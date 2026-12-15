#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use hunt_domain::{
    ApplicationStatus, AtsPlatform, CommunicationChannel, CompanyPolicy, CompanySlug, EmailEvent,
    EmailEventRecord, InterviewPack, MessageDirection, Opportunity, OpportunityId, OpportunityKind,
    RecruiterChannel, RecruiterLock, RecruiterMessage, RecruiterThread, ReplyApprovalState,
    RoleTrack, RollingCap, SubmittedVia,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::crypto::encrypt_vault_json;
use crate::pii::{validate_public_opportunity, validate_public_text};
use crate::tracker_io::{
    compute_pipeline_stats, ExportReport, ImportReport, PipelineStats, TrackerApplicationRow,
    TrackerLedgerFile, UpsertOutcome,
};
use crate::StoreError;

const MIGRATION_V1: &str = r#"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS opportunities (
    id TEXT PRIMARY KEY,
    company_slug TEXT NOT NULL,
    company_name TEXT NOT NULL,
    role TEXT NOT NULL,
    req_id TEXT NOT NULL,
    ats TEXT NOT NULL,
    track TEXT NOT NULL,
    kind_json TEXT NOT NULL,
    location TEXT NOT NULL,
    remote_eligible INTEGER NOT NULL,
    resume TEXT NOT NULL,
    url TEXT NOT NULL,
    wave TEXT NOT NULL,
    status TEXT NOT NULL,
    applied_date TEXT,
    submitted_via TEXT NOT NULL,
    notes TEXT NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_opportunities_company_req
    ON opportunities (company_slug, req_id)
    WHERE req_id <> '';

CREATE TABLE IF NOT EXISTS company_policies (
    company_slug TEXT PRIMARY KEY,
    max_applications INTEGER,
    window_days INTEGER
);

CREATE TABLE IF NOT EXISTS recruiter_locks (
    company_slug TEXT PRIMARY KEY,
    channel TEXT NOT NULL,
    reason TEXT NOT NULL,
    active INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS email_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    opportunity_id TEXT,
    company_slug TEXT NOT NULL,
    received_at_epoch INTEGER NOT NULL,
    event_kind TEXT NOT NULL,
    payload_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS interview_packs (
    opportunity_id TEXT PRIMARY KEY,
    company_slug TEXT NOT NULL,
    resume_artifact TEXT NOT NULL,
    jd_summary TEXT NOT NULL,
    company_brief TEXT NOT NULL,
    prep_topics_json TEXT NOT NULL
);
"#;

const MIGRATION_V2_TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS recruiter_threads (
    thread_id TEXT PRIMARY KEY,
    company_slug TEXT NOT NULL,
    opportunity_id TEXT,
    channel TEXT NOT NULL,
    counterpart_label TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS recruiter_messages (
    id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES recruiter_threads(thread_id) ON DELETE CASCADE,
    company_slug TEXT NOT NULL,
    opportunity_id TEXT,
    sender_label TEXT NOT NULL,
    channel TEXT NOT NULL,
    direction TEXT NOT NULL,
    subject TEXT,
    body TEXT NOT NULL,
    timestamp TEXT NOT NULL,
    approval_state_json TEXT NOT NULL,
    seq INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_recruiter_messages_thread_seq
    ON recruiter_messages (thread_id, seq);
"#;

/// Plaintext payload packaged inside an `EncryptedVaultEnvelope` for client-side WebCrypto unlock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultSnapshotPayload {
    pub schema_version: u8,
    pub updated_at: String,
    pub stats: PipelineStats,
    pub opportunities: Vec<Opportunity>,
    pub threads: Vec<RecruiterThread>,
    pub interview_packs: Vec<InterviewPack>,
}

/// Summary returned after writing an AES-256-GCM encrypted vault snapshot to disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedVaultReport {
    pub output_path: PathBuf,
    pub opportunities_count: usize,
    pub threads_count: usize,
    pub interview_packs_count: usize,
    pub iterations: u32,
}

/// Local-first SQLite store for HuntOS opportunities, policies, email events, and interview packs.
#[derive(Debug)]
pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
    /// Opens or creates a SQLite database at `path` and applies idempotent schema migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(StoreError::Io)?;
            }
        }
        let conn = Connection::open(path).map_err(StoreError::Sqlite)?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    /// Opens an isolated in-memory SQLite store (ideal for tests and ephemeral workflows).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory().map_err(StoreError::Sqlite)?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), StoreError> {
        self.conn
            .execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")
            .map_err(StoreError::Sqlite)?;
        self.conn
            .execute_batch(MIGRATION_V1)
            .map_err(StoreError::Sqlite)?;
        self.conn
            .execute(
                "INSERT OR IGNORE INTO schema_migrations (version) VALUES (1)",
                [],
            )
            .map_err(StoreError::Sqlite)?;

        self.conn
            .execute_batch(MIGRATION_V2_TABLES)
            .map_err(StoreError::Sqlite)?;

        if !self.table_has_column("email_events", "message_id")? {
            self.conn
                .execute("ALTER TABLE email_events ADD COLUMN message_id TEXT", [])
                .map_err(StoreError::Sqlite)?;
        }
        self.conn
            .execute(
                r#"
                CREATE UNIQUE INDEX IF NOT EXISTS idx_email_events_message_id
                    ON email_events (message_id)
                    WHERE message_id IS NOT NULL AND message_id <> ''
                "#,
                [],
            )
            .map_err(StoreError::Sqlite)?;
        self.conn
            .execute(
                "INSERT OR IGNORE INTO schema_migrations (version) VALUES (2)",
                [],
            )
            .map_err(StoreError::Sqlite)?;
        Ok(())
    }

    fn table_has_column(&self, table: &str, column: &str) -> Result<bool, StoreError> {
        let mut stmt = self
            .conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .map_err(StoreError::Sqlite)?;
        let names = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(StoreError::Sqlite)?;
        for name in names {
            if name.map_err(StoreError::Sqlite)? == column {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Returns the highest applied migration version.
    pub fn schema_version(&self) -> Result<u32, StoreError> {
        let ver: u32 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .map_err(StoreError::Sqlite)?;
        Ok(ver)
    }

    /// Deterministic upsert deduplicating on `OpportunityId` OR `(company_slug, req_id)`.
    pub fn upsert_opportunity(&mut self, opp: &Opportunity) -> Result<UpsertOutcome, StoreError> {
        let existing_id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM opportunities WHERE id = ?1",
                params![opp.id.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        let existing_by_req: Option<String> = if existing_id.is_none() && !opp.req_id.is_empty() {
            self.conn
                .query_row(
                    "SELECT id FROM opportunities WHERE company_slug = ?1 AND lower(req_id) = lower(?2)",
                    params![opp.company_slug.as_str(), &opp.req_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(StoreError::Sqlite)?
        } else {
            None
        };

        let target_id = existing_id
            .as_deref()
            .or(existing_by_req.as_deref())
            .unwrap_or_else(|| opp.id.as_str());
        let outcome = if existing_id.is_some() || existing_by_req.is_some() {
            UpsertOutcome::Updated
        } else {
            UpsertOutcome::Inserted
        };

        let kind_json = serde_json::to_string(&opp.kind).map_err(StoreError::Json)?;
        let remote_int = i32::from(opp.remote_eligible);

        self.conn
            .execute(
                r#"
                INSERT INTO opportunities (
                    id, company_slug, company_name, role, req_id, ats, track, kind_json,
                    location, remote_eligible, resume, url, wave, status, applied_date,
                    submitted_via, notes
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                ON CONFLICT(id) DO UPDATE SET
                    company_slug = excluded.company_slug,
                    company_name = excluded.company_name,
                    role = excluded.role,
                    req_id = excluded.req_id,
                    ats = excluded.ats,
                    track = excluded.track,
                    kind_json = excluded.kind_json,
                    location = excluded.location,
                    remote_eligible = excluded.remote_eligible,
                    resume = excluded.resume,
                    url = excluded.url,
                    wave = excluded.wave,
                    status = excluded.status,
                    applied_date = excluded.applied_date,
                    submitted_via = excluded.submitted_via,
                    notes = excluded.notes
                "#,
                params![
                    target_id,
                    opp.company_slug.as_str(),
                    &opp.company_name,
                    &opp.role,
                    &opp.req_id,
                    opp.ats.as_str(),
                    opp.track.as_str(),
                    &kind_json,
                    &opp.location,
                    remote_int,
                    &opp.resume,
                    &opp.url,
                    &opp.wave,
                    opp.status.as_tracker_str(),
                    opp.applied_date.as_deref(),
                    opp.submitted_via.as_str(),
                    &opp.notes,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        Ok(outcome)
    }

    pub fn get_opportunity(&self, id: &OpportunityId) -> Result<Opportunity, StoreError> {
        let row = self
            .conn
            .query_row(
                r#"
                SELECT id, company_slug, company_name, role, req_id, ats, track, kind_json,
                       location, remote_eligible, resume, url, wave, status, applied_date,
                       submitted_via, notes
                FROM opportunities
                WHERE id = ?1
                "#,
                params![id.as_str()],
                row_to_raw_opportunity,
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        match row {
            Some(raw) => decode_raw_opportunity(raw),
            None => Err(StoreError::NotFound(id.clone())),
        }
    }

    pub fn list_opportunities(&self) -> Result<Vec<Opportunity>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT id, company_slug, company_name, role, req_id, ats, track, kind_json,
                       location, remote_eligible, resume, url, wave, status, applied_date,
                       submitted_via, notes
                FROM opportunities
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map([], row_to_raw_opportunity)
            .map_err(StoreError::Sqlite)?;

        let mut out = Vec::new();
        for item in rows {
            let raw = item.map_err(StoreError::Sqlite)?;
            out.push(decode_raw_opportunity(raw)?);
        }
        sort_opportunities(&mut out);
        Ok(out)
    }

    pub fn list_opportunities_by_company(
        &self,
        company: &CompanySlug,
    ) -> Result<Vec<Opportunity>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT id, company_slug, company_name, role, req_id, ats, track, kind_json,
                       location, remote_eligible, resume, url, wave, status, applied_date,
                       submitted_via, notes
                FROM opportunities
                WHERE company_slug = ?1
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map(params![company.as_str()], row_to_raw_opportunity)
            .map_err(StoreError::Sqlite)?;

        let mut out = Vec::new();
        for item in rows {
            let raw = item.map_err(StoreError::Sqlite)?;
            out.push(decode_raw_opportunity(raw)?);
        }
        sort_opportunities(&mut out);
        Ok(out)
    }

    /// Upserts a company's rolling application cap and recruiter lock state.
    pub fn upsert_company_policy(&mut self, policy: &CompanyPolicy) -> Result<(), StoreError> {
        let (max_apps, window_days) = match policy.rolling_cap() {
            Some(cap) => (
                Some(i64::from(cap.max_applications())),
                Some(i64::from(cap.window_days())),
            ),
            None => (None, None),
        };
        self.conn
            .execute(
                r#"
                INSERT INTO company_policies (company_slug, max_applications, window_days)
                VALUES (?1, ?2, ?3)
                ON CONFLICT(company_slug) DO UPDATE SET
                    max_applications = excluded.max_applications,
                    window_days = excluded.window_days
                "#,
                params![policy.company().as_str(), max_apps, window_days],
            )
            .map_err(StoreError::Sqlite)?;

        match policy.recruiter_lock() {
            RecruiterLock::Unlocked => {
                self.conn
                    .execute(
                        "DELETE FROM recruiter_locks WHERE company_slug = ?1",
                        params![policy.company().as_str()],
                    )
                    .map_err(StoreError::Sqlite)?;
            }
            RecruiterLock::Locked { channel, reason } => {
                self.conn
                    .execute(
                        r#"
                        INSERT INTO recruiter_locks (company_slug, channel, reason, active)
                        VALUES (?1, ?2, ?3, 1)
                        ON CONFLICT(company_slug) DO UPDATE SET
                            channel = excluded.channel,
                            reason = excluded.reason,
                            active = 1
                        "#,
                        params![policy.company().as_str(), channel.as_str(), reason],
                    )
                    .map_err(StoreError::Sqlite)?;
            }
        }
        Ok(())
    }

    pub fn get_company_policy(
        &self,
        company: &CompanySlug,
    ) -> Result<Option<CompanyPolicy>, StoreError> {
        let cap_row: Option<(Option<u16>, Option<u16>)> = self
            .conn
            .query_row(
                "SELECT max_applications, window_days FROM company_policies WHERE company_slug = ?1",
                params![company.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        let lock_row: Option<(String, String, i32)> = self
            .conn
            .query_row(
                "SELECT channel, reason, active FROM recruiter_locks WHERE company_slug = ?1",
                params![company.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        if cap_row.is_none() && lock_row.is_none() {
            return Ok(None);
        }

        let rolling_cap = match cap_row {
            Some((Some(max_apps), Some(days))) => {
                Some(RollingCap::new(max_apps, days).map_err(StoreError::Domain)?)
            }
            _ => None,
        };

        let recruiter_lock = match lock_row {
            Some((chan_str, reason, active)) if active != 0 => RecruiterLock::Locked {
                channel: RecruiterChannel::parse(&chan_str).map_err(StoreError::Domain)?,
                reason,
            },
            _ => RecruiterLock::Unlocked,
        };

        Ok(Some(CompanyPolicy::new(
            company.clone(),
            rolling_cap,
            recruiter_lock,
        )))
    }

    /// Evaluates whether submitting `opportunity_id` for `company` satisfies stored policy guardrails.
    pub fn check_submission_policy(
        &self,
        company: &CompanySlug,
        opportunity_id: &OpportunityId,
    ) -> Result<(), StoreError> {
        let Some(policy) = self.get_company_policy(company)? else {
            return Ok(());
        };
        let company_opps = self.list_opportunities_by_company(company)?;
        let recent_count = company_opps
            .iter()
            .filter(|opp| opp.status.counts_toward_rolling_cap())
            .count();
        let existing_submitted_ids: Vec<OpportunityId> = company_opps
            .iter()
            .filter(|opp| opp.status.counts_toward_rolling_cap())
            .map(|opp| opp.id.clone())
            .collect();
        policy
            .evaluate_submission(
                opportunity_id,
                u16::try_from(recent_count).unwrap_or(u16::MAX),
                &existing_submitted_ids,
            )
            .map_err(StoreError::Policy)
    }

    /// Persists an inbound email reconciliation event.
    pub fn record_email_event(&mut self, record: &EmailEventRecord) -> Result<i64, StoreError> {
        let payload_json = serde_json::to_string(&record.event).map_err(StoreError::Json)?;
        let received_i64 = i64::try_from(record.received_at_epoch).unwrap_or(i64::MAX);
        self.conn
            .execute(
                r#"
                INSERT INTO email_events (opportunity_id, company_slug, received_at_epoch, event_kind, payload_json)
                VALUES (?1, ?2, ?3, ?4, ?5)
                "#,
                params![
                    record.opportunity_id.as_ref().map(OpportunityId::as_str),
                    record.company_slug.as_str(),
                    received_i64,
                    record.event.kind_str(),
                    &payload_json,
                ],
            )
            .map_err(StoreError::Sqlite)?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Returns `true` if an inbound email with `message_id` has already been ingested.
    pub fn has_email_message_id(&self, message_id: &str) -> Result<bool, StoreError> {
        let trimmed = message_id.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM email_events WHERE message_id = ?1 LIMIT 1",
                params![trimmed],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::Sqlite)?;
        Ok(exists.is_some())
    }

    /// Persists an inbound email reconciliation event deduplicated by `message_id`.
    /// Returns `Ok(None)` without mutating the database when `message_id` was already ingested.
    pub fn record_email_event_dedup(
        &mut self,
        message_id: &str,
        record: &EmailEventRecord,
    ) -> Result<Option<i64>, StoreError> {
        let trimmed = message_id.trim();
        if !trimmed.is_empty() && self.has_email_message_id(trimmed)? {
            return Ok(None);
        }
        let payload_json = serde_json::to_string(&record.event).map_err(StoreError::Json)?;
        let received_i64 = i64::try_from(record.received_at_epoch).unwrap_or(i64::MAX);
        let msg_id_opt = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        self.conn
            .execute(
                r#"
                INSERT INTO email_events (opportunity_id, company_slug, received_at_epoch, event_kind, payload_json, message_id)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                "#,
                params![
                    record.opportunity_id.as_ref().map(OpportunityId::as_str),
                    record.company_slug.as_str(),
                    received_i64,
                    record.event.kind_str(),
                    &payload_json,
                    msg_id_opt,
                ],
            )
            .map_err(StoreError::Sqlite)?;
        Ok(Some(self.conn.last_insert_rowid()))
    }

    /// Transitions an opportunity's lifecycle status while guaranteeing its original `applied_date`
    /// is never cleared or mutated (preserving historical daily submission velocity).
    pub fn reconcile_opportunity_status_preserving_applied_date(
        &mut self,
        opp_id: &OpportunityId,
        next_status: ApplicationStatus,
        note_suffix: Option<&str>,
    ) -> Result<Opportunity, StoreError> {
        let mut opp = self.get_opportunity(opp_id)?;
        let original_applied_date = opp.applied_date.clone();
        opp.status = next_status;
        if let Some(suffix) = note_suffix.map(str::trim).filter(|s| !s.is_empty()) {
            if !opp.notes.contains(suffix) {
                if opp.notes.is_empty() {
                    opp.notes = suffix.to_owned();
                } else {
                    opp.notes.push_str(" | ");
                    opp.notes.push_str(suffix);
                }
            }
        }
        opp.applied_date = original_applied_date;
        self.upsert_opportunity(&opp)?;
        Ok(opp)
    }

    /// Updates an opportunity's lifecycle `status`, optional `notes`, and optional `applied_date`
    /// while strictly enforcing:
    /// 1. Zero-PII invariant on `notes` (fails closed with `StoreError::PiiDetected` before write).
    /// 2. `applied_date` preservation: an already-set `applied_date` is never wiped when
    ///    transitioning to `interview`, `declined`, `submitted`, etc.
    /// 3. When transitioning to `submitted` and `applied_date` is blank, populates the provided
    ///    `applied_date` or `default_today_iso` (`YYYY-MM-DD`).
    pub fn update_application_status_and_notes(
        &mut self,
        opp_id: &OpportunityId,
        next_status: ApplicationStatus,
        notes: Option<&str>,
        applied_date: Option<&str>,
        default_today_iso: &str,
    ) -> Result<Opportunity, StoreError> {
        if let Some(new_notes) = notes {
            validate_public_text("notes", new_notes)?;
        }

        let mut opp = self.get_opportunity(opp_id)?;
        let existing_date = opp
            .applied_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let requested_date = applied_date
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        if let Some(ref date_str) = requested_date {
            if !is_valid_iso_date(date_str) {
                return Err(StoreError::Backend(format!(
                    "invalid applied_date '{date_str}': expected YYYY-MM-DD"
                )));
            }
        }

        opp.status = next_status;
        if let Some(new_notes) = notes {
            opp.notes = new_notes.trim().to_owned();
        }

        opp.applied_date = match existing_date {
            Some(preserved) => Some(preserved),
            None => match requested_date {
                Some(explicit) => Some(explicit),
                None if next_status == ApplicationStatus::Submitted => {
                    let fallback = default_today_iso.trim();
                    if is_valid_iso_date(fallback) {
                        Some(fallback.to_owned())
                    } else {
                        None
                    }
                }
                None => None,
            },
        };

        self.upsert_opportunity(&opp)?;
        Ok(opp)
    }

    /// Inserts or updates a unified recruiter thread and its messages in SQLite.
    pub fn upsert_recruiter_thread(&mut self, thread: &RecruiterThread) -> Result<(), StoreError> {
        let channel_str = serde_json::to_string(&thread.channel).map_err(StoreError::Json)?;
        self.conn
            .execute(
                r#"
                INSERT INTO recruiter_threads (
                    thread_id, company_slug, opportunity_id, channel, counterpart_label
                ) VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(thread_id) DO UPDATE SET
                    company_slug = excluded.company_slug,
                    opportunity_id = COALESCE(excluded.opportunity_id, recruiter_threads.opportunity_id),
                    channel = excluded.channel,
                    counterpart_label = excluded.counterpart_label
                "#,
                params![
                    &thread.thread_id,
                    thread.company_slug.as_str(),
                    thread.opportunity_id.as_ref().map(OpportunityId::as_str),
                    &channel_str,
                    &thread.counterpart_label,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        for msg in &thread.messages {
            self.append_recruiter_message(&thread.thread_id, msg)?;
        }
        Ok(())
    }

    /// Appends or updates a message inside an existing recruiter thread.
    pub fn append_recruiter_message(
        &mut self,
        thread_id: &str,
        msg: &RecruiterMessage,
    ) -> Result<(), StoreError> {
        let thread_exists: Option<String> = self
            .conn
            .query_row(
                "SELECT thread_id FROM recruiter_threads WHERE thread_id = ?1",
                params![thread_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::Sqlite)?;
        if thread_exists.is_none() {
            return Err(StoreError::ThreadNotFound(thread_id.to_owned()));
        }

        let existing_seq: Option<i64> = self
            .conn
            .query_row(
                "SELECT seq FROM recruiter_messages WHERE id = ?1",
                params![&msg.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        let seq = match existing_seq {
            Some(s) => s,
            None => self
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM recruiter_messages WHERE thread_id = ?1",
                    params![thread_id],
                    |row| row.get(0),
                )
                .map_err(StoreError::Sqlite)?,
        };

        let channel_json = serde_json::to_string(&msg.channel).map_err(StoreError::Json)?;
        let direction_json = serde_json::to_string(&msg.direction).map_err(StoreError::Json)?;
        let approval_json = serde_json::to_string(&msg.approval_state).map_err(StoreError::Json)?;

        self.conn
            .execute(
                r#"
                INSERT INTO recruiter_messages (
                    id, thread_id, company_slug, opportunity_id, sender_label,
                    channel, direction, subject, body, timestamp, approval_state_json, seq
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                ON CONFLICT(id) DO UPDATE SET
                    company_slug = excluded.company_slug,
                    opportunity_id = excluded.opportunity_id,
                    sender_label = excluded.sender_label,
                    channel = excluded.channel,
                    direction = excluded.direction,
                    subject = excluded.subject,
                    body = excluded.body,
                    timestamp = excluded.timestamp,
                    approval_state_json = excluded.approval_state_json
                "#,
                params![
                    &msg.id,
                    thread_id,
                    msg.company_slug.as_str(),
                    msg.opportunity_id.as_ref().map(OpportunityId::as_str),
                    &msg.sender_label,
                    &channel_json,
                    &direction_json,
                    msg.subject.as_deref(),
                    &msg.body,
                    &msg.timestamp,
                    &approval_json,
                    seq,
                ],
            )
            .map_err(StoreError::Sqlite)?;
        Ok(())
    }

    /// Updates the `ReplyApprovalState` of a persisted recruiter message.
    pub fn update_recruiter_message_state(
        &mut self,
        thread_id: &str,
        message_id: &str,
        state: &ReplyApprovalState,
    ) -> Result<(), StoreError> {
        let approval_json = serde_json::to_string(state).map_err(StoreError::Json)?;
        let updated = self
            .conn
            .execute(
                "UPDATE recruiter_messages SET approval_state_json = ?1 WHERE thread_id = ?2 AND id = ?3",
                params![&approval_json, thread_id, message_id],
            )
            .map_err(StoreError::Sqlite)?;
        if updated == 0 {
            return Err(StoreError::MessageNotFound {
                thread_id: thread_id.to_owned(),
                message_id: message_id.to_owned(),
            });
        }
        Ok(())
    }

    /// Fetches a unified recruiter thread and all its messages in chronological sequence order.
    pub fn get_recruiter_thread(&self, thread_id: &str) -> Result<RecruiterThread, StoreError> {
        let row = self
            .conn
            .query_row(
                r#"
                SELECT thread_id, company_slug, opportunity_id, channel, counterpart_label
                FROM recruiter_threads
                WHERE thread_id = ?1
                "#,
                params![thread_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        let Some((tid, comp_str, opp_opt, channel_json, counterpart_label)) = row else {
            return Err(StoreError::ThreadNotFound(thread_id.to_owned()));
        };

        let company_slug = CompanySlug::parse(comp_str).map_err(StoreError::Domain)?;
        let opportunity_id = match opp_opt {
            Some(raw) => Some(OpportunityId::parse(raw).map_err(StoreError::Domain)?),
            None => None,
        };
        let channel: CommunicationChannel =
            serde_json::from_str(&channel_json).map_err(StoreError::Json)?;
        let messages = self.list_messages_for_thread(&tid)?;

        Ok(RecruiterThread {
            thread_id: tid,
            company_slug,
            opportunity_id,
            channel,
            counterpart_label,
            messages,
        })
    }

    /// Lists all persisted recruiter threads across Email and LinkedIn channels.
    pub fn list_recruiter_threads(&self) -> Result<Vec<RecruiterThread>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT thread_id FROM recruiter_threads ORDER BY company_slug ASC, thread_id ASC",
            )
            .map_err(StoreError::Sqlite)?;
        let ids = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(StoreError::Sqlite)?;

        let mut threads = Vec::new();
        for id_res in ids {
            let tid = id_res.map_err(StoreError::Sqlite)?;
            threads.push(self.get_recruiter_thread(&tid)?);
        }
        Ok(threads)
    }

    fn list_messages_for_thread(
        &self,
        thread_id: &str,
    ) -> Result<Vec<RecruiterMessage>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT id, company_slug, opportunity_id, sender_label, channel, direction,
                       subject, body, timestamp, approval_state_json
                FROM recruiter_messages
                WHERE thread_id = ?1
                ORDER BY seq ASC
                "#,
            )
            .map_err(StoreError::Sqlite)?;

        let rows = stmt
            .query_map(params![thread_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                ))
            })
            .map_err(StoreError::Sqlite)?;

        let mut messages = Vec::new();
        for item in rows {
            let (
                id,
                comp_str,
                opp_opt,
                sender_label,
                channel_json,
                direction_json,
                subject,
                body,
                timestamp,
                approval_json,
            ) = item.map_err(StoreError::Sqlite)?;

            let company_slug = CompanySlug::parse(comp_str).map_err(StoreError::Domain)?;
            let opportunity_id = match opp_opt {
                Some(raw) => Some(OpportunityId::parse(raw).map_err(StoreError::Domain)?),
                None => None,
            };
            let channel: CommunicationChannel =
                serde_json::from_str(&channel_json).map_err(StoreError::Json)?;
            let direction: MessageDirection =
                serde_json::from_str(&direction_json).map_err(StoreError::Json)?;
            let approval_state: ReplyApprovalState =
                serde_json::from_str(&approval_json).map_err(StoreError::Json)?;

            messages.push(RecruiterMessage {
                id,
                company_slug,
                opportunity_id,
                sender_label,
                channel,
                direction,
                subject,
                body,
                timestamp,
                approval_state,
            });
        }
        Ok(messages)
    }

    pub fn list_email_events(
        &self,
        company: &CompanySlug,
    ) -> Result<Vec<EmailEventRecord>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT opportunity_id, company_slug, received_at_epoch, payload_json
                FROM email_events
                WHERE company_slug = ?1
                ORDER BY received_at_epoch DESC, id DESC
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map(params![company.as_str()], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(StoreError::Sqlite)?;

        let mut out = Vec::new();
        for item in rows {
            let (opp_id, comp_str, ts, payload_json) = item.map_err(StoreError::Sqlite)?;
            let opportunity_id = match opp_id {
                Some(raw) => Some(OpportunityId::parse(raw).map_err(StoreError::Domain)?),
                None => None,
            };
            let company_slug = CompanySlug::parse(comp_str).map_err(StoreError::Domain)?;
            let event: EmailEvent =
                serde_json::from_str(&payload_json).map_err(StoreError::Json)?;
            out.push(EmailEventRecord {
                opportunity_id,
                company_slug,
                received_at_epoch: u64::try_from(ts).unwrap_or(0),
                event,
            });
        }
        Ok(out)
    }

    pub fn upsert_interview_pack(&mut self, pack: &InterviewPack) -> Result<(), StoreError> {
        let topics_json = serde_json::to_string(&pack.prep_topics).map_err(StoreError::Json)?;
        self.conn
            .execute(
                r#"
                INSERT INTO interview_packs (
                    opportunity_id, company_slug, resume_artifact, jd_summary, company_brief, prep_topics_json
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                ON CONFLICT(opportunity_id) DO UPDATE SET
                    company_slug = excluded.company_slug,
                    resume_artifact = excluded.resume_artifact,
                    jd_summary = excluded.jd_summary,
                    company_brief = excluded.company_brief,
                    prep_topics_json = excluded.prep_topics_json
                "#,
                params![
                    pack.opportunity_id.as_str(),
                    pack.company_slug.as_str(),
                    &pack.resume_artifact,
                    &pack.jd_summary,
                    &pack.company_brief,
                    &topics_json,
                ],
            )
            .map_err(StoreError::Sqlite)?;
        Ok(())
    }

    pub fn get_interview_pack(&self, opp_id: &OpportunityId) -> Result<InterviewPack, StoreError> {
        let row = self
            .conn
            .query_row(
                r#"
                SELECT opportunity_id, company_slug, resume_artifact, jd_summary, company_brief, prep_topics_json
                FROM interview_packs
                WHERE opportunity_id = ?1
                "#,
                params![opp_id.as_str()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        match row {
            Some((id_str, comp_str, resume_artifact, jd_summary, company_brief, topics_json)) => {
                let opportunity_id = OpportunityId::parse(id_str).map_err(StoreError::Domain)?;
                let company_slug = CompanySlug::parse(comp_str).map_err(StoreError::Domain)?;
                let prep_topics: Vec<String> =
                    serde_json::from_str(&topics_json).map_err(StoreError::Json)?;
                Ok(InterviewPack {
                    opportunity_id,
                    company_slug,
                    resume_artifact,
                    jd_summary,
                    company_brief,
                    prep_topics,
                })
            }
            None => Err(StoreError::NotFound(opp_id.clone())),
        }
    }

    /// Lists all persisted interview preparation packs ordered by opportunity ID.
    pub fn list_interview_packs(&self) -> Result<Vec<InterviewPack>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT opportunity_id, company_slug, resume_artifact, jd_summary, company_brief, prep_topics_json
                FROM interview_packs
                ORDER BY opportunity_id ASC
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })
            .map_err(StoreError::Sqlite)?;

        let mut packs = Vec::new();
        for item in rows {
            let (id_str, comp_str, resume_artifact, jd_summary, company_brief, topics_json) =
                item.map_err(StoreError::Sqlite)?;
            let opportunity_id = OpportunityId::parse(id_str).map_err(StoreError::Domain)?;
            let company_slug = CompanySlug::parse(comp_str).map_err(StoreError::Domain)?;
            let prep_topics: Vec<String> =
                serde_json::from_str(&topics_json).map_err(StoreError::Json)?;
            packs.push(InterviewPack {
                opportunity_id,
                company_slug,
                resume_artifact,
                jd_summary,
                company_brief,
                prep_topics,
            });
        }
        Ok(packs)
    }

    /// Losslessly imports a `job-search-tracker/data/applications.json` document into SQLite,
    /// deduplicating by `(company_slug, req_id)` and `OpportunityId`.
    pub fn import_tracker_json(&mut self, raw_json: &str) -> Result<ImportReport, StoreError> {
        let ledger: TrackerLedgerFile = serde_json::from_str(raw_json).map_err(StoreError::Json)?;
        let total_in_file = ledger.applications.len();
        let mut inserted = 0usize;
        let mut updated = 0usize;
        let mut skipped_duplicates = 0usize;
        let mut seen_in_batch: BTreeSet<(String, String)> = BTreeSet::new();

        for row in ledger.applications {
            let opp = row.into_opportunity().map_err(StoreError::Domain)?;
            if !opp.req_id.is_empty() {
                let key = (
                    opp.company_slug.as_str().to_owned(),
                    opp.req_id.to_ascii_lowercase(),
                );
                if !seen_in_batch.insert(key) {
                    skipped_duplicates += 1;
                    continue;
                }
            }
            match self.upsert_opportunity(&opp)? {
                UpsertOutcome::Inserted => inserted += 1,
                UpsertOutcome::Updated => updated += 1,
            }
        }

        Ok(ImportReport {
            total_in_file,
            inserted,
            updated,
            skipped_duplicates,
            daily_goal: ledger.daily_goal,
            campaign_name: ledger.campaign_name,
        })
    }

    /// Computes full pipeline aggregate statistics from the SQLite ledger.
    pub fn compute_stats(
        &self,
        daily_goal: u16,
        campaign_name: &str,
        updated_at: &str,
    ) -> Result<PipelineStats, StoreError> {
        let apps = self.list_opportunities()?;
        Ok(compute_pipeline_stats(
            &apps,
            daily_goal,
            campaign_name,
            updated_at,
        ))
    }

    /// Validates EVERY stored opportunity through the zero-PII gate (failing closed before
    /// writing any file) and exports GitHub Pages–ready `applications.json` and `stats.json`.
    pub fn export_public_snapshot(
        &self,
        out_dir: impl AsRef<Path>,
        daily_goal: u16,
        campaign_name: &str,
        updated_at: &str,
    ) -> Result<ExportReport, StoreError> {
        let apps = self.list_opportunities()?;
        for opp in &apps {
            validate_public_opportunity(opp).map_err(StoreError::PiiDetected)?;
        }

        let stats = compute_pipeline_stats(&apps, daily_goal, campaign_name, updated_at);
        let ledger = TrackerLedgerFile {
            schema_version: 1,
            updated_at: updated_at.to_owned(),
            daily_goal,
            campaign_name: campaign_name.to_owned(),
            applications: apps
                .iter()
                .map(TrackerApplicationRow::from_opportunity)
                .collect(),
        };

        let out_root = out_dir.as_ref();
        fs::create_dir_all(out_root).map_err(StoreError::Io)?;

        let applications_path = out_root.join("applications.json");
        let stats_path = out_root.join("stats.json");

        let apps_json = serde_json::to_string_pretty(&ledger).map_err(StoreError::Json)? + "\n";
        let stats_json = serde_json::to_string_pretty(&stats).map_err(StoreError::Json)? + "\n";

        fs::write(&applications_path, apps_json).map_err(StoreError::Io)?;
        fs::write(&stats_path, stats_json).map_err(StoreError::Io)?;

        Ok(ExportReport {
            records_exported: apps.len(),
            applications_path,
            stats_path,
        })
    }

    /// Exports opportunities, recruiter threads, interview packs, and aggregate stats into a
    /// single WebCrypto-compatible AES-256-GCM authenticated ciphertext JSON file.
    /// Zero plaintext PII is ever written to disk.
    pub fn export_encrypted_vault(
        &self,
        output_path: impl AsRef<Path>,
        passphrase: &str,
        daily_goal: u16,
        campaign_name: &str,
        updated_at: &str,
    ) -> Result<EncryptedVaultReport, StoreError> {
        let opportunities = self.list_opportunities()?;
        let threads = self.list_recruiter_threads()?;
        let interview_packs = self.list_interview_packs()?;
        let stats = compute_pipeline_stats(&opportunities, daily_goal, campaign_name, updated_at);

        let payload = VaultSnapshotPayload {
            schema_version: 1,
            updated_at: updated_at.to_owned(),
            stats,
            opportunities,
            threads,
            interview_packs,
        };

        let opportunities_count = payload.opportunities.len();
        let threads_count = payload.threads.len();
        let interview_packs_count = payload.interview_packs.len();

        let plaintext = serde_json::to_string(&payload).map_err(StoreError::Json)?;
        let envelope = encrypt_vault_json(&plaintext, passphrase)?;
        let envelope_json =
            serde_json::to_string_pretty(&envelope).map_err(StoreError::Json)? + "\n";

        let target = output_path.as_ref();
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(StoreError::Io)?;
            }
        }
        fs::write(target, envelope_json).map_err(StoreError::Io)?;

        Ok(EncryptedVaultReport {
            output_path: target.to_path_buf(),
            opportunities_count,
            threads_count,
            interview_packs_count,
            iterations: envelope.iterations,
        })
    }
}

struct RawOpportunityRow {
    id: String,
    company_slug: String,
    company_name: String,
    role: String,
    req_id: String,
    ats: String,
    track: String,
    kind_json: String,
    location: String,
    remote_eligible: i32,
    resume: String,
    url: String,
    wave: String,
    status: String,
    applied_date: Option<String>,
    submitted_via: String,
    notes: String,
}

fn row_to_raw_opportunity(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawOpportunityRow> {
    Ok(RawOpportunityRow {
        id: row.get(0)?,
        company_slug: row.get(1)?,
        company_name: row.get(2)?,
        role: row.get(3)?,
        req_id: row.get(4)?,
        ats: row.get(5)?,
        track: row.get(6)?,
        kind_json: row.get(7)?,
        location: row.get(8)?,
        remote_eligible: row.get(9)?,
        resume: row.get(10)?,
        url: row.get(11)?,
        wave: row.get(12)?,
        status: row.get(13)?,
        applied_date: row.get(14)?,
        submitted_via: row.get(15)?,
        notes: row.get(16)?,
    })
}

fn decode_raw_opportunity(raw: RawOpportunityRow) -> Result<Opportunity, StoreError> {
    let id = OpportunityId::parse(raw.id).map_err(StoreError::Domain)?;
    let company_slug = CompanySlug::parse(raw.company_slug).map_err(StoreError::Domain)?;
    let ats = AtsPlatform::parse(&raw.ats).map_err(StoreError::Domain)?;
    let track = RoleTrack::parse(&raw.track).map_err(StoreError::Domain)?;
    let kind: OpportunityKind = serde_json::from_str(&raw.kind_json).map_err(StoreError::Json)?;
    let status = ApplicationStatus::parse_tracker_str(&raw.status).map_err(StoreError::Domain)?;
    let submitted_via = SubmittedVia::parse(&raw.submitted_via).map_err(StoreError::Domain)?;

    Ok(Opportunity {
        id,
        company_slug,
        company_name: raw.company_name,
        role: raw.role,
        req_id: raw.req_id,
        ats,
        track,
        kind,
        location: raw.location,
        remote_eligible: raw.remote_eligible != 0,
        resume: raw.resume,
        url: raw.url,
        wave: raw.wave,
        status,
        applied_date: raw.applied_date,
        submitted_via,
        notes: raw.notes,
    })
}

fn sort_opportunities(apps: &mut [Opportunity]) {
    apps.sort_by(|a, b| {
        a.status
            .sort_rank()
            .cmp(&b.status.sort_rank())
            .then_with(|| match (&a.applied_date, &b.applied_date) {
                (Some(da), Some(db)) => db.cmp(da),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| {
                a.company_name
                    .to_ascii_lowercase()
                    .cmp(&b.company_name.to_ascii_lowercase())
            })
            .then_with(|| {
                a.role
                    .to_ascii_lowercase()
                    .cmp(&b.role.to_ascii_lowercase())
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Returns today's UTC calendar date formatted as `YYYY-MM-DD` using stdlib only.
pub fn today_iso_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}")
}

fn is_valid_iso_date(raw: &str) -> bool {
    let b = raw.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits_ok = b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit);
    if !digits_ok {
        return false;
    }
    let month = raw[5..7].parse::<u8>().unwrap_or(0);
    let day = raw[8..10].parse::<u8>().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

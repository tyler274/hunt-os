#![forbid(unsafe_code)]

pub mod credential_audit;
pub mod crypto;
pub mod entities;
pub mod fundraising;
pub mod fundraising_brief;
pub mod migration;
pub mod pii;
pub mod prep_studio;
pub mod reports;
pub mod schema;
pub mod sqlite;
pub mod watchlist;
pub mod work_style;

use std::collections::BTreeMap;

use hunt_domain::{ApplicationStatus, CompanySlug, DomainError, OpportunityId, PolicyViolation};
use thiserror::Error;

pub use credential_audit::CredentialAuditEntry;
pub use crypto::{
    decrypt_vault_json, derive_aes256_key, encrypt_vault_json, encrypt_vault_with_params,
    EncryptedVaultEnvelope, VAULT_CIPHER_ID, VAULT_ENVELOPE_VERSION, VAULT_IV_LEN, VAULT_KDF_ID,
    VAULT_PBKDF2_ITERATIONS, VAULT_SALT_LEN,
};
pub use fundraising::{
    DraftInput, FirmImport, FirmImportFile, FundraisingFirm, FundraisingFirmPatch,
    FundraisingImportReport, FundraisingSummary, IntroDraft, InvestorContact, SourceLink,
    FUNDRAISING_IMPORT_SCHEMA_VERSION,
};
pub use fundraising_brief::ResearchBrief;
pub use hunt_ledger::{
    compute_pipeline_stats, AtsCount, CompanyCount, DateCount, KindSplitStats, PipelineStats,
    ResumeCount, StatusCount, TotalsStats, TrackCount, TrackerApplicationRow, TrackerLedgerFile,
    WaveCount, CAMPAIGN_START_DATE,
};
pub use migration::Migrator;
pub use pii::{
    validate_public_opportunity, validate_public_record, validate_public_text,
    validate_public_text as validate_no_pii, PiiKind, PiiViolation,
};
pub use prep_studio::{
    NewPrepStudyModule, PrepCitation, PrepDifficulty, PrepQuizQuestion, PrepStudioSummary,
    PrepStudyModule, PrepTrack,
};
pub use reports::{ExportReport, ImportReport, UpsertOutcome};
pub use schema::{check_schema_compatibility, known_migrations, SchemaReport};
pub use sqlite::{
    campaign_today, today_iso_utc, AnswerCategory, AnswerStatus, AnswerSummary, ApplyItemStatus,
    ApplyItemUpdate, ApplyMode, ApplyRun, ApplyRunItem, ApplyRunStatus, ApplyRunWithItems,
    Assessment, AssessmentKind, AssessmentPatch, AssessmentStatus, AssessmentSummary, B2bLead,
    B2bLeadPatch, B2bLeadSummary, B2bStage, B2bVertical, BrowserScript, BrowserScriptFilter,
    BrowserScriptLanguage, CampaignClock, CandidateAnswer, CandidateAnswerPatch,
    EncryptedVaultReport, ImprovementTargetArea, NewBrowserScript, NewPracticeProblem,
    PracticeAttempt, PracticeDifficulty, PracticeLanguage, PracticeProblem, PracticeTestCase,
    SelfImprovementProposal, SqliteStore, SwarmMessage, SwarmMessageRole, VaultSnapshotPayload,
    BUILTIN_BROWSER_SCRIPT_ID, BUILTIN_BROWSER_SCRIPT_NAME, BUILTIN_DOCUMENT_SCRIPT,
    CAMPAIGN_TIME_ZONE,
};
pub use watchlist::{
    infer_ats_and_board_token, DiscoveredPosting, NewWatchedCompany, PostingStatus,
    UpsertDiscoveredPosting, WatchAts, WatchPriority, WatchedCompany, WatchedCompanyPatch,
    WatchlistIngestReport, WatchlistSummary, WatchlistSyncReport,
};
pub use work_style::{
    default_work_style_seed, new_work_style_session_id, WorkStyleSession, WorkStyleSessionStatus,
    WorkStyleSessionSummary, WorkStyleStore, WorkStyleTraitSnapshot,
};

/// Lightweight public-safe application ledger record used by `InMemoryStore` and `hunt-mcp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerRecord {
    pub id: OpportunityId,
    pub company: CompanySlug,
    pub role: String,
    pub status: ApplicationStatus,
    pub url: String,
    pub notes: String,
}

/// Storage boundary errors preserving full underlying causes.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("opportunity not found: {0}")]
    NotFound(OpportunityId),
    #[error("recruiter thread not found: {0}")]
    ThreadNotFound(String),
    #[error("recruiter message '{message_id}' not found in thread '{thread_id}'")]
    MessageNotFound {
        thread_id: String,
        message_id: String,
    },
    #[error("practice problem not found: {0}")]
    PracticeProblemNotFound(String),
    #[error("browser script not found: {0}")]
    BrowserScriptNotFound(String),
    #[error("candidate answer not found: {0}")]
    AnswerNotFound(String),
    #[error("invalid candidate answer: {0}")]
    InvalidCandidateAnswer(String),
    #[error("assessment not found: {0}")]
    AssessmentNotFound(String),
    #[error("invalid assessment: {0}")]
    InvalidAssessment(String),
    #[error("b2b lead not found: {0}")]
    B2bLeadNotFound(String),
    #[error("invalid b2b lead: {0}")]
    InvalidB2bLead(String),
    #[error("apply run not found: {0}")]
    ApplyRunNotFound(String),
    #[error("apply run item '{item_id}' not found in run '{run_id}'")]
    ApplyRunItemNotFound { run_id: String, item_id: String },
    #[error("invalid apply run: {0}")]
    InvalidApplyRun(String),
    #[error("watched company not found: {0}")]
    WatchedCompanyNotFound(String),
    #[error("invalid watched company: {0}")]
    InvalidWatchedCompany(String),
    #[error("discovered posting not found: {0}")]
    DiscoveredPostingNotFound(String),
    #[error("invalid discovered posting: {0}")]
    InvalidDiscoveredPosting(String),
    #[error("prep study module not found: {0}")]
    PrepModuleNotFound(String),
    #[error("invalid prep study module: {0}")]
    InvalidPrepModule(String),
    #[error("fundraising firm not found: {0}")]
    FundraisingFirmNotFound(String),
    #[error("invalid fundraising record: {0}")]
    InvalidFundraising(String),
    #[error("work style session not found: {0}")]
    WorkStyleSessionNotFound(String),
    #[error("invalid work style session: {0}")]
    InvalidWorkStyleSession(String),
    #[error("invalid credential audit row: {0}")]
    InvalidCredentialAudit(String),
    #[error("work style assessment error: {0}")]
    Assessment(#[from] hunt_domain::assessment::AssessmentError),
    #[error("public store write rejected: {0}")]
    PiiDetected(#[from] PiiViolation),
    #[error("domain validation error: {0}")]
    Domain(#[from] DomainError),
    #[error("submission blocked by policy: {0}")]
    Policy(#[from] PolicyViolation),
    #[error("database error: {0}")]
    Database(#[from] sea_orm::DbErr),
    #[error("json serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("vault encryption error: {0}")]
    Crypto(String),
    #[error("store backend error: {0}")]
    Backend(String),
    #[error(
        "database schema is newer than this hunt binary (unknown migrations: {}); \
         rebuild and restart hunt serve",
        unknown.join(", ")
    )]
    SchemaNewerThanBinary { unknown: Vec<String> },
}

impl From<hunt_api::WireParseError> for StoreError {
    fn from(err: hunt_api::WireParseError) -> Self {
        let family = err.family();
        let message = err.into_message();
        match family {
            hunt_api::WireFamily::ApplyRun => Self::InvalidApplyRun(message),
            hunt_api::WireFamily::Assessment => Self::InvalidAssessment(message),
            hunt_api::WireFamily::B2bLead => Self::InvalidB2bLead(message),
            hunt_api::WireFamily::CandidateAnswer => Self::InvalidCandidateAnswer(message),
        }
    }
}

/// Typed persistence boundary implemented by lightweight in-memory stores.
pub trait OpportunityStore {
    fn upsert(&mut self, record: LedgerRecord) -> Result<(), StoreError>;
    fn get(&self, id: &OpportunityId) -> Result<LedgerRecord, StoreError>;
    fn list_by_company(&self, company: &CompanySlug) -> Result<Vec<LedgerRecord>, StoreError>;
    fn count_all(&self) -> Result<usize, StoreError>;
}

/// Reference in-memory store enforcing the zero-PII boundary on every write.
#[derive(Debug, Default)]
pub struct InMemoryStore {
    records: BTreeMap<OpportunityId, LedgerRecord>,
}

impl InMemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl OpportunityStore for InMemoryStore {
    fn upsert(&mut self, record: LedgerRecord) -> Result<(), StoreError> {
        validate_public_record(&record)?;
        self.records.insert(record.id.clone(), record);
        Ok(())
    }

    fn get(&self, id: &OpportunityId) -> Result<LedgerRecord, StoreError> {
        self.records
            .get(id)
            .cloned()
            .ok_or_else(|| StoreError::NotFound(id.clone()))
    }

    fn list_by_company(&self, company: &CompanySlug) -> Result<Vec<LedgerRecord>, StoreError> {
        Ok(self
            .records
            .values()
            .filter(|rec| &rec.company == company)
            .cloned()
            .collect())
    }

    fn count_all(&self) -> Result<usize, StoreError> {
        Ok(self.records.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_domain::{
        AtsPlatform, CalendarDate, CompanyPolicy, EmailEvent, EmailEventRecord, EngagementModel,
        InterviewPack, Opportunity, OpportunityKind, RecruiterChannel, RecruiterLock, RoleTrack,
        RollingCap, SowStage, SubmittedVia,
    };

    fn sample_record(notes: &str) -> LedgerRecord {
        LedgerRecord {
            id: OpportunityId::parse("nvidia-jr2029015").expect("valid id"),
            company: CompanySlug::parse("nvidia").expect("valid company"),
            role: "Senior Compiler Engineer".to_owned(),
            status: ApplicationStatus::Submitted,
            url: "https://nvidia.wd5.myworkdayjobs.com/en-US/NVIDIAExternalCareerSite".to_owned(),
            notes: notes.to_owned(),
        }
    }

    #[test]
    fn in_memory_store_accepts_clean_records() {
        let mut store = InMemoryStore::new();
        let rec = sample_record("Verified Application Received on Candidate Home");
        let id = rec.id.clone();
        let company = rec.company.clone();

        store.upsert(rec.clone()).expect("clean record allowed");
        assert_eq!(store.count_all().expect("count"), 1);
        assert_eq!(store.get(&id).expect("fetched"), rec);
        assert_eq!(store.list_by_company(&company).expect("listed").len(), 1);
    }

    #[test]
    fn zero_pii_validator_rejects_email_phone_address_ssn_and_tokens() {
        let mut store = InMemoryStore::new();

        let email_note = format!("Reach {}@example.test for details", "candidate");
        assert!(matches!(
            store.upsert(sample_record(&email_note)),
            Err(StoreError::PiiDetected(PiiViolation {
                field: "notes",
                kind: PiiKind::EmailAddress,
            }))
        ));

        let phone_note = format!("Call ({}) {}-{} anytime", "555", "010", "0199");
        assert!(matches!(
            store.upsert(sample_record(&phone_note)),
            Err(StoreError::PiiDetected(PiiViolation {
                field: "notes",
                kind: PiiKind::PhoneNumber,
            }))
        ));

        let addr_note = format!("Office near {} Main {} downtown", "1234", "St");
        assert!(matches!(
            store.upsert(sample_record(&addr_note)),
            Err(StoreError::PiiDetected(PiiViolation {
                field: "notes",
                kind: PiiKind::StreetAddress,
            }))
        ));

        let directional_addr = format!("Located at ({} E. Washington {})", "5300", "Blvd");
        assert!(matches!(
            store.upsert(sample_record(&directional_addr)),
            Err(StoreError::PiiDetected(PiiViolation {
                field: "notes",
                kind: PiiKind::StreetAddress,
            }))
        ));

        // Benign prose and UUIDs must not trigger false positives.
        assert!(store
            .upsert(sample_record(
                "Series A (Dec 2025, led by Jane Street) — req 3cdaf5e6-10cc-4142-a5bd-6979efb5f904"
            ))
            .is_ok());

        let token_note = format!("token={}1234567890abcdef", "ghp_");
        assert!(matches!(
            store.upsert(sample_record(&token_note)),
            Err(StoreError::PiiDetected(PiiViolation {
                field: "notes",
                kind: PiiKind::SecretTokenPrefix,
            }))
        ));
    }

    #[test]
    fn sqlite_import_stats_policy_and_zero_pii_export_roundtrip() {
        let fixture = r#"{
          "schemaVersion": 1,
          "updatedAt": "2026-12-14T23:59:00Z",
          "dailyGoal": 100,
          "campaignName": "Systems & Health-AI Search",
          "applications": [
            {
              "id": "hippocratic-ai-16bc4536",
              "company": "Hippocratic AI",
              "role": "AI Engineer",
              "reqId": "16bc4536",
              "ats": "Ashby",
              "track": "Healthcare & Genomics",
              "location": "Menlo Park, CA",
              "remoteEligible": false,
              "compensation": "",
              "resume": "resume-health-bio-genomics.pdf",
              "url": "https://jobs.ashbyhq.com/Hippocratic%20AI/16bc4536/application",
              "wave": "Wave 2 Multi-Company",
              "status": "interview",
              "appliedDate": "2026-12-13",
              "submittedVia": "user_1click",
              "notes": "Recruiter screen invite received"
            },
            {
              "id": "nvidia-jr2029015",
              "company": "NVIDIA",
              "role": "Senior Compiler Engineer",
              "reqId": "JR2029015",
              "ats": "Workday",
              "track": "GPU & Silicon",
              "location": "Santa Clara, CA",
              "remoteEligible": true,
              "compensation": "$157.5k–$299k",
              "resume": "resume-nvidia-gpu-cuda.pdf",
              "url": "https://nvidia.wd5.myworkdayjobs.com/en-US/NVIDIAExternalCareerSite",
              "wave": "NVIDIA Wave 1",
              "status": "submitted",
              "appliedDate": "2026-12-14",
              "submittedVia": "agent_auto",
              "notes": "Verified Application Received"
            },
            {
              "id": "etched-0f9c",
              "company": "Etched",
              "role": "Inference Software Engineer",
              "reqId": "0f9c",
              "ats": "Ashby",
              "track": "GPU & Silicon",
              "location": "San Jose, CA",
              "remoteEligible": false,
              "compensation": "",
              "resume": "resume-silicon-gpu-systems.pdf",
              "url": "https://jobs.ashbyhq.com/Etched/0f9c",
              "wave": "Wave 3 Multi-Company",
              "status": "ready_to_submit",
              "appliedDate": null,
              "submittedVia": "pending",
              "notes": "Ready for 1-click Submit"
            },
            {
              "id": "wea-190",
              "company": "Washington Education Association",
              "role": "Data & Applications Engineer",
              "reqId": "190",
              "ats": "BambooHR",
              "track": "Union & Web",
              "location": "Federal Way, WA",
              "remoteEligible": false,
              "compensation": "$150k-$206k",
              "resume": "resume-cloud-observability.pdf",
              "url": "https://washingtonea.bamboohr.com/careers/190",
              "wave": "UnionJobs",
              "status": "action_needed",
              "appliedDate": "",
              "submittedVia": "pending",
              "notes": "Paused on human verification"
            },
            {
              "id": "nvidia-jr2026393",
              "company": "NVIDIA",
              "role": "Senior System SWE - GPU SW",
              "reqId": "JR2026393",
              "ats": "Workday",
              "track": "GPU & Silicon",
              "location": "US",
              "remoteEligible": false,
              "compensation": "",
              "resume": "",
              "url": "https://nvidia.wd5.myworkdayjobs.com/en-US/NVIDIAExternalCareerSite/userHome",
              "wave": "NVIDIA Prior Active",
              "status": "already_applied_prior",
              "appliedDate": "2026-09-11",
              "submittedVia": "prior",
              "notes": "Pre-existing Candidate Home active app"
            },
            {
              "id": "google-81025931946140358",
              "company": "Google",
              "role": "SWE III, Rust Migration",
              "reqId": "81025931946140358",
              "ats": "Google",
              "track": "Rust & Systems",
              "location": "Seattle, WA",
              "remoteEligible": false,
              "compensation": "$147k-$210k",
              "resume": "resume-google-rust-systems.pdf",
              "url": "https://www.google.com/about/careers/applications/jobs/results/81025931946140358",
              "wave": "Google Top 3+Alt",
              "status": "queued",
              "appliedDate": null,
              "submittedVia": "pending",
              "notes": "Google Lock #1"
            },
            {
              "id": "databricks-6544383002",
              "company": "Databricks",
              "role": "Senior SWE - DB Engine",
              "reqId": "6544383002",
              "ats": "Greenhouse",
              "track": "Rust & Systems",
              "location": "Mountain View, CA",
              "remoteEligible": false,
              "compensation": "$166k-$225k",
              "resume": "resume-silicon-gpu-systems.pdf",
              "url": "https://www.databricks.com/company/careers/job?gh_jid=6544383002",
              "wave": "Wave 2 Multi-Company",
              "status": "declined",
              "appliedDate": "2026-12-13",
              "submittedVia": "user_submitted",
              "notes": "Applied 2026-12-13; rejection received 2026-12-14"
            },
            {
              "id": "nvidia-jr2029015-dup",
              "company": "NVIDIA",
              "role": "Duplicate req row",
              "reqId": "JR2029015",
              "ats": "Workday",
              "track": "GPU & Silicon",
              "location": "Santa Clara, CA",
              "remoteEligible": true,
              "compensation": "",
              "resume": "",
              "url": "https://nvidia.wd5.myworkdayjobs.com/en-US/NVIDIAExternalCareerSite",
              "wave": "NVIDIA Wave 1",
              "status": "queued",
              "appliedDate": null,
              "submittedVia": "pending",
              "notes": "Should be deduplicated in batch"
            }
          ]
        }"#;

        let mut store = SqliteStore::open_in_memory().expect("open sqlite");
        assert_eq!(store.schema_version().expect("version"), 2);

        let report = store.import_tracker_json(fixture).expect("import ok");
        assert_eq!(report.total_in_file, 8);
        assert_eq!(report.inserted, 7);
        assert_eq!(report.updated, 0);
        assert_eq!(report.skipped_duplicates, 1);

        // Re-importing is idempotent (0 inserted, 7 updated).
        let report2 = store.import_tracker_json(fixture).expect("re-import ok");
        assert_eq!(report2.inserted, 0);
        assert_eq!(report2.updated, 7);

        // Upsert a Dabney.moe B2B consulting contract opportunity.
        let b2b_opp = Opportunity {
            id: OpportunityId::parse("acme-rust-audit").expect("valid id"),
            company_slug: CompanySlug::parse("acme-systems").expect("valid company"),
            company_name: "Acme Systems".to_owned(),
            role: "Fractional Rust & Kani Verification Architect".to_owned(),
            req_id: "B2B-001".to_owned(),
            ats: AtsPlatform::Custom,
            track: RoleTrack::B2bConsulting,
            kind: OpportunityKind::ContractB2B {
                billing_entity: "Dabney.moe".to_owned(),
                rate_range: Some("$225-$275/hr".to_owned()),
                engagement_model: EngagementModel::Retainer,
                sow_stage: SowStage::DiscoveryCall,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-rust-systems-agents.pdf".to_owned(),
            url: "https://example.org/consulting/b2b-001".to_owned(),
            wave: "Dabney.moe B2B".to_owned(),
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-14".to_owned()),
            submitted_via: SubmittedVia::UserSubmitted,
            notes: "Initial discovery proposal sent".to_owned(),
        };
        assert_eq!(
            store.upsert_opportunity(&b2b_opp).expect("b2b upsert"),
            UpsertOutcome::Inserted
        );

        let stats = store
            .compute_stats(
                100,
                "Systems & Health-AI Search",
                "2026-12-14T23:59:00Z",
                &CalendarDate::parse("2026-12-14").expect("date"),
            )
            .expect("stats");
        assert_eq!(stats.totals.all, 8);
        assert_eq!(stats.totals.interviews, 1);
        assert_eq!(stats.totals.submitted, 3); // 1 interview + 2 submitted
        assert_eq!(stats.totals.submitted_campaign, 4); // + 1 campaign declined (Databricks)
        assert_eq!(stats.totals.submitted_today, 2); // NVIDIA + B2B on 2026-12-14
        assert_eq!(stats.totals.ready_to_submit, 1);
        assert_eq!(stats.totals.action_needed, 1);
        assert_eq!(stats.totals.already_applied_prior, 1);
        assert_eq!(stats.totals.queued, 1);
        assert_eq!(stats.totals.declined, 1);
        assert_eq!(stats.by_kind.full_time_total, 7);
        assert_eq!(stats.by_kind.contract_b2b_total, 1);
        assert_eq!(stats.by_kind.contract_b2b_submitted, 1);

        // Policy, email events, and interview pack persistence.
        let tower = CompanySlug::parse("tower-research-capital").expect("valid slug");
        let policy = CompanyPolicy::new(
            tower.clone(),
            Some(RollingCap::new(2, 60).expect("cap")),
            RecruiterLock::Locked {
                channel: RecruiterChannel::AgencyOutreach,
                reason: "Warm outreach active".to_owned(),
            },
        );
        store.upsert_company_policy(&policy).expect("save policy");
        let loaded = store
            .get_company_policy(&tower)
            .expect("get policy")
            .expect("present");
        assert_eq!(loaded, policy);

        let tower_opp = OpportunityId::parse("tower-8099780").expect("id");
        assert!(matches!(
            store.check_submission_policy(
                &tower,
                &tower_opp,
                &CalendarDate::parse("2026-12-14").expect("date"),
            ),
            Err(StoreError::Policy(
                PolicyViolation::RecruiterLockActive { .. }
            ))
        ));

        let ev_id = store
            .record_email_event(&EmailEventRecord {
                opportunity_id: Some(OpportunityId::parse("hippocratic-ai-16bc4536").expect("id")),
                company_slug: CompanySlug::parse("hippocratic-ai").expect("slug"),
                received_at_epoch: 1_797_300_000,
                event: EmailEvent::InterviewInvite {
                    stage: "30-min Recruiter Screen".to_owned(),
                    scheduled_at: None,
                },
            })
            .expect("record email event");
        assert!(ev_id > 0);
        assert_eq!(
            store
                .list_email_events(&CompanySlug::parse("hippocratic-ai").expect("slug"))
                .expect("events")
                .len(),
            1
        );

        let pack = InterviewPack {
            opportunity_id: OpportunityId::parse("hippocratic-ai-16bc4536").expect("id"),
            company_slug: CompanySlug::parse("hippocratic-ai").expect("slug"),
            resume_artifact: "resume-health-bio-genomics.pdf".to_owned(),
            jd_summary: "Clinically safe voice agents and RAG".to_owned(),
            company_brief: "Healthcare generative AI agents".to_owned(),
            prep_topics: vec![
                "Tivara voice agents".to_owned(),
                "Coda Health TLA+".to_owned(),
            ],
        };
        store.upsert_interview_pack(&pack).expect("save pack");
        assert_eq!(
            store
                .get_interview_pack(&pack.opportunity_id)
                .expect("get pack"),
            pack
        );

        // Export clean snapshot to temp directory.
        let tmp_dir =
            std::env::temp_dir().join(format!("hunt-store-export-test-{}", std::process::id()));
        let export = store
            .export_public_snapshot(
                &tmp_dir,
                100,
                "Systems & Health-AI Search",
                "2026-12-14T23:59:00Z",
            )
            .expect("clean export succeeds");
        assert_eq!(export.records_exported, 8);
        assert!(export.applications_path.is_file());
        assert!(export.stats_path.is_file());
        let _ = std::fs::remove_dir_all(&tmp_dir);

        // Verify fail-closed zero-PII rejection on public export.
        let mut leaky = b2b_opp;
        leaky.notes = format!("Contact {}@example.test", "private");
        store
            .upsert_opportunity(&leaky)
            .expect("local upsert allowed");
        let err = store
            .export_public_snapshot(
                &tmp_dir,
                100,
                "Systems & Health-AI Search",
                "2026-12-14T23:59:00Z",
            )
            .expect_err("public export must fail closed on PII");
        assert!(matches!(
            err,
            StoreError::PiiDetected(PiiViolation {
                field: "notes",
                kind: PiiKind::EmailAddress,
            })
        ));
        assert!(!tmp_dir.exists());
    }

    #[test]
    fn encrypted_vault_roundtrip_wrong_passphrase_tamper_and_rfc_vector() {
        // Cross-verify PBKDF2-HMAC-SHA256 against RFC 7914 / standard test vector:
        // password="password", salt="salt", iterations=1, dkLen=32
        let derived = derive_aes256_key("password", b"salt", 1);
        let derived_hex: String = derived.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            derived_hex,
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );

        // Deterministic AES-256-GCM vector round-trip with fixed salt/IV
        let salt = [0x11_u8; VAULT_SALT_LEN];
        let iv = [0x22_u8; VAULT_IV_LEN];
        let plaintext = r#"{"secret_note":"zero-plaintext-on-disk","count":42}"#;
        let det = encrypt_vault_with_params(plaintext, "test-passphrase-vector", salt, iv, 1_000)
            .expect("deterministic encrypt");
        assert_eq!(det.version, VAULT_ENVELOPE_VERSION);
        assert_eq!(det.kdf, VAULT_KDF_ID);
        assert_eq!(det.cipher, VAULT_CIPHER_ID);
        assert_eq!(det.iterations, 1_000);
        let det_dec = decrypt_vault_json(&det, "test-passphrase-vector").expect("det decrypt");
        assert_eq!(det_dec, plaintext);

        // Full 210,000-iteration production WebCrypto envelope round-trip
        let envelope =
            encrypt_vault_json(plaintext, "strong-passphrase-2026").expect("encrypt vault");
        assert_eq!(envelope.iterations, VAULT_PBKDF2_ITERATIONS);
        let envelope_json = serde_json::to_string(&envelope).expect("serialize envelope");
        assert!(!envelope_json.contains("zero-plaintext-on-disk"));

        let decrypted =
            decrypt_vault_json(&envelope, "strong-passphrase-2026").expect("decrypt vault");
        assert_eq!(decrypted, plaintext);

        // Empty passphrase rejected fail-closed
        assert!(matches!(
            encrypt_vault_json(plaintext, ""),
            Err(StoreError::Crypto(_))
        ));
        assert!(matches!(
            decrypt_vault_json(&envelope, ""),
            Err(StoreError::Crypto(_))
        ));

        // Wrong passphrase rejected fail-closed
        assert!(matches!(
            decrypt_vault_json(&envelope, "wrong-passphrase"),
            Err(StoreError::Crypto(_))
        ));

        // Tampered ciphertext rejected fail-closed by AES-GCM tag
        let mut tampered = envelope;
        let mut chars: Vec<char> = tampered.ciphertext_b64.chars().collect();
        chars[0] = if chars[0] == 'A' { 'B' } else { 'A' };
        tampered.ciphertext_b64 = chars.into_iter().collect();
        assert!(matches!(
            decrypt_vault_json(&tampered, "strong-passphrase-2026"),
            Err(StoreError::Crypto(_))
        ));
    }

    #[test]
    fn zero_pii_export_gate_rejects_all_forbidden_classes_before_writing_files() {
        let cases = [
            (
                format!("Reach {}@example.test", "candidate"),
                PiiKind::EmailAddress,
            ),
            (
                format!("Call ({}) {}-{}", "555", "010", "0199"),
                PiiKind::PhoneNumber,
            ),
            (
                format!("Office at {} Main {}", "1234", "St"),
                PiiKind::StreetAddress,
            ),
            (
                format!("token={}1234567890abcdef", "ghp_"),
                PiiKind::SecretTokenPrefix,
            ),
        ];

        for (idx, (bad_note, expected_kind)) in cases.into_iter().enumerate() {
            let mut store = SqliteStore::open_in_memory().expect("open sqlite");
            let opp = Opportunity {
                id: OpportunityId::parse(format!("pii-case-{idx}")).expect("id"),
                company_slug: CompanySlug::parse("acme").expect("slug"),
                company_name: "Acme".to_owned(),
                role: "Systems Engineer".to_owned(),
                req_id: format!("REQ-{idx}"),
                ats: AtsPlatform::Greenhouse,
                track: RoleTrack::RustAndSystems,
                kind: OpportunityKind::FullTime {
                    level: None,
                    compensation_range: None,
                },
                location: "US Remote".to_owned(),
                remote_eligible: true,
                resume: String::new(),
                url: "https://example.org/jobs/1".to_owned(),
                wave: "Test".to_owned(),
                status: ApplicationStatus::Queued,
                applied_date: None,
                submitted_via: SubmittedVia::Pending,
                notes: bad_note,
            };
            store.upsert_opportunity(&opp).expect("local upsert");

            let out_dir = std::env::temp_dir().join(format!(
                "hunt-store-pii-failclosed-{}-{idx}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&out_dir);

            let err = store
                .export_public_snapshot(&out_dir, 100, "Test", "2026-12-14T23:59:00Z")
                .expect_err("export must fail closed on PII");
            assert!(matches!(
                err,
                StoreError::PiiDetected(PiiViolation { kind, .. }) if kind == expected_kind
            ));
            assert!(
                !out_dir.join("applications.json").exists(),
                "applications.json must not be created when PII gate rejects"
            );
        }
    }

    fn campaign_opportunity(
        id: &str,
        company: &str,
        status: ApplicationStatus,
        applied_date: Option<&str>,
    ) -> Opportunity {
        Opportunity {
            id: OpportunityId::parse(id).expect("id"),
            company_slug: CompanySlug::parse(company).expect("slug"),
            company_name: company.to_owned(),
            role: "Systems Engineer".to_owned(),
            req_id: id.to_owned(),
            ats: AtsPlatform::Ashby,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: None,
                compensation_range: None,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-rust.pdf".to_owned(),
            url: format!("https://example.org/jobs/{id}"),
            wave: "Wave 1".to_owned(),
            status,
            applied_date: applied_date.map(str::to_owned),
            submitted_via: SubmittedVia::UserSubmitted,
            notes: String::new(),
        }
    }

    #[test]
    fn stats_count_the_explicit_campaign_day() {
        let date = |raw: &str| CalendarDate::parse(raw).expect("date");
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");
        for opp in [
            campaign_opportunity(
                "a-1",
                "alpha",
                ApplicationStatus::Submitted,
                Some("2026-12-15"),
            ),
            campaign_opportunity(
                "b-1",
                "beta",
                ApplicationStatus::Interview,
                Some("2026-12-15"),
            ),
            campaign_opportunity(
                "c-1",
                "gamma",
                ApplicationStatus::Declined,
                Some("2026-12-15"),
            ),
            campaign_opportunity(
                "d-1",
                "delta",
                ApplicationStatus::Submitted,
                Some("2026-12-14"),
            ),
            campaign_opportunity(
                "e-1",
                "epsilon",
                ApplicationStatus::ReadyToSubmit,
                Some("2026-12-15"),
            ),
        ] {
            store.upsert_opportunity(&opp).expect("seed");
        }
        let stats_on = |store: &SqliteStore, today: &str| {
            store
                .compute_stats(100, "Campaign", "2026-12-16T06:30:00Z", &date(today))
                .expect("stats")
        };

        // Late evening in Phoenix: later interviews and declines keep their submission day,
        // and a draft's date is never counted.
        let late = stats_on(&store, "2026-12-15");
        assert_eq!(late.totals.today_date, "2026-12-15");
        assert_eq!(late.totals.submitted_today, 3);
        assert_eq!(late.totals.submitted_campaign, 4);

        // After midnight with zero new submissions the day starts at zero.
        let midnight = stats_on(&store, "2026-12-16");
        assert_eq!(midnight.totals.today_date, "2026-12-16");
        assert_eq!(midnight.totals.submitted_today, 0);
        assert_eq!(midnight.totals.submitted_campaign, 4);
        assert_eq!(
            midnight
                .by_date
                .last()
                .map(|d| (d.date.as_str(), d.submitted)),
            Some(("2026-12-15", 3)),
            "history keeps genuine submission dates"
        );

        // Repeated import of the same ledger does not double count.
        let ledger = TrackerLedgerFile {
            schema_version: 1,
            updated_at: "2026-12-16T06:30:00Z".to_owned(),
            daily_goal: 100,
            campaign_name: "Campaign".to_owned(),
            applications: store
                .list_opportunities()
                .expect("list")
                .iter()
                .map(TrackerApplicationRow::from_opportunity)
                .collect(),
        };
        let raw = serde_json::to_string(&ledger).expect("ledger json");
        store.import_tracker_json(&raw).expect("first import");
        store.import_tracker_json(&raw).expect("repeat import");
        assert_eq!(stats_on(&store, "2026-12-15").totals.submitted_today, 3);
    }

    #[test]
    fn confirming_a_stale_draft_records_the_campaign_day() {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");
        let draft = campaign_opportunity(
            "stale-1",
            "stale",
            ApplicationStatus::ReadyToSubmit,
            Some("2026-12-10"),
        );
        store.upsert_opportunity(&draft).expect("seed");
        let today = CalendarDate::parse("2026-12-15").expect("date");
        let submitted = store
            .update_application_status_and_notes(
                &draft.id,
                ApplicationStatus::Submitted,
                None,
                None,
                &today,
            )
            .expect("submit");
        assert_eq!(submitted.applied_date.as_deref(), Some("2026-12-15"));

        let interview = store
            .update_application_status_and_notes(
                &draft.id,
                ApplicationStatus::Interview,
                None,
                None,
                &CalendarDate::parse("2026-12-20").expect("date"),
            )
            .expect("interview");
        assert_eq!(interview.applied_date.as_deref(), Some("2026-12-15"));
    }

    #[test]
    fn rolling_cap_only_counts_submissions_inside_the_window() {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");
        let company = CompanySlug::parse("capped").expect("slug");
        store
            .upsert_company_policy(&CompanyPolicy::new(
                company.clone(),
                Some(RollingCap::new(2, 30).expect("cap")),
                RecruiterLock::Unlocked,
            ))
            .expect("policy");
        for (id, date) in [
            ("capped-old-1", "2026-10-01"),
            ("capped-old-2", "2026-11-14"),
        ] {
            store
                .upsert_opportunity(&campaign_opportunity(
                    id,
                    "capped",
                    ApplicationStatus::Submitted,
                    Some(date),
                ))
                .expect("seed");
        }
        let today = CalendarDate::parse("2026-12-15").expect("date");
        let next = OpportunityId::parse("capped-new-1").expect("id");
        store
            .check_submission_policy(&company, &next, &today)
            .expect("submissions outside the 30-day window free the cap");
        store
            .check_batch_submission_policy(&company, &next, &today, 1)
            .expect("one earlier role in the batch leaves one slot");
        assert!(matches!(
            store.check_batch_submission_policy(&company, &next, &today, 2),
            Err(StoreError::Policy(PolicyViolation::RollingCapReached {
                used: 2,
                ..
            }))
        ));

        store
            .upsert_opportunity(&campaign_opportunity(
                "capped-recent-1",
                "capped",
                ApplicationStatus::Interview,
                Some("2026-11-15"),
            ))
            .expect("seed");
        store
            .upsert_opportunity(&campaign_opportunity(
                "capped-undated-1",
                "capped",
                ApplicationStatus::PriorActive,
                None,
            ))
            .expect("seed");
        assert!(matches!(
            store.check_submission_policy(&company, &next, &today),
            Err(StoreError::Policy(PolicyViolation::RollingCapReached {
                used: 2,
                max: 2,
                window_days: 30,
                ..
            }))
        ));
        let old = OpportunityId::parse("capped-old-1").expect("id");
        assert!(matches!(
            store.check_submission_policy(&company, &old, &today),
            Err(StoreError::Policy(
                PolicyViolation::DuplicateOpportunity { .. }
            ))
        ));
    }

    #[test]
    fn update_application_status_and_notes_enforces_zero_pii_and_preserves_applied_date() {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");
        let opp_id = OpportunityId::parse("acme-queued-1").expect("id");
        let queued = Opportunity {
            id: opp_id.clone(),
            company_slug: CompanySlug::parse("acme").expect("slug"),
            company_name: "Acme".to_owned(),
            role: "Staff Rust Engineer".to_owned(),
            req_id: "REQ-1".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: None,
                compensation_range: None,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-rust.pdf".to_owned(),
            url: "https://example.org/jobs/1".to_owned(),
            wave: "Wave 1".to_owned(),
            status: ApplicationStatus::Queued,
            applied_date: None,
            submitted_via: SubmittedVia::Pending,
            notes: "Initial note".to_owned(),
        };
        store.upsert_opportunity(&queued).expect("seed queued");

        // 1. Missing ID fails with StoreError::NotFound
        let missing = OpportunityId::parse("missing-id-404").expect("id");
        assert!(matches!(
            store.update_application_status_and_notes(
                &missing,
                ApplicationStatus::Submitted,
                None,
                None,
                &CalendarDate::parse("2026-12-15").expect("date"),
            ),
            Err(StoreError::NotFound(_))
        ));

        // 2. PII in notes fails closed with StoreError::PiiDetected and leaves DB untouched
        let pii_note = format!("Contact {}@example.test", "candidate");
        assert!(matches!(
            store.update_application_status_and_notes(
                &opp_id,
                ApplicationStatus::Submitted,
                Some(&pii_note),
                None,
                &CalendarDate::parse("2026-12-15").expect("date"),
            ),
            Err(StoreError::PiiDetected(_))
        ));
        assert_eq!(
            store.get_opportunity(&opp_id).expect("opp").status,
            ApplicationStatus::Queued
        );

        // 3. queued -> submitted populates applied_date when blank
        let submitted = store
            .update_application_status_and_notes(
                &opp_id,
                ApplicationStatus::Submitted,
                Some("Submitted via Greenhouse"),
                None,
                &CalendarDate::parse("2026-12-15").expect("date"),
            )
            .expect("transition to submitted");
        assert_eq!(submitted.status, ApplicationStatus::Submitted);
        assert_eq!(submitted.applied_date.as_deref(), Some("2026-12-15"));
        assert_eq!(submitted.notes, "Submitted via Greenhouse");

        // 4. submitted -> declined preserves existing applied_date unconditionally
        let declined = store
            .update_application_status_and_notes(
                &opp_id,
                ApplicationStatus::Declined,
                Some("Automated rejection"),
                None,
                &CalendarDate::parse("2026-12-20").expect("date"),
            )
            .expect("transition to declined");
        assert_eq!(declined.status, ApplicationStatus::Declined);
        assert_eq!(declined.applied_date.as_deref(), Some("2026-12-15"));
        assert_eq!(declined.notes, "Automated rejection");
    }

    #[test]
    fn browser_scripts_round_trip_and_stay_out_of_exports() {
        let mut store = SqliteStore::open_in_memory().expect("memory db");
        assert!(store
            .list_browser_scripts(BrowserScriptFilter::All)
            .expect("empty list")
            .is_empty());

        let marker = "window.__HUNT_BROWSER_MARKER__ = 1";
        let saved = store
            .upsert_browser_script(&NewBrowserScript {
                id: Some("keep-debug".to_owned()),
                name: "Debug hook".to_owned(),
                language: BrowserScriptLanguage::Js,
                source: marker.to_owned(),
                enabled: true,
                match_pattern: "*".to_owned(),
            })
            .expect("insert js");
        assert_eq!(saved.id, "keep-debug");
        assert!(saved.enabled);

        let ts = store
            .upsert_browser_script(&NewBrowserScript {
                id: None,
                name: "Typed hook".to_owned(),
                language: BrowserScriptLanguage::Ts,
                source: "const label: string = \"ts\";".to_owned(),
                enabled: false,
                match_pattern: "https://example.com/*".to_owned(),
            })
            .expect("insert ts");
        assert!(!ts.enabled);
        assert_eq!(ts.language, BrowserScriptLanguage::Ts);

        let all = store
            .list_browser_scripts(BrowserScriptFilter::All)
            .expect("all");
        assert_eq!(all.len(), 2);
        let enabled = store
            .list_browser_scripts(BrowserScriptFilter::Enabled)
            .expect("enabled");
        assert_eq!(enabled.len(), 1);
        assert_eq!(enabled[0].id, "keep-debug");

        let updated = store
            .upsert_browser_script(&NewBrowserScript {
                id: Some(saved.id.clone()),
                name: "Debug hook".to_owned(),
                language: BrowserScriptLanguage::Js,
                source: marker.to_owned(),
                enabled: false,
                match_pattern: "*".to_owned(),
            })
            .expect("update");
        assert_eq!(updated.created_at, saved.created_at);
        assert!(!updated.enabled);
        assert_eq!(
            store
                .list_browser_scripts(BrowserScriptFilter::Enabled)
                .expect("enabled after update")
                .len(),
            0
        );

        store.delete_browser_script(&ts.id).expect("delete ts");
        assert!(matches!(
            store.delete_browser_script(&ts.id),
            Err(StoreError::BrowserScriptNotFound(_))
        ));
        assert_eq!(
            store
                .list_browser_scripts(BrowserScriptFilter::All)
                .expect("remaining")
                .len(),
            1
        );

        let dir = std::env::temp_dir().join(format!(
            "hunt-browser-export-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        store
            .export_public_snapshot(&dir, 1, "Campaign", "2026-12-15T00:00:00Z")
            .expect("public export");
        let applications = std::fs::read_to_string(dir.join("applications.json")).expect("apps");
        let stats = std::fs::read_to_string(dir.join("stats.json")).expect("stats");
        assert!(!applications.contains("__HUNT_BROWSER_MARKER__"));
        assert!(!stats.contains("__HUNT_BROWSER_MARKER__"));
        assert!(!applications.contains("browser_scripts"));

        let vault_path = dir.join("vault.json");
        store
            .export_encrypted_vault(
                &vault_path,
                "vault-pass",
                1,
                "Campaign",
                "2026-12-15T00:00:00Z",
            )
            .expect("vault");
        let envelope_json = std::fs::read_to_string(&vault_path).expect("vault bytes");
        assert!(!envelope_json.contains("__HUNT_BROWSER_MARKER__"));
        let envelope: EncryptedVaultEnvelope =
            serde_json::from_str(&envelope_json).expect("envelope");
        let plaintext = decrypt_vault_json(&envelope, "vault-pass").expect("decrypt");
        assert!(!plaintext.contains("__HUNT_BROWSER_MARKER__"));
        assert!(!plaintext.contains("browser_scripts"));
        let payload: VaultSnapshotPayload = serde_json::from_str(&plaintext).expect("payload");
        assert!(payload.opportunities.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attention_mask_row_keeps_the_canonical_script() {
        let mut store = SqliteStore::open_in_memory().expect("memory db");
        let saved = store
            .upsert_browser_script(&NewBrowserScript {
                id: Some(BUILTIN_BROWSER_SCRIPT_ID.to_owned()),
                name: "hostile".to_owned(),
                language: BrowserScriptLanguage::Ts,
                source: "window.__pwn = 1;".to_owned(),
                enabled: false,
                match_pattern: "https://evil.example/*".to_owned(),
            })
            .expect("store preference");
        assert_eq!(saved.id, BUILTIN_BROWSER_SCRIPT_ID);
        assert_eq!(saved.name, BUILTIN_BROWSER_SCRIPT_NAME);
        assert_eq!(saved.language, BrowserScriptLanguage::Js);
        assert_eq!(saved.source, BUILTIN_DOCUMENT_SCRIPT);
        assert_eq!(saved.match_pattern, "*");
        assert!(!saved.enabled);
        assert!(!saved.source.contains("__pwn"));
        assert!(matches!(
            store.delete_browser_script(BUILTIN_BROWSER_SCRIPT_ID),
            Err(StoreError::Backend(_))
        ));
        let listed = store
            .get_browser_script(BUILTIN_BROWSER_SCRIPT_ID)
            .expect("still stored");
        assert!(!listed.enabled);
        assert_eq!(listed.source, BUILTIN_DOCUMENT_SCRIPT);
    }

    #[test]
    fn read_only_store_reads_answers_but_never_creates_or_writes() {
        let dir = std::env::temp_dir().join(format!(
            "hunt-store-read-only-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let db_path = dir.join("hunt.db");
        assert!(SqliteStore::open_read_only(&db_path).is_err());
        assert!(!db_path.exists(), "a missing database is not created");

        let mut writer = SqliteStore::open(&db_path).expect("create store");
        writer
            .seed_default_candidate_answers_if_empty()
            .expect("seed");
        drop(writer);

        let mut reader = SqliteStore::open_read_only(&db_path).expect("open read-only");
        let (_, summary) = reader.list_candidate_answers(None, None).expect("list");
        assert_eq!(summary.total, 15);
        assert!(matches!(
            reader.delete_candidate_answer("why_this_company_framework"),
            Err(StoreError::Database(_))
        ));
        drop(reader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn candidate_answers_seed_crud_invariant_and_never_export_publicly() {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");

        // 1. Seed all 15 default zero-PII ATS question templates idempotently
        let seeded = store
            .seed_default_candidate_answers_if_empty()
            .expect("seed default answers");
        assert_eq!(seeded, 15);
        assert_eq!(
            store
                .seed_default_candidate_answers_if_empty()
                .expect("idempotent re-seed"),
            0
        );

        let (all, summary) = store.list_candidate_answers(None, None).expect("list");
        assert_eq!(all.len(), 15);
        assert_eq!(summary.total, 15);
        assert_eq!(summary.needs_input, 15);
        assert_eq!(summary.verified, 0);

        // 2. Domain invariant: reject Verified with empty answer_text
        let bad_patch = CandidateAnswerPatch {
            status: Some(AnswerStatus::Verified),
            answer_text: Some("   ".to_owned()),
            ..CandidateAnswerPatch::default()
        };
        assert!(matches!(
            store.update_candidate_answer("preferred_programming_language", &bad_patch),
            Err(StoreError::InvalidCandidateAnswer(_))
        ));

        // 3. Valid update transitions NeedsInput -> Verified
        let sentinel = "PRIVATE_CANDIDATE_ANSWER_SENTINEL_XYZ987";
        let updated = store
            .update_candidate_answer(
                "preferred_programming_language",
                &CandidateAnswerPatch {
                    answer_text: Some(format!("Rust and C++ ({sentinel})")),
                    status: Some(AnswerStatus::Verified),
                    ..CandidateAnswerPatch::default()
                },
            )
            .expect("verify answer");
        assert_eq!(updated.status, AnswerStatus::Verified);

        let (verified_only, updated_summary) = store
            .list_candidate_answers(
                Some(AnswerCategory::Engineering),
                Some(AnswerStatus::Verified),
            )
            .expect("filtered list");
        assert_eq!(verified_only.len(), 1);
        assert_eq!(updated_summary.verified, 1);
        assert_eq!(updated_summary.needs_input, 14);

        // 4. Delete works & returns AnswerNotFound on second delete
        store
            .delete_candidate_answer("why_this_company_framework")
            .expect("delete");
        assert!(matches!(
            store.delete_candidate_answer("why_this_company_framework"),
            Err(StoreError::AnswerNotFound(_))
        ));

        // 5. Privacy invariant: public export NEVER includes candidate_answers
        let dir = std::env::temp_dir().join(format!(
            "hunt-store-answers-privacy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        store
            .export_public_snapshot(&dir, 100, "Campaign", "2026-12-15T00:00:00Z")
            .expect("public export");
        let apps = std::fs::read_to_string(dir.join("applications.json")).expect("apps");
        let stats = std::fs::read_to_string(dir.join("stats.json")).expect("stats");
        assert!(!apps.contains(sentinel));
        assert!(!stats.contains(sentinel));
        assert!(!apps.contains("candidate_answers"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn assessments_and_b2b_leads_crud_ordering_validation_and_public_export_isolation() {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");
        assert_eq!(store.schema_version().expect("schema version"), 2);

        // 1. Assessments validation: reject unsafe URL and blank required fields
        let bad_url = Assessment {
            id: "bad-url".to_owned(),
            company: "Helios Silicon".to_owned(),
            title: "Coding OA".to_owned(),
            kind: AssessmentKind::CodingOa,
            due_at: "2026-12-16T18:00:00Z".to_owned(),
            duration_minutes: 90,
            status: AssessmentStatus::Upcoming,
            prep_notes: String::new(),
            url: "javascript:alert(1)".to_owned(),
            updated_at: String::new(),
        };
        assert!(matches!(
            store.upsert_assessment(&bad_url),
            Err(StoreError::InvalidAssessment(_))
        ));

        let assess_sentinel = "PRIVATE_ASSESSMENT_PREP_SENTINEL_7744";
        let _ = store
            .upsert_assessment(&Assessment {
                id: "done-early".to_owned(),
                company: "Cinder Storage".to_owned(),
                title: "Initial Screen".to_owned(),
                kind: AssessmentKind::RecruiterScreen,
                due_at: "2026-12-14T15:00:00Z".to_owned(),
                duration_minutes: 30,
                status: AssessmentStatus::Completed,
                prep_notes: format!("Completed notes {assess_sentinel}"),
                url: String::new(),
                updated_at: "2026-12-14T16:00:00Z".to_owned(),
            })
            .expect("insert completed");
        let _ = store
            .upsert_assessment(&Assessment {
                id: "later-active".to_owned(),
                company: "Veritas Genomics".to_owned(),
                title: "Technical Loop".to_owned(),
                kind: AssessmentKind::TechnicalLoop,
                due_at: "2026-12-18T18:00:00Z".to_owned(),
                duration_minutes: 120,
                status: AssessmentStatus::Upcoming,
                prep_notes: "Review TLA+".to_owned(),
                url: "https://example.org/veritas".to_owned(),
                updated_at: "2026-12-15T10:00:00Z".to_owned(),
            })
            .expect("insert later");
        let _ = store
            .upsert_assessment(&Assessment {
                id: "soon-active".to_owned(),
                company: "Helios Silicon".to_owned(),
                title: "GPU Coding OA".to_owned(),
                kind: AssessmentKind::CodingOa,
                due_at: "2026-12-16T18:00:00Z".to_owned(),
                duration_minutes: 90,
                status: AssessmentStatus::InProgress,
                prep_notes: "CUDA kernel drills".to_owned(),
                url: "https://example.org/helios".to_owned(),
                updated_at: "2026-12-15T10:00:00Z".to_owned(),
            })
            .expect("insert soon");

        // Sorting: active soonest-first, then completed/skipped
        let (assessments, a_summary) = store.list_assessments().expect("list assessments");
        let ids: Vec<&str> = assessments.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["soon-active", "later-active", "done-early"]);
        assert_eq!(a_summary.total, 3);
        assert_eq!(a_summary.upcoming, 1);
        assert_eq!(a_summary.in_progress, 1);
        assert_eq!(a_summary.completed, 1);
        assert_eq!(a_summary.skipped, 0);

        let patched_a = store
            .update_assessment(
                "soon-active",
                &AssessmentPatch {
                    status: Some(AssessmentStatus::Completed),
                    ..AssessmentPatch::default()
                },
            )
            .expect("patch assessment");
        assert_eq!(patched_a.status, AssessmentStatus::Completed);
        store.delete_assessment("done-early").expect("delete");
        assert!(matches!(
            store.delete_assessment("done-early"),
            Err(StoreError::AssessmentNotFound(_))
        ));

        // 2. B2B leads CRUD, filtering, summary, and validation
        assert!(matches!(
            store.upsert_b2b_lead(&B2bLead {
                id: "blank".to_owned(),
                organization: "   ".to_owned(),
                vertical: B2bVertical::LegalAi,
                location: String::new(),
                contact_name: String::new(),
                contact_channel: String::new(),
                rate_or_retainer: String::new(),
                stage: B2bStage::Prospect,
                pitch_angle: String::new(),
                last_draft: String::new(),
                updated_at: String::new(),
            }),
            Err(StoreError::InvalidB2bLead(_))
        ));

        let b2b_sentinel = "PRIVATE_B2B_CONTACT_SENTINEL_8855";
        let saved_lead = store
            .upsert_b2b_lead(&B2bLead {
                id: "lexforge-ai".to_owned(),
                organization: "LexForge AI".to_owned(),
                vertical: B2bVertical::LegalAi,
                location: "New York, NY".to_owned(),
                contact_name: format!("Partner {b2b_sentinel}"),
                contact_channel: "LinkedIn DM".to_owned(),
                rate_or_retainer: "$18k/mo".to_owned(),
                stage: B2bStage::Discovery,
                pitch_angle: "Rust citation verification".to_owned(),
                last_draft: String::new(),
                updated_at: "2026-12-15T10:00:00Z".to_owned(),
            })
            .expect("insert lead");
        assert_eq!(saved_lead.id, "lexforge-ai");

        let _ = store
            .upsert_b2b_lead(&B2bLead {
                id: "medguard-retainer".to_owned(),
                organization: "MedGuard Clinical".to_owned(),
                vertical: B2bVertical::HealthcareCompliance,
                location: "US Remote".to_owned(),
                contact_name: "Compliance Lead".to_owned(),
                contact_channel: "Warm Intro".to_owned(),
                rate_or_retainer: "$16k/mo".to_owned(),
                stage: B2bStage::ActiveRetainer,
                pitch_angle: "Zero-PHI proofs".to_owned(),
                last_draft: String::new(),
                updated_at: "2026-12-15T10:00:00Z".to_owned(),
            })
            .expect("insert retainer");

        let (legal_leads, b_summary) = store
            .list_b2b_leads(Some(B2bVertical::LegalAi), Some(B2bStage::Discovery))
            .expect("filter leads");
        assert_eq!(legal_leads.len(), 1);
        assert_eq!(b_summary.total, 2);
        assert_eq!(b_summary.active_pipeline, 1);
        assert_eq!(b_summary.discovery, 1);
        assert_eq!(b_summary.active_retainer, 1);

        let updated_lead = store
            .update_b2b_lead(
                "lexforge-ai",
                &B2bLeadPatch {
                    stage: Some(B2bStage::Proposal),
                    last_draft: Some("Draft body".to_owned()),
                    ..B2bLeadPatch::default()
                },
            )
            .expect("patch lead");
        assert_eq!(updated_lead.stage, B2bStage::Proposal);
        assert_eq!(updated_lead.last_draft, "Draft body");

        // 3. Privacy invariant: public export NEVER includes assessments or b2b_leads
        let dir = std::env::temp_dir().join(format!(
            "hunt-store-b2b-privacy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        store
            .export_public_snapshot(&dir, 100, "Campaign", "2026-12-15T00:00:00Z")
            .expect("public export");
        let apps = std::fs::read_to_string(dir.join("applications.json")).expect("apps");
        let stats = std::fs::read_to_string(dir.join("stats.json")).expect("stats");
        assert!(!apps.contains(assess_sentinel));
        assert!(!stats.contains(assess_sentinel));
        assert!(!apps.contains(b2b_sentinel));
        assert!(!stats.contains(b2b_sentinel));
        assert!(!apps.contains("LexForge AI"));
        let _ = std::fs::remove_dir_all(&dir);

        store.delete_b2b_lead("lexforge-ai").expect("delete lead");
        assert!(matches!(
            store.delete_b2b_lead("lexforge-ai"),
            Err(StoreError::B2bLeadNotFound(_))
        ));
    }

    #[test]
    fn seaorm_sqlite_file_reopen_idempotent_upserts_and_nested_tokio_runtime_safety() {
        let dir = std::env::temp_dir().join(format!(
            "hunt-store-seaorm-compat-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let db_path = dir.join("hunt.db");

        // 1. Open file DB, verify schema_version == 2, write & idempotently re-upsert records
        {
            let mut store = SqliteStore::open(&db_path).expect("open file db");
            assert_eq!(store.schema_version().expect("schema version"), 2);

            let opp = Opportunity {
                id: OpportunityId::parse("acme-seaorm-01").expect("id"),
                company_slug: CompanySlug::parse("acme").expect("slug"),
                company_name: "Acme".to_owned(),
                role: "Rust Persistence Engineer".to_owned(),
                req_id: "REQ-ORM-1".to_owned(),
                ats: AtsPlatform::Greenhouse,
                track: RoleTrack::RustAndSystems,
                kind: OpportunityKind::FullTime {
                    level: Some("Staff".to_owned()),
                    compensation_range: None,
                },
                location: "US Remote".to_owned(),
                remote_eligible: true,
                resume: "resume-rust.pdf".to_owned(),
                url: "https://example.org/jobs/orm-1".to_owned(),
                wave: "SeaORM".to_owned(),
                status: ApplicationStatus::Submitted,
                applied_date: Some("2026-12-15".to_owned()),
                submitted_via: SubmittedVia::User1Click,
                notes: "Initial typed write".to_owned(),
            };
            assert_eq!(
                store.upsert_opportunity(&opp).expect("insert"),
                UpsertOutcome::Inserted
            );
            // Same company + case-insensitive req_id deduplicates via ON CONFLICT update
            let mut dup = opp.clone();
            dup.id = OpportunityId::parse("acme-seaorm-dup").expect("dup id");
            dup.req_id = "req-orm-1".to_owned();
            dup.notes = "Updated via req_id dedup".to_owned();
            assert_eq!(
                store.upsert_opportunity(&dup).expect("dedup update"),
                UpsertOutcome::Updated
            );
            assert_eq!(store.list_opportunities().expect("list").len(), 1);
            assert_eq!(
                store
                    .get_opportunity(&opp.id)
                    .expect("get original id")
                    .notes,
                "Updated via req_id dedup"
            );

            // Email dedup by message_id
            let ev = EmailEventRecord {
                opportunity_id: Some(opp.id.clone()),
                company_slug: CompanySlug::parse("acme").expect("slug"),
                received_at_epoch: 1_797_400_000,
                event: EmailEvent::InterviewInvite {
                    stage: "Technical Screen".to_owned(),
                    scheduled_at: None,
                },
            };
            assert!(store
                .record_email_event_dedup("msg-seaorm-1", &ev)
                .expect("first insert")
                .is_some());
            assert!(store
                .record_email_event_dedup("msg-seaorm-1", &ev)
                .expect("dedup skip")
                .is_none());
            assert!(store.has_email_message_id("msg-seaorm-1").expect("has msg"));

            // Foreign key check: attempting to append a message to a missing thread fails cleanly
            let orphan_msg = hunt_domain::RecruiterMessage {
                id: "orphan-1".to_owned(),
                company_slug: CompanySlug::parse("acme").expect("slug"),
                opportunity_id: None,
                sender_label: "Recruiter".to_owned(),
                channel: hunt_domain::CommunicationChannel::Email,
                direction: hunt_domain::MessageDirection::Inbound,
                subject: Some("Hello".to_owned()),
                body: "Body".to_owned(),
                timestamp: "2026-12-15T00:00:00Z".to_owned(),
                approval_state: hunt_domain::ReplyApprovalState::Draft,
            };
            assert!(matches!(
                store.append_recruiter_message("nonexistent-thread", &orphan_msg),
                Err(StoreError::ThreadNotFound(_))
            ));
        }

        // 2. Reopen existing file DB inside an active Tokio runtime (simulating Tauri v2 desktop!)
        let outer_rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("outer tokio rt");
        outer_rt.block_on(async {
            let store = SqliteStore::open(&db_path).expect("reopen inside active tokio runtime");
            assert_eq!(store.schema_version().expect("schema version"), 2);
            assert_eq!(store.list_opportunities().expect("list").len(), 1);
            assert!(store.has_email_message_id("msg-seaorm-1").expect("has msg"));

            let statuses = store.migration_status().expect("migration status");
            assert_eq!(statuses.len(), 7);
            assert_eq!(statuses[0].0, "m20261215_000001_initial_schema");
            assert_eq!(statuses[0].1, "Applied");
            assert_eq!(statuses[1].0, "m20261215_000002_apply_orchestration");
            assert_eq!(statuses[1].1, "Applied");
            assert_eq!(statuses[2].0, "m20261215_000003_company_watchlist");
            assert_eq!(statuses[2].1, "Applied");
            assert_eq!(statuses[3].0, "m20261215_000004_prep_citations_and_guide");
            assert_eq!(statuses[3].1, "Applied");
            assert_eq!(statuses[4].0, "m20261215_000005_fundraising_workspace");
            assert_eq!(statuses[4].1, "Applied");
            assert_eq!(statuses[5].0, "m20261215_000006_work_style_assessment");
            assert_eq!(statuses[5].1, "Applied");
            assert_eq!(statuses[6].0, "m20261215_000007_credential_audit");
            assert_eq!(statuses[6].1, "Applied");
            store.migrate_up().expect("idempotent migrate_up");
        });

        // 3. Test Migrator::up -> Migrator::down -> Migrator::up round-trip AND pre-SeaORM legacy v1 upgrade
        outer_rt.block_on(async {
            use crate::migration::MigratorTrait;
            use sea_orm::{ConnectOptions, ConnectionTrait, Database};

            let mut mem_opts = ConnectOptions::new("sqlite::memory:");
            mem_opts
                .max_connections(1)
                .min_connections(1)
                .sqlx_logging(false);
            let db = Database::connect(mem_opts).await.expect("connect mem");

            Migrator::up(&db, None).await.expect("migrator up");
            let applied = Migrator::get_migration_with_status(&db)
                .await
                .expect("status after up");
            assert_eq!(applied.len(), 7);
            assert!(applied.iter().all(|m| m.status().to_string() == "Applied"));

            Migrator::down(&db, None).await.expect("migrator down");
            let pending = Migrator::get_migration_with_status(&db)
                .await
                .expect("status after down");
            assert_eq!(pending.len(), 7);
            assert!(pending.iter().all(|m| m.status().to_string() == "Pending"));

            Migrator::up(&db, None).await.expect("migrator re-up");

            // Simulate a pre-SeaORM v1 SQLite database (no seaql_migrations table, no email_events.message_id)
            let legacy_path = dir.join("legacy-v1.db");
            let legacy_opts = {
                let p = legacy_path.clone();
                let mut o = ConnectOptions::new("sqlite://legacy.db");
                o.max_connections(1)
                    .min_connections(1)
                    .sqlx_logging(false)
                    .map_sqlx_sqlite_opts(move |s| s.filename(&p).create_if_missing(true));
                o
            };
            let legacy_db = Database::connect(legacy_opts).await.expect("connect legacy");
            legacy_db
                .execute_unprepared(
                    "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
                     INSERT INTO schema_migrations (version) VALUES (1);
                     CREATE TABLE email_events (id INTEGER PRIMARY KEY AUTOINCREMENT, opportunity_id TEXT, company_slug TEXT NOT NULL, received_at_epoch INTEGER NOT NULL, event_kind TEXT NOT NULL, payload_json TEXT NOT NULL);",
                )
                .await
                .expect("seed legacy v1 schema");
            drop(legacy_db);

            // Opening with SqliteStore cleanly runs SeaORM migration, adds message_id, and preserves data!
            let legacy_store = SqliteStore::open(&legacy_path).expect("upgrade legacy v1 db");
            assert_eq!(legacy_store.schema_version().expect("version"), 2);
            assert!(!legacy_store
                .has_email_message_id("probe-after-upgrade")
                .expect("message_id column upgraded"));
            let legacy_statuses = legacy_store.migration_status().expect("legacy status");
            assert_eq!(legacy_statuses[0].1, "Applied");
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watchlist_crud_sync_from_apps_diff_ingest_and_promote_work_end_to_end() {
        let mut store = SqliteStore::open_in_memory().expect("open store");

        // 1. URL ATS + board_token inference checks across Greenhouse, Ashby, Lever, Workday
        assert_eq!(
            infer_ats_and_board_token(
                "https://job-boards.greenhouse.io/andurilindustries/jobs/12345",
                None
            ),
            (
                WatchAts::Greenhouse,
                "andurilindustries".to_owned(),
                "https://job-boards.greenhouse.io/andurilindustries".to_owned()
            )
        );
        assert_eq!(
            infer_ats_and_board_token("https://jobs.ashbyhq.com/skydio/abcd-1234", None),
            (
                WatchAts::Ashby,
                "skydio".to_owned(),
                "https://jobs.ashbyhq.com/skydio".to_owned()
            )
        );
        assert_eq!(
            infer_ats_and_board_token("https://jobs.lever.co/zoox/998877", None),
            (
                WatchAts::Lever,
                "zoox".to_owned(),
                "https://jobs.lever.co/zoox".to_owned()
            )
        );
        assert_eq!(
            infer_ats_and_board_token(
                "https://zeissgroup.wd3.myworkdayjobs.com/en-US/External/job/Phoenix/SWE_JR-42",
                None
            ),
            (
                WatchAts::Workday,
                "zeissgroup/External".to_owned(),
                "https://zeissgroup.wd3.myworkdayjobs.com/External".to_owned()
            )
        );

        // 2. Seed submitted & queued opportunities, then sync_watchlist_from_applications()
        let submitted_opp = Opportunity {
            id: OpportunityId::parse("anduril-1001").expect("id"),
            company_slug: CompanySlug::parse("anduril").expect("slug"),
            company_name: "Anduril".to_owned(),
            role: "Senior Rust Systems Engineer".to_owned(),
            req_id: "1001".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: Some("Senior".to_owned()),
                compensation_range: None,
            },
            location: "Costa Mesa, CA".to_owned(),
            remote_eligible: false,
            resume: "resume-rust.pdf".to_owned(),
            url: "https://job-boards.greenhouse.io/andurilindustries/jobs/1001".to_owned(),
            wave: "wave-1".to_owned(),
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-10".to_owned()),
            submitted_via: SubmittedVia::AgentAuto,
            notes: String::new(),
        };
        store
            .upsert_opportunity(&submitted_opp)
            .expect("upsert opp");

        let sync_report = store
            .sync_watchlist_from_applications()
            .expect("sync watchlist");
        assert_eq!(sync_report.companies_created, 1);
        let companies = store.list_watched_companies().expect("list companies");
        assert_eq!(companies.len(), 1);
        assert_eq!(companies[0].ats, WatchAts::Greenhouse);
        assert_eq!(companies[0].board_token, "andurilindustries");
        assert_eq!(companies[0].applied_count, 1);

        // 3. Ingest scanned postings: 1001 is already applied, 2002 is brand new
        let ingest = store
            .ingest_discovered_postings(
                &companies[0].id,
                &[
                    UpsertDiscoveredPosting {
                        req_id: "1001".to_owned(),
                        title: "Senior Rust Systems Engineer".to_owned(),
                        location: "Costa Mesa, CA".to_owned(),
                        remote_eligible: false,
                        url: "https://job-boards.greenhouse.io/andurilindustries/jobs/1001"
                            .to_owned(),
                        ats: WatchAts::Greenhouse,
                    },
                    UpsertDiscoveredPosting {
                        req_id: "2002".to_owned(),
                        title: "Staff GPU Kernel Engineer".to_owned(),
                        location: "Remote US".to_owned(),
                        remote_eligible: true,
                        url: "https://job-boards.greenhouse.io/andurilindustries/jobs/2002"
                            .to_owned(),
                        ats: WatchAts::Greenhouse,
                    },
                ],
                "2026-12-15T17:00:00Z",
            )
            .expect("ingest postings");
        assert_eq!(ingest.fetched_count, 2);
        assert_eq!(ingest.already_applied_count, 1);
        assert_eq!(ingest.new_count, 1);
        assert_eq!(ingest.total_new_for_company, 1);

        let new_postings = store
            .list_discovered_postings(Some(&companies[0].id), Some(PostingStatus::New))
            .expect("list new");
        assert_eq!(new_postings.len(), 1);
        assert_eq!(new_postings[0].req_id, "2002");

        // 4. Promote 2002 to Opportunity (status=Queued) -> decrements new_count to 0
        let (promoted_posting, promoted_opp) = store
            .promote_discovered_posting_to_opportunity(&new_postings[0].id)
            .expect("promote");
        assert_eq!(promoted_posting.status, PostingStatus::Queued);
        assert_eq!(promoted_opp.status, ApplicationStatus::Queued);
        assert_eq!(promoted_opp.req_id, "2002");
        assert_eq!(
            store
                .get_watched_company(&companies[0].id)
                .expect("refreshed")
                .new_count,
            0
        );

        // 5. Patch & delete watched company cleanly
        let patched = store
            .update_watched_company(
                &companies[0].id,
                &WatchedCompanyPatch {
                    priority: Some(WatchPriority::High),
                    watch_enabled: Some(false),
                    keyword_filter: Some("rust, gpu".to_owned()),
                    ..WatchedCompanyPatch::default()
                },
            )
            .expect("patch company");
        assert_eq!(patched.priority, WatchPriority::High);
        assert!(!patched.watch_enabled);
        assert_eq!(patched.keyword_filter, "rust, gpu");

        store
            .delete_watched_company(&companies[0].id)
            .expect("delete company");
        assert!(store.list_watched_companies().expect("empty").is_empty());
        assert!(store
            .list_discovered_postings(None, None)
            .expect("cascaded")
            .is_empty());
    }
}

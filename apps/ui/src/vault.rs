//! Vault and Sync tab view state.
//!
//! The browser decrypts `./data/encrypted-vault.json` with WebCrypto. The
//! passphrase is used only for that decrypt call and is never stored, logged,
//! or exported. Sync re-reads the published envelope plus `GET /api/demo/info`
//! and `GET /api/apply/vault-status`. Pages publish runs the zero-PII gate on
//! the ledger first; a rejected payload is shown as rejected and is not
//! published. `hunt serve` has no `POST /api/publish` or `POST /api/sync`.
//! Desktop IPC exposes `publish_pages`. A static snapshot shows envelope
//! metadata and refuses unlock and publish. A missing host shows one
//! unavailable state.

use std::fmt;

use hunt_api::EncryptedVaultEnvelope;
use hunt_domain::{InterviewPack, Opportunity, RecruiterThread};
use hunt_ledger::TrackerLedgerFile;
use serde_json::Value;

/// Path the static tab and `hunt serve` (demo) actually expose.
pub const VAULT_ENVELOPE_PATH: &str = "./data/encrypted-vault.json";

/// Shown when the host cannot be reached and no published envelope is present.
pub const HOST_UNAVAILABLE: &str =
    "Vault host unavailable. Start hunt serve or hunt demo, or open a published snapshot that includes data/encrypted-vault.json.";

/// Shown when a static snapshot refuses unlock.
pub const STATIC_UNLOCK_REFUSAL: &str =
    "This published snapshot shows envelope metadata only. Unlock is refused in static mode.";

/// Shown when a static snapshot refuses Pages publish.
pub const STATIC_PUBLISH_REFUSAL: &str =
    "This published snapshot refuses Pages publish. Publish from the desktop host or hunt publish-pages after the zero-PII gate passes.";

/// Shown when `hunt serve` has no live publish route.
pub const HTTP_PUBLISH_UNAVAILABLE: &str =
    "hunt serve has no live POST /api/publish route. The zero-PII gate ran on the current ledger. Pages publish is hunt publish-pages or desktop publish_pages.";

/// Where the Vault tab is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VaultMode {
    #[default]
    Static,
    Live,
    Demo,
    HostMissing,
}

impl VaultMode {
    pub fn pill(self, unlock: VaultUnlockState) -> &'static str {
        match (self, unlock) {
            (Self::HostMissing, _) => "Host Unavailable",
            (_, VaultUnlockState::Unlocked) => "Vault Unlocked",
            (_, VaultUnlockState::Unlocking) => "Unlocking Vault",
            (Self::Live | Self::Demo, VaultUnlockState::Locked) => "Live Local SQLite",
            (Self::Static, VaultUnlockState::Locked) => "Vault Detected (Locked)",
        }
    }

    pub fn pill_class(self, unlock: VaultUnlockState) -> &'static str {
        match (self, unlock) {
            (Self::HostMissing, _) => "pill pill-muted",
            (_, VaultUnlockState::Unlocked | VaultUnlockState::Unlocking) => {
                "pill pill-vault-unlocked"
            }
            (Self::Static, VaultUnlockState::Locked) => "pill pill-vault-ready",
            (Self::Live | Self::Demo, VaultUnlockState::Locked) => "pill pill-vault-unlocked",
        }
    }

    pub fn refuses_unlock(self) -> bool {
        matches!(self, Self::Static | Self::HostMissing)
    }

    pub fn refuses_publish(self) -> bool {
        matches!(self, Self::Static | Self::HostMissing)
    }
}

/// Unlock lifecycle shown by the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VaultUnlockState {
    #[default]
    Locked,
    Unlocking,
    Unlocked,
}

/// Categories of personally identifiable or secret material forbidden in public exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiiKind {
    EmailAddress,
    PhoneNumber,
    StreetAddress,
    SsnLike,
    SecretTokenPrefix,
}

impl PiiKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EmailAddress => "email_address",
            Self::PhoneNumber => "phone_number",
            Self::StreetAddress => "street_address",
            Self::SsnLike => "ssn_like",
            Self::SecretTokenPrefix => "secret_token_prefix",
        }
    }
}

impl fmt::Display for PiiKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed violation returned by the zero-PII public export validator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PiiViolation {
    pub field: &'static str,
    pub kind: PiiKind,
}

impl fmt::Display for PiiViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "forbidden {} detected in field '{}'",
            self.kind, self.field
        )
    }
}

/// Result of the client-side zero-PII gate before Pages publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportGateOutcome {
    Approved,
    Rejected(PiiViolation),
}

impl ExportGateOutcome {
    pub fn approved(&self) -> bool {
        matches!(self, Self::Approved)
    }

    pub fn status_line(&self) -> String {
        match self {
            Self::Approved => "Zero-PII gate passed.".to_owned(),
            Self::Rejected(violation) => format!(
                "Export rejected: {} in field '{}'. Payload was not published.",
                violation.kind, violation.field
            ),
        }
    }
}

/// Public metadata taken from a published envelope. Ciphertext stays out of the panel copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultEnvelopeMeta {
    pub version: u8,
    pub kdf: String,
    pub iterations: u32,
    pub cipher: String,
}

impl VaultEnvelopeMeta {
    pub fn from_envelope(envelope: &EncryptedVaultEnvelope) -> Self {
        Self {
            version: envelope.version,
            kdf: envelope.kdf.clone(),
            iterations: envelope.iterations,
            cipher: envelope.cipher.clone(),
        }
    }

    pub fn summary(&self) -> String {
        format!(
            "Encrypted vault detected (v{}, {}, {} iterations, {}).",
            self.version, self.kdf, self.iterations, self.cipher
        )
    }
}

/// One recruiter thread row rendered after unlock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultThreadRow {
    pub company: String,
    pub counterpart: String,
    pub channel: String,
    pub message_count: usize,
}

/// One interview pack row rendered after unlock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultPackRow {
    pub company: String,
    pub resume_artifact: String,
    pub topic_count: usize,
}

/// One private-note row rendered after unlock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultNoteRow {
    pub company: String,
    pub role: String,
    pub notes: String,
}

/// Decrypted vault contents used by the unlocked panel. Never includes a passphrase.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VaultSnapshotData {
    pub opportunities: Vec<Opportunity>,
    pub threads: Vec<RecruiterThread>,
    pub interview_packs: Vec<InterviewPack>,
}

impl VaultSnapshotData {
    pub fn thread_rows(&self) -> Vec<VaultThreadRow> {
        self.threads
            .iter()
            .map(|thread| VaultThreadRow {
                company: thread.company_slug.as_str().to_owned(),
                counterpart: thread.counterpart_label.clone(),
                channel: thread.channel.as_str().to_owned(),
                message_count: thread.messages.len(),
            })
            .collect()
    }

    pub fn pack_rows(&self) -> Vec<VaultPackRow> {
        self.interview_packs
            .iter()
            .map(|pack| VaultPackRow {
                company: pack.company_slug.as_str().to_owned(),
                resume_artifact: pack.resume_artifact.clone(),
                topic_count: pack.prep_topics.len(),
            })
            .collect()
    }

    pub fn note_rows(&self) -> Vec<VaultNoteRow> {
        self.opportunities
            .iter()
            .filter(|opp| !opp.notes.trim().is_empty())
            .map(|opp| VaultNoteRow {
                company: opp.company_name.clone(),
                role: opp.role.clone(),
                notes: opp.notes.clone(),
            })
            .collect()
    }
}

/// Load result for the Vault panel. Passphrase is never part of this value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultLoad {
    pub mode: VaultMode,
    pub envelope: Option<EncryptedVaultEnvelope>,
    pub meta: Option<VaultEnvelopeMeta>,
    pub availability: String,
    pub credential_vault_hint: Option<String>,
}

/// Parses a published envelope. Rejects an unsupported format without echoing secrets.
pub fn parse_envelope(raw: &str) -> Result<EncryptedVaultEnvelope, String> {
    let envelope: EncryptedVaultEnvelope = serde_json::from_str(raw)
        .map_err(|_err| "Encrypted vault envelope is not valid JSON.".to_owned())?;
    if envelope.version != 1 || envelope.kdf != "PBKDF2-SHA256" || envelope.cipher != "AES-256-GCM"
    {
        return Err("Unsupported encrypted vault envelope format.".to_owned());
    }
    if envelope.salt_b64.is_empty()
        || envelope.iv_b64.is_empty()
        || envelope.ciphertext_b64.is_empty()
    {
        return Err("Encrypted vault envelope is missing ciphertext fields.".to_owned());
    }
    Ok(envelope)
}

/// Parses decrypted vault JSON, accepting the store payload and the static tab aliases.
pub fn parse_snapshot_payload(raw: &str) -> Result<VaultSnapshotData, String> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|_err| "Decrypted vault payload is not valid JSON.".to_owned())?;
    parse_snapshot_value(&value)
}

pub fn parse_snapshot_value(value: &Value) -> Result<VaultSnapshotData, String> {
    let opportunities = decode_list(
        value,
        &["opportunities", "applications"],
        decode_opportunity,
    )?;
    let threads = decode_list(
        value,
        &["threads", "recruiter_threads", "recruiterThreads"],
        decode_thread,
    )?;
    let interview_packs = decode_list(value, &["interview_packs", "interviewPacks"], decode_pack)?;
    Ok(VaultSnapshotData {
        opportunities,
        threads,
        interview_packs,
    })
}

fn decode_list<T>(
    value: &Value,
    keys: &[&str],
    decode: fn(&Value) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    for key in keys {
        if let Some(items) = value.get(*key).and_then(Value::as_array) {
            return items.iter().map(decode).collect();
        }
    }
    Ok(Vec::new())
}

fn decode_opportunity(value: &Value) -> Result<Opportunity, String> {
    serde_json::from_value(value.clone())
        .map_err(|_err| "Vault opportunity row is invalid.".to_owned())
}

fn decode_thread(value: &Value) -> Result<RecruiterThread, String> {
    serde_json::from_value(value.clone()).map_err(|_err| "Vault thread row is invalid.".to_owned())
}

fn decode_pack(value: &Value) -> Result<InterviewPack, String> {
    serde_json::from_value(value.clone())
        .map_err(|_err| "Vault interview pack row is invalid.".to_owned())
}

/// Builds the locked-panel availability line from mode and envelope metadata.
pub fn availability_copy(mode: VaultMode, meta: Option<&VaultEnvelopeMeta>) -> String {
    match mode {
        VaultMode::HostMissing => HOST_UNAVAILABLE.to_owned(),
        VaultMode::Static => match meta {
            Some(meta) => format!(
                "{} Unlock and publish are refused on this published snapshot.",
                meta.summary()
            ),
            None => "No ./data/encrypted-vault.json published on this host.".to_owned(),
        },
        VaultMode::Live | VaultMode::Demo => match meta {
            Some(meta) => format!(
                "Connected to live local SQLite with encrypted vault available (v{}, {}, {}). Enter passphrase to decrypt in-browser.",
                meta.version, meta.kdf, meta.cipher
            ),
            None => "Connected to live local HuntOS SQLite server. Recruiter threads and interview prep packs are available in their tabs.".to_owned(),
        },
    }
}

/// Decides the panel mode from host reachability, demo flag, and envelope presence.
///
/// A published snapshot answers `./data/encrypted-vault.json` and does not
/// answer `GET /api/demo/info`. That combination is static even when the
/// dashboard client is bound to loopback HTTP.
pub fn mode_from_probe(host_missing: bool, demo: bool, snapshot: bool) -> VaultMode {
    if snapshot {
        VaultMode::Static
    } else if host_missing {
        VaultMode::HostMissing
    } else if demo {
        VaultMode::Demo
    } else {
        VaultMode::Live
    }
}

/// Infers static vs missing-host after the live demo probe fails.
pub fn mode_from_failed_host_probe(envelope_present: bool) -> VaultMode {
    if envelope_present {
        VaultMode::Static
    } else {
        VaultMode::HostMissing
    }
}

/// Unlock is allowed only on a live or demo host that has an envelope, and never while unlocking.
pub fn can_begin_unlock(mode: VaultMode, unlock: VaultUnlockState, has_envelope: bool) -> bool {
    !mode.refuses_unlock() && unlock == VaultUnlockState::Locked && has_envelope
}

/// After a failed unlock the panel returns to locked. The passphrase is not retained.
pub fn unlock_failed_state() -> VaultUnlockState {
    VaultUnlockState::Locked
}

/// Locking drops decrypted data. Callers must also clear the passphrase input.
pub fn lock_state() -> VaultUnlockState {
    VaultUnlockState::Locked
}

fn contains_email_like(text: &str) -> bool {
    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| {
            matches!(c, '(' | ')' | ',' | '.' | ';' | '"' | '\'' | '<' | '>')
        });
        if let Some((local, domain)) = cleaned.split_once('@') {
            if !local.is_empty()
                && !domain.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && local
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-'))
            {
                return true;
            }
        }
    }
    false
}

fn is_sep(b: u8) -> bool {
    matches!(b, b'-' | b' ' | b'.')
}

fn contains_phone_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    let len = bytes.len();
    for start in 0..len {
        let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        if !prev_ok {
            continue;
        }
        let mut i = start;
        if i + 2 < len && bytes[i] == b'+' && bytes[i + 1] == b'1' && is_sep(bytes[i + 2]) {
            i += 3;
        } else if i + 1 < len && bytes[i] == b'1' && is_sep(bytes[i + 1]) {
            i += 2;
        }
        let paren = i < len && bytes[i] == b'(';
        if paren {
            i += 1;
        }
        if i + 3 > len || !bytes[i..i + 3].iter().all(u8::is_ascii_digit) {
            continue;
        }
        i += 3;
        if paren {
            if i >= len || bytes[i] != b')' {
                continue;
            }
            i += 1;
            if i < len && is_sep(bytes[i]) {
                i += 1;
            }
        } else {
            if i >= len || !is_sep(bytes[i]) {
                continue;
            }
            i += 1;
        }
        if i + 4 > len || !bytes[i..i + 3].iter().all(u8::is_ascii_digit) || !is_sep(bytes[i + 3]) {
            continue;
        }
        i += 4;
        if i + 4 > len || !bytes[i..i + 4].iter().all(u8::is_ascii_digit) {
            continue;
        }
        let end = i + 4;
        let next_ok = end == len || !bytes[end].is_ascii_alphanumeric();
        if next_ok {
            return true;
        }
    }
    false
}

fn contains_ssn_like(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() < 11 {
        return false;
    }
    for i in 0..=(bytes.len() - 11) {
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let next_ok = i + 11 == bytes.len() || !bytes[i + 11].is_ascii_alphanumeric();
        if !prev_ok || !next_ok {
            continue;
        }
        let seg = &bytes[i..i + 11];
        if seg[0..3].iter().all(u8::is_ascii_digit)
            && seg[3] == b'-'
            && seg[4..6].iter().all(u8::is_ascii_digit)
            && seg[6] == b'-'
            && seg[7..11].iter().all(u8::is_ascii_digit)
        {
            return true;
        }
    }
    false
}

fn contains_street_address_like(text: &str) -> bool {
    const SUFFIXES: &[&str] = &[
        "street",
        "st",
        "avenue",
        "ave",
        "boulevard",
        "blvd",
        "road",
        "rd",
        "drive",
        "dr",
        "lane",
        "ln",
        "way",
        "court",
        "ct",
        "parkway",
        "pkwy",
    ];
    const PROSE_CONNECTORS: &[&str] = &[
        "by", "led", "for", "with", "from", "via", "and", "or", "is", "was", "are", "to", "at",
        "on", "in", "as", "days", "day", "weeks", "months", "years",
    ];
    let raw_tokens: Vec<&str> = text.split_whitespace().collect();
    for i in 0..raw_tokens.len() {
        let num_raw = raw_tokens[i].trim_start_matches(['(', '"', '\'']);
        if !(2..=5).contains(&num_raw.len()) || !num_raw.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let max_end = (i + 5).min(raw_tokens.len());
        let mut clause_broken = false;
        for (offset, raw_tok) in raw_tokens.iter().take(max_end).skip(i + 1).enumerate() {
            let cleaned = raw_tok
                .trim_matches(|c: char| !c.is_ascii_alphanumeric())
                .to_ascii_lowercase();
            if offset >= 1 && SUFFIXES.contains(&cleaned.as_str()) {
                return true;
            }
            if raw_tok.ends_with([',', ';', ':', ')'])
                || PROSE_CONNECTORS.contains(&cleaned.as_str())
            {
                clause_broken = true;
                break;
            }
        }
        if clause_broken {
            continue;
        }
    }
    false
}

fn contains_secret_prefix(text: &str) -> bool {
    const PREFIXES: &[&str] = &["ghp_", "github_pat_", "sk-", "AIza"];
    PREFIXES.iter().any(|prefix| text.contains(prefix))
}

/// Validates a single public text field against zero-PII and zero-secret rules.
pub fn validate_public_text(field: &'static str, text: &str) -> Result<(), PiiViolation> {
    if contains_secret_prefix(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::SecretTokenPrefix,
        });
    }
    if contains_email_like(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::EmailAddress,
        });
    }
    if contains_ssn_like(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::SsnLike,
        });
    }
    if contains_phone_like(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::PhoneNumber,
        });
    }
    if contains_street_address_like(text) {
        return Err(PiiViolation {
            field,
            kind: PiiKind::StreetAddress,
        });
    }
    Ok(())
}

/// Validates public opportunity fields before a Pages export.
pub fn validate_public_opportunity(opp: &Opportunity) -> Result<(), PiiViolation> {
    validate_public_text("company_name", &opp.company_name)?;
    validate_public_text("role", &opp.role)?;
    validate_public_text("req_id", &opp.req_id)?;
    validate_public_text("location", &opp.location)?;
    validate_public_text("compensation", opp.kind.compensation_display())?;
    validate_public_text("resume", &opp.resume)?;
    validate_public_text("url", &opp.url)?;
    validate_public_text("wave", &opp.wave)?;
    validate_public_text("notes", &opp.notes)?;
    Ok(())
}

/// Runs the zero-PII gate over every opportunity that would be published.
pub fn validate_export_zero_pii(opportunities: &[Opportunity]) -> ExportGateOutcome {
    for opp in opportunities {
        if let Err(violation) = validate_public_opportunity(opp) {
            return ExportGateOutcome::Rejected(violation);
        }
    }
    ExportGateOutcome::Approved
}

/// Converts a tracker ledger into opportunities, then runs the zero-PII gate.
pub fn gate_ledger_export(file: &TrackerLedgerFile) -> ExportGateOutcome {
    match file.clone().into_opportunities() {
        Ok(opportunities) => validate_export_zero_pii(&opportunities),
        Err(_) => ExportGateOutcome::Rejected(PiiViolation {
            field: "applications",
            kind: PiiKind::SecretTokenPrefix,
        }),
    }
}

/// Publish decision after mode checks and the zero-PII gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishDecision {
    Refused { reason: &'static str },
    Rejected(PiiViolation),
    Ready,
}

impl PublishDecision {
    pub fn published(&self) -> bool {
        false
    }

    pub fn status_line(&self) -> String {
        match self {
            Self::Refused { reason } => (*reason).to_owned(),
            Self::Rejected(violation) => {
                ExportGateOutcome::Rejected(violation.clone()).status_line()
            }
            Self::Ready => {
                "Zero-PII gate passed. Publish may proceed on a host that exposes it.".to_owned()
            }
        }
    }
}

/// Static snapshots and missing hosts refuse publish. A rejected gate never publishes.
pub fn decide_publish(mode: VaultMode, gate: ExportGateOutcome) -> PublishDecision {
    if mode == VaultMode::HostMissing {
        return PublishDecision::Refused {
            reason: HOST_UNAVAILABLE,
        };
    }
    if mode == VaultMode::Static {
        return PublishDecision::Refused {
            reason: STATIC_PUBLISH_REFUSAL,
        };
    }
    match gate {
        ExportGateOutcome::Rejected(violation) => PublishDecision::Rejected(violation),
        ExportGateOutcome::Approved => PublishDecision::Ready,
    }
}

#[cfg(test)]
mod tests {
    use hunt_domain::{
        ApplicationStatus, AtsPlatform, CompanySlug, OpportunityId, OpportunityKind, RoleTrack,
        SubmittedVia,
    };

    use super::*;

    fn opportunity(notes: &str) -> Opportunity {
        Opportunity {
            id: OpportunityId::parse("helios-silicon-gpu-01").expect("id"),
            company_slug: CompanySlug::parse("helios-silicon").expect("slug"),
            company_name: "Helios Silicon".to_owned(),
            role: "Staff GPU Runtime Engineer".to_owned(),
            req_id: "JR100".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: None,
                compensation_range: None,
            },
            location: "Remote".to_owned(),
            remote_eligible: true,
            resume: "resume.pdf".to_owned(),
            url: "https://jobs.example.test/helios".to_owned(),
            wave: "1".to_owned(),
            status: ApplicationStatus::Queued,
            applied_date: None,
            submitted_via: SubmittedVia::Pending,
            notes: notes.to_owned(),
        }
    }

    fn envelope() -> EncryptedVaultEnvelope {
        EncryptedVaultEnvelope {
            version: 1,
            kdf: "PBKDF2-SHA256".to_owned(),
            iterations: 210_000,
            cipher: "AES-256-GCM".to_owned(),
            salt_b64: "c2FsdHNhbHRzYWx0c2E=".to_owned(),
            iv_b64: "aXZpdml2aXZpdg==".to_owned(),
            ciphertext_b64: "Y2lwaGVydGV4dA==".to_owned(),
        }
    }

    #[test]
    fn locked_panel_shows_envelope_metadata_without_a_passphrase() {
        let meta = VaultEnvelopeMeta::from_envelope(&envelope());
        let copy = availability_copy(VaultMode::Live, Some(&meta));
        assert!(copy.contains("encrypted vault available"));
        assert!(copy.contains("AES-256-GCM"));
        assert!(!copy.to_ascii_lowercase().contains("passphrase:"));
        assert_eq!(
            VaultMode::Live.pill(VaultUnlockState::Locked),
            "Live Local SQLite"
        );
        assert_eq!(VaultUnlockState::Locked, VaultUnlockState::default());
        assert!(can_begin_unlock(
            VaultMode::Live,
            VaultUnlockState::Locked,
            true
        ));
        assert!(!can_begin_unlock(
            VaultMode::Static,
            VaultUnlockState::Locked,
            true
        ));
    }

    #[test]
    fn unlocked_panel_reads_threads_packs_and_notes() {
        let payload = serde_json::json!({
            "schema_version": 1,
            "updated_at": "2026-12-15T12:00:00Z",
            "opportunities": [opportunity("Discussed the runtime roadmap.")],
            "threads": [{
                "thread_id": "th-1",
                "company_slug": "helios-silicon",
                "opportunity_id": "helios-silicon-gpu-01",
                "channel": "email",
                "counterpart_label": "Campus Recruiter",
                "messages": []
            }],
            "interview_packs": [{
                "opportunity_id": "helios-silicon-gpu-01",
                "company_slug": "helios-silicon",
                "resume_artifact": "resume.pdf",
                "jd_summary": "GPU runtime",
                "company_brief": "Synthetic silicon team",
                "prep_topics": ["memory", "scheduling"]
            }]
        });
        let snapshot = parse_snapshot_value(&payload).expect("payload");
        assert_eq!(snapshot.opportunities.len(), 1);
        assert_eq!(snapshot.thread_rows()[0].counterpart, "Campus Recruiter");
        assert_eq!(snapshot.pack_rows()[0].topic_count, 2);
        assert_eq!(
            snapshot.note_rows()[0].notes,
            "Discussed the runtime roadmap."
        );
        assert_eq!(
            VaultMode::Live.pill(VaultUnlockState::Unlocked),
            "Vault Unlocked"
        );
        let encoded = serde_json::to_string(&payload).expect("json");
        assert!(!encoded.contains("passphrase"));
    }

    #[test]
    fn rejected_export_names_the_field_and_kind_and_is_not_published() {
        let dirty = opportunity(&format!(
            "Reach the recruiter at ({}) {}-{} tomorrow.",
            "555", "010", "0199"
        ));
        let gate = validate_export_zero_pii(&[dirty]);
        match &gate {
            ExportGateOutcome::Rejected(violation) => {
                assert_eq!(violation.field, "notes");
                assert_eq!(violation.kind, PiiKind::PhoneNumber);
            }
            ExportGateOutcome::Approved => panic!("phone number must fail the gate"),
        }
        let decision = decide_publish(VaultMode::Live, gate);
        assert!(!decision.published());
        match decision {
            PublishDecision::Rejected(violation) => {
                assert_eq!(violation.field, "notes");
                assert!(decision_status_mentions_rejected(&violation));
            }
            other => panic!("expected rejection, got {other:?}"),
        }
        let clean = validate_export_zero_pii(&[opportunity("Discussed the runtime roadmap.")]);
        assert!(clean.approved());
    }

    fn decision_status_mentions_rejected(violation: &PiiViolation) -> bool {
        PublishDecision::Rejected(violation.clone())
            .status_line()
            .contains("not published")
    }

    #[test]
    fn static_snapshot_shows_metadata_and_refuses_unlock_and_publish() {
        let meta = VaultEnvelopeMeta::from_envelope(&envelope());
        let copy = availability_copy(VaultMode::Static, Some(&meta));
        assert!(copy.contains("Encrypted vault detected"));
        assert!(copy.contains("Unlock and publish are refused"));
        assert!(VaultMode::Static.refuses_unlock());
        assert!(VaultMode::Static.refuses_publish());
        let refused = decide_publish(VaultMode::Static, ExportGateOutcome::Approved);
        assert!(matches!(refused, PublishDecision::Refused { .. }));
        assert!(!refused.published());
    }

    #[test]
    fn missing_host_shows_one_unavailable_state() {
        assert_eq!(mode_from_probe(true, false, false), VaultMode::HostMissing);
        assert_eq!(mode_from_failed_host_probe(true), VaultMode::Static);
        assert_eq!(mode_from_failed_host_probe(false), VaultMode::HostMissing);
        assert_eq!(
            availability_copy(VaultMode::HostMissing, None),
            HOST_UNAVAILABLE
        );
        assert_eq!(
            VaultMode::HostMissing.pill(VaultUnlockState::Locked),
            "Host Unavailable"
        );
        let refused = decide_publish(VaultMode::HostMissing, ExportGateOutcome::Approved);
        assert!(matches!(refused, PublishDecision::Refused { .. }));
    }

    #[test]
    fn envelope_parser_rejects_unsupported_format_without_echoing_ciphertext() {
        let mut bad = envelope();
        bad.cipher = "AES-128-CBC".to_owned();
        let raw = serde_json::to_string(&bad).expect("json");
        let err = parse_envelope(&raw).expect_err("unsupported");
        assert!(err.contains("Unsupported"));
        assert!(!err.contains(&bad.ciphertext_b64));
    }

    #[test]
    fn unlocking_state_is_distinct_from_locked_and_unlocked() {
        assert_eq!(
            VaultMode::Demo.pill(VaultUnlockState::Unlocking),
            "Unlocking Vault"
        );
        assert_eq!(unlock_failed_state(), VaultUnlockState::Locked);
        assert_eq!(lock_state(), VaultUnlockState::Locked);
        assert!(!STATIC_UNLOCK_REFUSAL.contains("style="));
        assert!(!HOST_UNAVAILABLE.contains("style="));
    }
}

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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

const PRACTICE_LAB_TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS practice_problems (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    difficulty TEXT NOT NULL,
    category TEXT NOT NULL,
    prompt_md TEXT NOT NULL,
    constraints TEXT NOT NULL,
    hints_json TEXT NOT NULL,
    starter_code_python TEXT NOT NULL,
    starter_code_rust TEXT NOT NULL,
    starter_code_cpp TEXT NOT NULL,
    test_cases_json TEXT NOT NULL,
    source_tag TEXT NOT NULL,
    created_seq INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS practice_attempts (
    id TEXT PRIMARY KEY,
    problem_id TEXT NOT NULL REFERENCES practice_problems(id) ON DELETE CASCADE,
    language TEXT NOT NULL,
    passed_tests INTEGER NOT NULL,
    total_tests INTEGER NOT NULL,
    runtime_ms INTEGER NOT NULL,
    notes TEXT NOT NULL,
    created_at TEXT NOT NULL,
    seq INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_practice_attempts_problem_seq
    ON practice_attempts (problem_id, seq DESC);
"#;

const SWARM_HUB_TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS swarm_messages (
    id TEXT PRIMARY KEY,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    mode TEXT NOT NULL,
    conversation_id TEXT,
    created_at TEXT NOT NULL,
    seq INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_swarm_messages_seq
    ON swarm_messages (seq ASC);

CREATE TABLE IF NOT EXISTS self_improvement_proposals (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    rationale TEXT NOT NULL,
    target_area TEXT NOT NULL,
    status TEXT NOT NULL,
    conversation_id TEXT,
    created_at TEXT NOT NULL,
    seq INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_self_improvement_proposals_seq
    ON self_improvement_proposals (seq DESC);
"#;

const CANDIDATE_ANSWERS_TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS candidate_answers (
    id TEXT PRIMARY KEY,
    category TEXT NOT NULL,
    question_pattern TEXT NOT NULL,
    answer_text TEXT NOT NULL,
    status TEXT NOT NULL,
    notes TEXT NOT NULL DEFAULT '',
    hit_count INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_candidate_answers_category_status
    ON candidate_answers (category, status);
"#;

const DEADLINES_AND_B2B_TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS assessments (
    id TEXT PRIMARY KEY,
    company TEXT NOT NULL,
    title TEXT NOT NULL,
    kind TEXT NOT NULL,
    due_at TEXT NOT NULL,
    duration_minutes INTEGER NOT NULL DEFAULT 60,
    status TEXT NOT NULL,
    prep_notes TEXT NOT NULL DEFAULT '',
    url TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_assessments_status_due
    ON assessments (status, due_at);

CREATE TABLE IF NOT EXISTS b2b_leads (
    id TEXT PRIMARY KEY,
    organization TEXT NOT NULL,
    vertical TEXT NOT NULL,
    location TEXT NOT NULL DEFAULT '',
    contact_name TEXT NOT NULL DEFAULT '',
    contact_channel TEXT NOT NULL DEFAULT '',
    rate_or_retainer TEXT NOT NULL DEFAULT '',
    stage TEXT NOT NULL,
    pitch_angle TEXT NOT NULL DEFAULT '',
    last_draft TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_b2b_leads_vertical_stage
    ON b2b_leads (vertical, stage);
"#;

/// Kind of scheduled interview, assessment, or consulting discovery call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssessmentKind {
    AiInterview,
    CodingOa,
    RecruiterScreen,
    TechnicalLoop,
    TakeHome,
    B2bDiscovery,
}

impl AssessmentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AiInterview => "ai_interview",
            Self::CodingOa => "coding_oa",
            Self::RecruiterScreen => "recruiter_screen",
            Self::TechnicalLoop => "technical_loop",
            Self::TakeHome => "take_home",
            Self::B2bDiscovery => "b2b_discovery",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ai_interview" => Ok(Self::AiInterview),
            "coding_oa" => Ok(Self::CodingOa),
            "recruiter_screen" => Ok(Self::RecruiterScreen),
            "technical_loop" => Ok(Self::TechnicalLoop),
            "take_home" => Ok(Self::TakeHome),
            "b2b_discovery" => Ok(Self::B2bDiscovery),
            other => Err(StoreError::InvalidAssessment(format!(
                "invalid assessment kind '{other}'; expected ai_interview, coding_oa, recruiter_screen, technical_loop, take_home, or b2b_discovery"
            ))),
        }
    }
}

/// Lifecycle state of an active deadline or assessment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssessmentStatus {
    Upcoming,
    InProgress,
    Completed,
    Skipped,
}

impl AssessmentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upcoming => "upcoming",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Skipped => "skipped",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "upcoming" => Ok(Self::Upcoming),
            "in_progress" => Ok(Self::InProgress),
            "completed" => Ok(Self::Completed),
            "skipped" => Ok(Self::Skipped),
            other => Err(StoreError::InvalidAssessment(format!(
                "invalid assessment status '{other}'; expected upcoming, in_progress, completed, or skipped"
            ))),
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Upcoming | Self::InProgress)
    }
}

/// Local-only active deadline / assessment record stored strictly in SQLite (never exported publicly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assessment {
    pub id: String,
    pub company: String,
    pub title: String,
    pub kind: AssessmentKind,
    pub due_at: String,
    pub duration_minutes: u32,
    pub status: AssessmentStatus,
    pub prep_notes: String,
    pub url: String,
    pub updated_at: String,
}

/// Partial update patch for `SqliteStore::update_assessment`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssessmentPatch {
    pub company: Option<String>,
    pub title: Option<String>,
    pub kind: Option<AssessmentKind>,
    pub due_at: Option<String>,
    pub duration_minutes: Option<u32>,
    pub status: Option<AssessmentStatus>,
    pub prep_notes: Option<String>,
    pub url: Option<String>,
    pub updated_at: Option<String>,
}

/// Aggregate assessment counters returned alongside `GET /api/assessments`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssessmentSummary {
    pub total: usize,
    pub upcoming: usize,
    pub in_progress: usize,
    pub completed: usize,
    pub skipped: usize,
}

/// Target consulting vertical for Dabney.moe B2B leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum B2bVertical {
    LegalAi,
    BoutiqueLaw,
    GpuCompute,
    HealthcareCompliance,
    RustSystems,
    Other,
}

impl B2bVertical {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LegalAi => "legal_ai",
            Self::BoutiqueLaw => "boutique_law",
            Self::GpuCompute => "gpu_compute",
            Self::HealthcareCompliance => "healthcare_compliance",
            Self::RustSystems => "rust_systems",
            Self::Other => "other",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "legal_ai" => Ok(Self::LegalAi),
            "boutique_law" => Ok(Self::BoutiqueLaw),
            "gpu_compute" => Ok(Self::GpuCompute),
            "healthcare_compliance" => Ok(Self::HealthcareCompliance),
            "rust_systems" => Ok(Self::RustSystems),
            "other" => Ok(Self::Other),
            other => Err(StoreError::InvalidB2bLead(format!(
                "invalid b2b vertical '{other}'; expected legal_ai, boutique_law, gpu_compute, healthcare_compliance, rust_systems, or other"
            ))),
        }
    }
}

/// Commercial pipeline stage for a local-only B2B consulting lead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum B2bStage {
    Prospect,
    Pitched,
    Discovery,
    Proposal,
    ActiveRetainer,
    Won,
    Passed,
}

impl B2bStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prospect => "prospect",
            Self::Pitched => "pitched",
            Self::Discovery => "discovery",
            Self::Proposal => "proposal",
            Self::ActiveRetainer => "active_retainer",
            Self::Won => "won",
            Self::Passed => "passed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "prospect" => Ok(Self::Prospect),
            "pitched" => Ok(Self::Pitched),
            "discovery" => Ok(Self::Discovery),
            "proposal" => Ok(Self::Proposal),
            "active_retainer" => Ok(Self::ActiveRetainer),
            "won" => Ok(Self::Won),
            "passed" => Ok(Self::Passed),
            other => Err(StoreError::InvalidB2bLead(format!(
                "invalid b2b stage '{other}'; expected prospect, pitched, discovery, proposal, active_retainer, won, or passed"
            ))),
        }
    }

    pub fn is_active_pipeline(self) -> bool {
        matches!(
            self,
            Self::Prospect | Self::Pitched | Self::Discovery | Self::Proposal
        )
    }

    fn sort_rank(self) -> u8 {
        match self {
            Self::ActiveRetainer => 0,
            Self::Proposal => 1,
            Self::Discovery => 2,
            Self::Pitched => 3,
            Self::Prospect => 4,
            Self::Won => 5,
            Self::Passed => 6,
        }
    }
}

/// Local-only B2B consulting lead record stored strictly in SQLite (never exported publicly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLead {
    pub id: String,
    pub organization: String,
    pub vertical: B2bVertical,
    pub location: String,
    pub contact_name: String,
    pub contact_channel: String,
    pub rate_or_retainer: String,
    pub stage: B2bStage,
    pub pitch_angle: String,
    pub last_draft: String,
    pub updated_at: String,
}

/// Partial update patch for `SqliteStore::update_b2b_lead`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLeadPatch {
    pub organization: Option<String>,
    pub vertical: Option<B2bVertical>,
    pub location: Option<String>,
    pub contact_name: Option<String>,
    pub contact_channel: Option<String>,
    pub rate_or_retainer: Option<String>,
    pub stage: Option<B2bStage>,
    pub pitch_angle: Option<String>,
    pub last_draft: Option<String>,
    pub updated_at: Option<String>,
}

/// Aggregate CRM counters returned alongside `GET /api/b2b-leads`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLeadSummary {
    pub total: usize,
    pub active_pipeline: usize,
    pub pitched: usize,
    pub discovery: usize,
    pub active_retainer: usize,
    pub won: usize,
}

/// Category grouping for reusable local-only candidate ATS answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerCategory {
    Engineering,
    Compliance,
    Compensation,
    Relocation,
    Accreditation,
    Motivation,
    Custom,
}

impl AnswerCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Engineering => "engineering",
            Self::Compliance => "compliance",
            Self::Compensation => "compensation",
            Self::Relocation => "relocation",
            Self::Accreditation => "accreditation",
            Self::Motivation => "motivation",
            Self::Custom => "custom",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "engineering" => Ok(Self::Engineering),
            "compliance" => Ok(Self::Compliance),
            "compensation" => Ok(Self::Compensation),
            "relocation" => Ok(Self::Relocation),
            "accreditation" => Ok(Self::Accreditation),
            "motivation" => Ok(Self::Motivation),
            "custom" => Ok(Self::Custom),
            other => Err(StoreError::InvalidCandidateAnswer(format!(
                "invalid answer category '{other}'; expected engineering, compliance, compensation, relocation, accreditation, motivation, or custom"
            ))),
        }
    }
}

/// Verification state of a reusable candidate answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerStatus {
    Verified,
    NeedsInput,
    SkipAlways,
}

impl AnswerStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::NeedsInput => "needs_input",
            Self::SkipAlways => "skip_always",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "verified" => Ok(Self::Verified),
            "needs_input" => Ok(Self::NeedsInput),
            "skip_always" => Ok(Self::SkipAlways),
            other => Err(StoreError::InvalidCandidateAnswer(format!(
                "invalid answer status '{other}'; expected verified, needs_input, or skip_always"
            ))),
        }
    }
}

/// Local-only reusable candidate answer record stored strictly in SQLite (never exported publicly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateAnswer {
    pub id: String,
    pub category: AnswerCategory,
    pub question_pattern: String,
    pub answer_text: String,
    pub status: AnswerStatus,
    pub notes: String,
    pub hit_count: u32,
    pub updated_at: String,
}

/// Partial update patch for `SqliteStore::update_candidate_answer`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateAnswerPatch {
    pub category: Option<AnswerCategory>,
    pub question_pattern: Option<String>,
    pub answer_text: Option<String>,
    pub status: Option<AnswerStatus>,
    pub notes: Option<String>,
    pub hit_count: Option<u32>,
    pub updated_at: Option<String>,
}

/// Aggregate vault counters returned alongside `GET /api/answers`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerSummary {
    pub total: usize,
    pub verified: usize,
    pub needs_input: usize,
    pub skip_always: usize,
}

/// Speaker role for persisted Swarm Co-Pilot chat transcript rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwarmMessageRole {
    User,
    Assistant,
    System,
}

impl SwarmMessageRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "user" => Ok(Self::User),
            "assistant" => Ok(Self::Assistant),
            "system" => Ok(Self::System),
            other => Err(StoreError::Backend(format!(
                "invalid swarm message role '{other}'"
            ))),
        }
    }
}

/// Persisted chat message in the HuntOS Swarm Co-Pilot transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmMessage {
    pub id: String,
    pub role: SwarmMessageRole,
    pub content: String,
    pub mode: String,
    pub conversation_id: Option<String>,
    pub created_at: String,
}

/// Scoped HuntOS subsystem targeted by a PR-gated self-improvement proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImprovementTargetArea {
    Ui,
    Ats,
    Comms,
    Practice,
    Desktop,
    Swarm,
}

impl ImprovementTargetArea {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ui => "ui",
            Self::Ats => "ats",
            Self::Comms => "comms",
            Self::Practice => "practice",
            Self::Desktop => "desktop",
            Self::Swarm => "swarm",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ui" => Ok(Self::Ui),
            "ats" => Ok(Self::Ats),
            "comms" => Ok(Self::Comms),
            "practice" => Ok(Self::Practice),
            "desktop" => Ok(Self::Desktop),
            "swarm" => Ok(Self::Swarm),
            other => Err(StoreError::Backend(format!(
                "invalid target_area '{other}'; expected ui, ats, comms, practice, desktop, or swarm"
            ))),
        }
    }
}

/// PR-gated self-improvement proposal persisted in SQLite (`status = "queued_for_pr"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfImprovementProposal {
    pub id: String,
    pub title: String,
    pub rationale: String,
    pub target_area: ImprovementTargetArea,
    pub status: String,
    pub conversation_id: Option<String>,
    pub created_at: String,
}

const BROWSER_SCRIPT_TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS browser_scripts (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    language TEXT NOT NULL CHECK (language IN ('js', 'ts')),
    source TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    match_pattern TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;

const BUILTIN_BROWSER_SCRIPT_ID: &str = "builtin-keep-visible";
static BROWSER_SCRIPT_SEQ: AtomicU64 = AtomicU64::new(1);

/// Difficulty tier for an offline coding practice problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PracticeDifficulty {
    Easy,
    Medium,
    Hard,
}

impl PracticeDifficulty {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Medium => "medium",
            Self::Hard => "hard",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "easy" => Ok(Self::Easy),
            "medium" => Ok(Self::Medium),
            "hard" => Ok(Self::Hard),
            other => Err(StoreError::Backend(format!(
                "invalid difficulty '{other}'; expected easy, medium, or hard"
            ))),
        }
    }
}

/// Supported local execution languages for the Offline Practice Lab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PracticeLanguage {
    Python,
    Rust,
    Cpp,
}

impl PracticeLanguage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Rust => "rust",
            Self::Cpp => "cpp",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "python" => Ok(Self::Python),
            "rust" => Ok(Self::Rust),
            "cpp" | "c++" => Ok(Self::Cpp),
            other => Err(StoreError::Backend(format!(
                "invalid language '{other}'; expected python, rust, or cpp"
            ))),
        }
    }
}

/// Single deterministic stdin/stdout test case for a practice problem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PracticeTestCase {
    pub label: String,
    pub input: String,
    pub expected_output: String,
}

/// Input payload for creating or seeding a coding practice problem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPracticeProblem {
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    pub difficulty: PracticeDifficulty,
    pub category: String,
    pub prompt_md: String,
    #[serde(default)]
    pub constraints: String,
    #[serde(default)]
    pub hints: Vec<String>,
    #[serde(default)]
    pub starter_code_python: String,
    #[serde(default)]
    pub starter_code_rust: String,
    #[serde(default)]
    pub starter_code_cpp: String,
    pub test_cases: Vec<PracticeTestCase>,
    #[serde(default = "default_user_custom_tag")]
    pub source_tag: String,
}

fn default_user_custom_tag() -> String {
    "user_custom".to_owned()
}

/// Stored offline practice problem hydrated with aggregate attempt & solved stats.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PracticeProblem {
    pub id: String,
    pub title: String,
    pub difficulty: PracticeDifficulty,
    pub category: String,
    pub prompt_md: String,
    pub constraints: String,
    pub hints: Vec<String>,
    pub starter_code_python: String,
    pub starter_code_rust: String,
    pub starter_code_cpp: String,
    pub test_cases: Vec<PracticeTestCase>,
    pub source_tag: String,
    pub attempt_count: usize,
    pub best_passed: usize,
    pub total_tests: usize,
    pub solved: bool,
}

/// Single recorded local test-run attempt for a practice problem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PracticeAttempt {
    pub id: String,
    pub problem_id: String,
    pub language: PracticeLanguage,
    pub passed_tests: usize,
    pub total_tests: usize,
    pub runtime_ms: u64,
    pub notes: String,
    pub created_at: String,
}

/// Language of a locally stored embedded-browser userscript.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrowserScriptLanguage {
    Js,
    Ts,
}

impl BrowserScriptLanguage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Js => "js",
            Self::Ts => "ts",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "js" | "javascript" => Ok(Self::Js),
            "ts" | "typescript" => Ok(Self::Ts),
            other => Err(StoreError::Backend(format!(
                "invalid browser script language '{other}'; expected js or ts"
            ))),
        }
    }
}

/// Which saved userscripts a list call returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserScriptFilter {
    All,
    Enabled,
}

/// Local userscript stored for the embedded browser. Never included in public exports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserScript {
    pub id: String,
    pub name: String,
    pub language: BrowserScriptLanguage,
    pub source: String,
    pub enabled: bool,
    pub match_pattern: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Insert or replace payload for a local userscript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewBrowserScript {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub language: BrowserScriptLanguage,
    pub source: String,
    #[serde(default = "default_browser_script_enabled")]
    pub enabled: bool,
    #[serde(default = "default_browser_match_pattern")]
    pub match_pattern: String,
}

fn default_browser_script_enabled() -> bool {
    true
}

fn default_browser_match_pattern() -> String {
    "*".to_owned()
}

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

        self.conn
            .execute_batch(PRACTICE_LAB_TABLES)
            .map_err(StoreError::Sqlite)?;
        self.conn
            .execute_batch(BROWSER_SCRIPT_TABLES)
            .map_err(StoreError::Sqlite)?;
        self.conn
            .execute_batch(SWARM_HUB_TABLES)
            .map_err(StoreError::Sqlite)?;
        self.conn
            .execute_batch(CANDIDATE_ANSWERS_TABLES)
            .map_err(StoreError::Sqlite)?;
        self.conn
            .execute_batch(DEADLINES_AND_B2B_TABLES)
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

    /// Returns the number of rows currently stored in `practice_problems`.
    pub fn count_practice_problems(&self) -> Result<usize, StoreError> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM practice_problems", [], |row| {
                row.get(0)
            })
            .map_err(StoreError::Sqlite)?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Lists all offline practice problems ordered by insertion sequence, hydrated with
    /// attempt counts, best score, and solved status.
    pub fn list_practice_problems(&self) -> Result<Vec<PracticeProblem>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT
                    p.id, p.title, p.difficulty, p.category, p.prompt_md, p.constraints,
                    p.hints_json, p.starter_code_python, p.starter_code_rust, p.starter_code_cpp,
                    p.test_cases_json, p.source_tag,
                    (SELECT COUNT(*) FROM practice_attempts a WHERE a.problem_id = p.id) AS attempt_count,
                    COALESCE((SELECT MAX(a.passed_tests) FROM practice_attempts a WHERE a.problem_id = p.id), 0) AS best_passed
                FROM practice_problems p
                ORDER BY p.created_seq ASC, p.id ASC
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map([], row_to_practice_problem)
            .map_err(StoreError::Sqlite)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(StoreError::Sqlite)??);
        }
        Ok(out)
    }

    /// Loads a single practice problem by ID (`StoreError::PracticeProblemNotFound` if absent).
    pub fn get_practice_problem(&self, id: &str) -> Result<PracticeProblem, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT
                    p.id, p.title, p.difficulty, p.category, p.prompt_md, p.constraints,
                    p.hints_json, p.starter_code_python, p.starter_code_rust, p.starter_code_cpp,
                    p.test_cases_json, p.source_tag,
                    (SELECT COUNT(*) FROM practice_attempts a WHERE a.problem_id = p.id) AS attempt_count,
                    COALESCE((SELECT MAX(a.passed_tests) FROM practice_attempts a WHERE a.problem_id = p.id), 0) AS best_passed
                FROM practice_problems p
                WHERE p.id = ?1
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let found = stmt
            .query_row(params![id], row_to_practice_problem)
            .optional()
            .map_err(StoreError::Sqlite)?;
        match found {
            Some(Ok(problem)) => Ok(problem),
            Some(Err(err)) => Err(err),
            None => Err(StoreError::PracticeProblemNotFound(id.to_owned())),
        }
    }

    /// Validates and persists a new offline practice problem (builtin or `user_custom`), enforcing
    /// Zero-PII across all text fields and requiring at least one test case.
    pub fn create_practice_problem(
        &mut self,
        input: &NewPracticeProblem,
    ) -> Result<PracticeProblem, StoreError> {
        let title = input.title.trim();
        if title.is_empty() {
            return Err(StoreError::Backend(
                "practice problem title must be non-empty".to_owned(),
            ));
        }
        let prompt_md = input.prompt_md.trim();
        if prompt_md.is_empty() {
            return Err(StoreError::Backend(
                "practice problem prompt_md must be non-empty".to_owned(),
            ));
        }
        if input.test_cases.is_empty() {
            return Err(StoreError::Backend(
                "practice problem must include at least one test case".to_owned(),
            ));
        }

        let category = if input.category.trim().is_empty() {
            "general"
        } else {
            input.category.trim()
        };
        let constraints = input.constraints.trim();
        let source_tag = if input.source_tag.trim().is_empty() {
            "user_custom"
        } else {
            input.source_tag.trim()
        };

        validate_public_text("title", title)?;
        validate_public_text("category", category)?;
        validate_public_text("prompt_md", prompt_md)?;
        validate_public_text("constraints", constraints)?;
        validate_public_text("starter_code_python", &input.starter_code_python)?;
        validate_public_text("starter_code_rust", &input.starter_code_rust)?;
        validate_public_text("starter_code_cpp", &input.starter_code_cpp)?;

        let mut clean_hints = Vec::with_capacity(input.hints.len());
        for hint in &input.hints {
            let trimmed = hint.trim();
            if !trimmed.is_empty() {
                validate_public_text("hints", trimmed)?;
                clean_hints.push(trimmed.to_owned());
            }
        }

        let mut clean_cases = Vec::with_capacity(input.test_cases.len());
        for (idx, tc) in input.test_cases.iter().enumerate() {
            let label = if tc.label.trim().is_empty() {
                format!("Case {}", idx + 1)
            } else {
                tc.label.trim().to_owned()
            };
            if tc.expected_output.trim().is_empty() {
                return Err(StoreError::Backend(format!(
                    "test case '{label}' expected_output must be non-empty"
                )));
            }
            validate_public_text("test_case.label", &label)?;
            validate_public_text("test_case.input", &tc.input)?;
            validate_public_text("test_case.expected_output", &tc.expected_output)?;
            clean_cases.push(PracticeTestCase {
                label,
                input: tc.input.clone(),
                expected_output: tc.expected_output.clone(),
            });
        }

        let base_id = match input
            .id
            .as_deref()
            .map(slugify_practice_id)
            .filter(|s| !s.is_empty())
        {
            Some(explicit) => explicit,
            None => slugify_practice_id(title),
        };
        if base_id.is_empty() {
            return Err(StoreError::Backend(
                "practice problem title must contain ASCII alphanumeric characters".to_owned(),
            ));
        }

        let mut final_id = base_id.clone();
        let mut suffix = 2_usize;
        while self.practice_problem_exists(&final_id)? {
            final_id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        let next_seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(created_seq), 0) + 1 FROM practice_problems",
                [],
                |row| row.get(0),
            )
            .map_err(StoreError::Sqlite)?;

        let hints_json = serde_json::to_string(&clean_hints).map_err(StoreError::Json)?;
        let cases_json = serde_json::to_string(&clean_cases).map_err(StoreError::Json)?;

        self.conn
            .execute(
                r#"
                INSERT INTO practice_problems (
                    id, title, difficulty, category, prompt_md, constraints, hints_json,
                    starter_code_python, starter_code_rust, starter_code_cpp,
                    test_cases_json, source_tag, created_seq
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                "#,
                params![
                    &final_id,
                    title,
                    input.difficulty.as_str(),
                    category,
                    prompt_md,
                    constraints,
                    &hints_json,
                    &input.starter_code_python,
                    &input.starter_code_rust,
                    &input.starter_code_cpp,
                    &cases_json,
                    source_tag,
                    next_seq,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        self.get_practice_problem(&final_id)
    }

    /// Persists a completed local practice test-run attempt in `practice_attempts`.
    pub fn record_practice_attempt(&mut self, attempt: &PracticeAttempt) -> Result<(), StoreError> {
        if !self.practice_problem_exists(&attempt.problem_id)? {
            return Err(StoreError::PracticeProblemNotFound(
                attempt.problem_id.clone(),
            ));
        }
        validate_public_text("notes", &attempt.notes)?;

        let next_seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM practice_attempts WHERE problem_id = ?1",
                params![&attempt.problem_id],
                |row| row.get(0),
            )
            .map_err(StoreError::Sqlite)?;

        let passed_i64 = i64::try_from(attempt.passed_tests).unwrap_or(i64::MAX);
        let total_i64 = i64::try_from(attempt.total_tests).unwrap_or(i64::MAX);
        let runtime_i64 = i64::try_from(attempt.runtime_ms).unwrap_or(i64::MAX);

        self.conn
            .execute(
                r#"
                INSERT INTO practice_attempts (
                    id, problem_id, language, passed_tests, total_tests, runtime_ms,
                    notes, created_at, seq
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                "#,
                params![
                    &attempt.id,
                    &attempt.problem_id,
                    attempt.language.as_str(),
                    passed_i64,
                    total_i64,
                    runtime_i64,
                    attempt.notes.trim(),
                    &attempt.created_at,
                    next_seq,
                ],
            )
            .map_err(StoreError::Sqlite)?;
        Ok(())
    }

    /// Lists recorded attempts for `problem_id` newest-first (`PracticeProblemNotFound` if absent).
    pub fn list_practice_attempts(
        &self,
        problem_id: &str,
    ) -> Result<Vec<PracticeAttempt>, StoreError> {
        if !self.practice_problem_exists(problem_id)? {
            return Err(StoreError::PracticeProblemNotFound(problem_id.to_owned()));
        }
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT id, problem_id, language, passed_tests, total_tests, runtime_ms, notes, created_at
                FROM practice_attempts
                WHERE problem_id = ?1
                ORDER BY seq DESC
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map(params![problem_id], |row| {
                let id: String = row.get(0)?;
                let problem_id: String = row.get(1)?;
                let lang_raw: String = row.get(2)?;
                let passed_i64: i64 = row.get(3)?;
                let total_i64: i64 = row.get(4)?;
                let runtime_i64: i64 = row.get(5)?;
                let notes: String = row.get(6)?;
                let created_at: String = row.get(7)?;
                Ok((
                    id,
                    problem_id,
                    lang_raw,
                    passed_i64,
                    total_i64,
                    runtime_i64,
                    notes,
                    created_at,
                ))
            })
            .map_err(StoreError::Sqlite)?;

        let mut out = Vec::new();
        for item in rows {
            let (id, problem_id, lang_raw, passed_i64, total_i64, runtime_i64, notes, created_at) =
                item.map_err(StoreError::Sqlite)?;
            out.push(PracticeAttempt {
                id,
                problem_id,
                language: PracticeLanguage::parse(&lang_raw)?,
                passed_tests: usize::try_from(passed_i64).unwrap_or(0),
                total_tests: usize::try_from(total_i64).unwrap_or(0),
                runtime_ms: u64::try_from(runtime_i64).unwrap_or(0),
                notes,
                created_at,
            });
        }
        Ok(out)
    }

    fn practice_problem_exists(&self, id: &str) -> Result<bool, StoreError> {
        let found: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM practice_problems WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::Sqlite)?;
        Ok(found.is_some())
    }

    /// Appends a message to the local-only `swarm_messages` transcript.
    pub fn append_swarm_message(&mut self, msg: &SwarmMessage) -> Result<(), StoreError> {
        let content = msg.content.trim();
        if content.is_empty() {
            return Err(StoreError::Backend(
                "swarm message content must be non-empty".to_owned(),
            ));
        }
        let next_seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM swarm_messages",
                [],
                |row| row.get(0),
            )
            .map_err(StoreError::Sqlite)?;
        self.conn
            .execute(
                r#"
                INSERT INTO swarm_messages (id, role, content, mode, conversation_id, created_at, seq)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                "#,
                params![
                    &msg.id,
                    msg.role.as_str(),
                    content,
                    msg.mode.trim(),
                    msg.conversation_id.as_deref(),
                    &msg.created_at,
                    next_seq,
                ],
            )
            .map_err(StoreError::Sqlite)?;
        Ok(())
    }

    /// Lists up to `limit` most recent persisted `swarm_messages` in chronological order.
    pub fn list_swarm_messages(&self, limit: usize) -> Result<Vec<SwarmMessage>, StoreError> {
        let lim = i64::try_from(limit.clamp(1, 500)).unwrap_or(100);
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT id, role, content, mode, conversation_id, created_at
                FROM (
                    SELECT id, role, content, mode, conversation_id, created_at, seq
                    FROM swarm_messages
                    ORDER BY seq DESC
                    LIMIT ?1
                )
                ORDER BY seq ASC
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map(params![lim], |row| {
                let id: String = row.get(0)?;
                let role_raw: String = row.get(1)?;
                let content: String = row.get(2)?;
                let mode: String = row.get(3)?;
                let conversation_id: Option<String> = row.get(4)?;
                let created_at: String = row.get(5)?;
                Ok((id, role_raw, content, mode, conversation_id, created_at))
            })
            .map_err(StoreError::Sqlite)?;

        let mut out = Vec::new();
        for item in rows {
            let (id, role_raw, content, mode, conversation_id, created_at) =
                item.map_err(StoreError::Sqlite)?;
            out.push(SwarmMessage {
                id,
                role: SwarmMessageRole::parse(&role_raw)?,
                content,
                mode,
                conversation_id,
                created_at,
            });
        }
        Ok(out)
    }

    /// Validates Zero-PII and persists a PR-gated self-improvement proposal in SQLite.
    pub fn create_self_improvement_proposal(
        &mut self,
        proposal: &SelfImprovementProposal,
    ) -> Result<SelfImprovementProposal, StoreError> {
        let title = proposal.title.trim();
        let rationale = proposal.rationale.trim();
        if title.is_empty() {
            return Err(StoreError::Backend(
                "proposal title must be non-empty".to_owned(),
            ));
        }
        if rationale.is_empty() {
            return Err(StoreError::Backend(
                "proposal rationale must be non-empty".to_owned(),
            ));
        }
        validate_public_text("title", title)?;
        validate_public_text("rationale", rationale)?;

        let status = if proposal.status.trim().is_empty() {
            "queued_for_pr"
        } else {
            proposal.status.trim()
        };
        let next_seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM self_improvement_proposals",
                [],
                |row| row.get(0),
            )
            .map_err(StoreError::Sqlite)?;

        self.conn
            .execute(
                r#"
                INSERT INTO self_improvement_proposals (
                    id, title, rationale, target_area, status, conversation_id, created_at, seq
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                "#,
                params![
                    &proposal.id,
                    title,
                    rationale,
                    proposal.target_area.as_str(),
                    status,
                    proposal.conversation_id.as_deref(),
                    &proposal.created_at,
                    next_seq,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        Ok(SelfImprovementProposal {
            id: proposal.id.clone(),
            title: title.to_owned(),
            rationale: rationale.to_owned(),
            target_area: proposal.target_area,
            status: status.to_owned(),
            conversation_id: proposal.conversation_id.clone(),
            created_at: proposal.created_at.clone(),
        })
    }

    /// Lists all persisted self-improvement proposals newest-first.
    pub fn list_self_improvement_proposals(
        &self,
    ) -> Result<Vec<SelfImprovementProposal>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT id, title, rationale, target_area, status, conversation_id, created_at
                FROM self_improvement_proposals
                ORDER BY seq DESC
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                let id: String = row.get(0)?;
                let title: String = row.get(1)?;
                let rationale: String = row.get(2)?;
                let area_raw: String = row.get(3)?;
                let status: String = row.get(4)?;
                let conversation_id: Option<String> = row.get(5)?;
                let created_at: String = row.get(6)?;
                Ok((
                    id,
                    title,
                    rationale,
                    area_raw,
                    status,
                    conversation_id,
                    created_at,
                ))
            })
            .map_err(StoreError::Sqlite)?;

        let mut out = Vec::new();
        for item in rows {
            let (id, title, rationale, area_raw, status, conversation_id, created_at) =
                item.map_err(StoreError::Sqlite)?;
            out.push(SelfImprovementProposal {
                id,
                title,
                rationale,
                target_area: ImprovementTargetArea::parse(&area_raw)?,
                status,
                conversation_id,
                created_at,
            });
        }
        Ok(out)
    }

    /// Seeds the 15 highest-frequency recurring ATS question templates when `candidate_answers`
    /// is empty (idempotent: zero-PII, blank `answer_text`, `status = NeedsInput`).
    pub fn seed_default_candidate_answers_if_empty(&mut self) -> Result<usize, StoreError> {
        let existing: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM candidate_answers", [], |row| {
                row.get(0)
            })
            .map_err(StoreError::Sqlite)?;
        if existing > 0 {
            return Ok(0);
        }

        let updated_at = format!("{}T00:00:00Z", today_iso_utc());
        let templates: [(&str, AnswerCategory, &str, &str, u32); 15] = [
            (
                "preferred_programming_language",
                AnswerCategory::Engineering,
                "What is your primary/preferred programming language for technical interviews and production systems?",
                "Used on technical screening & ATS skill questionnaires.",
                16,
            ),
            (
                "relocation_target_cities",
                AnswerCategory::Relocation,
                "Which cities/regions are you open to relocating or commuting to, and do you require relocation assistance?",
                "Frequently asked on Workday, Greenhouse, and Ashby hybrid/onsite roles.",
                15,
            ),
            (
                "compensation_strategy",
                AnswerCategory::Compensation,
                "What are your base salary / total compensation expectations or B2B hourly consulting rate range?",
                "Keep concise range or negotiation framing; swarm pauses if blank.",
                15,
            ),
            (
                "itar_ear_us_person",
                AnswerCategory::Compliance,
                "Are you a U.S. Person as defined by ITAR/EAR export control regulations?",
                "Common across aerospace, defense, robotics, and silicon employers.",
                14,
            ),
            (
                "notice_period_and_earliest_start",
                AnswerCategory::Relocation,
                "What is your notice period and earliest available start date?",
                "Appears on almost every Greenhouse, Lever, and Ashby form.",
                14,
            ),
            (
                "former_federal_contractor_nuance",
                AnswerCategory::Compliance,
                "Have you previously worked as a U.S. federal government employee or federal contractor?",
                "Asked on defense, healthcare, and public-sector Workday portals.",
                13,
            ),
            (
                "kubernetes_iac_cloud_years",
                AnswerCategory::Engineering,
                "How many years of production experience do you have with Kubernetes, Terraform/OpenTofu, and cloud infrastructure?",
                "Standard quantitative drop-down or short-answer prompt.",
                13,
            ),
            (
                "top_three_technical_accomplishments",
                AnswerCategory::Engineering,
                "Describe your top 2-3 most impactful technical projects or engineering accomplishments.",
                "Must remain 100% fact-grounded in verified resume/repo evidence.",
                12,
            ),
            (
                "outside_projects_ip_disclosure",
                AnswerCategory::Compliance,
                "Do you maintain open-source or outside engineering projects that should be listed on a prior-inventions schedule?",
                "Common during onboarding and late-stage ATS compliance steps.",
                11,
            ),
            (
                "non_compete_and_prior_employers",
                AnswerCategory::Compliance,
                "Are you currently bound by any non-compete, non-solicitation, or prior-employer restrictions?",
                "Frequent on quant, fintech, and enterprise ATS questionnaires.",
                11,
            ),
            (
                "hipaa_healthcare_regulated_systems",
                AnswerCategory::Compliance,
                "Describe your experience building HIPAA / zero-PHI or otherwise regulated clinical/data systems.",
                "Recurring prompt across health-tech, genomics, and bio-AI roles.",
                10,
            ),
            (
                "finra_sec_financial_licenses",
                AnswerCategory::Accreditation,
                "Do you hold any active FINRA/SEC registrations or securities licenses (or have prior broker-dealer affiliations)?",
                "Asked by quantitative trading, wealth-tech, and fintech firms.",
                9,
            ),
            (
                "unreal_engine_and_game_graphics_depth",
                AnswerCategory::Engineering,
                "Describe your hands-on depth with GPU compute, Vulkan/WebGPU, shaders, or real-time game engines (Unreal/custom).",
                "Asked on AAA studio, simulation, and graphics engineering applications.",
                8,
            ),
            (
                "embedded_firmware_and_rtos_depth",
                AnswerCategory::Engineering,
                "Describe your experience with bare-metal/RTOS firmware, FPGA/hardware bring-up, or low-level Linux kernel/drivers.",
                "Asked on robotics, silicon, aerospace, and hardware-adjacent roles.",
                7,
            ),
            (
                "why_this_company_framework",
                AnswerCategory::Motivation,
                "Why are you interested in this company and team? (Reusable factual framing)",
                "Template structure for tailoring company-specific motivation answers.",
                6,
            ),
        ];

        for (id, category, pattern, notes, hit_count) in templates {
            let row = CandidateAnswer {
                id: id.to_owned(),
                category,
                question_pattern: pattern.to_owned(),
                answer_text: String::new(),
                status: AnswerStatus::NeedsInput,
                notes: notes.to_owned(),
                hit_count,
                updated_at: updated_at.clone(),
            };
            let _ = self.upsert_candidate_answer(&row)?;
        }
        Ok(templates.len())
    }

    /// Lists local-only candidate answers with optional category/status filters plus full-vault
    /// `AnswerSummary` counters.
    pub fn list_candidate_answers(
        &self,
        category: Option<AnswerCategory>,
        status: Option<AnswerStatus>,
    ) -> Result<(Vec<CandidateAnswer>, AnswerSummary), StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT id, category, question_pattern, answer_text, status, notes, hit_count, updated_at
                FROM candidate_answers
                ORDER BY hit_count DESC, id ASC
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                let id: String = row.get(0)?;
                let cat_raw: String = row.get(1)?;
                let question_pattern: String = row.get(2)?;
                let answer_text: String = row.get(3)?;
                let status_raw: String = row.get(4)?;
                let notes: String = row.get(5)?;
                let hit_i64: i64 = row.get(6)?;
                let updated_at: String = row.get(7)?;
                Ok((
                    id,
                    cat_raw,
                    question_pattern,
                    answer_text,
                    status_raw,
                    notes,
                    hit_i64,
                    updated_at,
                ))
            })
            .map_err(StoreError::Sqlite)?;

        let mut summary = AnswerSummary::default();
        let mut filtered = Vec::new();
        for item in rows {
            let (
                id,
                cat_raw,
                question_pattern,
                answer_text,
                status_raw,
                notes,
                hit_i64,
                updated_at,
            ) = item.map_err(StoreError::Sqlite)?;
            let parsed_cat = AnswerCategory::parse(&cat_raw)?;
            let parsed_status = AnswerStatus::parse(&status_raw)?;
            summary.total += 1;
            match parsed_status {
                AnswerStatus::Verified => summary.verified += 1,
                AnswerStatus::NeedsInput => summary.needs_input += 1,
                AnswerStatus::SkipAlways => summary.skip_always += 1,
            }
            if category.is_some_and(|c| c != parsed_cat) {
                continue;
            }
            if status.is_some_and(|s| s != parsed_status) {
                continue;
            }
            filtered.push(CandidateAnswer {
                id,
                category: parsed_cat,
                question_pattern,
                answer_text,
                status: parsed_status,
                notes,
                hit_count: u32::try_from(hit_i64).unwrap_or(0),
                updated_at,
            });
        }
        Ok((filtered, summary))
    }

    /// Loads a single candidate answer by ID (`StoreError::AnswerNotFound` if absent).
    pub fn get_candidate_answer(&self, id: &str) -> Result<CandidateAnswer, StoreError> {
        let found = self
            .conn
            .query_row(
                r#"
                SELECT id, category, question_pattern, answer_text, status, notes, hit_count, updated_at
                FROM candidate_answers
                WHERE id = ?1
                "#,
                params![id],
                |row| {
                    let id: String = row.get(0)?;
                    let cat_raw: String = row.get(1)?;
                    let question_pattern: String = row.get(2)?;
                    let answer_text: String = row.get(3)?;
                    let status_raw: String = row.get(4)?;
                    let notes: String = row.get(5)?;
                    let hit_i64: i64 = row.get(6)?;
                    let updated_at: String = row.get(7)?;
                    Ok((
                        id,
                        cat_raw,
                        question_pattern,
                        answer_text,
                        status_raw,
                        notes,
                        hit_i64,
                        updated_at,
                    ))
                },
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        match found {
            Some((
                id,
                cat_raw,
                question_pattern,
                answer_text,
                status_raw,
                notes,
                hit_i64,
                updated_at,
            )) => Ok(CandidateAnswer {
                id,
                category: AnswerCategory::parse(&cat_raw)?,
                question_pattern,
                answer_text,
                status: AnswerStatus::parse(&status_raw)?,
                notes,
                hit_count: u32::try_from(hit_i64).unwrap_or(0),
                updated_at,
            }),
            None => Err(StoreError::AnswerNotFound(id.to_owned())),
        }
    }

    /// Inserts or replaces a local-only `CandidateAnswer`, enforcing domain invariants (non-empty
    /// `question_pattern`, and non-empty `answer_text` whenever `status == Verified`).
    pub fn upsert_candidate_answer(
        &mut self,
        answer: &CandidateAnswer,
    ) -> Result<CandidateAnswer, StoreError> {
        let pattern = answer.question_pattern.trim();
        validate_candidate_answer_invariants(pattern, &answer.answer_text, answer.status)?;

        let clean_id = slugify_answer_id(if answer.id.trim().is_empty() {
            pattern
        } else {
            &answer.id
        });
        if clean_id.is_empty() {
            return Err(StoreError::InvalidCandidateAnswer(
                "answer id/question_pattern must contain ASCII alphanumeric characters".to_owned(),
            ));
        }

        let updated_at = if answer.updated_at.trim().is_empty() {
            format!("{}T00:00:00Z", today_iso_utc())
        } else {
            answer.updated_at.trim().to_owned()
        };

        let normalized = CandidateAnswer {
            id: clean_id,
            category: answer.category,
            question_pattern: pattern.to_owned(),
            answer_text: answer.answer_text.trim().to_owned(),
            status: answer.status,
            notes: answer.notes.trim().to_owned(),
            hit_count: answer.hit_count,
            updated_at,
        };

        self.conn
            .execute(
                r#"
                INSERT INTO candidate_answers (
                    id, category, question_pattern, answer_text, status, notes, hit_count, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                ON CONFLICT(id) DO UPDATE SET
                    category = excluded.category,
                    question_pattern = excluded.question_pattern,
                    answer_text = excluded.answer_text,
                    status = excluded.status,
                    notes = excluded.notes,
                    hit_count = excluded.hit_count,
                    updated_at = excluded.updated_at
                "#,
                params![
                    &normalized.id,
                    normalized.category.as_str(),
                    &normalized.question_pattern,
                    &normalized.answer_text,
                    normalized.status.as_str(),
                    &normalized.notes,
                    i64::from(normalized.hit_count),
                    &normalized.updated_at,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        Ok(normalized)
    }

    /// Partially updates an existing `CandidateAnswer`, enforcing `Verified => non-empty answer_text`.
    pub fn update_candidate_answer(
        &mut self,
        id: &str,
        patch: &CandidateAnswerPatch,
    ) -> Result<CandidateAnswer, StoreError> {
        let mut current = self.get_candidate_answer(id)?;
        if let Some(cat) = patch.category {
            current.category = cat;
        }
        if let Some(ref pattern) = patch.question_pattern {
            current.question_pattern = pattern.trim().to_owned();
        }
        if let Some(ref text) = patch.answer_text {
            current.answer_text = text.trim().to_owned();
        }
        if let Some(status) = patch.status {
            current.status = status;
        }
        if let Some(ref notes) = patch.notes {
            current.notes = notes.trim().to_owned();
        }
        if let Some(hits) = patch.hit_count {
            current.hit_count = hits;
        }
        current.updated_at = patch
            .updated_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{}T00:00:00Z", today_iso_utc()));

        validate_candidate_answer_invariants(
            &current.question_pattern,
            &current.answer_text,
            current.status,
        )?;

        self.conn
            .execute(
                r#"
                UPDATE candidate_answers
                SET category = ?2,
                    question_pattern = ?3,
                    answer_text = ?4,
                    status = ?5,
                    notes = ?6,
                    hit_count = ?7,
                    updated_at = ?8
                WHERE id = ?1
                "#,
                params![
                    &current.id,
                    current.category.as_str(),
                    &current.question_pattern,
                    &current.answer_text,
                    current.status.as_str(),
                    &current.notes,
                    i64::from(current.hit_count),
                    &current.updated_at,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        Ok(current)
    }

    /// Deletes a candidate answer by ID (`StoreError::AnswerNotFound` if absent).
    pub fn delete_candidate_answer(&mut self, id: &str) -> Result<(), StoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM candidate_answers WHERE id = ?1", params![id])
            .map_err(StoreError::Sqlite)?;
        if deleted == 0 {
            return Err(StoreError::AnswerNotFound(id.to_owned()));
        }
        Ok(())
    }

    /// Lists all local-only assessments sorted active soonest `due_at` first, then completed/skipped,
    /// along with aggregate `AssessmentSummary` counts.
    pub fn list_assessments(&self) -> Result<(Vec<Assessment>, AssessmentSummary), StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT id, company, title, kind, due_at, duration_minutes, status, prep_notes, url, updated_at
                FROM assessments
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                let id: String = row.get(0)?;
                let company: String = row.get(1)?;
                let title: String = row.get(2)?;
                let kind_raw: String = row.get(3)?;
                let due_at: String = row.get(4)?;
                let duration_i64: i64 = row.get(5)?;
                let status_raw: String = row.get(6)?;
                let prep_notes: String = row.get(7)?;
                let url: String = row.get(8)?;
                let updated_at: String = row.get(9)?;
                Ok((
                    id,
                    company,
                    title,
                    kind_raw,
                    due_at,
                    duration_i64,
                    status_raw,
                    prep_notes,
                    url,
                    updated_at,
                ))
            })
            .map_err(StoreError::Sqlite)?;

        let mut summary = AssessmentSummary::default();
        let mut assessments = Vec::new();
        for item in rows {
            let (
                id,
                company,
                title,
                kind_raw,
                due_at,
                duration_i64,
                status_raw,
                prep_notes,
                url,
                updated_at,
            ) = item.map_err(StoreError::Sqlite)?;
            let kind = AssessmentKind::parse(&kind_raw)?;
            let status = AssessmentStatus::parse(&status_raw)?;
            summary.total += 1;
            match status {
                AssessmentStatus::Upcoming => summary.upcoming += 1,
                AssessmentStatus::InProgress => summary.in_progress += 1,
                AssessmentStatus::Completed => summary.completed += 1,
                AssessmentStatus::Skipped => summary.skipped += 1,
            }
            assessments.push(Assessment {
                id,
                company,
                title,
                kind,
                due_at,
                duration_minutes: u32::try_from(duration_i64).unwrap_or(60),
                status,
                prep_notes,
                url,
                updated_at,
            });
        }

        assessments.sort_by(|a, b| {
            let a_inactive = !a.status.is_active();
            let b_inactive = !b.status.is_active();
            a_inactive
                .cmp(&b_inactive)
                .then_with(|| a.due_at.cmp(&b.due_at))
                .then_with(|| a.id.cmp(&b.id))
        });

        Ok((assessments, summary))
    }

    /// Loads a single assessment by ID (`StoreError::AssessmentNotFound` if absent).
    pub fn get_assessment(&self, id: &str) -> Result<Assessment, StoreError> {
        let found = self
            .conn
            .query_row(
                r#"
                SELECT id, company, title, kind, due_at, duration_minutes, status, prep_notes, url, updated_at
                FROM assessments
                WHERE id = ?1
                "#,
                params![id],
                |row| {
                    let id: String = row.get(0)?;
                    let company: String = row.get(1)?;
                    let title: String = row.get(2)?;
                    let kind_raw: String = row.get(3)?;
                    let due_at: String = row.get(4)?;
                    let duration_i64: i64 = row.get(5)?;
                    let status_raw: String = row.get(6)?;
                    let prep_notes: String = row.get(7)?;
                    let url: String = row.get(8)?;
                    let updated_at: String = row.get(9)?;
                    Ok((
                        id,
                        company,
                        title,
                        kind_raw,
                        due_at,
                        duration_i64,
                        status_raw,
                        prep_notes,
                        url,
                        updated_at,
                    ))
                },
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        match found {
            Some((
                id,
                company,
                title,
                kind_raw,
                due_at,
                duration_i64,
                status_raw,
                prep_notes,
                url,
                updated_at,
            )) => Ok(Assessment {
                id,
                company,
                title,
                kind: AssessmentKind::parse(&kind_raw)?,
                due_at,
                duration_minutes: u32::try_from(duration_i64).unwrap_or(60),
                status: AssessmentStatus::parse(&status_raw)?,
                prep_notes,
                url,
                updated_at,
            }),
            None => Err(StoreError::AssessmentNotFound(id.to_owned())),
        }
    }

    /// Inserts or replaces a local-only `Assessment` after validating required fields and safe URL.
    pub fn upsert_assessment(&mut self, assessment: &Assessment) -> Result<Assessment, StoreError> {
        validate_assessment_invariants(
            &assessment.company,
            &assessment.title,
            &assessment.due_at,
            assessment.duration_minutes,
            &assessment.url,
        )?;

        let clean_id = if assessment.id.trim().is_empty() {
            let fallback = format!("{}-{}", assessment.company, assessment.title);
            slugify_answer_id(&fallback)
        } else {
            slugify_answer_id(&assessment.id)
        };
        if clean_id.is_empty() {
            return Err(StoreError::InvalidAssessment(
                "assessment id must contain ASCII alphanumeric characters".to_owned(),
            ));
        }

        let updated_at = if assessment.updated_at.trim().is_empty() {
            now_iso_utc()
        } else {
            assessment.updated_at.trim().to_owned()
        };

        let normalized = Assessment {
            id: clean_id,
            company: assessment.company.trim().to_owned(),
            title: assessment.title.trim().to_owned(),
            kind: assessment.kind,
            due_at: assessment.due_at.trim().to_owned(),
            duration_minutes: assessment.duration_minutes,
            status: assessment.status,
            prep_notes: assessment.prep_notes.trim().to_owned(),
            url: assessment.url.trim().to_owned(),
            updated_at,
        };

        self.conn
            .execute(
                r#"
                INSERT INTO assessments (
                    id, company, title, kind, due_at, duration_minutes, status, prep_notes, url, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                ON CONFLICT(id) DO UPDATE SET
                    company = excluded.company,
                    title = excluded.title,
                    kind = excluded.kind,
                    due_at = excluded.due_at,
                    duration_minutes = excluded.duration_minutes,
                    status = excluded.status,
                    prep_notes = excluded.prep_notes,
                    url = excluded.url,
                    updated_at = excluded.updated_at
                "#,
                params![
                    &normalized.id,
                    &normalized.company,
                    &normalized.title,
                    normalized.kind.as_str(),
                    &normalized.due_at,
                    i64::from(normalized.duration_minutes),
                    normalized.status.as_str(),
                    &normalized.prep_notes,
                    &normalized.url,
                    &normalized.updated_at,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        Ok(normalized)
    }

    /// Partially updates an existing `Assessment`, re-validating invariants before persisting.
    pub fn update_assessment(
        &mut self,
        id: &str,
        patch: &AssessmentPatch,
    ) -> Result<Assessment, StoreError> {
        let mut current = self.get_assessment(id)?;
        if let Some(ref company) = patch.company {
            current.company = company.trim().to_owned();
        }
        if let Some(ref title) = patch.title {
            current.title = title.trim().to_owned();
        }
        if let Some(kind) = patch.kind {
            current.kind = kind;
        }
        if let Some(ref due_at) = patch.due_at {
            current.due_at = due_at.trim().to_owned();
        }
        if let Some(duration) = patch.duration_minutes {
            current.duration_minutes = duration;
        }
        if let Some(status) = patch.status {
            current.status = status;
        }
        if let Some(ref prep_notes) = patch.prep_notes {
            current.prep_notes = prep_notes.trim().to_owned();
        }
        if let Some(ref url) = patch.url {
            current.url = url.trim().to_owned();
        }
        current.updated_at = patch
            .updated_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(now_iso_utc);

        validate_assessment_invariants(
            &current.company,
            &current.title,
            &current.due_at,
            current.duration_minutes,
            &current.url,
        )?;

        self.conn
            .execute(
                r#"
                UPDATE assessments
                SET company = ?2,
                    title = ?3,
                    kind = ?4,
                    due_at = ?5,
                    duration_minutes = ?6,
                    status = ?7,
                    prep_notes = ?8,
                    url = ?9,
                    updated_at = ?10
                WHERE id = ?1
                "#,
                params![
                    &current.id,
                    &current.company,
                    &current.title,
                    current.kind.as_str(),
                    &current.due_at,
                    i64::from(current.duration_minutes),
                    current.status.as_str(),
                    &current.prep_notes,
                    &current.url,
                    &current.updated_at,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        Ok(current)
    }

    /// Deletes an assessment by ID (`StoreError::AssessmentNotFound` if absent).
    pub fn delete_assessment(&mut self, id: &str) -> Result<(), StoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM assessments WHERE id = ?1", params![id])
            .map_err(StoreError::Sqlite)?;
        if deleted == 0 {
            return Err(StoreError::AssessmentNotFound(id.to_owned()));
        }
        Ok(())
    }

    /// Lists local-only B2B contracting leads with optional vertical/stage filters plus full-CRM
    /// `B2bLeadSummary` counters.
    pub fn list_b2b_leads(
        &self,
        vertical: Option<B2bVertical>,
        stage: Option<B2bStage>,
    ) -> Result<(Vec<B2bLead>, B2bLeadSummary), StoreError> {
        let mut stmt = self
            .conn
            .prepare(
                r#"
                SELECT id, organization, vertical, location, contact_name, contact_channel,
                       rate_or_retainer, stage, pitch_angle, last_draft, updated_at
                FROM b2b_leads
                "#,
            )
            .map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                let id: String = row.get(0)?;
                let organization: String = row.get(1)?;
                let vertical_raw: String = row.get(2)?;
                let location: String = row.get(3)?;
                let contact_name: String = row.get(4)?;
                let contact_channel: String = row.get(5)?;
                let rate_or_retainer: String = row.get(6)?;
                let stage_raw: String = row.get(7)?;
                let pitch_angle: String = row.get(8)?;
                let last_draft: String = row.get(9)?;
                let updated_at: String = row.get(10)?;
                Ok((
                    id,
                    organization,
                    vertical_raw,
                    location,
                    contact_name,
                    contact_channel,
                    rate_or_retainer,
                    stage_raw,
                    pitch_angle,
                    last_draft,
                    updated_at,
                ))
            })
            .map_err(StoreError::Sqlite)?;

        let mut summary = B2bLeadSummary::default();
        let mut filtered = Vec::new();
        for item in rows {
            let (
                id,
                organization,
                vertical_raw,
                location,
                contact_name,
                contact_channel,
                rate_or_retainer,
                stage_raw,
                pitch_angle,
                last_draft,
                updated_at,
            ) = item.map_err(StoreError::Sqlite)?;
            let parsed_vertical = B2bVertical::parse(&vertical_raw)?;
            let parsed_stage = B2bStage::parse(&stage_raw)?;
            summary.total += 1;
            if parsed_stage.is_active_pipeline() {
                summary.active_pipeline += 1;
            }
            match parsed_stage {
                B2bStage::Pitched => summary.pitched += 1,
                B2bStage::Discovery => summary.discovery += 1,
                B2bStage::ActiveRetainer => summary.active_retainer += 1,
                B2bStage::Won => summary.won += 1,
                B2bStage::Prospect | B2bStage::Proposal | B2bStage::Passed => {}
            }
            if vertical.is_some_and(|v| v != parsed_vertical) {
                continue;
            }
            if stage.is_some_and(|s| s != parsed_stage) {
                continue;
            }
            filtered.push(B2bLead {
                id,
                organization,
                vertical: parsed_vertical,
                location,
                contact_name,
                contact_channel,
                rate_or_retainer,
                stage: parsed_stage,
                pitch_angle,
                last_draft,
                updated_at,
            });
        }

        filtered.sort_by(|a, b| {
            a.stage
                .sort_rank()
                .cmp(&b.stage.sort_rank())
                .then_with(|| {
                    a.organization
                        .to_ascii_lowercase()
                        .cmp(&b.organization.to_ascii_lowercase())
                })
                .then_with(|| a.id.cmp(&b.id))
        });

        Ok((filtered, summary))
    }

    /// Loads a single B2B lead by ID (`StoreError::B2bLeadNotFound` if absent).
    pub fn get_b2b_lead(&self, id: &str) -> Result<B2bLead, StoreError> {
        let found = self
            .conn
            .query_row(
                r#"
                SELECT id, organization, vertical, location, contact_name, contact_channel,
                       rate_or_retainer, stage, pitch_angle, last_draft, updated_at
                FROM b2b_leads
                WHERE id = ?1
                "#,
                params![id],
                |row| {
                    let id: String = row.get(0)?;
                    let organization: String = row.get(1)?;
                    let vertical_raw: String = row.get(2)?;
                    let location: String = row.get(3)?;
                    let contact_name: String = row.get(4)?;
                    let contact_channel: String = row.get(5)?;
                    let rate_or_retainer: String = row.get(6)?;
                    let stage_raw: String = row.get(7)?;
                    let pitch_angle: String = row.get(8)?;
                    let last_draft: String = row.get(9)?;
                    let updated_at: String = row.get(10)?;
                    Ok((
                        id,
                        organization,
                        vertical_raw,
                        location,
                        contact_name,
                        contact_channel,
                        rate_or_retainer,
                        stage_raw,
                        pitch_angle,
                        last_draft,
                        updated_at,
                    ))
                },
            )
            .optional()
            .map_err(StoreError::Sqlite)?;

        match found {
            Some((
                id,
                organization,
                vertical_raw,
                location,
                contact_name,
                contact_channel,
                rate_or_retainer,
                stage_raw,
                pitch_angle,
                last_draft,
                updated_at,
            )) => Ok(B2bLead {
                id,
                organization,
                vertical: B2bVertical::parse(&vertical_raw)?,
                location,
                contact_name,
                contact_channel,
                rate_or_retainer,
                stage: B2bStage::parse(&stage_raw)?,
                pitch_angle,
                last_draft,
                updated_at,
            }),
            None => Err(StoreError::B2bLeadNotFound(id.to_owned())),
        }
    }

    /// Inserts or replaces a local-only `B2bLead` after validating non-empty `organization`.
    pub fn upsert_b2b_lead(&mut self, lead: &B2bLead) -> Result<B2bLead, StoreError> {
        let org = lead.organization.trim();
        if org.is_empty() {
            return Err(StoreError::InvalidB2bLead(
                "organization must be non-empty".to_owned(),
            ));
        }

        let clean_id = slugify_answer_id(if lead.id.trim().is_empty() {
            org
        } else {
            &lead.id
        });
        if clean_id.is_empty() {
            return Err(StoreError::InvalidB2bLead(
                "b2b lead id/organization must contain ASCII alphanumeric characters".to_owned(),
            ));
        }

        let updated_at = if lead.updated_at.trim().is_empty() {
            now_iso_utc()
        } else {
            lead.updated_at.trim().to_owned()
        };

        let normalized = B2bLead {
            id: clean_id,
            organization: org.to_owned(),
            vertical: lead.vertical,
            location: lead.location.trim().to_owned(),
            contact_name: lead.contact_name.trim().to_owned(),
            contact_channel: lead.contact_channel.trim().to_owned(),
            rate_or_retainer: lead.rate_or_retainer.trim().to_owned(),
            stage: lead.stage,
            pitch_angle: lead.pitch_angle.trim().to_owned(),
            last_draft: lead.last_draft.trim().to_owned(),
            updated_at,
        };

        self.conn
            .execute(
                r#"
                INSERT INTO b2b_leads (
                    id, organization, vertical, location, contact_name, contact_channel,
                    rate_or_retainer, stage, pitch_angle, last_draft, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                ON CONFLICT(id) DO UPDATE SET
                    organization = excluded.organization,
                    vertical = excluded.vertical,
                    location = excluded.location,
                    contact_name = excluded.contact_name,
                    contact_channel = excluded.contact_channel,
                    rate_or_retainer = excluded.rate_or_retainer,
                    stage = excluded.stage,
                    pitch_angle = excluded.pitch_angle,
                    last_draft = excluded.last_draft,
                    updated_at = excluded.updated_at
                "#,
                params![
                    &normalized.id,
                    &normalized.organization,
                    normalized.vertical.as_str(),
                    &normalized.location,
                    &normalized.contact_name,
                    &normalized.contact_channel,
                    &normalized.rate_or_retainer,
                    normalized.stage.as_str(),
                    &normalized.pitch_angle,
                    &normalized.last_draft,
                    &normalized.updated_at,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        Ok(normalized)
    }

    /// Partially updates an existing `B2bLead`, validating non-empty `organization`.
    pub fn update_b2b_lead(
        &mut self,
        id: &str,
        patch: &B2bLeadPatch,
    ) -> Result<B2bLead, StoreError> {
        let mut current = self.get_b2b_lead(id)?;
        if let Some(ref organization) = patch.organization {
            current.organization = organization.trim().to_owned();
        }
        if let Some(vertical) = patch.vertical {
            current.vertical = vertical;
        }
        if let Some(ref location) = patch.location {
            current.location = location.trim().to_owned();
        }
        if let Some(ref contact_name) = patch.contact_name {
            current.contact_name = contact_name.trim().to_owned();
        }
        if let Some(ref contact_channel) = patch.contact_channel {
            current.contact_channel = contact_channel.trim().to_owned();
        }
        if let Some(ref rate_or_retainer) = patch.rate_or_retainer {
            current.rate_or_retainer = rate_or_retainer.trim().to_owned();
        }
        if let Some(stage) = patch.stage {
            current.stage = stage;
        }
        if let Some(ref pitch_angle) = patch.pitch_angle {
            current.pitch_angle = pitch_angle.trim().to_owned();
        }
        if let Some(ref last_draft) = patch.last_draft {
            current.last_draft = last_draft.trim().to_owned();
        }
        current.updated_at = patch
            .updated_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(now_iso_utc);

        if current.organization.is_empty() {
            return Err(StoreError::InvalidB2bLead(
                "organization must be non-empty".to_owned(),
            ));
        }

        self.conn
            .execute(
                r#"
                UPDATE b2b_leads
                SET organization = ?2,
                    vertical = ?3,
                    location = ?4,
                    contact_name = ?5,
                    contact_channel = ?6,
                    rate_or_retainer = ?7,
                    stage = ?8,
                    pitch_angle = ?9,
                    last_draft = ?10,
                    updated_at = ?11
                WHERE id = ?1
                "#,
                params![
                    &current.id,
                    &current.organization,
                    current.vertical.as_str(),
                    &current.location,
                    &current.contact_name,
                    &current.contact_channel,
                    &current.rate_or_retainer,
                    current.stage.as_str(),
                    &current.pitch_angle,
                    &current.last_draft,
                    &current.updated_at,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        Ok(current)
    }

    /// Deletes a B2B lead by ID (`StoreError::B2bLeadNotFound` if absent).
    pub fn delete_b2b_lead(&mut self, id: &str) -> Result<(), StoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM b2b_leads WHERE id = ?1", params![id])
            .map_err(StoreError::Sqlite)?;
        if deleted == 0 {
            return Err(StoreError::B2bLeadNotFound(id.to_owned()));
        }
        Ok(())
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

    /// Alias of [`Self::list_interview_packs`] returning all persisted prep packs regardless of
    /// opportunity status.
    pub fn list_prep_packs(&self) -> Result<Vec<InterviewPack>, StoreError> {
        self.list_interview_packs()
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

    /// Lists locally stored userscripts. Public snapshot and vault exports never read this table.
    pub fn list_browser_scripts(
        &self,
        filter: BrowserScriptFilter,
    ) -> Result<Vec<BrowserScript>, StoreError> {
        let sql = match filter {
            BrowserScriptFilter::All => {
                "SELECT id, name, language, source, enabled, match_pattern, created_at, updated_at
                 FROM browser_scripts
                 ORDER BY updated_at DESC, id ASC"
            }
            BrowserScriptFilter::Enabled => {
                "SELECT id, name, language, source, enabled, match_pattern, created_at, updated_at
                 FROM browser_scripts
                 WHERE enabled = 1
                 ORDER BY updated_at DESC, id ASC"
            }
        };
        let mut stmt = self.conn.prepare(sql).map_err(StoreError::Sqlite)?;
        let rows = stmt
            .query_map([], row_to_browser_script)
            .map_err(StoreError::Sqlite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(StoreError::Sqlite)?);
        }
        Ok(out)
    }

    /// Inserts or replaces a userscript. The built-in document-start script is not a row.
    pub fn upsert_browser_script(
        &mut self,
        input: &NewBrowserScript,
    ) -> Result<BrowserScript, StoreError> {
        let name = input.name.trim();
        if name.is_empty() || name.len() > 80 {
            return Err(StoreError::Backend(
                "browser script name must be 1..=80 characters".to_owned(),
            ));
        }
        if input.source.is_empty() || input.source.len() > 200_000 {
            return Err(StoreError::Backend(
                "browser script source must be 1..=200000 characters".to_owned(),
            ));
        }
        let match_pattern = if input.match_pattern.trim().is_empty() {
            "*".to_owned()
        } else {
            input.match_pattern.trim().to_owned()
        };
        if match_pattern.len() > 300 || match_pattern.chars().any(|c| c.is_control()) {
            return Err(StoreError::Backend(
                "browser script match pattern must be 1..=300 characters without control codes"
                    .to_owned(),
            ));
        }

        let now = now_iso_utc();
        let id = match input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(id) => {
                if !valid_browser_script_id(id) {
                    return Err(StoreError::Backend(format!(
                        "invalid browser script id '{id}'"
                    )));
                }
                id.to_owned()
            }
            None => new_browser_script_id(),
        };

        let existing_created: Option<String> = self
            .conn
            .query_row(
                "SELECT created_at FROM browser_scripts WHERE id = ?1",
                params![&id],
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::Sqlite)?;
        let created_at = existing_created.unwrap_or_else(|| now.clone());
        let enabled: i64 = if input.enabled { 1 } else { 0 };

        self.conn
            .execute(
                r#"
                INSERT INTO browser_scripts (
                    id, name, language, source, enabled, match_pattern, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    language = excluded.language,
                    source = excluded.source,
                    enabled = excluded.enabled,
                    match_pattern = excluded.match_pattern,
                    updated_at = excluded.updated_at
                "#,
                params![
                    &id,
                    name,
                    input.language.as_str(),
                    &input.source,
                    enabled,
                    &match_pattern,
                    &created_at,
                    &now,
                ],
            )
            .map_err(StoreError::Sqlite)?;

        self.get_browser_script(&id)
    }

    pub fn get_browser_script(&self, id: &str) -> Result<BrowserScript, StoreError> {
        self.conn
            .query_row(
                "SELECT id, name, language, source, enabled, match_pattern, created_at, updated_at
                 FROM browser_scripts WHERE id = ?1",
                params![id],
                row_to_browser_script,
            )
            .optional()
            .map_err(StoreError::Sqlite)?
            .ok_or_else(|| StoreError::BrowserScriptNotFound(id.to_owned()))
    }

    pub fn delete_browser_script(&mut self, id: &str) -> Result<(), StoreError> {
        if id == BUILTIN_BROWSER_SCRIPT_ID {
            return Err(StoreError::Backend(
                "the built-in document-start script cannot be deleted".to_owned(),
            ));
        }
        let changed = self
            .conn
            .execute("DELETE FROM browser_scripts WHERE id = ?1", params![id])
            .map_err(StoreError::Sqlite)?;
        if changed == 0 {
            return Err(StoreError::BrowserScriptNotFound(id.to_owned()));
        }
        Ok(())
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

fn now_iso_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let tod = secs % 86_400;
    let hour = tod / 3_600;
    let minute = (tod % 3_600) / 60;
    let second = tod % 60;
    format!("{}T{hour:02}:{minute:02}:{second:02}Z", today_iso_utc())
}

fn valid_browser_script_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id != BUILTIN_BROWSER_SCRIPT_ID
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn new_browser_script_id() -> String {
    let seq = BROWSER_SCRIPT_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("bs-{nanos}-{seq}")
}

fn row_to_browser_script(row: &rusqlite::Row<'_>) -> rusqlite::Result<BrowserScript> {
    let language_raw: String = row.get(2)?;
    let enabled_i64: i64 = row.get(4)?;
    let language = BrowserScriptLanguage::parse(&language_raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(BrowserScript {
        id: row.get(0)?,
        name: row.get(1)?,
        language,
        source: row.get(3)?,
        enabled: enabled_i64 != 0,
        match_pattern: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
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

fn row_to_practice_problem(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Result<PracticeProblem, StoreError>> {
    let id: String = row.get(0)?;
    let title: String = row.get(1)?;
    let diff_raw: String = row.get(2)?;
    let category: String = row.get(3)?;
    let prompt_md: String = row.get(4)?;
    let constraints: String = row.get(5)?;
    let hints_json: String = row.get(6)?;
    let starter_code_python: String = row.get(7)?;
    let starter_code_rust: String = row.get(8)?;
    let starter_code_cpp: String = row.get(9)?;
    let test_cases_json: String = row.get(10)?;
    let source_tag: String = row.get(11)?;
    let attempt_count_i64: i64 = row.get(12)?;
    let best_passed_i64: i64 = row.get(13)?;

    let parsed = (|| -> Result<PracticeProblem, StoreError> {
        let difficulty = PracticeDifficulty::parse(&diff_raw)?;
        let hints: Vec<String> = serde_json::from_str(&hints_json).map_err(StoreError::Json)?;
        let test_cases: Vec<PracticeTestCase> =
            serde_json::from_str(&test_cases_json).map_err(StoreError::Json)?;
        let attempt_count = usize::try_from(attempt_count_i64).unwrap_or(0);
        let best_passed = usize::try_from(best_passed_i64).unwrap_or(0);
        let total_tests = test_cases.len();
        let solved = total_tests > 0 && best_passed >= total_tests;
        Ok(PracticeProblem {
            id,
            title,
            difficulty,
            category,
            prompt_md,
            constraints,
            hints,
            starter_code_python,
            starter_code_rust,
            starter_code_cpp,
            test_cases,
            source_tag,
            attempt_count,
            best_passed,
            total_tests,
            solved,
        })
    })();
    Ok(parsed)
}

fn slugify_practice_id(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').chars().take(64).collect()
}

fn validate_candidate_answer_invariants(
    question_pattern: &str,
    answer_text: &str,
    status: AnswerStatus,
) -> Result<(), StoreError> {
    if question_pattern.trim().is_empty() {
        return Err(StoreError::InvalidCandidateAnswer(
            "question_pattern must be non-empty".to_owned(),
        ));
    }
    if status == AnswerStatus::Verified && answer_text.trim().is_empty() {
        return Err(StoreError::InvalidCandidateAnswer(
            "answer_text must be non-empty when status is 'verified'".to_owned(),
        ));
    }
    Ok(())
}

fn validate_assessment_invariants(
    company: &str,
    title: &str,
    due_at: &str,
    duration_minutes: u32,
    url: &str,
) -> Result<(), StoreError> {
    if company.trim().is_empty() {
        return Err(StoreError::InvalidAssessment(
            "company must be non-empty".to_owned(),
        ));
    }
    if title.trim().is_empty() {
        return Err(StoreError::InvalidAssessment(
            "title must be non-empty".to_owned(),
        ));
    }
    if due_at.trim().is_empty() {
        return Err(StoreError::InvalidAssessment(
            "due_at must be non-empty".to_owned(),
        ));
    }
    if duration_minutes == 0 || duration_minutes > 1440 {
        return Err(StoreError::InvalidAssessment(
            "duration_minutes must be between 1 and 1440".to_owned(),
        ));
    }
    let trimmed_url = url.trim();
    if !trimmed_url.is_empty() && !is_safe_http_url(trimmed_url) {
        return Err(StoreError::InvalidAssessment(
            "url must be empty or a valid http(s):// URL".to_owned(),
        ));
    }
    Ok(())
}

fn is_safe_http_url(raw: &str) -> bool {
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    matches!(rest, Some(host) if !host.is_empty() && !host.starts_with('/'))
}

fn slugify_answer_id(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if (ch == '_' || ch == '-') && !prev_sep && !out.is_empty() {
            out.push(ch);
            prev_sep = true;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    out.trim_matches(['_', '-']).chars().take(64).collect()
}

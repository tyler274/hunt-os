#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::crypto::encrypt_vault_json;
use crate::entities::{
    apply_run, apply_run_item, assessment, b2b_lead, browser_script, candidate_answer,
    company_policy, email_event, interview_pack, opportunity, practice_attempt, practice_problem,
    recruiter_lock, recruiter_message, recruiter_thread, schema_migration,
    self_improvement_proposal, swarm_message,
};
use crate::migration::{Migrator, MigratorTrait, SchemaManager};
use crate::pii::{validate_public_opportunity, validate_public_text};
use crate::reports::{ExportReport, ImportReport, UpsertOutcome};
use crate::schema::{check_schema_compatibility, SchemaReport};
use crate::StoreError;
use hunt_domain::{
    ApplicationStatus, AtsPlatform, CommunicationChannel, CompanyPolicy, CompanySlug, EmailEvent,
    EmailEventRecord, InterviewPack, MessageDirection, Opportunity, OpportunityId, OpportunityKind,
    RecruiterChannel, RecruiterLock, RecruiterMessage, RecruiterThread, ReplyApprovalState,
    RoleTrack, RollingCap, SubmittedVia,
};
use hunt_domain::{CalendarDate, CampaignTimeZone};
use hunt_ledger::{
    compute_pipeline_stats, PipelineStats, TrackerApplicationRow, TrackerLedgerFile,
};
use local_sqlite::{file_options, immediate, StoreRuntime};
use sea_orm::sea_query::{Expr, ExprTrait, Func, OnConflict};
use sea_orm::EntityName;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectOptions, Database, DatabaseConnection, EntityTrait,
    NotSet, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set,
};
use sea_orm_migration::seaql_migrations;
use serde::{Deserialize, Serialize};

pub const BUILTIN_BROWSER_SCRIPT_ID: &str = "builtin-keep-visible";
pub const BUILTIN_BROWSER_SCRIPT_NAME: &str = "Keep page visible";

/// Document-start attention mask. Injection uses this text; a stored row with
/// the reserved id only records whether the user left the mask on.
pub const BUILTIN_DOCUMENT_SCRIPT: &str = "\
Object.defineProperty(document, 'visibilityState', {value: 'visible', writable: false});\n\
Object.defineProperty(document, 'hidden', {value: false, writable: false});\n\
Object.defineProperty(document, 'hasFocus', {value: function () { return true; }, writable: false});\n\
window.addEventListener('visibilitychange', (e) => e.stopImmediatePropagation(), true);\n\
window.addEventListener('webkitvisibilitychange', (e) => e.stopImmediatePropagation(), true);\n\
window.addEventListener('blur', (e) => e.stopImmediatePropagation(), true);\n\
window.addEventListener('focus', (e) => e.stopImmediatePropagation(), true);\n\
window.addEventListener('mouseleave', (e) => e.stopImmediatePropagation(), true);\n\
window.addEventListener('mouseout', (e) => e.stopImmediatePropagation(), true);\n\
window.addEventListener('pointerleave', (e) => e.stopImmediatePropagation(), true);\n\
window.addEventListener('pointerout', (e) => e.stopImmediatePropagation(), true);\n\
window.addEventListener('pagehide', (e) => e.stopImmediatePropagation(), true);";
static BROWSER_SCRIPT_SEQ: AtomicU64 = AtomicU64::new(1);

/// Execution mode for a native HuntOS browser apply orchestration run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyMode {
    DryRun,
    DraftOnly,
    SubmitVerified,
}

impl ApplyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DryRun => "dry_run",
            Self::DraftOnly => "draft_only",
            Self::SubmitVerified => "submit_verified",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dry_run" => Ok(Self::DryRun),
            "draft_only" => Ok(Self::DraftOnly),
            "submit_verified" => Ok(Self::SubmitVerified),
            other => Err(StoreError::InvalidApplyRun(format!(
                "invalid apply mode '{other}'; expected dry_run, draft_only, or submit_verified"
            ))),
        }
    }
}

/// Overall lifecycle state of a browser apply batch run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyRunStatus {
    Queued,
    Running,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

impl ApplyRunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "paused" => Ok(Self::Paused),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            other => Err(StoreError::InvalidApplyRun(format!(
                "invalid apply run status '{other}'; expected queued, running, paused, completed, cancelled, or failed"
            ))),
        }
    }
}

/// Per-opportunity execution state inside a browser apply batch run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyItemStatus {
    Pending,
    PreflightBlocked,
    Running,
    DryRunReady,
    CodeRequired,
    NeedsInput,
    BotCheck,
    Drafted,
    Confirmed,
    Failed,
    Cancelled,
}

impl ApplyItemStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::PreflightBlocked => "preflight_blocked",
            Self::Running => "running",
            Self::DryRunReady => "dry_run_ready",
            Self::CodeRequired => "code_required",
            Self::NeedsInput => "needs_input",
            Self::BotCheck => "bot_check",
            Self::Drafted => "drafted",
            Self::Confirmed => "confirmed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pending" | "queued" => Ok(Self::Pending),
            "preflight_blocked" => Ok(Self::PreflightBlocked),
            "running" | "in_progress" => Ok(Self::Running),
            "dry_run_ready" => Ok(Self::DryRunReady),
            "code_required" => Ok(Self::CodeRequired),
            "needs_input" => Ok(Self::NeedsInput),
            "bot_check" => Ok(Self::BotCheck),
            "drafted" | "draft_ready" => Ok(Self::Drafted),
            "confirmed" => Ok(Self::Confirmed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(StoreError::InvalidApplyRun(format!(
                "invalid apply item status '{other}'"
            ))),
        }
    }

    pub fn is_paused(self) -> bool {
        matches!(self, Self::CodeRequired | Self::NeedsInput | Self::BotCheck)
    }

    pub fn is_failed(self) -> bool {
        matches!(self, Self::Failed | Self::PreflightBlocked)
    }

    /// Returns `true` when starting the run would hand this item to the browser runner.
    pub fn is_dispatchable(self) -> bool {
        !matches!(
            self,
            Self::Confirmed | Self::PreflightBlocked | Self::Cancelled
        )
    }

    /// Returns `true` while the item still owns its opportunity: queued, in flight or paused for a human.
    pub fn holds_opportunity(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::Running | Self::CodeRequired | Self::NeedsInput | Self::BotCheck
        )
    }
}

/// Local-only browser apply orchestration batch header stored strictly in SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyRun {
    pub id: String,
    pub mode: ApplyMode,
    pub status: ApplyRunStatus,
    pub total_items: usize,
    pub confirmed_count: usize,
    pub paused_count: usize,
    pub failed_count: usize,
    pub created_at: String,
    pub updated_at: String,
}

/// Local-only per-opportunity item inside a browser apply batch run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyRunItem {
    pub id: String,
    pub run_id: String,
    pub opportunity_id: String,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub role: String,
    pub ats: String,
    pub apply_url: String,
    pub resume_path: String,
    pub status: ApplyItemStatus,
    #[serde(default)]
    pub missing_questions: Vec<String>,
    pub provided_code: Option<String>,
    pub confirmation_url: Option<String>,
    pub last_message: String,
    pub updated_at: String,
}

/// Full hydrated browser apply batch run with all ordered items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyRunWithItems {
    #[serde(flatten)]
    pub run: ApplyRun,
    pub items: Vec<ApplyRunItem>,
}

/// Typed update payload for [`SqliteStore::update_apply_item`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyItemUpdate {
    pub status: ApplyItemStatus,
    pub missing_questions: Option<Vec<String>>,
    pub confirmation_url: Option<String>,
    pub clear_provided_code: bool,
    pub last_message: String,
}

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

impl NewBrowserScript {
    /// The reserved attention-mask id stores the on/off flag and the canonical
    /// script. Caller-supplied name, language, source, and match pattern are ignored.
    pub fn canonicalize_builtin(mut self) -> Self {
        let reserved = self
            .id
            .as_deref()
            .map(str::trim)
            .is_some_and(|id| id == BUILTIN_BROWSER_SCRIPT_ID);
        if reserved {
            self.id = Some(BUILTIN_BROWSER_SCRIPT_ID.to_owned());
            self.name = BUILTIN_BROWSER_SCRIPT_NAME.to_owned();
            self.language = BrowserScriptLanguage::Js;
            self.source = BUILTIN_DOCUMENT_SCRIPT.to_owned();
            self.match_pattern = "*".to_owned();
        }
        self
    }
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

/// Local-first SQLite store backed by typed SeaORM entities and `sea-orm-migration`.
#[derive(Debug)]
pub struct SqliteStore {
    pub(crate) db: DatabaseConnection,
    rt: StoreRuntime,
}

/// Reads applied migration versions from `seaql_migrations` without creating the table.
async fn applied_migrations<'c, C>(conn: &'c C) -> Result<Vec<String>, StoreError>
where
    C: sea_orm::ConnectionTrait,
    &'c C: crate::migration::IntoSchemaManagerConnection<'c>,
{
    if !SchemaManager::new(conn)
        .has_table(seaql_migrations::Entity.table_name())
        .await?
    {
        return Ok(Vec::new());
    }
    Ok(seaql_migrations::Entity::find()
        .order_by_asc(seaql_migrations::Column::Version)
        .all(conn)
        .await?
        .into_iter()
        .map(|row| row.version)
        .collect())
}

impl SqliteStore {
    /// Opens or creates a SQLite database at `path` and applies idempotent SeaORM migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::connect_with_options(file_options(path.as_ref())?)
    }

    /// Opens an existing database for reads only: never creates the file, runs migrations or writes.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let db_path = path.as_ref().to_path_buf();
        let mut opts = ConnectOptions::new("sqlite://hunt-os.db");
        opts.max_connections(1)
            .min_connections(1)
            .sqlx_logging(false)
            .map_sqlx_sqlite_opts(move |s| {
                s.filename(&db_path)
                    .read_only(true)
                    .create_if_missing(false)
                    .busy_timeout(Duration::from_secs(5))
            });
        let rt = StoreRuntime::new()?;
        let db = rt.run(Database::connect(opts))?;
        Ok(Self { db, rt })
    }

    /// Opens an isolated in-memory SQLite store (ideal for tests and ephemeral workflows).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let mut opts = ConnectOptions::new("sqlite::memory:");
        opts.max_connections(1)
            .min_connections(1)
            .sqlx_logging(false)
            .map_sqlx_sqlite_opts(|s| s.foreign_keys(true).busy_timeout(Duration::from_secs(5)));
        Self::connect_with_options(opts)
    }

    fn connect_with_options(opts: ConnectOptions) -> Result<Self, StoreError> {
        let rt = StoreRuntime::new()?;
        let db = rt.run(async {
            let db = Database::connect(opts).await?;
            let tx = immediate(&db).await?;
            if SchemaManager::new(&tx).has_table("board_agent").await? {
                return Err(StoreError::Backend(
                    "cannot open a board as a ledger".into(),
                ));
            }
            check_schema_compatibility(applied_migrations(&tx).await?)?;
            Migrator::up(&tx, None).await?;
            tx.commit().await?;
            Ok::<_, StoreError>(db)
        })?;
        Ok(Self { db, rt })
    }

    pub(crate) fn run<F>(&self, fut: F) -> F::Output
    where
        F: Future + Send,
        F::Output: Send,
    {
        self.rt.run(fut)
    }

    /// Applies any pending official SeaORM migrations idempotently via `Migrator::up`.
    pub fn migrate_up(&self) -> Result<(), StoreError> {
        self.run(Migrator::up(&self.db, None))?;
        Ok(())
    }

    /// Returns `(migration_name, status)` pairs tracked by `sea-orm-migration` (`seaql_migrations`).
    pub fn migration_status(&self) -> Result<Vec<(String, String)>, StoreError> {
        let items = self.run(Migrator::get_migration_with_status(&self.db))?;
        Ok(items
            .into_iter()
            .map(|m| (m.name().to_owned(), m.status().to_string()))
            .collect())
    }

    /// Checks this ledger's applied migrations against the migrations compiled into this binary.
    pub fn schema_report(&self) -> Result<SchemaReport, StoreError> {
        check_schema_compatibility(self.run(applied_migrations(&self.db))?)
    }

    /// Checks the ledger at `path` without creating it, migrating it or writing to it.
    ///
    /// Returns [`StoreError::SchemaNewerThanBinary`] when a newer `hunt` build migrated it.
    pub fn check_schema_at(path: impl AsRef<Path>) -> Result<SchemaReport, StoreError> {
        Self::open_read_only(path)?.schema_report()
    }

    /// Returns the highest applied migration version.
    pub fn schema_version(&self) -> Result<u32, StoreError> {
        let row = self.run(
            schema_migration::Entity::find()
                .order_by_desc(schema_migration::Column::Version)
                .one(&self.db),
        )?;
        Ok(row.map_or(0, |m| u32::try_from(m.version).unwrap_or(0)))
    }

    /// Deterministic upsert deduplicating on `OpportunityId` OR `(company_slug, req_id)`.
    pub fn upsert_opportunity(&mut self, opp: &Opportunity) -> Result<UpsertOutcome, StoreError> {
        let kind_json = serde_json::to_string(&opp.kind).map_err(StoreError::Json)?;
        let remote_int = i32::from(opp.remote_eligible);

        self.run(async {
            let existing_id = opportunity::Entity::find_by_id(opp.id.as_str())
                .one(&self.db)
                .await?
                .map(|m| m.id);

            let existing_by_req = if existing_id.is_none() && !opp.req_id.is_empty() {
                opportunity::Entity::find()
                    .filter(opportunity::Column::CompanySlug.eq(opp.company_slug.as_str()))
                    .filter(
                        Expr::expr(Func::lower(Expr::col(opportunity::Column::ReqId)))
                            .eq(opp.req_id.to_ascii_lowercase()),
                    )
                    .one(&self.db)
                    .await?
                    .map(|m| m.id)
            } else {
                None
            };

            let target_id = existing_id
                .as_deref()
                .or(existing_by_req.as_deref())
                .unwrap_or_else(|| opp.id.as_str())
                .to_owned();
            let outcome = if existing_id.is_some() || existing_by_req.is_some() {
                UpsertOutcome::Updated
            } else {
                UpsertOutcome::Inserted
            };

            let model = opportunity::ActiveModel {
                id: Set(target_id),
                company_slug: Set(opp.company_slug.as_str().to_owned()),
                company_name: Set(opp.company_name.clone()),
                role: Set(opp.role.clone()),
                req_id: Set(opp.req_id.clone()),
                ats: Set(opp.ats.as_str().to_owned()),
                track: Set(opp.track.as_str().to_owned()),
                kind_json: Set(kind_json),
                location: Set(opp.location.clone()),
                remote_eligible: Set(remote_int),
                resume: Set(opp.resume.clone()),
                url: Set(opp.url.clone()),
                wave: Set(opp.wave.clone()),
                status: Set(opp.status.as_tracker_str().to_owned()),
                applied_date: Set(opp.applied_date.clone()),
                submitted_via: Set(opp.submitted_via.as_str().to_owned()),
                notes: Set(opp.notes.clone()),
            };

            let on_conflict = OnConflict::column(opportunity::Column::Id)
                .update_columns([
                    opportunity::Column::CompanySlug,
                    opportunity::Column::CompanyName,
                    opportunity::Column::Role,
                    opportunity::Column::ReqId,
                    opportunity::Column::Ats,
                    opportunity::Column::Track,
                    opportunity::Column::KindJson,
                    opportunity::Column::Location,
                    opportunity::Column::RemoteEligible,
                    opportunity::Column::Resume,
                    opportunity::Column::Url,
                    opportunity::Column::Wave,
                    opportunity::Column::Status,
                    opportunity::Column::AppliedDate,
                    opportunity::Column::SubmittedVia,
                    opportunity::Column::Notes,
                ])
                .to_owned();

            opportunity::Entity::insert(model)
                .on_conflict(on_conflict)
                .exec(&self.db)
                .await?;

            Ok(outcome)
        })
    }

    pub fn get_opportunity(&self, id: &OpportunityId) -> Result<Opportunity, StoreError> {
        let found = self.run(opportunity::Entity::find_by_id(id.as_str()).one(&self.db))?;
        match found {
            Some(model) => decode_opportunity_model(model),
            None => Err(StoreError::NotFound(id.clone())),
        }
    }

    pub fn list_opportunities(&self) -> Result<Vec<Opportunity>, StoreError> {
        let models = self.run(opportunity::Entity::find().all(&self.db))?;
        let mut out = Vec::with_capacity(models.len());
        for model in models {
            out.push(decode_opportunity_model(model)?);
        }
        sort_opportunities(&mut out);
        Ok(out)
    }

    pub fn list_opportunities_by_company(
        &self,
        company: &CompanySlug,
    ) -> Result<Vec<Opportunity>, StoreError> {
        let models = self.run(
            opportunity::Entity::find()
                .filter(opportunity::Column::CompanySlug.eq(company.as_str()))
                .all(&self.db),
        )?;
        let mut out = Vec::with_capacity(models.len());
        for model in models {
            out.push(decode_opportunity_model(model)?);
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
        let slug = policy.company().as_str().to_owned();

        self.run(async {
            let cap_model = company_policy::ActiveModel {
                company_slug: Set(slug.clone()),
                max_applications: Set(max_apps),
                window_days: Set(window_days),
            };
            let cap_conflict = OnConflict::column(company_policy::Column::CompanySlug)
                .update_columns([
                    company_policy::Column::MaxApplications,
                    company_policy::Column::WindowDays,
                ])
                .to_owned();
            company_policy::Entity::insert(cap_model)
                .on_conflict(cap_conflict)
                .exec(&self.db)
                .await?;

            match policy.recruiter_lock() {
                RecruiterLock::Unlocked => {
                    recruiter_lock::Entity::delete_by_id(slug)
                        .exec(&self.db)
                        .await?;
                }
                RecruiterLock::Locked { channel, reason } => {
                    let lock_model = recruiter_lock::ActiveModel {
                        company_slug: Set(slug),
                        channel: Set(channel.as_str().to_owned()),
                        reason: Set(reason.clone()),
                        active: Set(1),
                    };
                    let lock_conflict = OnConflict::column(recruiter_lock::Column::CompanySlug)
                        .update_columns([
                            recruiter_lock::Column::Channel,
                            recruiter_lock::Column::Reason,
                            recruiter_lock::Column::Active,
                        ])
                        .to_owned();
                    recruiter_lock::Entity::insert(lock_model)
                        .on_conflict(lock_conflict)
                        .exec(&self.db)
                        .await?;
                }
            }
            Ok(())
        })
    }

    pub fn get_company_policy(
        &self,
        company: &CompanySlug,
    ) -> Result<Option<CompanyPolicy>, StoreError> {
        let (cap_row, lock_row) = self.run(async {
            let cap = company_policy::Entity::find_by_id(company.as_str())
                .one(&self.db)
                .await?;
            let lock = recruiter_lock::Entity::find_by_id(company.as_str())
                .one(&self.db)
                .await?;
            Ok::<_, StoreError>((cap, lock))
        })?;

        if cap_row.is_none() && lock_row.is_none() {
            return Ok(None);
        }

        let rolling_cap = match cap_row {
            Some(c) => match (c.max_applications, c.window_days) {
                (Some(max_apps), Some(days)) => {
                    let max_u16 = u16::try_from(max_apps).unwrap_or(u16::MAX);
                    let days_u16 = u16::try_from(days).unwrap_or(u16::MAX);
                    Some(RollingCap::new(max_u16, days_u16).map_err(StoreError::Domain)?)
                }
                _ => None,
            },
            None => None,
        };

        let recruiter_lock = match lock_row {
            Some(l) if l.active != 0 => RecruiterLock::Locked {
                channel: RecruiterChannel::parse(&l.channel).map_err(StoreError::Domain)?,
                reason: l.reason,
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
        today: &CalendarDate,
    ) -> Result<(), StoreError> {
        self.check_batch_submission_policy(company, opportunity_id, today, 0)
    }

    /// Like [`Self::check_submission_policy`], counting `reserved` earlier roles for the
    /// same employer in the batch under review against the rolling cap.
    pub fn check_batch_submission_policy(
        &self,
        company: &CompanySlug,
        opportunity_id: &OpportunityId,
        today: &CalendarDate,
        reserved: usize,
    ) -> Result<(), StoreError> {
        let Some(policy) = self.get_company_policy(company)? else {
            return Ok(());
        };
        let company_opps = self.list_opportunities_by_company(company)?;
        let submitted: Vec<&Opportunity> = company_opps
            .iter()
            .filter(|opp| opp.status.counts_toward_rolling_cap())
            .collect();
        let recent_count = policy.rolling_cap().map_or(0, |cap| {
            submitted
                .iter()
                .filter(|opp| {
                    let applied = opp
                        .applied_date
                        .as_deref()
                        .and_then(|raw| CalendarDate::parse(raw).ok());
                    cap.counts_on(applied.as_ref(), today)
                })
                .count()
                + reserved
        });
        let existing_submitted_ids: Vec<OpportunityId> =
            submitted.iter().map(|opp| opp.id.clone()).collect();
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
        let model = email_event::ActiveModel {
            id: NotSet,
            opportunity_id: Set(record
                .opportunity_id
                .as_ref()
                .map(|id| id.as_str().to_owned())),
            company_slug: Set(record.company_slug.as_str().to_owned()),
            received_at_epoch: Set(received_i64),
            event_kind: Set(record.event.kind_str().to_owned()),
            payload_json: Set(payload_json),
            message_id: Set(None),
        };
        let res = self.run(email_event::Entity::insert(model).exec(&self.db))?;
        Ok(res.last_insert_id)
    }

    /// Returns `true` if an inbound email with `message_id` has already been ingested.
    pub fn has_email_message_id(&self, message_id: &str) -> Result<bool, StoreError> {
        let trimmed = message_id.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let exists = self.run(
            email_event::Entity::find()
                .filter(email_event::Column::MessageId.eq(trimmed))
                .one(&self.db),
        )?;
        Ok(exists.is_some())
    }

    /// Returns `true` if an inbound email was already ingested under any of `message_ids`
    /// (its canonical key or a legacy alias).
    pub fn has_any_email_message_id(&self, message_ids: &[String]) -> Result<bool, StoreError> {
        let ids: Vec<&str> = message_ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty())
            .collect();
        if ids.is_empty() {
            return Ok(false);
        }
        let exists = self.run(
            email_event::Entity::find()
                .filter(email_event::Column::MessageId.is_in(ids))
                .one(&self.db),
        )?;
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
        let msg_id_opt = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        let model = email_event::ActiveModel {
            id: NotSet,
            opportunity_id: Set(record
                .opportunity_id
                .as_ref()
                .map(|id| id.as_str().to_owned())),
            company_slug: Set(record.company_slug.as_str().to_owned()),
            received_at_epoch: Set(received_i64),
            event_kind: Set(record.event.kind_str().to_owned()),
            payload_json: Set(payload_json),
            message_id: Set(msg_id_opt),
        };
        let res = self.run(email_event::Entity::insert(model).exec(&self.db))?;
        Ok(Some(res.last_insert_id))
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
        let _ = self.upsert_opportunity(&opp)?;
        Ok(opp)
    }

    /// Updates an opportunity's lifecycle `status`, optional `notes`, and optional `applied_date`
    /// while strictly enforcing:
    /// 1. Zero-PII invariant on `notes` (fails closed with `StoreError::PiiDetected` before write).
    /// 2. `applied_date` preservation: an already-set `applied_date` is never wiped when
    ///    transitioning to `interview`, `declined`, `submitted`, etc.
    /// 3. A date stored on a pre-submission draft is not evidence of submission. Transitioning a
    ///    draft to `submitted` records the provided `applied_date` or the campaign `today`.
    pub fn update_application_status_and_notes(
        &mut self,
        opp_id: &OpportunityId,
        next_status: ApplicationStatus,
        notes: Option<&str>,
        applied_date: Option<&str>,
        today: &CalendarDate,
    ) -> Result<Opportunity, StoreError> {
        if let Some(new_notes) = notes {
            validate_public_text("notes", new_notes)?;
        }

        let mut opp = self.get_opportunity(opp_id)?;
        let confirms_draft =
            opp.status.is_pre_submission() && next_status == ApplicationStatus::Submitted;
        let existing_date = opp
            .applied_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !confirms_draft)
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
                None if next_status == ApplicationStatus::Submitted => Some(today.to_string()),
                None => None,
            },
        };

        let _ = self.upsert_opportunity(&opp)?;
        Ok(opp)
    }

    /// Returns the number of rows currently stored in `practice_problems`.
    pub fn count_practice_problems(&self) -> Result<usize, StoreError> {
        let count = self.run(practice_problem::Entity::find().count(&self.db))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Lists all offline practice problems ordered by insertion sequence, hydrated with
    /// attempt counts, best score, and solved status.
    pub fn list_practice_problems(&self) -> Result<Vec<PracticeProblem>, StoreError> {
        let (problems, attempts) = self.run(async {
            let probs = practice_problem::Entity::find()
                .order_by_asc(practice_problem::Column::CreatedSeq)
                .order_by_asc(practice_problem::Column::Id)
                .all(&self.db)
                .await?;
            let atts = practice_attempt::Entity::find().all(&self.db).await?;
            Ok::<_, StoreError>((probs, atts))
        })?;

        let mut stats: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for att in &attempts {
            let entry = stats.entry(att.problem_id.as_str()).or_insert((0, 0));
            entry.0 += 1;
            let passed = usize::try_from(att.passed_tests).unwrap_or(0);
            if passed > entry.1 {
                entry.1 = passed;
            }
        }

        let mut out = Vec::with_capacity(problems.len());
        for prob in problems {
            let (attempt_count, best_passed) =
                stats.get(prob.id.as_str()).copied().unwrap_or((0, 0));
            out.push(decode_practice_problem(prob, attempt_count, best_passed)?);
        }
        Ok(out)
    }

    /// Loads a single practice problem by ID (`StoreError::PracticeProblemNotFound` if absent).
    pub fn get_practice_problem(&self, id: &str) -> Result<PracticeProblem, StoreError> {
        let (found, attempts) = self.run(async {
            let prob = practice_problem::Entity::find_by_id(id)
                .one(&self.db)
                .await?;
            let atts = if prob.is_some() {
                practice_attempt::Entity::find()
                    .filter(practice_attempt::Column::ProblemId.eq(id))
                    .all(&self.db)
                    .await?
            } else {
                Vec::new()
            };
            Ok::<_, StoreError>((prob, atts))
        })?;

        let Some(prob) = found else {
            return Err(StoreError::PracticeProblemNotFound(id.to_owned()));
        };
        let attempt_count = attempts.len();
        let best_passed = attempts
            .iter()
            .map(|a| usize::try_from(a.passed_tests).unwrap_or(0))
            .max()
            .unwrap_or(0);
        decode_practice_problem(prob, attempt_count, best_passed)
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

        let hints_json = serde_json::to_string(&clean_hints).map_err(StoreError::Json)?;
        let cases_json = serde_json::to_string(&clean_cases).map_err(StoreError::Json)?;

        self.run(async {
            let next_seq = practice_problem::Entity::find()
                .order_by_desc(practice_problem::Column::CreatedSeq)
                .one(&self.db)
                .await?
                .map_or(0, |m| m.created_seq)
                + 1;

            let model = practice_problem::ActiveModel {
                id: Set(final_id.clone()),
                title: Set(title.to_owned()),
                difficulty: Set(input.difficulty.as_str().to_owned()),
                category: Set(category.to_owned()),
                prompt_md: Set(prompt_md.to_owned()),
                constraints: Set(constraints.to_owned()),
                hints_json: Set(hints_json),
                starter_code_python: Set(input.starter_code_python.clone()),
                starter_code_rust: Set(input.starter_code_rust.clone()),
                starter_code_cpp: Set(input.starter_code_cpp.clone()),
                test_cases_json: Set(cases_json),
                source_tag: Set(source_tag.to_owned()),
                created_seq: Set(next_seq),
            };
            practice_problem::Entity::insert(model)
                .exec(&self.db)
                .await?;
            Ok::<_, StoreError>(())
        })?;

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

        let passed_i64 = i64::try_from(attempt.passed_tests).unwrap_or(i64::MAX);
        let total_i64 = i64::try_from(attempt.total_tests).unwrap_or(i64::MAX);
        let runtime_i64 = i64::try_from(attempt.runtime_ms).unwrap_or(i64::MAX);

        self.run(async {
            let next_seq = practice_attempt::Entity::find()
                .filter(practice_attempt::Column::ProblemId.eq(&attempt.problem_id))
                .order_by_desc(practice_attempt::Column::Seq)
                .one(&self.db)
                .await?
                .map_or(0, |m| m.seq)
                + 1;

            let model = practice_attempt::ActiveModel {
                id: Set(attempt.id.clone()),
                problem_id: Set(attempt.problem_id.clone()),
                language: Set(attempt.language.as_str().to_owned()),
                passed_tests: Set(passed_i64),
                total_tests: Set(total_i64),
                runtime_ms: Set(runtime_i64),
                notes: Set(attempt.notes.trim().to_owned()),
                created_at: Set(attempt.created_at.clone()),
                seq: Set(next_seq),
            };
            practice_attempt::Entity::insert(model)
                .exec(&self.db)
                .await?;
            Ok(())
        })
    }

    /// Lists recorded attempts for `problem_id` newest-first (`PracticeProblemNotFound` if absent).
    pub fn list_practice_attempts(
        &self,
        problem_id: &str,
    ) -> Result<Vec<PracticeAttempt>, StoreError> {
        if !self.practice_problem_exists(problem_id)? {
            return Err(StoreError::PracticeProblemNotFound(problem_id.to_owned()));
        }
        let rows = self.run(
            practice_attempt::Entity::find()
                .filter(practice_attempt::Column::ProblemId.eq(problem_id))
                .order_by_desc(practice_attempt::Column::Seq)
                .all(&self.db),
        )?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(PracticeAttempt {
                id: row.id,
                problem_id: row.problem_id,
                language: PracticeLanguage::parse(&row.language)?,
                passed_tests: usize::try_from(row.passed_tests).unwrap_or(0),
                total_tests: usize::try_from(row.total_tests).unwrap_or(0),
                runtime_ms: u64::try_from(row.runtime_ms).unwrap_or(0),
                notes: row.notes,
                created_at: row.created_at,
            });
        }
        Ok(out)
    }

    fn practice_problem_exists(&self, id: &str) -> Result<bool, StoreError> {
        let found = self.run(practice_problem::Entity::find_by_id(id).one(&self.db))?;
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
        self.run(async {
            let next_seq = swarm_message::Entity::find()
                .order_by_desc(swarm_message::Column::Seq)
                .one(&self.db)
                .await?
                .map_or(0, |m| m.seq)
                + 1;

            let model = swarm_message::ActiveModel {
                id: Set(msg.id.clone()),
                role: Set(msg.role.as_str().to_owned()),
                content: Set(content.to_owned()),
                mode: Set(msg.mode.trim().to_owned()),
                conversation_id: Set(msg.conversation_id.clone()),
                created_at: Set(msg.created_at.clone()),
                seq: Set(next_seq),
            };
            swarm_message::Entity::insert(model).exec(&self.db).await?;
            Ok(())
        })
    }

    /// Lists up to `limit` most recent persisted `swarm_messages` in chronological order.
    pub fn list_swarm_messages(&self, limit: usize) -> Result<Vec<SwarmMessage>, StoreError> {
        let lim = u64::try_from(limit.clamp(1, 500)).unwrap_or(100);
        let mut rows = self.run(
            swarm_message::Entity::find()
                .order_by_desc(swarm_message::Column::Seq)
                .limit(lim)
                .all(&self.db),
        )?;
        rows.reverse();

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(SwarmMessage {
                id: row.id,
                role: SwarmMessageRole::parse(&row.role)?,
                content: row.content,
                mode: row.mode,
                conversation_id: row.conversation_id,
                created_at: row.created_at,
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

        self.run(async {
            let next_seq = self_improvement_proposal::Entity::find()
                .order_by_desc(self_improvement_proposal::Column::Seq)
                .one(&self.db)
                .await?
                .map_or(0, |m| m.seq)
                + 1;

            let model = self_improvement_proposal::ActiveModel {
                id: Set(proposal.id.clone()),
                title: Set(title.to_owned()),
                rationale: Set(rationale.to_owned()),
                target_area: Set(proposal.target_area.as_str().to_owned()),
                status: Set(status.to_owned()),
                conversation_id: Set(proposal.conversation_id.clone()),
                created_at: Set(proposal.created_at.clone()),
                seq: Set(next_seq),
            };
            self_improvement_proposal::Entity::insert(model)
                .exec(&self.db)
                .await?;
            Ok::<_, StoreError>(())
        })?;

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
        let rows = self.run(
            self_improvement_proposal::Entity::find()
                .order_by_desc(self_improvement_proposal::Column::Seq)
                .all(&self.db),
        )?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(SelfImprovementProposal {
                id: row.id,
                title: row.title,
                rationale: row.rationale,
                target_area: ImprovementTargetArea::parse(&row.target_area)?,
                status: row.status,
                conversation_id: row.conversation_id,
                created_at: row.created_at,
            });
        }
        Ok(out)
    }

    /// Seeds the 15 highest-frequency recurring ATS question templates when `candidate_answers`
    /// is empty (idempotent: zero-PII, blank `answer_text`, `status = NeedsInput`).
    pub fn seed_default_candidate_answers_if_empty(&mut self) -> Result<usize, StoreError> {
        let existing = self.run(candidate_answer::Entity::find().count(&self.db))?;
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
        let rows = self.run(
            candidate_answer::Entity::find()
                .order_by_desc(candidate_answer::Column::HitCount)
                .order_by_asc(candidate_answer::Column::Id)
                .all(&self.db),
        )?;

        let mut summary = AnswerSummary::default();
        let mut filtered = Vec::new();
        for row in rows {
            let parsed_cat = AnswerCategory::parse(&row.category)?;
            let parsed_status = AnswerStatus::parse(&row.status)?;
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
                id: row.id,
                category: parsed_cat,
                question_pattern: row.question_pattern,
                answer_text: row.answer_text,
                status: parsed_status,
                notes: row.notes,
                hit_count: u32::try_from(row.hit_count).unwrap_or(0),
                updated_at: row.updated_at,
            });
        }
        Ok((filtered, summary))
    }

    /// Loads a single candidate answer by ID (`StoreError::AnswerNotFound` if absent).
    pub fn get_candidate_answer(&self, id: &str) -> Result<CandidateAnswer, StoreError> {
        let found = self.run(candidate_answer::Entity::find_by_id(id).one(&self.db))?;
        match found {
            Some(row) => Ok(CandidateAnswer {
                id: row.id,
                category: AnswerCategory::parse(&row.category)?,
                question_pattern: row.question_pattern,
                answer_text: row.answer_text,
                status: AnswerStatus::parse(&row.status)?,
                notes: row.notes,
                hit_count: u32::try_from(row.hit_count).unwrap_or(0),
                updated_at: row.updated_at,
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

        let model = candidate_answer::ActiveModel {
            id: Set(normalized.id.clone()),
            category: Set(normalized.category.as_str().to_owned()),
            question_pattern: Set(normalized.question_pattern.clone()),
            answer_text: Set(normalized.answer_text.clone()),
            status: Set(normalized.status.as_str().to_owned()),
            notes: Set(normalized.notes.clone()),
            hit_count: Set(i64::from(normalized.hit_count)),
            updated_at: Set(normalized.updated_at.clone()),
        };
        let on_conflict = OnConflict::column(candidate_answer::Column::Id)
            .update_columns([
                candidate_answer::Column::Category,
                candidate_answer::Column::QuestionPattern,
                candidate_answer::Column::AnswerText,
                candidate_answer::Column::Status,
                candidate_answer::Column::Notes,
                candidate_answer::Column::HitCount,
                candidate_answer::Column::UpdatedAt,
            ])
            .to_owned();

        self.run(
            candidate_answer::Entity::insert(model)
                .on_conflict(on_conflict)
                .exec(&self.db),
        )?;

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

        let model = candidate_answer::ActiveModel {
            id: Set(current.id.clone()),
            category: Set(current.category.as_str().to_owned()),
            question_pattern: Set(current.question_pattern.clone()),
            answer_text: Set(current.answer_text.clone()),
            status: Set(current.status.as_str().to_owned()),
            notes: Set(current.notes.clone()),
            hit_count: Set(i64::from(current.hit_count)),
            updated_at: Set(current.updated_at.clone()),
        };
        let _ = self.run(model.update(&self.db))?;

        Ok(current)
    }

    /// Deletes a candidate answer by ID (`StoreError::AnswerNotFound` if absent).
    pub fn delete_candidate_answer(&mut self, id: &str) -> Result<(), StoreError> {
        let res = self.run(candidate_answer::Entity::delete_by_id(id).exec(&self.db))?;
        if res.rows_affected == 0 {
            return Err(StoreError::AnswerNotFound(id.to_owned()));
        }
        Ok(())
    }

    /// Lists all local-only assessments sorted active soonest `due_at` first, then completed/skipped,
    /// along with aggregate `AssessmentSummary` counts.
    pub fn list_assessments(&self) -> Result<(Vec<Assessment>, AssessmentSummary), StoreError> {
        let rows = self.run(assessment::Entity::find().all(&self.db))?;

        let mut summary = AssessmentSummary::default();
        let mut assessments = Vec::with_capacity(rows.len());
        for row in rows {
            let kind = AssessmentKind::parse(&row.kind)?;
            let status = AssessmentStatus::parse(&row.status)?;
            summary.total += 1;
            match status {
                AssessmentStatus::Upcoming => summary.upcoming += 1,
                AssessmentStatus::InProgress => summary.in_progress += 1,
                AssessmentStatus::Completed => summary.completed += 1,
                AssessmentStatus::Skipped => summary.skipped += 1,
            }
            assessments.push(Assessment {
                id: row.id,
                company: row.company,
                title: row.title,
                kind,
                due_at: row.due_at,
                duration_minutes: u32::try_from(row.duration_minutes).unwrap_or(60),
                status,
                prep_notes: row.prep_notes,
                url: row.url,
                updated_at: row.updated_at,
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
        let found = self.run(assessment::Entity::find_by_id(id).one(&self.db))?;
        match found {
            Some(row) => Ok(Assessment {
                id: row.id,
                company: row.company,
                title: row.title,
                kind: AssessmentKind::parse(&row.kind)?,
                due_at: row.due_at,
                duration_minutes: u32::try_from(row.duration_minutes).unwrap_or(60),
                status: AssessmentStatus::parse(&row.status)?,
                prep_notes: row.prep_notes,
                url: row.url,
                updated_at: row.updated_at,
            }),
            None => Err(StoreError::AssessmentNotFound(id.to_owned())),
        }
    }

    /// Inserts or replaces a local-only `Assessment` after validating required fields and safe URL.
    pub fn upsert_assessment(&mut self, item: &Assessment) -> Result<Assessment, StoreError> {
        validate_assessment_invariants(
            &item.company,
            &item.title,
            &item.due_at,
            item.duration_minutes,
            &item.url,
        )?;

        let clean_id = if item.id.trim().is_empty() {
            let fallback = format!("{}-{}", item.company, item.title);
            slugify_answer_id(&fallback)
        } else {
            slugify_answer_id(&item.id)
        };
        if clean_id.is_empty() {
            return Err(StoreError::InvalidAssessment(
                "assessment id must contain ASCII alphanumeric characters".to_owned(),
            ));
        }

        let updated_at = if item.updated_at.trim().is_empty() {
            now_iso_utc()
        } else {
            item.updated_at.trim().to_owned()
        };

        let normalized = Assessment {
            id: clean_id,
            company: item.company.trim().to_owned(),
            title: item.title.trim().to_owned(),
            kind: item.kind,
            due_at: item.due_at.trim().to_owned(),
            duration_minutes: item.duration_minutes,
            status: item.status,
            prep_notes: item.prep_notes.trim().to_owned(),
            url: item.url.trim().to_owned(),
            updated_at,
        };

        let model = assessment::ActiveModel {
            id: Set(normalized.id.clone()),
            company: Set(normalized.company.clone()),
            title: Set(normalized.title.clone()),
            kind: Set(normalized.kind.as_str().to_owned()),
            due_at: Set(normalized.due_at.clone()),
            duration_minutes: Set(i64::from(normalized.duration_minutes)),
            status: Set(normalized.status.as_str().to_owned()),
            prep_notes: Set(normalized.prep_notes.clone()),
            url: Set(normalized.url.clone()),
            updated_at: Set(normalized.updated_at.clone()),
        };
        let on_conflict = OnConflict::column(assessment::Column::Id)
            .update_columns([
                assessment::Column::Company,
                assessment::Column::Title,
                assessment::Column::Kind,
                assessment::Column::DueAt,
                assessment::Column::DurationMinutes,
                assessment::Column::Status,
                assessment::Column::PrepNotes,
                assessment::Column::Url,
                assessment::Column::UpdatedAt,
            ])
            .to_owned();

        self.run(
            assessment::Entity::insert(model)
                .on_conflict(on_conflict)
                .exec(&self.db),
        )?;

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

        let model = assessment::ActiveModel {
            id: Set(current.id.clone()),
            company: Set(current.company.clone()),
            title: Set(current.title.clone()),
            kind: Set(current.kind.as_str().to_owned()),
            due_at: Set(current.due_at.clone()),
            duration_minutes: Set(i64::from(current.duration_minutes)),
            status: Set(current.status.as_str().to_owned()),
            prep_notes: Set(current.prep_notes.clone()),
            url: Set(current.url.clone()),
            updated_at: Set(current.updated_at.clone()),
        };
        let _ = self.run(model.update(&self.db))?;

        Ok(current)
    }

    /// Deletes an assessment by ID (`StoreError::AssessmentNotFound` if absent).
    pub fn delete_assessment(&mut self, id: &str) -> Result<(), StoreError> {
        let res = self.run(assessment::Entity::delete_by_id(id).exec(&self.db))?;
        if res.rows_affected == 0 {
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
        let rows = self.run(b2b_lead::Entity::find().all(&self.db))?;

        let mut summary = B2bLeadSummary::default();
        let mut filtered = Vec::new();
        for row in rows {
            let parsed_vertical = B2bVertical::parse(&row.vertical)?;
            let parsed_stage = B2bStage::parse(&row.stage)?;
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
                id: row.id,
                organization: row.organization,
                vertical: parsed_vertical,
                location: row.location,
                contact_name: row.contact_name,
                contact_channel: row.contact_channel,
                rate_or_retainer: row.rate_or_retainer,
                stage: parsed_stage,
                pitch_angle: row.pitch_angle,
                last_draft: row.last_draft,
                updated_at: row.updated_at,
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
        let found = self.run(b2b_lead::Entity::find_by_id(id).one(&self.db))?;
        match found {
            Some(row) => Ok(B2bLead {
                id: row.id,
                organization: row.organization,
                vertical: B2bVertical::parse(&row.vertical)?,
                location: row.location,
                contact_name: row.contact_name,
                contact_channel: row.contact_channel,
                rate_or_retainer: row.rate_or_retainer,
                stage: B2bStage::parse(&row.stage)?,
                pitch_angle: row.pitch_angle,
                last_draft: row.last_draft,
                updated_at: row.updated_at,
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

        let model = b2b_lead::ActiveModel {
            id: Set(normalized.id.clone()),
            organization: Set(normalized.organization.clone()),
            vertical: Set(normalized.vertical.as_str().to_owned()),
            location: Set(normalized.location.clone()),
            contact_name: Set(normalized.contact_name.clone()),
            contact_channel: Set(normalized.contact_channel.clone()),
            rate_or_retainer: Set(normalized.rate_or_retainer.clone()),
            stage: Set(normalized.stage.as_str().to_owned()),
            pitch_angle: Set(normalized.pitch_angle.clone()),
            last_draft: Set(normalized.last_draft.clone()),
            updated_at: Set(normalized.updated_at.clone()),
        };
        let on_conflict = OnConflict::column(b2b_lead::Column::Id)
            .update_columns([
                b2b_lead::Column::Organization,
                b2b_lead::Column::Vertical,
                b2b_lead::Column::Location,
                b2b_lead::Column::ContactName,
                b2b_lead::Column::ContactChannel,
                b2b_lead::Column::RateOrRetainer,
                b2b_lead::Column::Stage,
                b2b_lead::Column::PitchAngle,
                b2b_lead::Column::LastDraft,
                b2b_lead::Column::UpdatedAt,
            ])
            .to_owned();

        self.run(
            b2b_lead::Entity::insert(model)
                .on_conflict(on_conflict)
                .exec(&self.db),
        )?;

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

        let model = b2b_lead::ActiveModel {
            id: Set(current.id.clone()),
            organization: Set(current.organization.clone()),
            vertical: Set(current.vertical.as_str().to_owned()),
            location: Set(current.location.clone()),
            contact_name: Set(current.contact_name.clone()),
            contact_channel: Set(current.contact_channel.clone()),
            rate_or_retainer: Set(current.rate_or_retainer.clone()),
            stage: Set(current.stage.as_str().to_owned()),
            pitch_angle: Set(current.pitch_angle.clone()),
            last_draft: Set(current.last_draft.clone()),
            updated_at: Set(current.updated_at.clone()),
        };
        let _ = self.run(model.update(&self.db))?;

        Ok(current)
    }

    /// Deletes a B2B lead by ID (`StoreError::B2bLeadNotFound` if absent).
    pub fn delete_b2b_lead(&mut self, id: &str) -> Result<(), StoreError> {
        let res = self.run(b2b_lead::Entity::delete_by_id(id).exec(&self.db))?;
        if res.rows_affected == 0 {
            return Err(StoreError::B2bLeadNotFound(id.to_owned()));
        }
        Ok(())
    }

    /// Creates a local-only browser apply orchestration batch and all of its items using SeaORM.
    pub fn create_apply_run(
        &mut self,
        run_id: &str,
        mode: ApplyMode,
        items: &[ApplyRunItem],
    ) -> Result<ApplyRunWithItems, StoreError> {
        let clean_run_id = run_id.trim();
        if clean_run_id.is_empty() {
            return Err(StoreError::InvalidApplyRun(
                "apply run id must be non-empty".to_owned(),
            ));
        }
        if items.is_empty() {
            return Err(StoreError::InvalidApplyRun(
                "apply run must contain at least one item".to_owned(),
            ));
        }

        let now = now_iso_utc();
        let (confirmed_count, paused_count, failed_count) = summarize_apply_items(items);
        let initial_status = if items.iter().any(|i| i.status == ApplyItemStatus::Pending) {
            ApplyRunStatus::Queued
        } else if paused_count > 0 {
            ApplyRunStatus::Paused
        } else if failed_count == items.len() {
            ApplyRunStatus::Failed
        } else {
            ApplyRunStatus::Completed
        };

        self.run(async {
            let run_model = apply_run::ActiveModel {
                id: Set(clean_run_id.to_owned()),
                mode: Set(mode.as_str().to_owned()),
                status: Set(initial_status.as_str().to_owned()),
                total_items: Set(i64::try_from(items.len()).unwrap_or(i64::MAX)),
                confirmed_count: Set(i64::try_from(confirmed_count).unwrap_or(i64::MAX)),
                paused_count: Set(i64::try_from(paused_count).unwrap_or(i64::MAX)),
                failed_count: Set(i64::try_from(failed_count).unwrap_or(i64::MAX)),
                created_at: Set(now.clone()),
                updated_at: Set(now.clone()),
            };
            apply_run::Entity::insert(run_model).exec(&self.db).await?;

            for item in items {
                let missing_json =
                    serde_json::to_string(&item.missing_questions).map_err(StoreError::Json)?;
                let item_updated = if item.updated_at.trim().is_empty() {
                    now.clone()
                } else {
                    item.updated_at.trim().to_owned()
                };
                let item_model = apply_run_item::ActiveModel {
                    id: Set(item.id.clone()),
                    run_id: Set(clean_run_id.to_owned()),
                    opportunity_id: Set(item.opportunity_id.clone()),
                    ats: Set(item.ats.clone()),
                    apply_url: Set(item.apply_url.clone()),
                    resume_path: Set(item.resume_path.clone()),
                    status: Set(item.status.as_str().to_owned()),
                    missing_questions_json: Set(missing_json),
                    provided_code: Set(item.provided_code.clone()),
                    confirmation_url: Set(item.confirmation_url.clone()),
                    last_message: Set(item.last_message.clone()),
                    updated_at: Set(item_updated),
                };
                apply_run_item::Entity::insert(item_model)
                    .exec(&self.db)
                    .await?;
            }
            Ok::<_, StoreError>(())
        })?;

        self.get_apply_run(clean_run_id)
    }

    /// Lists all local-only browser apply runs newest-first, each hydrated with its ordered items.
    pub fn list_apply_runs(&self) -> Result<Vec<ApplyRunWithItems>, StoreError> {
        let (runs, all_items, all_opps) = self.run(async {
            let runs = apply_run::Entity::find()
                .order_by_desc(apply_run::Column::CreatedAt)
                .order_by_desc(apply_run::Column::Id)
                .all(&self.db)
                .await?;
            let items = apply_run_item::Entity::find()
                .order_by_asc(apply_run_item::Column::Id)
                .all(&self.db)
                .await?;
            let opps = opportunity::Entity::find().all(&self.db).await?;
            Ok::<_, StoreError>((runs, items, opps))
        })?;

        let opp_meta: BTreeMap<String, (String, String)> = all_opps
            .into_iter()
            .map(|o| (o.id, (o.company_name, o.role)))
            .collect();

        let mut items_by_run: BTreeMap<String, Vec<ApplyRunItem>> = BTreeMap::new();
        for row in all_items {
            let (company, role) = opp_meta
                .get(&row.opportunity_id)
                .cloned()
                .unwrap_or_default();
            let decoded = decode_apply_run_item(row, company, role)?;
            items_by_run
                .entry(decoded.run_id.clone())
                .or_default()
                .push(decoded);
        }

        let mut out = Vec::with_capacity(runs.len());
        for run_row in runs {
            let items = items_by_run.remove(&run_row.id).unwrap_or_default();
            out.push(ApplyRunWithItems {
                run: decode_apply_run(run_row)?,
                items,
            });
        }
        Ok(out)
    }

    /// Loads a single browser apply run with all of its items (`ApplyRunNotFound` if absent).
    pub fn get_apply_run(&self, run_id: &str) -> Result<ApplyRunWithItems, StoreError> {
        let (run_opt, item_rows, opps) = self.run(async {
            let run = apply_run::Entity::find_by_id(run_id).one(&self.db).await?;
            let items = if run.is_some() {
                apply_run_item::Entity::find()
                    .filter(apply_run_item::Column::RunId.eq(run_id))
                    .order_by_asc(apply_run_item::Column::Id)
                    .all(&self.db)
                    .await?
            } else {
                Vec::new()
            };
            let opps = if run.is_some() {
                opportunity::Entity::find().all(&self.db).await?
            } else {
                Vec::new()
            };
            Ok::<_, StoreError>((run, items, opps))
        })?;

        let Some(run_row) = run_opt else {
            return Err(StoreError::ApplyRunNotFound(run_id.to_owned()));
        };

        let opp_meta: BTreeMap<String, (String, String)> = opps
            .into_iter()
            .map(|o| (o.id, (o.company_name, o.role)))
            .collect();

        let mut items = Vec::with_capacity(item_rows.len());
        for row in item_rows {
            let (company, role) = opp_meta
                .get(&row.opportunity_id)
                .cloned()
                .unwrap_or_default();
            items.push(decode_apply_run_item(row, company, role)?);
        }

        Ok(ApplyRunWithItems {
            run: decode_apply_run(run_row)?,
            items,
        })
    }

    /// Maps each opportunity still owned by an apply run item to that run's id.
    pub fn apply_run_holds(&self) -> Result<BTreeMap<String, String>, StoreError> {
        let rows = self.run(apply_run_item::Entity::find().all(&self.db))?;
        let mut holds = BTreeMap::new();
        for row in rows {
            if ApplyItemStatus::parse(&row.status)?.holds_opportunity() {
                holds.insert(row.opportunity_id, row.run_id);
            }
        }
        Ok(holds)
    }

    /// Stores a human-supplied email security code on a paused `apply_run_items` row.
    pub fn set_apply_item_code(
        &mut self,
        run_id: &str,
        item_id: &str,
        code: &str,
    ) -> Result<ApplyRunWithItems, StoreError> {
        let trimmed = code.trim();
        if trimmed.len() < 4
            || trimmed.len() > 12
            || !trimmed.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(StoreError::InvalidApplyRun(
                "code must be 4 to 12 ASCII alphanumeric characters".to_owned(),
            ));
        }

        let now = now_iso_utc();
        self.run(async {
            let run = apply_run::Entity::find_by_id(run_id).one(&self.db).await?;
            if run.is_none() {
                return Err(StoreError::ApplyRunNotFound(run_id.to_owned()));
            }
            let item = apply_run_item::Entity::find()
                .filter(apply_run_item::Column::RunId.eq(run_id))
                .filter(apply_run_item::Column::Id.eq(item_id))
                .one(&self.db)
                .await?;
            let Some(item_row) = item else {
                return Err(StoreError::ApplyRunItemNotFound {
                    run_id: run_id.to_owned(),
                    item_id: item_id.to_owned(),
                });
            };
            let mut active: apply_run_item::ActiveModel = item_row.into();
            active.provided_code = Set(Some(trimmed.to_owned()));
            active.last_message = Set("Security code provided; ready to resume.".to_owned());
            active.updated_at = Set(now.clone());
            let _ = active.update(&self.db).await?;

            let _ = apply_run::Entity::update_many()
                .col_expr(apply_run::Column::UpdatedAt, Expr::value(now))
                .filter(apply_run::Column::Id.eq(run_id))
                .exec(&self.db)
                .await?;
            Ok::<_, StoreError>(())
        })?;

        self.get_apply_run(run_id)
    }

    /// Cancels a browser apply run and marks all non-terminal (`pending` / `running` / paused)
    /// items as `cancelled`.
    pub fn cancel_apply_run(&mut self, run_id: &str) -> Result<ApplyRunWithItems, StoreError> {
        let now = now_iso_utc();
        self.run(async {
            let run_opt = apply_run::Entity::find_by_id(run_id).one(&self.db).await?;
            let Some(run_row) = run_opt else {
                return Err(StoreError::ApplyRunNotFound(run_id.to_owned()));
            };
            let items = apply_run_item::Entity::find()
                .filter(apply_run_item::Column::RunId.eq(run_id))
                .all(&self.db)
                .await?;

            let mut confirmed = 0_usize;
            let mut failed = 0_usize;
            for item_row in items {
                let st = ApplyItemStatus::parse(&item_row.status)?;
                if matches!(
                    st,
                    ApplyItemStatus::Pending
                        | ApplyItemStatus::Running
                        | ApplyItemStatus::DryRunReady
                        | ApplyItemStatus::CodeRequired
                        | ApplyItemStatus::NeedsInput
                        | ApplyItemStatus::BotCheck
                ) {
                    let mut active: apply_run_item::ActiveModel = item_row.into();
                    active.status = Set(ApplyItemStatus::Cancelled.as_str().to_owned());
                    active.provided_code = Set(None);
                    active.last_message = Set("Cancelled by user.".to_owned());
                    active.updated_at = Set(now.clone());
                    let _ = active.update(&self.db).await?;
                } else {
                    if st == ApplyItemStatus::Confirmed {
                        confirmed += 1;
                    }
                    if st.is_failed() {
                        failed += 1;
                    }
                }
            }

            let mut active_run: apply_run::ActiveModel = run_row.into();
            active_run.status = Set(ApplyRunStatus::Cancelled.as_str().to_owned());
            active_run.confirmed_count = Set(i64::try_from(confirmed).unwrap_or(i64::MAX));
            active_run.paused_count = Set(0);
            active_run.failed_count = Set(i64::try_from(failed).unwrap_or(i64::MAX));
            active_run.updated_at = Set(now);
            let _ = active_run.update(&self.db).await?;
            Ok::<_, StoreError>(())
        })?;

        self.get_apply_run(run_id)
    }

    /// Updates the status of an existing browser apply run and recomputes item summary counters.
    pub fn update_apply_run_status(
        &mut self,
        run_id: &str,
        status: ApplyRunStatus,
    ) -> Result<ApplyRunWithItems, StoreError> {
        let now = now_iso_utc();
        self.run(async {
            let run_opt = apply_run::Entity::find_by_id(run_id).one(&self.db).await?;
            let Some(run_row) = run_opt else {
                return Err(StoreError::ApplyRunNotFound(run_id.to_owned()));
            };
            let item_rows = apply_run_item::Entity::find()
                .filter(apply_run_item::Column::RunId.eq(run_id))
                .all(&self.db)
                .await?;

            let mut confirmed = 0_usize;
            let mut paused = 0_usize;
            let mut failed = 0_usize;
            for item_row in &item_rows {
                let st = ApplyItemStatus::parse(&item_row.status)?;
                if st == ApplyItemStatus::Confirmed {
                    confirmed += 1;
                }
                if st.is_paused() {
                    paused += 1;
                }
                if st.is_failed() {
                    failed += 1;
                }
            }

            let mut active_run: apply_run::ActiveModel = run_row.into();
            active_run.status = Set(status.as_str().to_owned());
            active_run.total_items = Set(i64::try_from(item_rows.len()).unwrap_or(i64::MAX));
            active_run.confirmed_count = Set(i64::try_from(confirmed).unwrap_or(i64::MAX));
            active_run.paused_count = Set(i64::try_from(paused).unwrap_or(i64::MAX));
            active_run.failed_count = Set(i64::try_from(failed).unwrap_or(i64::MAX));
            active_run.updated_at = Set(now);
            let _ = active_run.update(&self.db).await?;
            Ok::<_, StoreError>(())
        })?;

        self.get_apply_run(run_id)
    }

    /// Updates a single `apply_run_items` row and refreshes its parent run counters.
    pub fn update_apply_item(
        &mut self,
        run_id: &str,
        item_id: &str,
        update: &ApplyItemUpdate,
    ) -> Result<ApplyRunWithItems, StoreError> {
        let now = now_iso_utc();
        let missing_json = match update.missing_questions.as_ref() {
            Some(qs) => Some(serde_json::to_string(qs).map_err(StoreError::Json)?),
            None => None,
        };

        self.run(async {
            let run_opt = apply_run::Entity::find_by_id(run_id).one(&self.db).await?;
            let Some(run_row) = run_opt else {
                return Err(StoreError::ApplyRunNotFound(run_id.to_owned()));
            };
            let item_opt = apply_run_item::Entity::find()
                .filter(apply_run_item::Column::RunId.eq(run_id))
                .filter(apply_run_item::Column::Id.eq(item_id))
                .one(&self.db)
                .await?;
            let Some(item_row) = item_opt else {
                return Err(StoreError::ApplyRunItemNotFound {
                    run_id: run_id.to_owned(),
                    item_id: item_id.to_owned(),
                });
            };

            let mut active: apply_run_item::ActiveModel = item_row.into();
            active.status = Set(update.status.as_str().to_owned());
            if let Some(json_str) = missing_json {
                active.missing_questions_json = Set(json_str);
            }
            if let Some(ref url) = update.confirmation_url {
                active.confirmation_url = Set(Some(url.clone()));
            }
            if update.clear_provided_code {
                active.provided_code = Set(None);
            }
            active.last_message = Set(update.last_message.clone());
            active.updated_at = Set(now.clone());
            let _ = active.update(&self.db).await?;

            let all_items = apply_run_item::Entity::find()
                .filter(apply_run_item::Column::RunId.eq(run_id))
                .all(&self.db)
                .await?;

            let mut confirmed = 0_usize;
            let mut paused = 0_usize;
            let mut failed = 0_usize;
            let mut pending_or_running = 0_usize;
            for r in &all_items {
                let st = ApplyItemStatus::parse(&r.status)?;
                if st == ApplyItemStatus::Confirmed {
                    confirmed += 1;
                }
                if st.is_paused() {
                    paused += 1;
                }
                if st.is_failed() {
                    failed += 1;
                }
                if matches!(st, ApplyItemStatus::Pending | ApplyItemStatus::Running) {
                    pending_or_running += 1;
                }
            }

            let derived_run_status = if pending_or_running > 0 {
                ApplyRunStatus::Running
            } else if paused > 0 {
                ApplyRunStatus::Paused
            } else if failed > 0 && confirmed == 0 && failed == all_items.len() {
                ApplyRunStatus::Failed
            } else {
                ApplyRunStatus::Completed
            };

            let mut active_run: apply_run::ActiveModel = run_row.into();
            active_run.status = Set(derived_run_status.as_str().to_owned());
            active_run.total_items = Set(i64::try_from(all_items.len()).unwrap_or(i64::MAX));
            active_run.confirmed_count = Set(i64::try_from(confirmed).unwrap_or(i64::MAX));
            active_run.paused_count = Set(i64::try_from(paused).unwrap_or(i64::MAX));
            active_run.failed_count = Set(i64::try_from(failed).unwrap_or(i64::MAX));
            active_run.updated_at = Set(now);
            let _ = active_run.update(&self.db).await?;
            Ok::<_, StoreError>(())
        })?;

        self.get_apply_run(run_id)
    }

    /// Inserts or updates a unified recruiter thread and its messages in SQLite.
    pub fn upsert_recruiter_thread(&mut self, thread: &RecruiterThread) -> Result<(), StoreError> {
        let channel_str = serde_json::to_string(&thread.channel).map_err(StoreError::Json)?;
        self.run(async {
            let existing = recruiter_thread::Entity::find_by_id(&thread.thread_id)
                .one(&self.db)
                .await?;
            let effective_opp_id = thread
                .opportunity_id
                .as_ref()
                .map(|id| id.as_str().to_owned())
                .or_else(|| existing.and_then(|e| e.opportunity_id));

            let model = recruiter_thread::ActiveModel {
                thread_id: Set(thread.thread_id.clone()),
                company_slug: Set(thread.company_slug.as_str().to_owned()),
                opportunity_id: Set(effective_opp_id),
                channel: Set(channel_str),
                counterpart_label: Set(thread.counterpart_label.clone()),
            };
            let on_conflict = OnConflict::column(recruiter_thread::Column::ThreadId)
                .update_columns([
                    recruiter_thread::Column::CompanySlug,
                    recruiter_thread::Column::OpportunityId,
                    recruiter_thread::Column::Channel,
                    recruiter_thread::Column::CounterpartLabel,
                ])
                .to_owned();
            recruiter_thread::Entity::insert(model)
                .on_conflict(on_conflict)
                .exec(&self.db)
                .await?;
            Ok::<_, StoreError>(())
        })?;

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
        let channel_json = serde_json::to_string(&msg.channel).map_err(StoreError::Json)?;
        let direction_json = serde_json::to_string(&msg.direction).map_err(StoreError::Json)?;
        let approval_json = serde_json::to_string(&msg.approval_state).map_err(StoreError::Json)?;

        self.run(async {
            let thread_exists = recruiter_thread::Entity::find_by_id(thread_id)
                .one(&self.db)
                .await?;
            if thread_exists.is_none() {
                return Err(StoreError::ThreadNotFound(thread_id.to_owned()));
            }

            let existing_seq = recruiter_message::Entity::find_by_id(&msg.id)
                .one(&self.db)
                .await?
                .map(|m| m.seq);

            let seq = match existing_seq {
                Some(s) => s,
                None => {
                    recruiter_message::Entity::find()
                        .filter(recruiter_message::Column::ThreadId.eq(thread_id))
                        .order_by_desc(recruiter_message::Column::Seq)
                        .one(&self.db)
                        .await?
                        .map_or(0, |m| m.seq)
                        + 1
                }
            };

            let model = recruiter_message::ActiveModel {
                id: Set(msg.id.clone()),
                thread_id: Set(thread_id.to_owned()),
                company_slug: Set(msg.company_slug.as_str().to_owned()),
                opportunity_id: Set(msg.opportunity_id.as_ref().map(|id| id.as_str().to_owned())),
                sender_label: Set(msg.sender_label.clone()),
                channel: Set(channel_json),
                direction: Set(direction_json),
                subject: Set(msg.subject.clone()),
                body: Set(msg.body.clone()),
                timestamp: Set(msg.timestamp.clone()),
                approval_state_json: Set(approval_json),
                seq: Set(seq),
            };
            let on_conflict = OnConflict::column(recruiter_message::Column::Id)
                .update_columns([
                    recruiter_message::Column::CompanySlug,
                    recruiter_message::Column::OpportunityId,
                    recruiter_message::Column::SenderLabel,
                    recruiter_message::Column::Channel,
                    recruiter_message::Column::Direction,
                    recruiter_message::Column::Subject,
                    recruiter_message::Column::Body,
                    recruiter_message::Column::Timestamp,
                    recruiter_message::Column::ApprovalStateJson,
                ])
                .to_owned();
            recruiter_message::Entity::insert(model)
                .on_conflict(on_conflict)
                .exec(&self.db)
                .await?;
            Ok(())
        })
    }

    /// Updates the `ReplyApprovalState` of a persisted recruiter message.
    pub fn update_recruiter_message_state(
        &mut self,
        thread_id: &str,
        message_id: &str,
        state: &ReplyApprovalState,
    ) -> Result<(), StoreError> {
        let approval_json = serde_json::to_string(state).map_err(StoreError::Json)?;
        let res = self.run(
            recruiter_message::Entity::update_many()
                .col_expr(
                    recruiter_message::Column::ApprovalStateJson,
                    Expr::value(approval_json),
                )
                .filter(recruiter_message::Column::ThreadId.eq(thread_id))
                .filter(recruiter_message::Column::Id.eq(message_id))
                .exec(&self.db),
        )?;
        if res.rows_affected == 0 {
            return Err(StoreError::MessageNotFound {
                thread_id: thread_id.to_owned(),
                message_id: message_id.to_owned(),
            });
        }
        Ok(())
    }

    /// Fetches a unified recruiter thread and all its messages in chronological sequence order.
    pub fn get_recruiter_thread(&self, thread_id: &str) -> Result<RecruiterThread, StoreError> {
        let found = self.run(recruiter_thread::Entity::find_by_id(thread_id).one(&self.db))?;
        let Some(row) = found else {
            return Err(StoreError::ThreadNotFound(thread_id.to_owned()));
        };

        let company_slug = CompanySlug::parse(row.company_slug).map_err(StoreError::Domain)?;
        let opportunity_id = match row.opportunity_id {
            Some(raw) => Some(OpportunityId::parse(raw).map_err(StoreError::Domain)?),
            None => None,
        };
        let channel: CommunicationChannel =
            serde_json::from_str(&row.channel).map_err(StoreError::Json)?;
        let messages = self.list_messages_for_thread(&row.thread_id)?;

        Ok(RecruiterThread {
            thread_id: row.thread_id,
            company_slug,
            opportunity_id,
            channel,
            counterpart_label: row.counterpart_label,
            messages,
        })
    }

    /// Lists all persisted recruiter threads across Email and LinkedIn channels.
    pub fn list_recruiter_threads(&self) -> Result<Vec<RecruiterThread>, StoreError> {
        let rows = self.run(
            recruiter_thread::Entity::find()
                .order_by_asc(recruiter_thread::Column::CompanySlug)
                .order_by_asc(recruiter_thread::Column::ThreadId)
                .all(&self.db),
        )?;

        let mut threads = Vec::with_capacity(rows.len());
        for row in rows {
            let company_slug = CompanySlug::parse(row.company_slug).map_err(StoreError::Domain)?;
            let opportunity_id = match row.opportunity_id {
                Some(raw) => Some(OpportunityId::parse(raw).map_err(StoreError::Domain)?),
                None => None,
            };
            let channel: CommunicationChannel =
                serde_json::from_str(&row.channel).map_err(StoreError::Json)?;
            let messages = self.list_messages_for_thread(&row.thread_id)?;
            threads.push(RecruiterThread {
                thread_id: row.thread_id,
                company_slug,
                opportunity_id,
                channel,
                counterpart_label: row.counterpart_label,
                messages,
            });
        }
        Ok(threads)
    }

    fn list_messages_for_thread(
        &self,
        thread_id: &str,
    ) -> Result<Vec<RecruiterMessage>, StoreError> {
        let rows = self.run(
            recruiter_message::Entity::find()
                .filter(recruiter_message::Column::ThreadId.eq(thread_id))
                .order_by_asc(recruiter_message::Column::Seq)
                .all(&self.db),
        )?;

        let mut messages = Vec::with_capacity(rows.len());
        for row in rows {
            let company_slug = CompanySlug::parse(row.company_slug).map_err(StoreError::Domain)?;
            let opportunity_id = match row.opportunity_id {
                Some(raw) => Some(OpportunityId::parse(raw).map_err(StoreError::Domain)?),
                None => None,
            };
            let channel: CommunicationChannel =
                serde_json::from_str(&row.channel).map_err(StoreError::Json)?;
            let direction: MessageDirection =
                serde_json::from_str(&row.direction).map_err(StoreError::Json)?;
            let approval_state: ReplyApprovalState =
                serde_json::from_str(&row.approval_state_json).map_err(StoreError::Json)?;

            messages.push(RecruiterMessage {
                id: row.id,
                company_slug,
                opportunity_id,
                sender_label: row.sender_label,
                channel,
                direction,
                subject: row.subject,
                body: row.body,
                timestamp: row.timestamp,
                approval_state,
            });
        }
        Ok(messages)
    }

    pub fn list_email_events(
        &self,
        company: &CompanySlug,
    ) -> Result<Vec<EmailEventRecord>, StoreError> {
        let rows = self.run(
            email_event::Entity::find()
                .filter(email_event::Column::CompanySlug.eq(company.as_str()))
                .order_by_desc(email_event::Column::ReceivedAtEpoch)
                .order_by_desc(email_event::Column::Id)
                .all(&self.db),
        )?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let opportunity_id = match row.opportunity_id {
                Some(raw) => Some(OpportunityId::parse(raw).map_err(StoreError::Domain)?),
                None => None,
            };
            let company_slug = CompanySlug::parse(row.company_slug).map_err(StoreError::Domain)?;
            let event: EmailEvent =
                serde_json::from_str(&row.payload_json).map_err(StoreError::Json)?;
            out.push(EmailEventRecord {
                opportunity_id,
                company_slug,
                received_at_epoch: u64::try_from(row.received_at_epoch).unwrap_or(0),
                event,
            });
        }
        Ok(out)
    }

    pub fn upsert_interview_pack(&mut self, pack: &InterviewPack) -> Result<(), StoreError> {
        let topics_json = serde_json::to_string(&pack.prep_topics).map_err(StoreError::Json)?;
        let model = interview_pack::ActiveModel {
            opportunity_id: Set(pack.opportunity_id.as_str().to_owned()),
            company_slug: Set(pack.company_slug.as_str().to_owned()),
            resume_artifact: Set(pack.resume_artifact.clone()),
            jd_summary: Set(pack.jd_summary.clone()),
            company_brief: Set(pack.company_brief.clone()),
            prep_topics_json: Set(topics_json),
        };
        let on_conflict = OnConflict::column(interview_pack::Column::OpportunityId)
            .update_columns([
                interview_pack::Column::CompanySlug,
                interview_pack::Column::ResumeArtifact,
                interview_pack::Column::JdSummary,
                interview_pack::Column::CompanyBrief,
                interview_pack::Column::PrepTopicsJson,
            ])
            .to_owned();
        self.run(
            interview_pack::Entity::insert(model)
                .on_conflict(on_conflict)
                .exec(&self.db),
        )?;
        Ok(())
    }

    pub fn get_interview_pack(&self, opp_id: &OpportunityId) -> Result<InterviewPack, StoreError> {
        let found = self.run(interview_pack::Entity::find_by_id(opp_id.as_str()).one(&self.db))?;
        match found {
            Some(row) => decode_interview_pack(row),
            None => Err(StoreError::NotFound(opp_id.clone())),
        }
    }

    /// Lists all persisted interview preparation packs ordered by opportunity ID.
    pub fn list_interview_packs(&self) -> Result<Vec<InterviewPack>, StoreError> {
        let rows = self.run(
            interview_pack::Entity::find()
                .order_by_asc(interview_pack::Column::OpportunityId)
                .all(&self.db),
        )?;
        let mut packs = Vec::with_capacity(rows.len());
        for row in rows {
            packs.push(decode_interview_pack(row)?);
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
        today: &CalendarDate,
    ) -> Result<PipelineStats, StoreError> {
        let apps = self.list_opportunities()?;
        Ok(compute_pipeline_stats(
            &apps,
            daily_goal,
            campaign_name,
            updated_at,
            today,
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

        let today = CAMPAIGN_TIME_ZONE
            .date_of_utc_timestamp(updated_at)
            .map_err(StoreError::Domain)?;
        let stats = compute_pipeline_stats(&apps, daily_goal, campaign_name, updated_at, &today);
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
        let today = CAMPAIGN_TIME_ZONE
            .date_of_utc_timestamp(updated_at)
            .map_err(StoreError::Domain)?;
        let stats = compute_pipeline_stats(
            &opportunities,
            daily_goal,
            campaign_name,
            updated_at,
            &today,
        );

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
        let mut query = browser_script::Entity::find();
        if matches!(filter, BrowserScriptFilter::Enabled) {
            query = query.filter(browser_script::Column::Enabled.eq(1_i64));
        }
        let rows = self.run(
            query
                .order_by_desc(browser_script::Column::UpdatedAt)
                .order_by_asc(browser_script::Column::Id)
                .all(&self.db),
        )?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(decode_browser_script(row)?);
        }
        Ok(out)
    }

    /// Inserts or replaces a userscript. The reserved attention-mask id keeps the
    /// canonical script and records only whether that mask is enabled.
    pub fn upsert_browser_script(
        &mut self,
        input: &NewBrowserScript,
    ) -> Result<BrowserScript, StoreError> {
        let input = input.clone().canonicalize_builtin();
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

        let enabled: i64 = i64::from(input.enabled);
        self.run(async {
            let existing_created = browser_script::Entity::find_by_id(&id)
                .one(&self.db)
                .await?
                .map(|m| m.created_at);
            let created_at = existing_created.unwrap_or_else(|| now.clone());

            let model = browser_script::ActiveModel {
                id: Set(id.clone()),
                name: Set(name.to_owned()),
                language: Set(input.language.as_str().to_owned()),
                source: Set(input.source.clone()),
                enabled: Set(enabled),
                match_pattern: Set(match_pattern),
                created_at: Set(created_at),
                updated_at: Set(now),
            };
            let on_conflict = OnConflict::column(browser_script::Column::Id)
                .update_columns([
                    browser_script::Column::Name,
                    browser_script::Column::Language,
                    browser_script::Column::Source,
                    browser_script::Column::Enabled,
                    browser_script::Column::MatchPattern,
                    browser_script::Column::UpdatedAt,
                ])
                .to_owned();
            browser_script::Entity::insert(model)
                .on_conflict(on_conflict)
                .exec(&self.db)
                .await?;
            Ok::<_, StoreError>(())
        })?;

        self.get_browser_script(&id)
    }

    pub fn get_browser_script(&self, id: &str) -> Result<BrowserScript, StoreError> {
        let found = self.run(browser_script::Entity::find_by_id(id).one(&self.db))?;
        match found {
            Some(row) => decode_browser_script(row),
            None => Err(StoreError::BrowserScriptNotFound(id.to_owned())),
        }
    }

    pub fn delete_browser_script(&mut self, id: &str) -> Result<(), StoreError> {
        if id == BUILTIN_BROWSER_SCRIPT_ID {
            return Err(StoreError::Backend(
                "the built-in document-start script cannot be deleted".to_owned(),
            ));
        }
        let res = self.run(browser_script::Entity::delete_by_id(id).exec(&self.db))?;
        if res.rows_affected == 0 {
            return Err(StoreError::BrowserScriptNotFound(id.to_owned()));
        }
        Ok(())
    }
}

fn decode_opportunity_model(row: opportunity::Model) -> Result<Opportunity, StoreError> {
    let id = OpportunityId::parse(row.id).map_err(StoreError::Domain)?;
    let company_slug = CompanySlug::parse(row.company_slug).map_err(StoreError::Domain)?;
    let ats = AtsPlatform::parse(&row.ats).map_err(StoreError::Domain)?;
    let track = RoleTrack::parse(&row.track).map_err(StoreError::Domain)?;
    let kind: OpportunityKind = serde_json::from_str(&row.kind_json).map_err(StoreError::Json)?;
    let status = ApplicationStatus::parse_tracker_str(&row.status).map_err(StoreError::Domain)?;
    let submitted_via = SubmittedVia::parse(&row.submitted_via).map_err(StoreError::Domain)?;

    Ok(Opportunity {
        id,
        company_slug,
        company_name: row.company_name,
        role: row.role,
        req_id: row.req_id,
        ats,
        track,
        kind,
        location: row.location,
        remote_eligible: row.remote_eligible != 0,
        resume: row.resume,
        url: row.url,
        wave: row.wave,
        status,
        applied_date: row.applied_date,
        submitted_via,
        notes: row.notes,
    })
}

fn decode_interview_pack(row: interview_pack::Model) -> Result<InterviewPack, StoreError> {
    let opportunity_id = OpportunityId::parse(row.opportunity_id).map_err(StoreError::Domain)?;
    let company_slug = CompanySlug::parse(row.company_slug).map_err(StoreError::Domain)?;
    let prep_topics: Vec<String> =
        serde_json::from_str(&row.prep_topics_json).map_err(StoreError::Json)?;
    Ok(InterviewPack {
        opportunity_id,
        company_slug,
        resume_artifact: row.resume_artifact,
        jd_summary: row.jd_summary,
        company_brief: row.company_brief,
        prep_topics,
    })
}

fn decode_browser_script(row: browser_script::Model) -> Result<BrowserScript, StoreError> {
    Ok(BrowserScript {
        id: row.id,
        name: row.name,
        language: BrowserScriptLanguage::parse(&row.language)?,
        source: row.source,
        enabled: row.enabled != 0,
        match_pattern: row.match_pattern,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn summarize_apply_items(items: &[ApplyRunItem]) -> (usize, usize, usize) {
    let mut confirmed = 0_usize;
    let mut paused = 0_usize;
    let mut failed = 0_usize;
    for item in items {
        if item.status == ApplyItemStatus::Confirmed {
            confirmed += 1;
        }
        if item.status.is_paused() {
            paused += 1;
        }
        if item.status.is_failed() {
            failed += 1;
        }
    }
    (confirmed, paused, failed)
}

fn decode_apply_run(row: apply_run::Model) -> Result<ApplyRun, StoreError> {
    Ok(ApplyRun {
        id: row.id,
        mode: ApplyMode::parse(&row.mode)?,
        status: ApplyRunStatus::parse(&row.status)?,
        total_items: usize::try_from(row.total_items).unwrap_or(0),
        confirmed_count: usize::try_from(row.confirmed_count).unwrap_or(0),
        paused_count: usize::try_from(row.paused_count).unwrap_or(0),
        failed_count: usize::try_from(row.failed_count).unwrap_or(0),
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn decode_apply_run_item(
    row: apply_run_item::Model,
    company: String,
    role: String,
) -> Result<ApplyRunItem, StoreError> {
    let missing_questions: Vec<String> = if row.missing_questions_json.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&row.missing_questions_json).map_err(StoreError::Json)?
    };
    Ok(ApplyRunItem {
        id: row.id,
        run_id: row.run_id,
        opportunity_id: row.opportunity_id,
        company,
        role,
        ats: row.ats,
        apply_url: row.apply_url,
        resume_path: row.resume_path,
        status: ApplyItemStatus::parse(&row.status)?,
        missing_questions,
        provided_code: row.provided_code,
        confirmation_url: row.confirmation_url,
        last_message: row.last_message,
        updated_at: row.updated_at,
    })
}

fn decode_practice_problem(
    row: practice_problem::Model,
    attempt_count: usize,
    best_passed: usize,
) -> Result<PracticeProblem, StoreError> {
    let difficulty = PracticeDifficulty::parse(&row.difficulty)?;
    let hints: Vec<String> = serde_json::from_str(&row.hints_json).map_err(StoreError::Json)?;
    let test_cases: Vec<PracticeTestCase> =
        serde_json::from_str(&row.test_cases_json).map_err(StoreError::Json)?;
    let total_tests = test_cases.len();
    let solved = total_tests > 0 && best_passed >= total_tests;
    Ok(PracticeProblem {
        id: row.id,
        title: row.title,
        difficulty,
        category: row.category,
        prompt_md: row.prompt_md,
        constraints: row.constraints,
        hints,
        starter_code_python: row.starter_code_python,
        starter_code_rust: row.starter_code_rust,
        starter_code_cpp: row.starter_code_cpp,
        test_cases,
        source_tag: row.source_tag,
        attempt_count,
        best_passed,
        total_tests,
        solved,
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

pub(crate) fn now_iso_utc() -> String {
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

/// Time zone that defines the application campaign day.
pub const CAMPAIGN_TIME_ZONE: CampaignTimeZone = CampaignTimeZone::AmericaPhoenix;

/// Returns the current campaign day in [`CAMPAIGN_TIME_ZONE`].
pub fn campaign_today() -> CalendarDate {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    CAMPAIGN_TIME_ZONE.date_at(secs)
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

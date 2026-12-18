//! Browser apply orchestration wire types: `/api/apply/*`.

use serde::{Deserialize, Serialize};

use crate::error::{WireFamily, WireParseError};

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

    pub fn parse(raw: &str) -> Result<Self, WireParseError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dry_run" => Ok(Self::DryRun),
            "draft_only" => Ok(Self::DraftOnly),
            "submit_verified" => Ok(Self::SubmitVerified),
            other => Err(WireParseError::new(WireFamily::ApplyRun, format!("invalid apply mode '{other}'; expected dry_run, draft_only, or submit_verified"))),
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

    pub fn parse(raw: &str) -> Result<Self, WireParseError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "paused" => Ok(Self::Paused),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            other => Err(WireParseError::new(WireFamily::ApplyRun, format!("invalid apply run status '{other}'; expected queued, running, paused, completed, cancelled, or failed"))),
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

    pub fn parse(raw: &str) -> Result<Self, WireParseError> {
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
            other => Err(WireParseError::new(
                WireFamily::ApplyRun,
                format!("invalid apply item status '{other}'"),
            )),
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

/// Host capabilities reported with `GET /api/apply/runs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyCapabilities {
    pub playwright_available: bool,
    pub python_available: bool,
    pub profile_configured: bool,
    pub verified_answers_count: usize,
    pub resume_dir: String,
    pub supported_ats: Vec<String>,
}

/// `GET /api/apply/runs` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyRunListResponse {
    pub runs: Vec<ApplyRunWithItems>,
    pub capabilities: ApplyCapabilities,
    pub storage_notice: String,
}

/// `POST /api/apply/runs` and `POST /api/apply/review` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyBatchRequest {
    pub opportunity_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ApplyMode>,
    /// Token from `POST /api/apply/review`; required to create a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_token: Option<String>,
}

/// Response carrying one hydrated run: create, start, provide-code and cancel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyRunResponse {
    pub run: ApplyRunWithItems,
    /// Present on `POST /api/apply/runs/{id}/start`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched: Option<bool>,
}

/// `POST /api/apply/runs/{id}/provide-code` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvideCodeRequest {
    pub item_id: String,
    pub code: String,
}

/// One pre-submission role judged by the shared apply gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyVerdict {
    pub opportunity_id: String,
    pub company: String,
    pub role: String,
    pub req_id: String,
    pub ats: String,
    pub url: String,
    pub resume: String,
    pub status: String,
    pub eligible: bool,
    pub resume_verified: bool,
    pub reason: Option<String>,
    pub next_action: Option<String>,
}

/// `GET /api/apply/queue` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyQueueResponse {
    pub today: String,
    pub roles: Vec<ApplyVerdict>,
}

/// `POST /api/apply/review` response. `review_token` is set only when nothing is blocked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyReviewResponse {
    pub mode: ApplyMode,
    pub today: String,
    pub items: Vec<ApplyVerdict>,
    pub blocked_count: usize,
    pub review_token: Option<String>,
}

/// Bitwarden CLI session state reported by `GET /api/apply/vault-status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultSessionStatus {
    Unlocked,
    Locked,
    Unauthenticated,
    Unavailable,
}

impl VaultSessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unlocked => "unlocked",
            Self::Locked => "locked",
            Self::Unauthenticated => "unauthenticated",
            Self::Unavailable => "unavailable",
        }
    }
}

/// `GET /api/apply/vault-status` response. Never carries account identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyVaultStatus {
    pub installed: bool,
    pub status: VaultSessionStatus,
    pub server_url: Option<String>,
    pub hint: String,
    pub unlock_command: String,
    pub supported_ats: Vec<String>,
}

/// `GET /api/apply/profile` response. The profile body is local-only free-form JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApplyProfileResponse {
    pub configured: bool,
    pub profile: serde_json::Value,
}

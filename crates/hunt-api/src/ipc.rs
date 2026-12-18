//! Desktop IPC wire types shared by `hunt-desktop` and the UI.
//!
//! `IpcRequest` is the tagged `{ "command": ..., "payload": ... }` envelope
//! that `HuntDesktopHost::handle_request` accepts, and every command answers
//! with an [`IpcResponse`].

use std::collections::BTreeMap;
use std::path::PathBuf;

use hunt_domain::{CompanySlug, InterviewPack, Opportunity, OpportunityId, RecruiterMessage};
use serde::{Deserialize, Serialize};

/// Structured IPC error payload matching Tauri v2 command error serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcErrorBody {
    pub code: String,
    pub message: String,
}

/// Standard typed envelope returned by every `HuntDesktopHost` IPC command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcResponse<T> {
    pub ok: bool,
    pub data: Option<T>,
    pub error: Option<IpcErrorBody>,
}

impl<T> IpcResponse<T> {
    pub fn ok(data: T) -> Self {
        Self {
            ok: true,
            data: Some(data),
            error: None,
        }
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(IpcErrorBody {
                code: code.into(),
                message: message.into(),
            }),
        }
    }
}

/// Filter parameters for `list_opportunities`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpportunityFilter {
    #[serde(default)]
    pub company_slug: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub track: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Interview pack response bundling typed metadata and rendered Markdown preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterviewPackPayload {
    pub pack: InterviewPack,
    pub markdown: String,
}

/// Policy evaluation result returned by `check_policy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyCheckPayload {
    pub allowed: bool,
    pub company_slug: CompanySlug,
    pub opportunity_id: OpportunityId,
    pub pause_reason: Option<String>,
    pub violation: Option<String>,
}

/// Result returned by `publish_pages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishPagesPayload {
    pub records_exported: usize,
    pub data_dir: PathBuf,
    pub ui_assets_copied: usize,
    pub encrypted_vault_path: Option<PathBuf>,
}

/// Parameters for `publish_pages` (never accepts a raw passphrase; uses env var name only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishPagesParams {
    pub out_dir: PathBuf,
    #[serde(default)]
    pub ui_dir: Option<PathBuf>,
    #[serde(default)]
    pub encrypt_passphrase_env: Option<String>,
    #[serde(default)]
    pub daily_goal: Option<u16>,
    #[serde(default)]
    pub campaign_name: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Result returned by `update_application_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateApplicationStatusPayload {
    pub updated: bool,
    pub application: Opportunity,
}

/// Result returned by `verify_resume_gate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeGatePayload {
    pub filename: String,
    pub page_count: u16,
    pub page_size: String,
    pub sha256: String,
    pub status: String,
    pub defects: Vec<String>,
    pub grounded_claims_only: bool,
}

/// Result returned by `draft_thread_reply` (strictly locked to `ReplyApprovalState::Draft`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftReplyPayload {
    pub thread_id: String,
    pub message_id: String,
    pub approval_state: String,
    pub requires_explicit_human_approval: bool,
    pub auto_send_blocked: bool,
    pub message: RecruiterMessage,
}

/// Allowlisted local sidecar roles supervised by `HuntDesktopHost`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidecarKind {
    HuntMcp,
    AntigravityOrchestrator,
}

/// Launch specification for a supervised local sidecar process. The desktop
/// host validates it against its non-shell allowlist before spawning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarLaunchSpec {
    pub kind: SidecarKind,
    pub executable: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub working_dir: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Tagged IPC request enum matching Tauri v2 `invoke(command, payload)` semantics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", content = "payload", rename_all = "snake_case")]
pub enum IpcRequest {
    GetStats {
        #[serde(default)]
        daily_goal: Option<u16>,
        #[serde(default)]
        campaign_name: Option<String>,
        #[serde(default)]
        updated_at: Option<String>,
    },
    ListOpportunities(#[serde(default)] OpportunityFilter),
    ListContracts,
    ListThreads,
    GetInterviewPack {
        opportunity_id: String,
    },
    GenerateInterviewPack {
        opportunity_id: String,
        #[serde(default)]
        resume_sha256: Option<String>,
        #[serde(default)]
        jd_summary: Option<String>,
    },
    UpdateApplicationStatus {
        opportunity_id: String,
        status: String,
        #[serde(default)]
        notes: Option<String>,
        #[serde(default)]
        applied_date: Option<String>,
    },
    VerifyResumeGate {
        pdf_path: PathBuf,
    },
    CheckPolicy {
        company_slug: String,
        opportunity_id: String,
    },
    DraftThreadReply {
        thread_id: String,
        body: String,
        #[serde(default)]
        subject: Option<String>,
        #[serde(default)]
        created_at: Option<String>,
    },
    ApproveReply {
        thread_id: String,
        #[serde(default)]
        message_id: Option<String>,
        approved_at: String,
    },
    PublishPages(PublishPagesParams),
    SidecarStatus,
    StartSidecar {
        spec: SidecarLaunchSpec,
    },
    StopSidecar,
    ListBrowserScripts,
    UpsertBrowserScript {
        #[serde(default)]
        id: Option<String>,
        name: String,
        language: String,
        source: String,
        #[serde(default = "default_script_enabled")]
        enabled: bool,
        #[serde(default = "default_match_pattern")]
        match_pattern: String,
    },
    DeleteBrowserScript {
        id: String,
    },
    NavigateBrowser {
        url: String,
    },
}

impl IpcRequest {
    /// The `command` tag this request serializes under.
    pub fn command(&self) -> &'static str {
        match self {
            Self::GetStats { .. } => "get_stats",
            Self::ListOpportunities(_) => "list_opportunities",
            Self::ListContracts => "list_contracts",
            Self::ListThreads => "list_threads",
            Self::GetInterviewPack { .. } => "get_interview_pack",
            Self::GenerateInterviewPack { .. } => "generate_interview_pack",
            Self::UpdateApplicationStatus { .. } => "update_application_status",
            Self::VerifyResumeGate { .. } => "verify_resume_gate",
            Self::CheckPolicy { .. } => "check_policy",
            Self::DraftThreadReply { .. } => "draft_thread_reply",
            Self::ApproveReply { .. } => "approve_reply",
            Self::PublishPages(_) => "publish_pages",
            Self::SidecarStatus => "sidecar_status",
            Self::StartSidecar { .. } => "start_sidecar",
            Self::StopSidecar => "stop_sidecar",
            Self::ListBrowserScripts => "list_browser_scripts",
            Self::UpsertBrowserScript { .. } => "upsert_browser_script",
            Self::DeleteBrowserScript { .. } => "delete_browser_script",
            Self::NavigateBrowser { .. } => "navigate_browser",
        }
    }
}

fn default_script_enabled() -> bool {
    true
}

fn default_match_pattern() -> String {
    "*".to_owned()
}

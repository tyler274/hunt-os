#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use hunt_ats::{
    inspect_pdf_file, verify_one_page_resume, ResumeArtifactReport, ResumeGateError,
    ResumeVerificationError, MIN_RESUME_EXTRACTED_CHARS,
};
use hunt_comms::{
    generate_interview_pack, render_interview_pack_markdown, CommsError, ReplyDispatcher,
};
use hunt_domain::{
    ApplicationStatus, CompanySlug, DomainError, FactGraph, InterviewPack, MessageDirection,
    Opportunity, OpportunityId, PolicyViolation, RecruiterMessage, RecruiterThread,
    ReplyApprovalState, RoleTrack,
};
use hunt_store::{
    campaign_today, BrowserScript, BrowserScriptFilter, NewBrowserScript, PipelineStats,
    SqliteStore, StoreError,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::scripts::{self, BuiltinBrowserScript, ScriptError};
use crate::sidecar::{
    SidecarError, SidecarLaunchSpec, SidecarStatusSnapshot, SidecarSupervisor,
    DEFAULT_TELEMETRY_CAPACITY,
};

static DESKTOP_DRAFT_SEQ: AtomicU64 = AtomicU64::new(1);

pub const DEFAULT_DAILY_GOAL: u16 = 100;
pub const DEFAULT_CAMPAIGN_NAME: &str = "Systems, GPU, AI Infra & Health-AI Job Search";
pub const DEFAULT_UPDATED_AT: &str = "2026-12-15T00:00:00Z";

/// Typed IPC host error preserving underlying domain, store, comms, and sidecar causes.
#[derive(Debug, Error)]
pub enum IpcError {
    #[error("invalid IPC argument: {0}")]
    InvalidArgument(String),
    #[error("domain validation error: {0}")]
    Domain(#[from] DomainError),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("communications error: {0}")]
    Comms(#[from] CommsError),
    #[error("resume verification error: {0}")]
    Resume(#[from] ResumeVerificationError),
    #[error("sidecar supervision error: {0}")]
    Sidecar(#[from] SidecarError),
    #[error("filesystem error for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

impl IpcError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidArgument(_) => "INVALID_ARGUMENT",
            Self::Domain(_) => "DOMAIN_ERROR",
            Self::Store(StoreError::PiiDetected(_)) => "PII_DETECTED",
            Self::Store(
                StoreError::NotFound(_)
                | StoreError::ThreadNotFound(_)
                | StoreError::BrowserScriptNotFound(_),
            ) => "NOT_FOUND",
            Self::Store(StoreError::Policy(_)) => "POLICY_BLOCKED",
            Self::Store(_) => "STORE_ERROR",
            Self::Comms(_) => "COMMS_ERROR",
            Self::Resume(_) => "RESUME_VERIFICATION_ERROR",
            Self::Sidecar(_) => "SIDECAR_ERROR",
            Self::Io { .. } => "IO_ERROR",
            Self::Json(_) => "JSON_ERROR",
        }
    }
}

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

    pub fn from_error(err: &IpcError) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(IpcErrorBody {
                code: err.code().to_owned(),
                message: err.to_string(),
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

fn default_script_enabled() -> bool {
    true
}

fn default_match_pattern() -> String {
    "*".to_owned()
}

/// Catalog returned by `list_browser_scripts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BrowserScriptCatalog {
    pub builtin: BuiltinBrowserScript,
    pub scripts: Vec<BrowserScript>,
}

/// Native desktop IPC host owning the local SQLite store and supervised sidecar lifecycle.
#[derive(Debug)]
pub struct HuntDesktopHost {
    store: SqliteStore,
    sidecar: SidecarSupervisor,
}

impl HuntDesktopHost {
    /// Opens a desktop IPC host backed by `db_path` (or `:memory:` when `None`).
    pub fn open(db_path: Option<&Path>) -> Result<Self, IpcError> {
        let store = match db_path {
            Some(path) if path != Path::new(":memory:") => SqliteStore::open(path)?,
            _ => SqliteStore::open_in_memory()?,
        };
        Ok(Self {
            store,
            sidecar: SidecarSupervisor::new(DEFAULT_TELEMETRY_CAPACITY),
        })
    }

    pub fn from_store(store: SqliteStore) -> Self {
        Self {
            store,
            sidecar: SidecarSupervisor::new(DEFAULT_TELEMETRY_CAPACITY),
        }
    }

    pub fn store(&self) -> &SqliteStore {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut SqliteStore {
        &mut self.store
    }

    pub fn sidecar_mut(&mut self) -> &mut SidecarSupervisor {
        &mut self.sidecar
    }

    pub fn get_stats(
        &self,
        daily_goal: Option<u16>,
        campaign_name: Option<&str>,
        updated_at: Option<&str>,
    ) -> Result<PipelineStats, IpcError> {
        let stats = self.store.compute_stats(
            daily_goal.unwrap_or(DEFAULT_DAILY_GOAL),
            campaign_name.unwrap_or(DEFAULT_CAMPAIGN_NAME),
            updated_at.unwrap_or(DEFAULT_UPDATED_AT),
            &campaign_today(),
        )?;
        Ok(stats)
    }

    pub fn list_opportunities(
        &self,
        filter: &OpportunityFilter,
    ) -> Result<Vec<Opportunity>, IpcError> {
        let mut opps = match filter
            .company_slug
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => {
                let slug = CompanySlug::parse(raw)?;
                self.store.list_opportunities_by_company(&slug)?
            }
            None => self.store.list_opportunities()?,
        };

        if let Some(raw_status) = filter
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let status = ApplicationStatus::parse_tracker_str(raw_status)?;
            opps.retain(|o| o.status == status);
        }

        if let Some(raw_track) = filter
            .track
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let track = RoleTrack::parse(raw_track)?;
            opps.retain(|o| o.track == track);
        }

        if let Some(limit) = filter.limit {
            opps.truncate(limit);
        }

        Ok(opps)
    }

    pub fn list_contracts(&self) -> Result<Vec<Opportunity>, IpcError> {
        let opps = self.store.list_opportunities()?;
        Ok(opps
            .into_iter()
            .filter(|o| o.kind.is_contract_b2b())
            .collect())
    }

    pub fn list_threads(&self) -> Result<Vec<RecruiterThread>, IpcError> {
        Ok(self.store.list_recruiter_threads()?)
    }

    pub fn get_interview_pack(
        &self,
        opportunity_id: &str,
    ) -> Result<InterviewPackPayload, IpcError> {
        let opp_id = OpportunityId::parse(opportunity_id)?;
        let pack = self.store.get_interview_pack(&opp_id)?;
        let opp = self.store.get_opportunity(&opp_id).ok();
        let markdown = render_interview_pack_markdown(&pack, opp.as_ref());
        Ok(InterviewPackPayload { pack, markdown })
    }

    /// Generates and persists a fresh fact-grounded `InterviewPack` bound strictly to the
    /// opportunity's stored resume, company, role, track, and notes (zero fabricated metrics).
    pub fn generate_interview_pack(
        &mut self,
        opportunity_id: &str,
        resume_sha256: Option<&str>,
        jd_summary: Option<&str>,
    ) -> Result<InterviewPackPayload, IpcError> {
        let opp_id = OpportunityId::parse(opportunity_id)?;
        let opp = self.store.get_opportunity(&opp_id)?;
        let summary = match jd_summary.map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => explicit.to_owned(),
            None if !opp.notes.trim().is_empty() => format!(
                "{} ({}) — {}. Notes: {}",
                opp.role,
                opp.track.as_str(),
                opp.location,
                opp.notes.trim()
            ),
            None => format!("{} ({}) — {}", opp.role, opp.track.as_str(), opp.location),
        };
        let pack = generate_interview_pack(&opp, resume_sha256, &summary, &FactGraph::default());
        self.store.upsert_interview_pack(&pack)?;
        let markdown = render_interview_pack_markdown(&pack, Some(&opp));
        Ok(InterviewPackPayload { pack, markdown })
    }

    /// Updates an opportunity's status & optional notes while enforcing the zero-PII guard and
    /// preserving any already-set `applied_date`.
    pub fn update_application_status(
        &mut self,
        opportunity_id: &str,
        status_raw: &str,
        notes: Option<&str>,
        applied_date: Option<&str>,
    ) -> Result<UpdateApplicationStatusPayload, IpcError> {
        let opp_id = OpportunityId::parse(opportunity_id)?;
        let next_status = parse_ipc_editable_status(status_raw)?;
        let updated = self.store.update_application_status_and_notes(
            &opp_id,
            next_status,
            notes,
            applied_date,
            &campaign_today(),
        )?;
        Ok(UpdateApplicationStatusPayload {
            updated: true,
            application: updated,
        })
    }

    /// Verifies a local `.pdf` resume artifact through the single-page US Letter ATS-clean gate.
    pub fn verify_resume_gate(&self, pdf_path: &Path) -> Result<ResumeGatePayload, IpcError> {
        if pdf_path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(IpcError::InvalidArgument(
                "pdf_path must not contain parent-directory traversal ('..')".to_owned(),
            ));
        }
        let Some(filename) = pdf_path.file_name().and_then(|n| n.to_str()) else {
            return Err(IpcError::InvalidArgument(
                "pdf_path must name a .pdf file".to_owned(),
            ));
        };
        if !filename.to_ascii_lowercase().ends_with(".pdf") {
            return Err(IpcError::InvalidArgument(
                "pdf_path must have a .pdf extension".to_owned(),
            ));
        }

        let inspection = inspect_pdf_file(pdf_path)?;
        let gate_ok = verify_one_page_resume(&inspection.report).is_ok();
        let defects = collect_ipc_resume_defects(&inspection.report);
        let page_size = format!(
            "{}x{} pts ({})",
            inspection.report.dimensions.width,
            inspection.report.dimensions.height,
            if inspection.report.dimensions.is_us_letter() {
                "US Letter"
            } else {
                "Non-Letter"
            }
        );

        Ok(ResumeGatePayload {
            filename: filename.to_owned(),
            page_count: inspection.report.page_count,
            page_size,
            sha256: inspection.sha256,
            status: if gate_ok { "pass" } else { "fail" }.to_owned(),
            defects,
            grounded_claims_only: true,
        })
    }

    /// Appends an outbound candidate draft strictly in `ReplyApprovalState::Draft`.
    /// Never approves and never auto-sends outbound messages.
    pub fn draft_thread_reply(
        &mut self,
        thread_id: &str,
        body: &str,
        subject: Option<&str>,
        created_at: Option<&str>,
    ) -> Result<DraftReplyPayload, IpcError> {
        let trimmed_body = body.trim();
        if trimmed_body.is_empty() {
            return Err(IpcError::InvalidArgument(
                "draft reply body must be non-empty".to_owned(),
            ));
        }

        let thread = self.store.get_recruiter_thread(thread_id)?;
        let resolved_subject = subject
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                thread
                    .messages
                    .iter()
                    .rev()
                    .find_map(|m| m.subject.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        if s.to_ascii_lowercase().starts_with("re:") {
                            s.to_owned()
                        } else {
                            format!("Re: {s}")
                        }
                    })
            });

        let seq = DESKTOP_DRAFT_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let message_id = format!("desktop-draft-{}-{seq}-{nanos}", thread.messages.len() + 1);
        let timestamp = created_at
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_UPDATED_AT)
            .to_owned();

        let msg = RecruiterMessage {
            id: message_id.clone(),
            company_slug: thread.company_slug,
            opportunity_id: thread.opportunity_id,
            sender_label: "Candidate".to_owned(),
            channel: thread.channel,
            direction: MessageDirection::Outbound,
            subject: resolved_subject,
            body: trimmed_body.to_owned(),
            timestamp,
            approval_state: ReplyApprovalState::Draft,
        };
        self.store.append_recruiter_message(thread_id, &msg)?;

        Ok(DraftReplyPayload {
            thread_id: thread_id.to_owned(),
            message_id,
            approval_state: "draft".to_owned(),
            requires_explicit_human_approval: true,
            auto_send_blocked: true,
            message: msg,
        })
    }

    pub fn check_policy(
        &self,
        company_slug: &str,
        opportunity_id: &str,
    ) -> Result<PolicyCheckPayload, IpcError> {
        let company = CompanySlug::parse(company_slug)?;
        let opp_id = OpportunityId::parse(opportunity_id)?;
        match self
            .store
            .check_submission_policy(&company, &opp_id, &campaign_today())
        {
            Ok(()) => Ok(PolicyCheckPayload {
                allowed: true,
                company_slug: company,
                opportunity_id: opp_id,
                pause_reason: None,
                violation: None,
            }),
            Err(StoreError::Policy(violation)) => {
                let pause_reason = match violation {
                    PolicyViolation::RecruiterLockActive { .. } => "RECRUITER_LOCK",
                    PolicyViolation::RollingCapReached { .. } => "POLICY_CAP_EXCEEDED",
                    PolicyViolation::DuplicateOpportunity { .. } => "DUPLICATE_OPPORTUNITY",
                };
                Ok(PolicyCheckPayload {
                    allowed: false,
                    company_slug: company,
                    opportunity_id: opp_id,
                    pause_reason: Some(pause_reason.to_owned()),
                    violation: Some(violation.to_string()),
                })
            }
            Err(other) => Err(IpcError::Store(other)),
        }
    }

    /// Transitions a `Draft` reply into `Approved` after explicit human UI confirmation.
    /// Never auto-sends outbound messages.
    pub fn approve_reply(
        &mut self,
        thread_id: &str,
        message_id: Option<&str>,
        approved_at: &str,
    ) -> Result<RecruiterMessage, IpcError> {
        let target_msg_id = match message_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => id.to_owned(),
            None => {
                let thread = self.store.get_recruiter_thread(thread_id)?;
                let draft = thread
                    .messages
                    .iter()
                    .rev()
                    .find(|m| matches!(m.approval_state, ReplyApprovalState::Draft))
                    .ok_or_else(|| {
                        IpcError::InvalidArgument(format!(
                            "no Draft message found in thread '{thread_id}'"
                        ))
                    })?;
                draft.id.clone()
            }
        };

        let approved = ReplyDispatcher::approve_reply(
            &mut self.store,
            thread_id,
            &target_msg_id,
            approved_at,
        )?;
        Ok(approved)
    }

    /// Validates all public records through the fail-closed zero-PII gate, writes static JSON +
    /// optional UI bundle, and optionally writes a WebCrypto AES-256-GCM encrypted vault using a
    /// passphrase read strictly from an environment variable.
    pub fn publish_pages(
        &self,
        params: &PublishPagesParams,
    ) -> Result<PublishPagesPayload, IpcError> {
        let passphrase = match params
            .encrypt_passphrase_env
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(var_name) => {
                let val = env::var(var_name).map_err(|err| {
                    IpcError::InvalidArgument(format!(
                        "environment variable {var_name:?} is not set ({err})"
                    ))
                })?;
                if val.is_empty() {
                    return Err(IpcError::InvalidArgument(format!(
                        "environment variable {var_name:?} must be non-empty"
                    )));
                }
                Some(val)
            }
            None => None,
        };

        let daily_goal = params.daily_goal.unwrap_or(DEFAULT_DAILY_GOAL);
        let campaign_name = params
            .campaign_name
            .as_deref()
            .unwrap_or(DEFAULT_CAMPAIGN_NAME);
        let updated_at = params.updated_at.as_deref().unwrap_or(DEFAULT_UPDATED_AT);

        let data_dir = params.out_dir.join("data");
        let report =
            self.store
                .export_public_snapshot(&data_dir, daily_goal, campaign_name, updated_at)?;

        let mut ui_assets_copied = 0_usize;
        if let Some(ref ui_dir) = params.ui_dir {
            if !ui_dir.is_dir() {
                return Err(IpcError::InvalidArgument(format!(
                    "ui_dir '{}' does not exist or is not a directory",
                    ui_dir.display()
                )));
            }
            for asset in ["index.html", "styles.css", "app.js"] {
                let src = ui_dir.join(asset);
                if src.is_file() {
                    let dst = params.out_dir.join(asset);
                    fs::copy(&src, &dst).map_err(|source| IpcError::Io { path: src, source })?;
                    ui_assets_copied += 1;
                }
            }
        }

        let mut encrypted_vault_path = None;
        if let Some(ref secret) = passphrase {
            let vault_path = data_dir.join("encrypted-vault.json");
            let vault_report = self.store.export_encrypted_vault(
                &vault_path,
                secret,
                daily_goal,
                campaign_name,
                updated_at,
            )?;
            encrypted_vault_path = Some(vault_report.output_path);
        }

        Ok(PublishPagesPayload {
            records_exported: report.records_exported,
            data_dir,
            ui_assets_copied,
            encrypted_vault_path,
        })
    }

    pub fn sidecar_status(&mut self) -> SidecarStatusSnapshot {
        self.sidecar.status()
    }

    pub fn start_sidecar(
        &mut self,
        spec: SidecarLaunchSpec,
    ) -> Result<SidecarStatusSnapshot, IpcError> {
        Ok(self.sidecar.start(spec)?)
    }

    pub fn stop_sidecar(&mut self) -> Result<SidecarStatusSnapshot, IpcError> {
        Ok(self.sidecar.stop()?)
    }

    pub fn list_browser_scripts(&self) -> Result<BrowserScriptCatalog, IpcError> {
        let rows = self.store.list_browser_scripts(BrowserScriptFilter::All)?;
        let (builtin, scripts) = scripts::browser_script_catalog(rows);
        Ok(BrowserScriptCatalog { builtin, scripts })
    }

    pub fn upsert_browser_script(
        &mut self,
        input: NewBrowserScript,
    ) -> Result<BrowserScript, IpcError> {
        let input = input.canonicalize_builtin();
        scripts::compile_user_script(input.language, &input.source).map_err(script_ipc_error)?;
        Ok(self.store.upsert_browser_script(&input)?)
    }

    pub fn delete_browser_script(&mut self, id: &str) -> Result<(), IpcError> {
        if id == scripts::BUILTIN_SCRIPT_ID {
            return Err(IpcError::InvalidArgument(
                "the built-in document-start script cannot be deleted".to_owned(),
            ));
        }
        Ok(self.store.delete_browser_script(id)?)
    }

    /// Headless sessions have no webview. The desktop shell navigates through Tauri directly.
    pub fn navigate_browser(&mut self, url: &str) -> Result<(), IpcError> {
        scripts::require_http_url(url).map_err(script_ipc_error)?;
        Err(script_ipc_error(ScriptError::desktop_webview_required()))
    }

    /// Dispatches a serialized `IpcRequest` and returns a uniform JSON `IpcResponse<Value>`.
    pub fn handle_request(&mut self, request: IpcRequest) -> IpcResponse<Value> {
        let res: Result<Value, IpcError> = match request {
            IpcRequest::GetStats {
                daily_goal,
                campaign_name,
                updated_at,
            } => self
                .get_stats(daily_goal, campaign_name.as_deref(), updated_at.as_deref())
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::ListOpportunities(filter) => self
                .list_opportunities(&filter)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::ListContracts => self
                .list_contracts()
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::ListThreads => self
                .list_threads()
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::GetInterviewPack { opportunity_id } => self
                .get_interview_pack(&opportunity_id)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::GenerateInterviewPack {
                opportunity_id,
                resume_sha256,
                jd_summary,
            } => self
                .generate_interview_pack(
                    &opportunity_id,
                    resume_sha256.as_deref(),
                    jd_summary.as_deref(),
                )
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::UpdateApplicationStatus {
                opportunity_id,
                status,
                notes,
                applied_date,
            } => self
                .update_application_status(
                    &opportunity_id,
                    &status,
                    notes.as_deref(),
                    applied_date.as_deref(),
                )
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::VerifyResumeGate { pdf_path } => self
                .verify_resume_gate(&pdf_path)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::CheckPolicy {
                company_slug,
                opportunity_id,
            } => self
                .check_policy(&company_slug, &opportunity_id)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::DraftThreadReply {
                thread_id,
                body,
                subject,
                created_at,
            } => self
                .draft_thread_reply(&thread_id, &body, subject.as_deref(), created_at.as_deref())
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::ApproveReply {
                thread_id,
                message_id,
                approved_at,
            } => self
                .approve_reply(&thread_id, message_id.as_deref(), &approved_at)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::PublishPages(params) => self
                .publish_pages(&params)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::SidecarStatus => {
                let snap = self.sidecar_status();
                serde_json::to_value(snap).map_err(IpcError::Json)
            }
            IpcRequest::StartSidecar { spec } => self
                .start_sidecar(spec)
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::StopSidecar => self
                .stop_sidecar()
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::ListBrowserScripts => self
                .list_browser_scripts()
                .and_then(|v| Ok(serde_json::to_value(v)?)),
            IpcRequest::UpsertBrowserScript {
                id,
                name,
                language,
                source,
                enabled,
                match_pattern,
            } => {
                let language = match hunt_store::BrowserScriptLanguage::parse(&language) {
                    Ok(language) => language,
                    Err(err) => {
                        return IpcResponse::from_error(&IpcError::InvalidArgument(err.to_string()))
                    }
                };
                self.upsert_browser_script(NewBrowserScript {
                    id,
                    name,
                    language,
                    source,
                    enabled,
                    match_pattern,
                })
                .and_then(|v| Ok(serde_json::to_value(v)?))
            }
            IpcRequest::DeleteBrowserScript { id } => self
                .delete_browser_script(&id)
                .map(|()| serde_json::json!({ "deleted": id })),
            IpcRequest::NavigateBrowser { url } => self
                .navigate_browser(&url)
                .map(|()| serde_json::json!({ "url": url })),
        };

        match res {
            Ok(data) => IpcResponse::ok(data),
            Err(err) => IpcResponse::from_error(&err),
        }
    }

    /// Runs a newline-delimited JSON IPC loop over stdin/stdout (used by `--stdio-ipc` harnesses).
    pub fn serve_stdio_ipc<R: BufRead, W: Write>(
        &mut self,
        mut reader: R,
        mut writer: W,
    ) -> Result<(), IpcError> {
        let mut line = String::new();
        loop {
            line.clear();
            let bytes = reader.read_line(&mut line).map_err(|source| IpcError::Io {
                path: PathBuf::from("<stdin>"),
                source,
            })?;
            if bytes == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            let response = match serde_json::from_str::<IpcRequest>(trimmed) {
                Ok(req) => self.handle_request(req),
                Err(err) => IpcResponse::from_error(&IpcError::Json(err)),
            };
            let encoded = serde_json::to_string(&response)?;
            writeln!(writer, "{encoded}").map_err(|source| IpcError::Io {
                path: PathBuf::from("<stdout>"),
                source,
            })?;
            writer.flush().map_err(|source| IpcError::Io {
                path: PathBuf::from("<stdout>"),
                source,
            })?;
        }
        Ok(())
    }
}

fn script_ipc_error(err: ScriptError) -> IpcError {
    IpcError::InvalidArgument(err.to_string())
}

fn parse_ipc_editable_status(raw: &str) -> Result<ApplicationStatus, IpcError> {
    let trimmed = raw.trim();
    if let Ok(status) = ApplicationStatus::parse_tracker_str(trimmed) {
        return Ok(status);
    }
    match trimmed {
        "offer" => Ok(ApplicationStatus::Interview),
        "withdrawn" => Ok(ApplicationStatus::Declined),
        other => Err(IpcError::InvalidArgument(format!(
            "invalid status '{other}'; expected one of queued, ready_to_submit, action_needed, submitted, interview, already_applied_prior, offer, declined, withdrawn"
        ))),
    }
}

fn collect_ipc_resume_defects(report: &ResumeArtifactReport) -> Vec<String> {
    let mut defects = Vec::new();
    if report.page_count != 1 {
        defects.push(format!(
            "{} (exceeds 1-page hard gate)",
            ResumeGateError::NotSinglePage {
                found: report.page_count,
            }
        ));
    }
    if !report.dimensions.is_us_letter() {
        defects.push(
            ResumeGateError::NonLetterDimensions {
                width: report.dimensions.width,
                height: report.dimensions.height,
            }
            .to_string(),
        );
    }
    if report.extracted_chars < MIN_RESUME_EXTRACTED_CHARS {
        defects.push(
            ResumeGateError::EmptyTextLayer {
                extracted_chars: report.extracted_chars,
            }
            .to_string(),
        );
    }
    if report.has_replacement_glyphs {
        defects.push(ResumeGateError::CorruptedGlyphs.to_string());
    }
    if report.has_line_end_hyphenation {
        defects.push(ResumeGateError::LineEndHyphenation.to_string());
    }
    defects
}

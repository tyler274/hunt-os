//! Every `/api/*` operation the dashboard calls, as a typed [`Endpoint`].
//!
//! Each struct is one `HuntClient` call: its fields are the path and query
//! parameters or the JSON body, and `Endpoint::Response` is the decoded type.
//! Routes whose payloads are still described as [`JsonValue`] keep their exact
//! path and method here; the slice that ports their tab replaces the value
//! with a typed response.

use hunt_domain::{Opportunity, RecruiterThread};
use serde::{Deserialize, Serialize};

use crate::answers::{
    AnswerFilter, AnswerListResponse, AnswerResponse, AnswerUpdate, NewCandidateAnswer,
};
use crate::apply::{
    ApplyBatchRequest, ApplyProfileResponse, ApplyQueueResponse, ApplyReviewResponse,
    ApplyRunListResponse, ApplyRunResponse, ApplyVaultStatus, ProvideCodeRequest,
};
use crate::assessments::{
    AssessmentListResponse, AssessmentResponse, AssessmentUpdate, NewAssessment,
};
use crate::b2b::{
    B2bLeadFilter, B2bLeadListResponse, B2bLeadResponse, B2bLeadUpdate, DraftPitchRequest,
    DraftPitchResponse,
};
use crate::endpoint::{encode_segment, query_string, Endpoint, HttpRequest, Method};
use crate::error::HuntApiError;
use crate::ipc::{IpcRequest, OpportunityFilter};
use crate::ledger::{
    ApplicationStatusResponse, ApplicationStatusUpdate, DemoInfo, HealthResponse, PipelineStats,
    PolicyCheckResponse, SearchResponse, TrackerLedgerFile,
};
use crate::threads::{
    ApproveReplyRequest, ApproveReplyResponse, DraftReplyRequest, DraftReplyResponse,
};
use crate::watchlist::{
    DeleteWatchedCompanyResponse, NewWatchedCompany, PostingActionResponse, ScanCompanyResponse,
    ScanWatchlistRequest, ScanWatchlistResponse, WatchedCompanyPatch, WatchedCompanyResponse,
    WatchlistResponse, WatchlistSyncResponse,
};

/// Free-form JSON payload for routes whose tab has not been ported yet.
pub type JsonValue = serde_json::Value;

/// `{ "deleted": true, "id": ... }` returned by DELETE routes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedResponse {
    pub deleted: bool,
    pub id: String,
}

/// Empty JSON object a route accepts but does not read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmptyBody {}

macro_rules! get_endpoint {
    ($(#[$meta:meta])* $name:ident, $op:literal, $path:literal, $resp:ty $(, snapshot = $file:literal)?) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
        pub struct $name;

        impl Endpoint for $name {
            type Response = $resp;
            const OPERATION: &'static str = $op;
            const MUTATES: bool = false;

            fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
                Ok(HttpRequest::get($path))
            }

            $(
            fn snapshot_file(&self) -> Option<&'static str> {
                Some($file)
            }
            )?
        }
    };
}

macro_rules! body_endpoint {
    ($(#[$meta:meta])* $name:ident, $op:literal, $method:ident, $path:literal, $body:ty, $resp:ty) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name(pub $body);

        impl Endpoint for $name {
            type Response = $resp;
            const OPERATION: &'static str = $op;
            const MUTATES: bool = true;

            fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
                HttpRequest::with_json(Method::$method, $path, &self.0, $op)
            }
        }
    };
}

macro_rules! id_endpoint {
    ($(#[$meta:meta])* $name:ident, $op:literal, $method:ident, $prefix:literal, $suffix:literal, $resp:ty) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name {
            pub id: String,
        }

        impl Endpoint for $name {
            type Response = $resp;
            const OPERATION: &'static str = $op;
            const MUTATES: bool = !matches!(Method::$method, Method::Get);

            fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
                Ok(HttpRequest::without_body(
                    Method::$method,
                    format!("{}{}{}", $prefix, encode_segment(&self.id), $suffix),
                ))
            }
        }
    };
}

macro_rules! id_body_endpoint {
    ($(#[$meta:meta])* $name:ident, $op:literal, $method:ident, $prefix:literal, $suffix:literal, $body:ty, $resp:ty) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            pub id: String,
            pub body: $body,
        }

        impl Endpoint for $name {
            type Response = $resp;
            const OPERATION: &'static str = $op;
            const MUTATES: bool = true;

            fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
                HttpRequest::with_json(
                    Method::$method,
                    format!("{}{}{}", $prefix, encode_segment(&self.id), $suffix),
                    &self.body,
                    $op,
                )
            }
        }
    };
}

// ---------------------------------------------------------------------------
// Health, ledger and stats
// ---------------------------------------------------------------------------

/// `GET /api/health`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GetHealth;

impl Endpoint for GetHealth {
    type Response = HealthResponse;
    const OPERATION: &'static str = "get_health";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get("/api/health"))
    }

    fn typed_error_status(&self, status: u16) -> bool {
        status == 503
    }
}

get_endpoint!(
    /// `GET /api/demo/info`.
    GetDemoInfo, "get_demo_info", "/api/demo/info", DemoInfo
);

/// `GET /api/stats`; desktop `get_stats`; snapshot `data/stats.json`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GetStats;

impl Endpoint for GetStats {
    type Response = PipelineStats;
    const OPERATION: &'static str = "get_stats";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get("/api/stats"))
    }

    fn ipc_request(&self) -> Option<IpcRequest> {
        Some(IpcRequest::GetStats {
            daily_goal: None,
            campaign_name: None,
            updated_at: None,
        })
    }

    fn snapshot_file(&self) -> Option<&'static str> {
        Some("stats.json")
    }
}

get_endpoint!(
    /// `GET /api/applications`; snapshot `data/applications.json`.
    ListApplications, "list_applications", "/api/applications", TrackerLedgerFile,
    snapshot = "applications.json"
);

id_body_endpoint!(
    /// `PATCH /api/applications/{id}`.
    UpdateApplicationStatus, "update_application_status", Patch, "/api/applications/", "",
    ApplicationStatusUpdate, ApplicationStatusResponse
);

/// `GET /api/contracts`; desktop `list_contracts`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListContracts;

impl Endpoint for ListContracts {
    type Response = Vec<Opportunity>;
    const OPERATION: &'static str = "list_contracts";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get("/api/contracts"))
    }

    fn ipc_request(&self) -> Option<IpcRequest> {
        Some(IpcRequest::ListContracts)
    }
}

/// Desktop `list_opportunities`. Loopback HTTP serves the ledger as
/// [`ListApplications`] instead.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListOpportunities(pub OpportunityFilter);

impl Endpoint for ListOpportunities {
    type Response = Vec<Opportunity>;
    const OPERATION: &'static str = "list_opportunities";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Err(HuntApiError::Unsupported {
            operation: Self::OPERATION,
            transport: "loopback HTTP",
        })
    }

    fn ipc_request(&self) -> Option<IpcRequest> {
        Some(IpcRequest::ListOpportunities(self.0.clone()))
    }
}

/// `GET /api/threads`; desktop `list_threads`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListThreads;

impl Endpoint for ListThreads {
    type Response = Vec<RecruiterThread>;
    const OPERATION: &'static str = "list_threads";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get("/api/threads"))
    }

    fn ipc_request(&self) -> Option<IpcRequest> {
        Some(IpcRequest::ListThreads)
    }
}

id_body_endpoint!(
    /// `POST /api/threads/{id}/draft-reply`. Stages a draft; never sends mail.
    DraftThreadReply, "draft_thread_reply", Post, "/api/threads/", "/draft-reply",
    DraftReplyRequest, DraftReplyResponse
);

id_body_endpoint!(
    /// `POST /api/threads/{id}/approve`. Records approval; never sends mail.
    ApproveThreadReply, "approve_thread_reply", Post, "/api/threads/", "/approve",
    ApproveReplyRequest, ApproveReplyResponse
);

/// `GET /api/policy-check?company=..&opportunity=..`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyCheck {
    pub company: String,
    pub opportunity: String,
}

impl Endpoint for PolicyCheck {
    type Response = PolicyCheckResponse;
    const OPERATION: &'static str = "policy_check";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get(format!(
            "/api/policy-check{}",
            query_string(&[
                ("company", Some(&self.company)),
                ("opportunity", Some(&self.opportunity)),
            ])
        )))
    }
}

/// `GET /api/search?q=..&kind=..&limit=..`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Search {
    pub q: String,
    pub kind: Option<String>,
    pub limit: Option<usize>,
}

impl Endpoint for Search {
    type Response = SearchResponse;
    const OPERATION: &'static str = "search";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        let limit = self.limit.map(|l| l.to_string());
        Ok(HttpRequest::get(format!(
            "/api/search{}",
            query_string(&[
                ("q", Some(&self.q)),
                ("kind", self.kind.as_deref()),
                ("limit", limit.as_deref()),
            ])
        )))
    }
}

// ---------------------------------------------------------------------------
// Answer vault
// ---------------------------------------------------------------------------

/// `GET /api/answers?category=..&status=..`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListAnswers(pub AnswerFilter);

impl Endpoint for ListAnswers {
    type Response = AnswerListResponse;
    const OPERATION: &'static str = "list_answers";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get(format!(
            "/api/answers{}",
            query_string(&[
                ("category", self.0.category.map(|c| c.as_str())),
                ("status", self.0.status.map(|s| s.as_str())),
            ])
        )))
    }
}

body_endpoint!(
    /// `POST /api/answers`.
    CreateAnswer, "create_answer", Post, "/api/answers", NewCandidateAnswer, AnswerResponse
);

id_body_endpoint!(
    /// `PATCH /api/answers/{id}`.
    UpdateAnswer, "update_answer", Patch, "/api/answers/", "", AnswerUpdate, AnswerResponse
);

id_endpoint!(
    /// `DELETE /api/answers/{id}`.
    DeleteAnswer, "delete_answer", Delete, "/api/answers/", "", DeletedResponse
);

// ---------------------------------------------------------------------------
// Assessments and deadlines
// ---------------------------------------------------------------------------

get_endpoint!(
    /// `GET /api/assessments`.
    ListAssessments, "list_assessments", "/api/assessments", AssessmentListResponse
);

body_endpoint!(
    /// `POST /api/assessments`.
    CreateAssessment, "create_assessment", Post, "/api/assessments", NewAssessment,
    AssessmentResponse
);

id_body_endpoint!(
    /// `PATCH /api/assessments/{id}`.
    UpdateAssessment, "update_assessment", Patch, "/api/assessments/", "", AssessmentUpdate,
    AssessmentResponse
);

id_endpoint!(
    /// `DELETE /api/assessments/{id}`.
    DeleteAssessment, "delete_assessment", Delete, "/api/assessments/", "", DeletedResponse
);

// ---------------------------------------------------------------------------
// B2B leads
// ---------------------------------------------------------------------------

/// `GET /api/b2b-leads?vertical=..&stage=..`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListB2bLeads(pub B2bLeadFilter);

impl Endpoint for ListB2bLeads {
    type Response = B2bLeadListResponse;
    const OPERATION: &'static str = "list_b2b_leads";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get(format!(
            "/api/b2b-leads{}",
            query_string(&[
                ("vertical", self.0.vertical.map(|v| v.as_str())),
                ("stage", self.0.stage.map(|s| s.as_str())),
            ])
        )))
    }
}

body_endpoint!(
    /// `POST /api/b2b-leads`. `organization` is required.
    CreateB2bLead, "create_b2b_lead", Post, "/api/b2b-leads", B2bLeadUpdate, B2bLeadResponse
);

id_body_endpoint!(
    /// `PATCH /api/b2b-leads/{id}`.
    UpdateB2bLead, "update_b2b_lead", Patch, "/api/b2b-leads/", "", B2bLeadUpdate,
    B2bLeadResponse
);

id_endpoint!(
    /// `DELETE /api/b2b-leads/{id}`.
    DeleteB2bLead, "delete_b2b_lead", Delete, "/api/b2b-leads/", "", DeletedResponse
);

id_body_endpoint!(
    /// `POST /api/b2b-leads/{id}/draft-pitch`. The draft is never sent.
    DraftB2bPitch, "draft_b2b_pitch", Post, "/api/b2b-leads/", "/draft-pitch",
    DraftPitchRequest, DraftPitchResponse
);

// ---------------------------------------------------------------------------
// Browser apply runs
// ---------------------------------------------------------------------------

get_endpoint!(
    /// `GET /api/apply/runs`.
    ListApplyRuns, "list_apply_runs", "/api/apply/runs", ApplyRunListResponse
);

body_endpoint!(
    /// `POST /api/apply/runs`. Requires the token from [`ReviewApplyBatch`].
    CreateApplyRun, "create_apply_run", Post, "/api/apply/runs", ApplyBatchRequest,
    ApplyRunResponse
);

get_endpoint!(
    /// `GET /api/apply/queue`.
    GetApplyQueue, "get_apply_queue", "/api/apply/queue", ApplyQueueResponse
);

body_endpoint!(
    /// `POST /api/apply/review`.
    ReviewApplyBatch, "review_apply_batch", Post, "/api/apply/review", ApplyBatchRequest,
    ApplyReviewResponse
);

id_endpoint!(
    /// `POST /api/apply/runs/{id}/start`.
    StartApplyRun, "start_apply_run", Post, "/api/apply/runs/", "/start", ApplyRunResponse
);

id_endpoint!(
    /// `POST /api/apply/runs/{id}/cancel`.
    CancelApplyRun, "cancel_apply_run", Post, "/api/apply/runs/", "/cancel", ApplyRunResponse
);

id_body_endpoint!(
    /// `POST /api/apply/runs/{id}/provide-code`.
    ProvideApplyCode, "provide_apply_code", Post, "/api/apply/runs/", "/provide-code",
    ProvideCodeRequest, ApplyRunResponse
);

get_endpoint!(
    /// `GET /api/apply/profile`.
    GetApplyProfile, "get_apply_profile", "/api/apply/profile", ApplyProfileResponse
);

body_endpoint!(
    /// `PUT /api/apply/profile`.
    PutApplyProfile, "put_apply_profile", Put, "/api/apply/profile", JsonValue,
    ApplyProfileResponse
);

get_endpoint!(
    /// `GET /api/apply/vault-status`.
    GetApplyVaultStatus, "get_apply_vault_status", "/api/apply/vault-status", ApplyVaultStatus
);

// ---------------------------------------------------------------------------
// Routes typed as JSON values until their tab is ported
// ---------------------------------------------------------------------------

get_endpoint!(
    /// `GET /api/prep`.
    ListPrepPacks, "list_prep_packs", "/api/prep", JsonValue
);

id_endpoint!(
    /// `GET /api/prep/{opportunity_id}`.
    GetPrepPack, "get_prep_pack", Get, "/api/prep/", "", JsonValue
);

body_endpoint!(
    /// `POST /api/prep/generate`.
    GeneratePrepPack, "generate_prep_pack", Post, "/api/prep/generate", JsonValue, JsonValue
);

/// `GET /api/prep/modules?track=..`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListPrepModules {
    pub track: Option<String>,
}

impl Endpoint for ListPrepModules {
    type Response = JsonValue;
    const OPERATION: &'static str = "list_prep_modules";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get(format!(
            "/api/prep/modules{}",
            query_string(&[("track", self.track.as_deref())])
        )))
    }
}

body_endpoint!(
    /// `POST /api/prep/modules`.
    CreatePrepModule, "create_prep_module", Post, "/api/prep/modules", JsonValue, JsonValue
);

id_body_endpoint!(
    /// `POST /api/prep/modules/{id}/progress`.
    RecordPrepProgress, "record_prep_progress", Post, "/api/prep/modules/", "/progress",
    JsonValue, JsonValue
);

/// `GET /api/prep/citations?q=..`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListPrepCitations {
    pub q: Option<String>,
}

impl Endpoint for ListPrepCitations {
    type Response = JsonValue;
    const OPERATION: &'static str = "list_prep_citations";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get(format!(
            "/api/prep/citations{}",
            query_string(&[("q", self.q.as_deref())])
        )))
    }
}

get_endpoint!(
    /// `GET /api/guide/tools`.
    ListGuideTools, "list_guide_tools", "/api/guide/tools", JsonValue
);

body_endpoint!(
    /// `POST /api/guide/chat`.
    GuideChat, "guide_chat", Post, "/api/guide/chat", JsonValue, JsonValue
);

/// `GET /api/work-style/sessions?limit=..`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListWorkStyleSessions {
    pub limit: Option<usize>,
}

impl Endpoint for ListWorkStyleSessions {
    type Response = JsonValue;
    const OPERATION: &'static str = "list_work_style_sessions";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        let limit = self.limit.map(|l| l.to_string());
        Ok(HttpRequest::get(format!(
            "/api/work-style/sessions{}",
            query_string(&[("limit", limit.as_deref())])
        )))
    }
}

body_endpoint!(
    /// `POST /api/work-style/sessions`.
    SaveWorkStyleSession, "save_work_style_session", Post, "/api/work-style/sessions",
    JsonValue, JsonValue
);

/// `GET /api/work-style/sessions/{id}/report?role=..`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetWorkStyleReport {
    pub id: String,
    pub role: Option<String>,
}

impl Endpoint for GetWorkStyleReport {
    type Response = JsonValue;
    const OPERATION: &'static str = "get_work_style_report";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get(format!(
            "/api/work-style/sessions/{}/report{}",
            encode_segment(&self.id),
            query_string(&[("role", self.role.as_deref())])
        )))
    }
}

body_endpoint!(
    /// `POST /api/discover`.
    Discover, "discover", Post, "/api/discover", JsonValue, JsonValue
);

body_endpoint!(
    /// `POST /api/opportunities/queue`.
    QueueOpportunity, "queue_opportunity", Post, "/api/opportunities/queue", JsonValue,
    JsonValue
);

get_endpoint!(
    /// `GET /api/resumes`.
    ListResumes, "list_resumes", "/api/resumes", JsonValue
);

body_endpoint!(
    /// `POST /api/resumes/tailor`.
    TailorResume, "tailor_resume", Post, "/api/resumes/tailor", JsonValue, JsonValue
);

body_endpoint!(
    /// `POST /api/resumes/compile`.
    CompileResume, "compile_resume", Post, "/api/resumes/compile", JsonValue, JsonValue
);

body_endpoint!(
    /// `POST /api/resumes/verify`.
    VerifyResume, "verify_resume", Post, "/api/resumes/verify", JsonValue, JsonValue
);

get_endpoint!(
    /// `GET /api/practice/problems`.
    ListPracticeProblems, "list_practice_problems", "/api/practice/problems", JsonValue
);

body_endpoint!(
    /// `POST /api/practice/problems`.
    CreatePracticeProblem, "create_practice_problem", Post, "/api/practice/problems",
    JsonValue, JsonValue
);

id_body_endpoint!(
    /// `POST /api/practice/problems/{id}/run`.
    RunPracticeSolution, "run_practice_solution", Post, "/api/practice/problems/", "/run",
    JsonValue, JsonValue
);

id_endpoint!(
    /// `GET /api/practice/problems/{id}/attempts`.
    ListPracticeAttempts, "list_practice_attempts", Get, "/api/practice/problems/", "/attempts",
    JsonValue
);

body_endpoint!(
    /// `POST /api/practice/solve-screenshot`.
    SolvePracticeScreenshot, "solve_practice_screenshot", Post,
    "/api/practice/solve-screenshot", JsonValue, JsonValue
);

get_endpoint!(
    /// `GET /api/swarm/status`.
    GetSwarmStatus, "get_swarm_status", "/api/swarm/status", JsonValue
);

body_endpoint!(
    /// `POST /api/swarm/chat`.
    SwarmChat, "swarm_chat", Post, "/api/swarm/chat", JsonValue, JsonValue
);

body_endpoint!(
    /// `POST /api/swarm/self-improve`.
    SwarmSelfImprove, "swarm_self_improve", Post, "/api/swarm/self-improve", JsonValue,
    JsonValue
);

get_endpoint!(
    /// `GET /api/fundraising`.
    ListFundraising, "list_fundraising", "/api/fundraising", JsonValue
);

body_endpoint!(
    /// `POST /api/fundraising/import`.
    ImportFundraising, "import_fundraising", Post, "/api/fundraising/import", JsonValue,
    JsonValue
);

id_body_endpoint!(
    /// `PATCH /api/fundraising/firms/{id}`.
    UpdateFundraisingFirm, "update_fundraising_firm", Patch, "/api/fundraising/firms/", "",
    JsonValue, JsonValue
);

id_body_endpoint!(
    /// `POST /api/fundraising/firms/{id}/drafts`.
    SaveFundraisingDraft, "save_fundraising_draft", Post, "/api/fundraising/firms/", "/drafts",
    JsonValue, JsonValue
);

get_endpoint!(
    /// `GET /api/watchlist`.
    GetWatchlist, "get_watchlist", "/api/watchlist", WatchlistResponse
);

body_endpoint!(
    /// `POST /api/watchlist`.
    CreateWatchedCompany, "create_watched_company", Post, "/api/watchlist", NewWatchedCompany,
    WatchedCompanyResponse
);

id_body_endpoint!(
    /// `PATCH /api/watchlist/{id}`.
    UpdateWatchedCompany, "update_watched_company", Patch, "/api/watchlist/", "",
    WatchedCompanyPatch, WatchedCompanyResponse
);

id_endpoint!(
    /// `DELETE /api/watchlist/{id}`.
    DeleteWatchedCompany, "delete_watched_company", Delete, "/api/watchlist/", "",
    DeleteWatchedCompanyResponse
);

id_endpoint!(
    /// `POST /api/watchlist/{id}/scan`.
    ScanWatchedCompany, "scan_watched_company", Post, "/api/watchlist/", "/scan",
    ScanCompanyResponse
);

body_endpoint!(
    /// `POST /api/watchlist/scan`.
    ScanWatchlist, "scan_watchlist", Post, "/api/watchlist/scan", ScanWatchlistRequest,
    ScanWatchlistResponse
);

body_endpoint!(
    /// `POST /api/watchlist/sync-from-apps`.
    SyncWatchlistFromApps, "sync_watchlist_from_apps", Post, "/api/watchlist/sync-from-apps",
    EmptyBody, WatchlistSyncResponse
);

id_endpoint!(
    /// `POST /api/watchlist/postings/{id}/queue`.
    QueueDiscoveredPosting, "queue_discovered_posting", Post, "/api/watchlist/postings/",
    "/queue", PostingActionResponse
);

id_endpoint!(
    /// `POST /api/watchlist/postings/{id}/dismiss`.
    DismissDiscoveredPosting, "dismiss_discovered_posting", Post, "/api/watchlist/postings/",
    "/dismiss", PostingActionResponse
);

/// `GET /api/browser/scripts`; desktop `list_browser_scripts`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListBrowserScripts;

impl Endpoint for ListBrowserScripts {
    type Response = JsonValue;
    const OPERATION: &'static str = "list_browser_scripts";
    const MUTATES: bool = false;

    fn http_request(&self) -> Result<HttpRequest, HuntApiError> {
        Ok(HttpRequest::get("/api/browser/scripts"))
    }

    fn ipc_request(&self) -> Option<IpcRequest> {
        Some(IpcRequest::ListBrowserScripts)
    }
}

body_endpoint!(
    /// `POST /api/browser/scripts`.
    UpsertBrowserScript, "upsert_browser_script", Post, "/api/browser/scripts", JsonValue,
    JsonValue
);

id_endpoint!(
    /// `DELETE /api/browser/scripts/{id}`.
    DeleteBrowserScript, "delete_browser_script", Delete, "/api/browser/scripts/", "",
    JsonValue
);

body_endpoint!(
    /// `POST /api/browser/navigate`.
    NavigateBrowser, "navigate_browser", Post, "/api/browser/navigate", JsonValue, JsonValue
);

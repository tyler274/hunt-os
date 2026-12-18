#![forbid(unsafe_code)]
//! WASM-safe wire types shared by `hunt serve`, `hunt-desktop` IPC and the
//! Leptos dashboard, plus the transport-neutral `HuntClient` boundary.
//!
//! This crate performs no I/O. Transports live in the UI (browser `fetch`,
//! Tauri `invoke`) and in the hosts; they all decode through
//! [`endpoint::decode_http`], [`endpoint::decode_ipc`] and
//! [`endpoint::decode_snapshot`].

pub mod answers;
pub mod apply;
pub mod assessments;
pub mod b2b;
pub mod endpoint;
pub mod error;
pub mod ipc;
pub mod ledger;
pub mod routes;
pub mod threads;
pub mod watchlist;

pub use answers::{
    AnswerCategory, AnswerFilter, AnswerListResponse, AnswerResponse, AnswerStatus, AnswerSummary,
    AnswerUpdate, CandidateAnswer, CandidateAnswerPatch, NewCandidateAnswer,
};
pub use apply::{
    ApplyBatchRequest, ApplyCapabilities, ApplyItemStatus, ApplyMode, ApplyProfileResponse,
    ApplyQueueResponse, ApplyReviewResponse, ApplyRun, ApplyRunItem, ApplyRunListResponse,
    ApplyRunResponse, ApplyRunStatus, ApplyRunWithItems, ApplyVaultStatus, ApplyVerdict,
    ProvideCodeRequest, VaultSessionStatus,
};
pub use assessments::{
    Assessment, AssessmentKind, AssessmentListResponse, AssessmentPatch, AssessmentResponse,
    AssessmentStatus, AssessmentSummary, AssessmentUpdate, NewAssessment,
};
pub use b2b::{
    B2bLead, B2bLeadFilter, B2bLeadListResponse, B2bLeadPatch, B2bLeadResponse, B2bLeadSummary,
    B2bLeadUpdate, B2bStage, B2bVertical, DraftPitchRequest, DraftPitchResponse,
};
pub use endpoint::{
    decode_http, decode_ipc, decode_snapshot, snapshot_file_for, Endpoint, HttpReply, HttpRequest,
    HuntClient, Method, TransportKind,
};
pub use error::{HuntApiError, WireFamily, WireParseError};
pub use ipc::{
    DraftReplyPayload, InterviewPackPayload, IpcErrorBody, IpcRequest, IpcResponse,
    OpportunityFilter, PolicyCheckPayload, PublishPagesParams, PublishPagesPayload,
    ResumeGatePayload, SidecarKind, SidecarLaunchSpec, UpdateApplicationStatusPayload,
};
pub use ledger::{
    ApiErrorBody, ApplicationStatusResponse, ApplicationStatusUpdate, DemoInfo,
    EncryptedVaultEnvelope, HealthResponse, PipelineStats, PolicyCheckResponse, SchemaHealth,
    SearchHitView, SearchResponse, TrackerApplicationRow, TrackerLedgerFile,
};
pub use threads::{
    ApproveReplyRequest, ApproveReplyResponse, DraftReplyRequest, DraftReplyResponse,
};
pub use watchlist::{
    DeleteWatchedCompanyResponse, DiscoveredPosting, NewWatchedCompany, PostingActionResponse,
    ScanCompanyResponse, ScanResultItem, ScanWatchlistRequest, ScanWatchlistResponse,
    WatchedCompany, WatchedCompanyPatch, WatchedCompanyResponse, WatchlistIngestReport,
    WatchlistResponse, WatchlistSummary, WatchlistSyncReport, WatchlistSyncResponse,
};

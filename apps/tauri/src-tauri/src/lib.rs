#![forbid(unsafe_code)]

pub mod ipc;
pub mod sidecar;

pub use ipc::{
    DraftReplyPayload, HuntDesktopHost, InterviewPackPayload, IpcError, IpcErrorBody, IpcRequest,
    IpcResponse, OpportunityFilter, PolicyCheckPayload, PublishPagesParams, PublishPagesPayload,
    ResumeGatePayload, UpdateApplicationStatusPayload,
};
pub use sidecar::{
    validate_launch_spec, SidecarError, SidecarKind, SidecarLaunchSpec, SidecarState,
    SidecarStatusSnapshot, SidecarSupervisor, TelemetryLine, TelemetryStream,
    DEFAULT_TELEMETRY_CAPACITY,
};

#![forbid(unsafe_code)]

pub mod ipc;
pub mod scripts;
pub mod sidecar;

#[cfg(feature = "webview")]
mod browser_ui;

#[cfg(feature = "webview")]
pub use browser_ui::run_desktop_shell;

pub use ipc::{
    DraftReplyPayload, HuntDesktopHost, InterviewPackPayload, IpcError, IpcErrorBody, IpcRequest,
    IpcResponse, OpportunityFilter, PolicyCheckPayload, PublishPagesParams, PublishPagesPayload,
    ResumeGatePayload, UpdateApplicationStatusPayload,
};
pub use scripts::{
    attention_mask_enabled, browser_script_catalog, build_injection_bundle, builtin_browser_script,
    compile_user_script, require_http_url, user_agent_preset, BuiltinBrowserScript, ScriptError,
    UserAgentPreset, BUILTIN_DOCUMENT_SCRIPT,
};
pub use sidecar::{
    validate_launch_spec, SidecarError, SidecarKind, SidecarLaunchSpec, SidecarState,
    SidecarStatusSnapshot, SidecarSupervisor, TelemetryLine, TelemetryStream,
    DEFAULT_TELEMETRY_CAPACITY,
};

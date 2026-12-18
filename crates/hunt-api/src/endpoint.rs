//! Typed endpoint descriptions and the transport-neutral `HuntClient` boundary.
//!
//! An [`Endpoint`] names one dashboard operation, its loopback HTTP request,
//! its desktop IPC command when one exists, its static Pages snapshot file
//! when one exists, and its response type. Transports only move bytes; the
//! decode helpers here turn those bytes into the response type or a typed
//! [`HuntApiError`]. A body that does not match is never replaced by a default.

use std::future::Future;

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::error::HuntApiError;
use crate::ipc::{IpcRequest, IpcResponse};
use crate::ledger::ApiErrorBody;

/// HTTP method of a loopback `/api/*` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    Get,
    Post,
    Patch,
    Put,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

/// Loopback request for `hunt serve`. `path` is absolute and already percent-encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: Method,
    pub path: String,
    /// JSON body, if the route takes one.
    pub body: Option<String>,
}

impl HttpRequest {
    pub fn get(path: impl Into<String>) -> Self {
        Self {
            method: Method::Get,
            path: path.into(),
            body: None,
        }
    }

    pub fn with_json<B: Serialize>(
        method: Method,
        path: impl Into<String>,
        body: &B,
        what: &'static str,
    ) -> Result<Self, HuntApiError> {
        let body = serde_json::to_string(body).map_err(|err| HuntApiError::encode(what, err))?;
        Ok(Self {
            method,
            path: path.into(),
            body: Some(body),
        })
    }

    pub fn without_body(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            body: None,
        }
    }
}

/// Raw loopback reply: status code and body text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpReply {
    pub status: u16,
    pub body: String,
}

/// One dashboard operation with a single response type across every transport.
pub trait Endpoint {
    type Response: DeserializeOwned;

    /// Stable operation name used in errors and the route map.
    const OPERATION: &'static str;
    /// `true` when the operation writes local state. Mutations are refused on
    /// the read-only static snapshot.
    const MUTATES: bool;

    /// Loopback HTTP request for `hunt serve`.
    fn http_request(&self) -> Result<HttpRequest, HuntApiError>;

    /// Desktop IPC request, when `HuntDesktopHost::handle_request` answers this
    /// operation with the same response type.
    fn ipc_request(&self) -> Option<IpcRequest> {
        None
    }

    /// File under the Pages `data/` directory that holds this response.
    fn snapshot_file(&self) -> Option<&'static str> {
        None
    }

    /// Non-2xx statuses whose body is still a `Self::Response`. `/api/health`
    /// answers 503 with a typed body when the ledger is unusable.
    fn typed_error_status(&self, _status: u16) -> bool {
        false
    }
}

/// Decodes a loopback reply for `E`.
pub fn decode_http<E: Endpoint>(
    endpoint: &E,
    reply: &HttpReply,
) -> Result<E::Response, HuntApiError> {
    let success = (200..300).contains(&reply.status);
    if success || endpoint.typed_error_status(reply.status) {
        return serde_json::from_str(&reply.body)
            .map_err(|err| HuntApiError::decode(E::OPERATION, err));
    }
    let message = serde_json::from_str::<ApiErrorBody>(&reply.body)
        .map(|body| body.error)
        .unwrap_or_else(|_| reply.body.trim().to_owned());
    Err(HuntApiError::Http {
        status: reply.status,
        message,
    })
}

/// Decodes a desktop IPC envelope for `E`.
pub fn decode_ipc<E: Endpoint>(body: &str) -> Result<E::Response, HuntApiError> {
    let envelope: IpcResponse<E::Response> =
        serde_json::from_str(body).map_err(|err| HuntApiError::decode(E::OPERATION, err))?;
    if let Some(err) = envelope.error {
        return Err(HuntApiError::Ipc {
            code: err.code,
            message: err.message,
        });
    }
    match (envelope.ok, envelope.data) {
        (true, Some(data)) => Ok(data),
        (true, None) => Err(HuntApiError::Decode {
            what: E::OPERATION,
            message: "IPC envelope reported ok without data".to_owned(),
        }),
        (false, _) => Err(HuntApiError::Ipc {
            code: "UNKNOWN".to_owned(),
            message: "IPC envelope reported failure without an error body".to_owned(),
        }),
    }
}

/// Resolves the snapshot file for `E`, refusing writes and live-only reads.
pub fn snapshot_file_for<E: Endpoint>(endpoint: &E) -> Result<&'static str, HuntApiError> {
    if E::MUTATES {
        return Err(HuntApiError::ReadOnlySnapshot {
            operation: E::OPERATION,
        });
    }
    endpoint
        .snapshot_file()
        .ok_or(HuntApiError::ReadOnlySnapshot {
            operation: E::OPERATION,
        })
}

/// Decodes a static snapshot file body for `E`.
pub fn decode_snapshot<E: Endpoint>(body: &str) -> Result<E::Response, HuntApiError> {
    serde_json::from_str(body).map_err(|err| HuntApiError::decode(E::OPERATION, err))
}

/// Which host the dashboard is talking to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransportKind {
    /// `hunt serve` loopback `/api/*`.
    LoopbackHttp,
    /// `hunt-desktop` IPC.
    DesktopIpc,
    /// Read-only Pages snapshot under `data/`.
    StaticSnapshot,
}

impl TransportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LoopbackHttp => "loopback HTTP",
            Self::DesktopIpc => "desktop IPC",
            Self::StaticSnapshot => "static snapshot",
        }
    }
}

/// The single typed boundary between the dashboard and its host.
///
/// Implementations move bytes over one transport and decode them with
/// [`decode_http`], [`decode_ipc`] or [`decode_snapshot`].
pub trait HuntClient {
    fn transport(&self) -> TransportKind;

    fn call<E: Endpoint>(
        &self,
        endpoint: &E,
    ) -> impl Future<Output = Result<E::Response, HuntApiError>>;
}

/// Percent-encodes one path segment (RFC 3986 unreserved characters pass through).
pub fn encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Builds `?k=v&...` from present pairs; returns an empty string when none are present.
pub fn query_string(pairs: &[(&str, Option<&str>)]) -> String {
    let parts: Vec<String> = pairs
        .iter()
        .filter_map(|(key, value)| value.map(|v| format!("{key}={}", encode_segment(v))))
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

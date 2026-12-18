//! Typed errors for wire parsing and transport decoding.

use std::fmt;

use thiserror::Error;

/// Record family whose wire value failed to parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WireFamily {
    ApplyRun,
    Assessment,
    B2bLead,
    CandidateAnswer,
}

impl WireFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApplyRun => "apply run",
            Self::Assessment => "assessment",
            Self::B2bLead => "b2b lead",
            Self::CandidateAnswer => "candidate answer",
        }
    }
}

impl fmt::Display for WireFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A raw string that is not a valid value of a wire enum.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct WireParseError {
    family: WireFamily,
    message: String,
}

impl WireParseError {
    pub fn new(family: WireFamily, message: impl Into<String>) -> Self {
        Self {
            family,
            message: message.into(),
        }
    }

    pub fn family(&self) -> WireFamily {
        self.family
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn into_message(self) -> String {
        self.message
    }
}

/// Failure of a `HuntClient` call, whichever transport carried it.
///
/// A response body that does not match its `hunt-api` type is always
/// [`HuntApiError::Decode`]; it is never replaced by a default value.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HuntApiError {
    /// The request could not be encoded.
    #[error("failed to encode {what}: {message}")]
    Encode { what: &'static str, message: String },
    /// The response body does not match the expected `hunt-api` type.
    #[error("failed to decode {what}: {message}")]
    Decode { what: &'static str, message: String },
    /// `hunt serve` answered with a non-success HTTP status.
    #[error("HTTP {status}: {message}")]
    Http { status: u16, message: String },
    /// The desktop host returned an IPC error envelope.
    #[error("IPC {code}: {message}")]
    Ipc { code: String, message: String },
    /// The transport itself failed (network, Tauri bridge, fetch).
    #[error("transport failure: {0}")]
    Transport(String),
    /// The operation needs a live host but the client is reading a static snapshot.
    #[error("'{operation}' is unavailable in the read-only static snapshot")]
    ReadOnlySnapshot { operation: &'static str },
    /// The active transport has no route for this operation.
    #[error("'{operation}' is not supported by the {transport} transport")]
    Unsupported {
        operation: &'static str,
        transport: &'static str,
    },
}

impl HuntApiError {
    pub fn decode(what: &'static str, err: impl fmt::Display) -> Self {
        Self::Decode {
            what,
            message: err.to_string(),
        }
    }

    pub fn encode(what: &'static str, err: impl fmt::Display) -> Self {
        Self::Encode {
            what,
            message: err.to_string(),
        }
    }
}

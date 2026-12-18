#![forbid(unsafe_code)]

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Typed validation error raised when parsing domain identifiers, dates, or policies.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    #[error("{kind} must not be empty")]
    EmptyIdentifier { kind: &'static str },
    #[error("{kind} contains invalid characters: {value:?}")]
    InvalidIdentifierCharacter { kind: &'static str, value: String },
    #[error("rolling cap requires positive max_applications ({max_applications}) and window_days ({window_days})")]
    InvalidRollingCap {
        max_applications: u16,
        window_days: u16,
    },
    #[error("invalid ISO date (expected YYYY-MM-DD): {value:?}")]
    InvalidDate { value: String },
    #[error("invalid UTC timestamp (expected YYYY-MM-DDTHH:MM:SSZ): {value:?}")]
    InvalidTimestamp { value: String },
    #[error("unknown {kind}: {value:?}")]
    UnknownEnumValue { kind: &'static str, value: String },
    #[error(
        "cannot mark recruiter message as sent from state {state}; explicit approval is required"
    )]
    UnapprovedMessageDispatch { state: &'static str },
    #[error("cannot approve recruiter message from state {state}")]
    InvalidReplyApprovalTransition { state: &'static str },
    #[error("timestamp must not be empty")]
    EmptyTimestamp,
    #[error("cannot move an application from {from} to {to}")]
    InvalidStatusTransition {
        from: &'static str,
        to: &'static str,
    },
}

fn is_valid_slug_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')
}

/// Converts a human-readable company name into a validated `CompanySlug`.
pub fn slugify_company(name: &str) -> Result<CompanySlug, DomainError> {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    CompanySlug::parse(trimmed)
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u16> {
    let mut acc = 0u16;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u16::from(b - b'0'))?;
    }
    Some(acc)
}

/// Validates a `YYYY-MM-DD` calendar date string without external chrono dependencies.
pub fn validate_iso_date(raw: &str) -> Result<String, DomainError> {
    let bytes = raw.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return Err(DomainError::InvalidDate {
            value: raw.to_owned(),
        });
    }
    let Some(year) = parse_ascii_digits(&bytes[0..4]) else {
        return Err(DomainError::InvalidDate {
            value: raw.to_owned(),
        });
    };
    let Some(month) = parse_ascii_digits(&bytes[5..7]) else {
        return Err(DomainError::InvalidDate {
            value: raw.to_owned(),
        });
    };
    let Some(day) = parse_ascii_digits(&bytes[8..10]) else {
        return Err(DomainError::InvalidDate {
            value: raw.to_owned(),
        });
    };
    if !(1970..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(DomainError::InvalidDate {
            value: raw.to_owned(),
        });
    }
    Ok(raw.to_owned())
}

/// Validated canonical opportunity identifier (e.g. `nvidia-jr2029015`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct OpportunityId(String);

impl OpportunityId {
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let trimmed = raw.as_ref().trim();
        if trimmed.is_empty() {
            return Err(DomainError::EmptyIdentifier {
                kind: "OpportunityId",
            });
        }
        if !trimmed.chars().all(is_valid_slug_char) {
            return Err(DomainError::InvalidIdentifierCharacter {
                kind: "OpportunityId",
                value: trimmed.to_owned(),
            });
        }
        Ok(Self(trimmed.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for OpportunityId {
    type Error = DomainError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<OpportunityId> for String {
    fn from(value: OpportunityId) -> Self {
        value.0
    }
}

impl fmt::Display for OpportunityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validated company slug identifier (e.g. `google`, `tower-research-capital`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CompanySlug(String);

impl CompanySlug {
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let trimmed = raw.as_ref().trim();
        if trimmed.is_empty() {
            return Err(DomainError::EmptyIdentifier {
                kind: "CompanySlug",
            });
        }
        if !trimmed.chars().all(is_valid_slug_char) {
            return Err(DomainError::InvalidIdentifierCharacter {
                kind: "CompanySlug",
                value: trimmed.to_owned(),
            });
        }
        Ok(Self(trimmed.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CompanySlug {
    type Error = DomainError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<CompanySlug> for String {
    fn from(value: CompanySlug) -> Self {
        value.0
    }
}

impl fmt::Display for CompanySlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

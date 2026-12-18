#![forbid(unsafe_code)]

//! Secret-free credential vocabulary shared by the credential provider, the audit log and the UI.
//!
//! Nothing in this module holds a password or session token. Secrets live only in the native
//! `hunt-credentials` crate; these types name *which* site was used, *who* used it and *how*.

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Validation errors for credential identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CredentialIdError {
    #[error("site must not be empty")]
    EmptySite,
    #[error("site {value:?} must not contain user info ('@')")]
    SiteWithUserInfo { value: String },
    #[error("site {value:?} is not a valid ASCII host name with at least two labels")]
    InvalidSite { value: String },
    #[error("agent id must be 1..=64 characters of [A-Za-z0-9._:-]; got {value:?}")]
    InvalidAgentId { value: String },
    #[error("unknown credential {kind} {value:?}")]
    UnknownValue { kind: &'static str, value: String },
}

/// Normalized host name of a career site (for example a Workday tenant
/// `nvidia.wd5.myworkdayjobs.com`). Parsed from a bare host or a URL; scheme, port, path,
/// query and a leading `www.` are dropped and the host is lowercased.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SiteDomain(String);

impl SiteDomain {
    pub fn parse(raw: &str) -> Result<Self, CredentialIdError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(CredentialIdError::EmptySite);
        }
        let without_scheme = match trimmed.find("://") {
            Some(idx) => &trimmed[idx + 3..],
            None => trimmed,
        };
        let authority = without_scheme
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();
        if authority.contains('@') {
            return Err(CredentialIdError::SiteWithUserInfo {
                value: trimmed.to_owned(),
            });
        }
        let host = authority
            .rsplit_once(':')
            .filter(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
            .map_or(authority, |(host, _)| host)
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();

        let invalid = || CredentialIdError::InvalidSite {
            value: trimmed.to_owned(),
        };
        if host.len() > 253 {
            return Err(invalid());
        }
        let labels: Vec<&str> = host.split('.').collect();
        if labels.len() < 2 {
            return Err(invalid());
        }
        for label in &labels {
            let valid = !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !valid {
                return Err(invalid());
            }
        }
        Ok(Self(host))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// True when `host` is this site or one of its subdomains (`login.nvidia.com` for
    /// `nvidia.com`). A parent domain never matches a more specific site, so one Workday
    /// tenant's login cannot satisfy another tenant.
    pub fn covers(&self, host: &SiteDomain) -> bool {
        host.0 == self.0
            || host
                .0
                .strip_suffix(&self.0)
                .is_some_and(|prefix| prefix.ends_with('.'))
    }
}

impl fmt::Display for SiteDomain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for SiteDomain {
    type Error = CredentialIdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<SiteDomain> for String {
    fn from(value: SiteDomain) -> Self {
        value.0
    }
}

/// Identifier of the agent or operator tool that used a credential, recorded in the audit log.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AgentId(String);

impl AgentId {
    pub fn parse(raw: &str) -> Result<Self, CredentialIdError> {
        let trimmed = raw.trim();
        let valid = (1..=64).contains(&trimmed.len())
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
        if valid {
            Ok(Self(trimmed.to_owned()))
        } else {
            Err(CredentialIdError::InvalidAgentId {
                value: trimmed.chars().take(80).collect(),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AgentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for AgentId {
    type Error = CredentialIdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<AgentId> for String {
    fn from(value: AgentId) -> Self {
        value.0
    }
}

macro_rules! str_enum {
    ($(#[$meta:meta])* $name:ident, $kind:literal { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            pub fn parse(raw: &str) -> Result<Self, CredentialIdError> {
                match raw.trim() {
                    $($text => Ok(Self::$variant),)+
                    other => Err(CredentialIdError::UnknownValue {
                        kind: $kind,
                        value: other.to_owned(),
                    }),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

str_enum!(
    /// What a caller did with a stored credential.
    CredentialAction, "action" {
        Lookup => "lookup",
        Reveal => "reveal",
        Create => "create",
    }
);

str_enum!(
    /// How a credential use ended. Never carries secret values.
    CredentialOutcome, "outcome" {
        Ok => "ok",
        Locked => "locked",
        NotFound => "not_found",
        Ambiguous => "ambiguous",
        AlreadyExists => "already_exists",
        Failed => "failed",
    }
);

/// One secret-free audit entry for a credential use. The store adds the timestamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialAuditEvent {
    pub site: SiteDomain,
    pub action: CredentialAction,
    pub agent: AgentId,
    pub outcome: CredentialOutcome,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_domain_normalizes_urls_and_hosts() {
        for raw in [
            "nvidia.wd5.myworkdayjobs.com",
            "https://NVIDIA.wd5.myworkdayjobs.com/en-US/careers?x=1",
            "http://nvidia.wd5.myworkdayjobs.com:443/",
            "www.nvidia.wd5.myworkdayjobs.com.",
        ] {
            assert_eq!(
                SiteDomain::parse(raw).expect(raw).as_str(),
                "nvidia.wd5.myworkdayjobs.com"
            );
        }
        for bad in [
            "",
            "localhost",
            "user@example.com",
            "bad_host.com",
            "a..b",
            "-a.com",
        ] {
            assert!(SiteDomain::parse(bad).is_err(), "{bad} must be rejected");
        }
    }

    #[test]
    fn covers_matches_subdomains_but_not_parents_or_siblings() {
        let site = SiteDomain::parse("nvidia.com").expect("site");
        let tenant = SiteDomain::parse("nvidia.wd5.myworkdayjobs.com").expect("tenant");
        let workday = SiteDomain::parse("myworkdayjobs.com").expect("workday");
        assert!(site.covers(&SiteDomain::parse("login.nvidia.com").expect("login")));
        assert!(site.covers(&site));
        assert!(!site.covers(&SiteDomain::parse("notnvidia.com").expect("other")));
        assert!(!tenant.covers(&workday));
        assert!(workday.covers(&tenant));
    }

    #[test]
    fn agent_id_and_enums_round_trip() {
        assert_eq!(
            AgentId::parse(" cursor:apply-1 ").expect("id").as_str(),
            "cursor:apply-1"
        );
        assert!(AgentId::parse("has space").is_err());
        assert!(AgentId::parse("").is_err());
        for action in [
            CredentialAction::Lookup,
            CredentialAction::Reveal,
            CredentialAction::Create,
        ] {
            assert_eq!(CredentialAction::parse(action.as_str()), Ok(action));
        }
        assert_eq!(
            CredentialOutcome::parse("not_found"),
            Ok(CredentialOutcome::NotFound)
        );
        assert!(CredentialOutcome::parse("leaked").is_err());
    }
}

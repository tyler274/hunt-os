#![forbid(unsafe_code)]

//! Native-only career-site credential provider.
//!
//! The operator unlocks the vault in their own shell and hands HuntOS a session token through
//! `BW_SESSION` or a `0600` session file. HuntOS never asks for, accepts or stores the master
//! password, never unlocks the vault, and never writes a password or session token to logs,
//! `hunt.db`, exports or error messages. Every credential use is recorded in the secret-free
//! `credential_audit` table through [`AuditedCredentials`].

mod audited;
mod bitwarden;
mod runner;
mod session;

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use hunt_domain::SiteDomain;
use secrecy::ExposeSecret;
use serde::Serialize;
use thiserror::Error;

pub use audited::{AuditedCredentials, CredentialSummary};
pub use bitwarden::{BitwardenProvider, MIN_GENERATED_PASSWORD_LEN};
pub use runner::{BwInvocation, BwOutput, CommandRunner, ProcessRunner, RunError};
pub use secrecy::SecretString;
pub use session::{
    default_session_file, SessionConfig, SessionSource, SessionToken, BW_SESSION_ENV,
    SESSION_FILE_ENV,
};

/// Shell command the operator runs to hand HuntOS an unlocked session.
pub const OPERATOR_UNLOCK_HINT: &str = "umask 077; bw unlock --raw > ~/.config/bw-session";

/// Opaque, non-secret reference to a vault item (the Bitwarden item id).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ItemRef(String);

impl ItemRef {
    pub fn parse(raw: &str) -> Result<Self, CredentialError> {
        let trimmed = raw.trim();
        let valid = (1..=64).contains(&trimmed.len())
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if valid {
            Ok(Self(trimmed.to_owned()))
        } else {
            Err(CredentialError::MalformedOutput {
                operation: "item id",
                detail: "vault item id is not an alphanumeric/dash token".to_owned(),
            })
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ItemRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Lock state of the credential vault as reported by the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultState {
    Unlocked,
    Locked,
    Unauthenticated,
    Unavailable,
}

impl VaultState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unlocked => "unlocked",
            Self::Locked => "locked",
            Self::Unauthenticated => "unauthenticated",
            Self::Unavailable => "unavailable",
        }
    }
}

impl fmt::Display for VaultState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Secret-free vault status with an operator hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VaultStatusReport {
    pub vault: VaultState,
    pub session: SessionSource,
    pub server_url: Option<String>,
    pub hint: String,
}

/// Explicit operator approval for an action that creates an external account or vault item.
///
/// Callers construct it only from an explicit operator signal (`--operator-approved` on the CLI,
/// `human_approved: true` on the MCP boundary); the provider cannot be asked to create a login
/// without one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorApproval(());

impl OperatorApproval {
    /// Records that the human operator explicitly approved this specific action.
    pub fn granted_by_operator() -> Self {
        Self(())
    }
}

/// A login read from (or just saved to) the vault. The password is held in a zeroizing
/// [`SecretString`] and is redacted from `Debug` and `Display`.
pub struct Credential {
    pub site: SiteDomain,
    pub item_ref: ItemRef,
    pub username: Option<String>,
    password: Option<SecretString>,
}

impl Credential {
    pub fn new(
        site: SiteDomain,
        item_ref: ItemRef,
        username: Option<String>,
        password: Option<SecretString>,
    ) -> Self {
        Self {
            site,
            item_ref,
            username,
            password,
        }
    }

    pub fn has_password(&self) -> bool {
        self.password.is_some()
    }

    /// Exposes the password. Call only at the point of use (stdout for `--reveal`, or typing into
    /// a login form), never to build a log line or error.
    pub fn expose_password(&self) -> Option<&str> {
        self.password.as_ref().map(ExposeSecret::expose_secret)
    }

    /// Moves the password out as a redacting [`RevealedSecret`].
    pub fn into_revealed_password(self) -> Option<RevealedSecret> {
        self.password.map(RevealedSecret)
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential")
            .field("site", &self.site)
            .field("item_ref", &self.item_ref)
            .field("username", &self.username)
            .field(
                "password",
                &if self.password.is_some() {
                    "[REDACTED]"
                } else {
                    "None"
                },
            )
            .finish()
    }
}

impl fmt::Display for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "login for {} (item {}, password [REDACTED])",
            self.site, self.item_ref
        )
    }
}

/// A secret the operator asked to reveal. Redacted from `Debug`/`Display`; read it with
/// [`RevealedSecret::expose`] only to write it to stdout.
pub struct RevealedSecret(SecretString);

impl RevealedSecret {
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl Clone for RevealedSecret {
    fn clone(&self) -> Self {
        Self(SecretString::from(self.0.expose_secret().to_owned()))
    }
}

impl PartialEq for RevealedSecret {
    fn eq(&self, other: &Self) -> bool {
        self.expose() == other.expose()
    }
}

impl Eq for RevealedSecret {}

impl fmt::Debug for RevealedSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RevealedSecret([REDACTED])")
    }
}

impl fmt::Display for RevealedSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Typed credential errors. No variant carries a password or session token; CLI stderr is
/// scrubbed of known secrets and truncated before it is stored in [`CredentialError::CliFailed`].
#[derive(Debug, Error)]
pub enum CredentialError {
    #[error(
        "refusing session file {path}: mode {mode:04o} grants group/other access; run `chmod 600 {path}`"
    )]
    SessionFileInsecure { path: PathBuf, mode: u32 },
    #[error(
        "refusing session file {path}: owned by uid {owner}, not the current user (uid {current})"
    )]
    SessionFileNotOwned {
        path: PathBuf,
        owner: u32,
        current: u32,
    },
    #[error("refusing session file {path}: not a regular file")]
    SessionFileNotRegular { path: PathBuf },
    #[error("failed to read session file {path}: {source}")]
    SessionFileUnreadable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("session file {path} is empty")]
    SessionFileEmpty { path: PathBuf },
    #[error("Bitwarden vault is {state}; the operator must unlock it: `{OPERATOR_UNLOCK_HINT}`")]
    Locked { state: VaultState },
    #[error("no login item matches site {site}")]
    NotFound { site: SiteDomain },
    #[error("{} login items match site {site} ({}); remove duplicates or use a more specific site", item_refs.len(), join_refs(item_refs))]
    Ambiguous {
        site: SiteDomain,
        item_refs: Vec<ItemRef>,
    },
    #[error(
        "a login for site {site} already exists (item {item_ref}); refusing to create another"
    )]
    AlreadyExists { site: SiteDomain, item_ref: ItemRef },
    #[error("invalid username: {0}")]
    InvalidUsername(String),
    #[error("Bitwarden CLI `{bin}` was not found; install it or set HUNT_BW_BIN")]
    CliMissing { bin: String },
    #[error("failed to run Bitwarden CLI for `{operation}`: {source}")]
    CliSpawn {
        operation: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("Bitwarden CLI `{operation}` timed out after {after:?}")]
    CliTimeout {
        operation: &'static str,
        after: Duration,
    },
    #[error("Bitwarden CLI `{operation}` failed (exit {}): {detail}", code.map_or_else(|| "signal".to_owned(), |c| c.to_string()))]
    CliFailed {
        operation: &'static str,
        code: Option<i32>,
        detail: String,
    },
    #[error("unexpected Bitwarden CLI output for `{operation}`: {detail}")]
    MalformedOutput {
        operation: &'static str,
        detail: String,
    },
    #[error("generated password failed the strength check: {0}")]
    WeakGeneratedPassword(&'static str),
    #[error("created item {item_ref} did not read back with the generated password; not using it")]
    CreateNotPersisted { item_ref: ItemRef },
    #[error("failed to write credential audit row{}: {source}", item_ref.as_ref().map(|r| format!(" (vault item {r} exists)")).unwrap_or_default())]
    Audit {
        item_ref: Option<ItemRef>,
        #[source]
        source: hunt_store::StoreError,
    },
}

fn join_refs(refs: &[ItemRef]) -> String {
    refs.iter()
        .map(ItemRef::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Backend-neutral credential provider. Implementations never unlock the vault themselves.
pub trait CredentialProvider {
    /// Reports whether the vault is unlocked for HuntOS. Fails only on a refused session file.
    fn status(&self) -> Result<VaultStatusReport, CredentialError>;

    /// Pulls the latest vault contents from the server.
    fn sync(&self) -> Result<(), CredentialError>;

    /// Returns the single login whose URIs match `site`.
    fn find_login(&self, site: &SiteDomain) -> Result<Credential, CredentialError>;

    /// Generates a strong password, saves a new login item for `site` to the vault, verifies it
    /// reads back, and only then returns it.
    fn create_login(
        &self,
        site: &SiteDomain,
        username: &str,
        approval: OperatorApproval,
    ) -> Result<Credential, CredentialError>;
}

impl<P: CredentialProvider + ?Sized> CredentialProvider for &P {
    fn status(&self) -> Result<VaultStatusReport, CredentialError> {
        (**self).status()
    }
    fn sync(&self) -> Result<(), CredentialError> {
        (**self).sync()
    }
    fn find_login(&self, site: &SiteDomain) -> Result<Credential, CredentialError> {
        (**self).find_login(site)
    }
    fn create_login(
        &self,
        site: &SiteDomain,
        username: &str,
        approval: OperatorApproval,
    ) -> Result<Credential, CredentialError> {
        (**self).create_login(site, username, approval)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_debug_and_display_redact_the_password() {
        let secret = "correct-horse-battery-staple-9!";
        let cred = Credential::new(
            SiteDomain::parse("example.com").expect("site"),
            ItemRef::parse("item-1").expect("ref"),
            Some("candidate@example.com".to_owned()),
            Some(SecretString::from(secret.to_owned())),
        );
        let debug = format!("{cred:?}");
        let display = format!("{cred}");
        assert!(!debug.contains(secret), "{debug}");
        assert!(!display.contains(secret), "{display}");
        assert!(debug.contains("[REDACTED]"));
        assert_eq!(cred.expose_password(), Some(secret));

        let revealed = cred.into_revealed_password().expect("password");
        assert!(!format!("{revealed:?} {revealed}").contains(secret));
        assert_eq!(revealed.clone().expose(), secret);
    }

    #[test]
    fn item_ref_rejects_non_tokens() {
        assert!(ItemRef::parse("2f6c1a8e-0b5d-4c1e-9a77-000000000001").is_ok());
        assert!(ItemRef::parse("bad id").is_err());
        assert!(ItemRef::parse("").is_err());
    }
}

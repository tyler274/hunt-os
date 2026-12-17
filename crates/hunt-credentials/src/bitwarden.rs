#![forbid(unsafe_code)]

//! Bitwarden CLI (`bw`) backend.

use std::time::Duration;

use hunt_domain::SiteDomain;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

use crate::runner::{BwInvocation, BwOutput, CommandRunner, ProcessRunner, RunError};
use crate::session::{SessionConfig, SessionSource, SessionToken};
use crate::{
    Credential, CredentialError, CredentialProvider, ItemRef, OperatorApproval, VaultState,
    VaultStatusReport, OPERATOR_UNLOCK_HINT,
};

/// Minimum length of a password generated for a new account.
pub const MIN_GENERATED_PASSWORD_LEN: usize = 24;
const GENERATED_PASSWORD_LEN: usize = 32;
const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ERROR_DETAIL_CHARS: usize = 300;
const BW_LOGIN_ITEM_TYPE: u8 = 1;

/// Credential provider backed by the Bitwarden CLI.
#[derive(Debug)]
pub struct BitwardenProvider<R: CommandRunner = ProcessRunner> {
    runner: R,
    session: SessionConfig,
}

impl BitwardenProvider<ProcessRunner> {
    /// `bw` from `HUNT_BW_BIN` or `PATH`; session from `BW_SESSION` or the session file.
    pub fn from_env() -> Self {
        Self::new(ProcessRunner::from_env(), SessionConfig::from_env())
    }
}

#[derive(Deserialize)]
struct BwStatus {
    status: Option<String>,
    #[serde(rename = "serverUrl")]
    server_url: Option<String>,
}

#[derive(Deserialize)]
struct BwItem {
    id: String,
    #[serde(rename = "type")]
    kind: u8,
    #[serde(default)]
    login: Option<BwLogin>,
}

#[derive(Deserialize)]
struct BwLogin {
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<Zeroizing<String>>,
    #[serde(default)]
    uris: Option<Vec<BwUri>>,
}

#[derive(Deserialize)]
struct BwUri {
    #[serde(default)]
    uri: Option<String>,
}

impl BwItem {
    fn matches(&self, site: &SiteDomain) -> bool {
        self.kind == BW_LOGIN_ITEM_TYPE
            && self
                .login
                .as_ref()
                .and_then(|login| login.uris.as_ref())
                .is_some_and(|uris| {
                    uris.iter()
                        .filter_map(|u| u.uri.as_deref())
                        .filter_map(|raw| SiteDomain::parse(raw).ok())
                        .any(|host| site.covers(&host))
                })
    }

    fn into_credential(self, site: &SiteDomain) -> Result<Credential, CredentialError> {
        let item_ref = ItemRef::parse(&self.id)?;
        let (username, password) = match self.login {
            Some(login) => (
                login.username.filter(|u| !u.trim().is_empty()),
                login
                    .password
                    .filter(|p| !p.is_empty())
                    .map(|p| SecretString::from(p.as_str().to_owned())),
            ),
            None => (None, None),
        };
        Ok(Credential::new(site.clone(), item_ref, username, password))
    }
}

fn parse_state(raw: Option<&str>) -> VaultState {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("unlocked") => VaultState::Unlocked,
        Some("locked") => VaultState::Locked,
        Some("unauthenticated") => VaultState::Unauthenticated,
        _ => VaultState::Unavailable,
    }
}

fn status_hint(state: VaultState, session: &SessionSource) -> String {
    match (state, session) {
        (VaultState::Unlocked, _) => "Vault unlocked; credential lookup and creation are available.".to_owned(),
        (VaultState::Unauthenticated, _) => format!(
            "Bitwarden CLI is not logged in. The operator runs `bw login`, then `{OPERATOR_UNLOCK_HINT}`."
        ),
        (VaultState::Locked, SessionSource::Missing { .. }) => format!(
            "No session provided. The operator runs `{OPERATOR_UNLOCK_HINT}` (or exports BW_SESSION)."
        ),
        (VaultState::Locked, _) => format!(
            "The provided session is locked or expired. The operator runs `{OPERATOR_UNLOCK_HINT}` again."
        ),
        (VaultState::Unavailable, _) => {
            "Bitwarden CLI is unavailable; install `bw` or set HUNT_BW_BIN.".to_owned()
        }
    }
}

/// Removes every known secret from CLI diagnostics and bounds their length.
fn scrub(stderr: &str, secrets: &[&str]) -> String {
    let mut text = stderr.trim().to_owned();
    for secret in secrets.iter().filter(|s| s.len() >= 4) {
        text = text.replace(secret, "[REDACTED]");
    }
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_ERROR_DETAIL_CHARS)
        .collect();
    if text.chars().count() > MAX_ERROR_DETAIL_CHARS {
        out.push('…');
    }
    if out.is_empty() {
        "no diagnostic output".to_owned()
    } else {
        out
    }
}

/// Checks length and that every character class is present.
fn check_strength(password: &str) -> Result<(), CredentialError> {
    if password.chars().count() < MIN_GENERATED_PASSWORD_LEN {
        return Err(CredentialError::WeakGeneratedPassword(
            "shorter than the minimum length",
        ));
    }
    type ClassCheck = (&'static str, fn(&char) -> bool);
    let checks: [ClassCheck; 4] = [
        ("missing an uppercase letter", char::is_ascii_uppercase),
        ("missing a lowercase letter", char::is_ascii_lowercase),
        ("missing a digit", char::is_ascii_digit),
        ("missing a special character", |c: &char| {
            c.is_ascii_punctuation()
        }),
    ];
    for (reason, check) in checks {
        if !password.chars().any(|c| check(&c)) {
            return Err(CredentialError::WeakGeneratedPassword(reason));
        }
    }
    if password
        .chars()
        .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(CredentialError::WeakGeneratedPassword(
            "contains whitespace or control characters",
        ));
    }
    Ok(())
}

fn validate_username(raw: &str) -> Result<&str, CredentialError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 254 {
        return Err(CredentialError::InvalidUsername(
            "must be 1..=254 characters".to_owned(),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(CredentialError::InvalidUsername(
            "must not contain control characters".to_owned(),
        ));
    }
    Ok(trimmed)
}

impl<R: CommandRunner> BitwardenProvider<R> {
    pub fn new(runner: R, session: SessionConfig) -> Self {
        Self { runner, session }
    }

    pub fn runner(&self) -> &R {
        &self.runner
    }

    fn invoke(
        &self,
        operation: &'static str,
        args: &[&str],
        stdin: Option<&SecretString>,
        session: Option<&SessionToken>,
        timeout: Duration,
        secrets: &[&str],
    ) -> Result<BwOutput, CredentialError> {
        let invocation = BwInvocation {
            operation,
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            stdin,
            session,
            timeout,
        };
        let output = self.runner.run(&invocation).map_err(|err| match err {
            RunError::NotFound => CredentialError::CliMissing {
                bin: self.runner.program(),
            },
            RunError::Spawn(source) => CredentialError::CliSpawn { operation, source },
            RunError::Timeout(after) => CredentialError::CliTimeout { operation, after },
        })?;
        if output.success() {
            return Ok(output);
        }
        let mut known: Vec<&str> = secrets.to_vec();
        if let Some(token) = session {
            known.push(token.expose_for_child_env());
        }
        let detail = scrub(&output.stderr, &known);
        if detail.to_ascii_lowercase().contains("vault is locked")
            || detail.to_ascii_lowercase().contains("not logged in")
        {
            return Err(CredentialError::Locked {
                state: VaultState::Locked,
            });
        }
        Err(CredentialError::CliFailed {
            operation,
            code: output.code,
            detail,
        })
    }

    fn query_state(
        &self,
        session: Option<&SessionToken>,
    ) -> Result<(VaultState, Option<String>), CredentialError> {
        let output = self.invoke("status", &["status"], None, session, STATUS_TIMEOUT, &[])?;
        let parsed: BwStatus = serde_json::from_str(output.stdout.trim()).map_err(|err| {
            CredentialError::MalformedOutput {
                operation: "status",
                detail: err.to_string(),
            }
        })?;
        let server_url = parsed
            .server_url
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        Ok((parse_state(parsed.status.as_deref()), server_url))
    }

    /// Resolves the operator's session and confirms `bw` reports the vault unlocked.
    fn unlocked_session(&self) -> Result<SessionToken, CredentialError> {
        let (token, _source) = self.session.resolve()?;
        let token = token.ok_or(CredentialError::Locked {
            state: VaultState::Locked,
        })?;
        match self.query_state(Some(&token))?.0 {
            VaultState::Unlocked => Ok(token),
            state => Err(CredentialError::Locked { state }),
        }
    }

    fn list_items(
        &self,
        site: &SiteDomain,
        session: &SessionToken,
    ) -> Result<Vec<BwItem>, CredentialError> {
        let output = self.invoke(
            "list items",
            &["list", "items", "--search", site.as_str()],
            None,
            Some(session),
            DEFAULT_TIMEOUT,
            &[],
        )?;
        serde_json::from_str(output.stdout.trim()).map_err(|err| CredentialError::MalformedOutput {
            operation: "list items",
            detail: format!("expected a JSON array of items ({})", err.classify_name()),
        })
    }

    fn find_with_session(
        &self,
        site: &SiteDomain,
        session: &SessionToken,
    ) -> Result<Credential, CredentialError> {
        let mut matches: Vec<BwItem> = self
            .list_items(site, session)?
            .into_iter()
            .filter(|item| item.matches(site))
            .collect();
        match matches.len() {
            0 => Err(CredentialError::NotFound { site: site.clone() }),
            1 => matches.remove(0).into_credential(site),
            _ => Err(CredentialError::Ambiguous {
                site: site.clone(),
                item_refs: matches
                    .iter()
                    .map(|item| ItemRef::parse(&item.id))
                    .collect::<Result<_, _>>()?,
            }),
        }
    }

    fn generate_password(&self, session: &SessionToken) -> Result<SecretString, CredentialError> {
        let length = GENERATED_PASSWORD_LEN.to_string();
        let output = self.invoke(
            "generate",
            &[
                "generate",
                "--length",
                &length,
                "--uppercase",
                "--lowercase",
                "--number",
                "--special",
            ],
            None,
            Some(session),
            DEFAULT_TIMEOUT,
            &[],
        )?;
        let password = output.stdout.trim();
        check_strength(password)?;
        Ok(SecretString::from(password.to_owned()))
    }
}

trait ClassifyName {
    fn classify_name(&self) -> &'static str;
}

impl ClassifyName for serde_json::Error {
    fn classify_name(&self) -> &'static str {
        match self.classify() {
            serde_json::error::Category::Io => "io",
            serde_json::error::Category::Syntax => "syntax",
            serde_json::error::Category::Data => "unexpected shape",
            serde_json::error::Category::Eof => "truncated",
        }
    }
}

impl<R: CommandRunner> CredentialProvider for BitwardenProvider<R> {
    fn status(&self) -> Result<VaultStatusReport, CredentialError> {
        let (token, source) = self.session.resolve()?;
        let (vault, server_url) = match self.query_state(token.as_ref()) {
            Ok(state) => state,
            Err(CredentialError::CliMissing { .. }) => (VaultState::Unavailable, None),
            Err(CredentialError::Locked { state }) => (state, None),
            Err(other) => return Err(other),
        };
        // Without a session HuntOS cannot use the vault even if another shell unlocked it.
        let vault = if token.is_none() && vault == VaultState::Unlocked {
            VaultState::Locked
        } else {
            vault
        };
        Ok(VaultStatusReport {
            vault,
            hint: status_hint(vault, &source),
            session: source,
            server_url,
        })
    }

    fn sync(&self) -> Result<(), CredentialError> {
        let session = self.unlocked_session()?;
        self.invoke(
            "sync",
            &["sync"],
            None,
            Some(&session),
            DEFAULT_TIMEOUT,
            &[],
        )?;
        Ok(())
    }

    fn find_login(&self, site: &SiteDomain) -> Result<Credential, CredentialError> {
        let session = self.unlocked_session()?;
        self.find_with_session(site, &session)
    }

    fn create_login(
        &self,
        site: &SiteDomain,
        username: &str,
        _approval: OperatorApproval,
    ) -> Result<Credential, CredentialError> {
        let username = validate_username(username)?;
        let session = self.unlocked_session()?;
        match self.find_with_session(site, &session) {
            Ok(existing) => {
                return Err(CredentialError::AlreadyExists {
                    site: site.clone(),
                    item_ref: existing.item_ref.clone(),
                })
            }
            Err(CredentialError::NotFound { .. }) => {}
            Err(other) => return Err(other),
        }

        let password = self.generate_password(&session)?;
        let item = Zeroizing::new(
            json!({
                "type": BW_LOGIN_ITEM_TYPE,
                "name": format!("HuntOS: {site}"),
                "notes": "Created by HuntOS with operator approval.",
                "favorite": false,
                "reprompt": 0,
                "login": {
                    "username": username,
                    "password": password.expose_secret(),
                    "uris": [{ "match": null, "uri": format!("https://{site}") }],
                },
            })
            .to_string(),
        );
        let item_json = SecretString::from(item.as_str().to_owned());
        let secrets = [password.expose_secret()];

        let encoded = self.invoke(
            "encode",
            &["encode"],
            Some(&item_json),
            Some(&session),
            DEFAULT_TIMEOUT,
            &secrets,
        )?;
        let encoded = SecretString::from(encoded.stdout.trim().to_owned());
        let created = self.invoke(
            "create item",
            &["create", "item"],
            Some(&encoded),
            Some(&session),
            DEFAULT_TIMEOUT,
            &secrets,
        )?;
        let created: BwItem = serde_json::from_str(created.stdout.trim()).map_err(|err| {
            CredentialError::MalformedOutput {
                operation: "create item",
                detail: format!("expected the created item JSON ({})", err.classify_name()),
            }
        })?;
        let item_ref = ItemRef::parse(&created.id)?;

        // Read the item back from the vault so the password is only used once it is persisted.
        let stored = self.invoke(
            "get item",
            &["get", "item", item_ref.as_str()],
            None,
            Some(&session),
            DEFAULT_TIMEOUT,
            &secrets,
        )?;
        let stored: BwItem = serde_json::from_str(stored.stdout.trim()).map_err(|err| {
            CredentialError::MalformedOutput {
                operation: "get item",
                detail: format!("expected the stored item JSON ({})", err.classify_name()),
            }
        })?;
        let persisted = stored.id == item_ref.as_str()
            && stored
                .login
                .as_ref()
                .and_then(|l| l.password.as_ref())
                .is_some_and(|p| p.as_str() == password.expose_secret());
        if !persisted {
            return Err(CredentialError::CreateNotPersisted { item_ref });
        }
        Ok(Credential::new(
            site.clone(),
            item_ref,
            Some(username.to_owned()),
            Some(password),
        ))
    }
}

#[cfg(test)]
pub(crate) mod tests;

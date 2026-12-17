#![forbid(unsafe_code)]

//! Operator-provided Bitwarden session token: `BW_SESSION` or a private `0600` file.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::CredentialError;

/// Environment variable `bw` reads its session token from.
pub const BW_SESSION_ENV: &str = "BW_SESSION";
/// Overrides the session file location.
pub const SESSION_FILE_ENV: &str = "HUNT_BW_SESSION_FILE";

const MAX_SESSION_FILE_BYTES: u64 = 4096;

/// An unlocked-vault session token. Redacted from `Debug`/`Display` and zeroized on drop.
pub struct SessionToken(SecretString);

impl SessionToken {
    pub fn new(raw: SecretString) -> Option<Self> {
        let trimmed = raw.expose_secret().trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(Self(SecretString::from(trimmed.to_owned())))
        }
    }

    pub(crate) fn expose_for_child_env(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken([REDACTED])")
    }
}

/// Where the session token came from (never the token itself).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionSource {
    Env,
    File { path: PathBuf },
    Missing { path: PathBuf },
}

/// How to locate the session token: an explicit env value (taken from `BW_SESSION`) or a file.
#[derive(Debug)]
pub struct SessionConfig {
    env_token: Option<SessionToken>,
    file: PathBuf,
}

/// Default session file: `$HUNT_BW_SESSION_FILE`, else `~/.config/bw-session`.
pub fn default_session_file() -> PathBuf {
    if let Some(path) = std::env::var_os(SESSION_FILE_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    match std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        Some(home) => PathBuf::from(home).join(".config").join("bw-session"),
        None => PathBuf::from(".config").join("bw-session"),
    }
}

impl SessionConfig {
    /// Reads `BW_SESSION` from the environment and uses [`default_session_file`].
    pub fn from_env() -> Self {
        let env_token = std::env::var(BW_SESSION_ENV)
            .ok()
            .and_then(|raw| SessionToken::new(SecretString::from(raw)));
        Self {
            env_token,
            file: default_session_file(),
        }
    }

    /// Explicit configuration, used by tests and callers that resolve paths themselves.
    pub fn new(env_token: Option<SessionToken>, file: impl Into<PathBuf>) -> Self {
        Self {
            env_token,
            file: file.into(),
        }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Resolves the token. `Ok(None)` means no session was provided (vault effectively locked).
    /// A session file that exists but is not a private regular file owned by the current user is
    /// refused with a typed error rather than silently ignored.
    pub fn resolve(&self) -> Result<(Option<SessionToken>, SessionSource), CredentialError> {
        if let Some(token) = &self.env_token {
            return Ok((
                Some(SessionToken(SecretString::from(
                    token.0.expose_secret().to_owned(),
                ))),
                SessionSource::Env,
            ));
        }
        let path = self.file.clone();
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((None, SessionSource::Missing { path }));
            }
            Err(source) => return Err(CredentialError::SessionFileUnreadable { path, source }),
        };
        let metadata =
            file.metadata()
                .map_err(|source| CredentialError::SessionFileUnreadable {
                    path: path.clone(),
                    source,
                })?;
        if !metadata.is_file() {
            return Err(CredentialError::SessionFileNotRegular { path });
        }
        check_private(&path, &metadata)?;

        let mut raw = Zeroizing::new(String::new());
        (&mut file)
            .take(MAX_SESSION_FILE_BYTES)
            .read_to_string(&mut raw)
            .map_err(|source| CredentialError::SessionFileUnreadable {
                path: path.clone(),
                source,
            })?;
        match SessionToken::new(SecretString::from(raw.as_str().to_owned())) {
            Some(token) => Ok((Some(token), SessionSource::File { path })),
            None => Err(CredentialError::SessionFileEmpty { path }),
        }
    }
}

#[cfg(unix)]
fn check_private(path: &Path, metadata: &std::fs::Metadata) -> Result<(), CredentialError> {
    use std::os::unix::fs::MetadataExt;

    let mode = metadata.mode() & 0o7777;
    if mode & 0o077 != 0 {
        return Err(CredentialError::SessionFileInsecure {
            path: path.to_owned(),
            mode,
        });
    }
    let current = rustix::process::getuid().as_raw();
    if metadata.uid() != current {
        return Err(CredentialError::SessionFileNotOwned {
            path: path.to_owned(),
            owner: metadata.uid(),
            current,
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_private(_path: &Path, _metadata: &std::fs::Metadata) -> Result<(), CredentialError> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn write_session(dir: &Path, mode: u32, body: &str) -> PathBuf {
        let path = dir.join("bw-session");
        std::fs::write(&path, body).expect("write");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("chmod");
        path
    }

    #[test]
    fn private_file_resolves_and_redacts() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = write_session(dir.path(), 0o600, "fake-session-token\n");
        let (token, source) = SessionConfig::new(None, &path).resolve().expect("resolve");
        let token = token.expect("token");
        assert_eq!(token.expose_for_child_env(), "fake-session-token");
        assert_eq!(source, SessionSource::File { path });
        assert!(!format!("{token:?}").contains("fake-session-token"));
    }

    #[test]
    fn group_or_world_readable_file_is_refused() {
        let dir = tempfile::tempdir().expect("tmp");
        for mode in [0o640, 0o604, 0o644, 0o660] {
            let path = write_session(dir.path(), mode, "fake-session-token");
            let err = SessionConfig::new(None, &path)
                .resolve()
                .expect_err("insecure file must be refused");
            assert!(
                matches!(err, CredentialError::SessionFileInsecure { mode: m, .. } if m == mode),
                "{err:?}"
            );
            assert!(!err.to_string().contains("fake-session-token"));
        }
    }

    #[test]
    fn missing_file_is_not_an_error_and_env_wins() {
        let dir = tempfile::tempdir().expect("tmp");
        let missing = dir.path().join("absent");
        let (token, source) = SessionConfig::new(None, &missing)
            .resolve()
            .expect("resolve");
        assert!(token.is_none());
        assert_eq!(
            source,
            SessionSource::Missing {
                path: missing.clone()
            }
        );

        let env = SessionToken::new(SecretString::from("env-token".to_owned()));
        let (token, source) = SessionConfig::new(env, &missing)
            .resolve()
            .expect("resolve");
        assert_eq!(token.expect("token").expose_for_child_env(), "env-token");
        assert_eq!(source, SessionSource::Env);
    }

    #[test]
    fn empty_file_and_directory_are_refused() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = write_session(dir.path(), 0o600, "  \n");
        assert!(matches!(
            SessionConfig::new(None, &path).resolve(),
            Err(CredentialError::SessionFileEmpty { .. })
        ));
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).expect("mkdir");
        std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        assert!(matches!(
            SessionConfig::new(None, &sub).resolve(),
            Err(CredentialError::SessionFileNotRegular { .. })
        ));
    }
}

#![forbid(unsafe_code)]

//! Process boundary for the `bw` CLI, behind a trait so tests never touch a real vault.

use std::fmt;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use secrecy::{ExposeSecret, SecretString};
use zeroize::Zeroizing;

use crate::session::{SessionToken, BW_SESSION_ENV};

/// Upper bound on captured stdout; a vault search never legitimately exceeds this.
const MAX_STDOUT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_STDERR_BYTES: u64 = 64 * 1024;

/// One `bw` invocation. The session token travels only through the child's environment and the
/// optional payload only through stdin; neither is ever placed in `args`.
pub struct BwInvocation<'a> {
    pub operation: &'static str,
    pub args: Vec<String>,
    pub stdin: Option<&'a SecretString>,
    pub session: Option<&'a SessionToken>,
    pub timeout: Duration,
}

impl fmt::Debug for BwInvocation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BwInvocation")
            .field("operation", &self.operation)
            .field("args", &self.args)
            .field("stdin", &self.stdin.map(|_| "[REDACTED]"))
            .field("session", &self.session.map(|_| "[REDACTED]"))
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Captured result of a finished `bw` process. Stdout may hold secrets and is zeroized on drop.
pub struct BwOutput {
    pub code: Option<i32>,
    pub stdout: Zeroizing<String>,
    pub stderr: String,
}

impl BwOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

impl fmt::Debug for BwOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BwOutput")
            .field("code", &self.code)
            .field("stdout", &"[REDACTED]")
            .field("stderr_len", &self.stderr.len())
            .finish()
    }
}

/// Failure to run the process at all (as opposed to a non-zero exit).
#[derive(Debug)]
pub enum RunError {
    NotFound,
    Spawn(std::io::Error),
    Timeout(Duration),
}

/// Executes `bw` invocations. Implemented by [`ProcessRunner`] and by test fakes.
pub trait CommandRunner {
    fn run(&self, invocation: &BwInvocation<'_>) -> Result<BwOutput, RunError>;
    /// Program name used in error messages.
    fn program(&self) -> String;
}

/// Runs the real `bw` binary with a scrubbed, non-interactive environment.
#[derive(Debug, Clone)]
pub struct ProcessRunner {
    bin: PathBuf,
}

impl ProcessRunner {
    pub fn new(bin: impl Into<PathBuf>) -> Self {
        Self { bin: bin.into() }
    }

    /// Uses `HUNT_BW_BIN` when set, otherwise `bw` from `PATH`.
    pub fn from_env() -> Self {
        let bin = std::env::var("HUNT_BW_BIN")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "bw".to_owned());
        Self::new(bin)
    }
}

impl CommandRunner for ProcessRunner {
    fn program(&self) -> String {
        self.bin.display().to_string()
    }

    fn run(&self, invocation: &BwInvocation<'_>) -> Result<BwOutput, RunError> {
        let mut command = Command::new(&self.bin);
        command
            .args(&invocation.args)
            .env_remove(BW_SESSION_ENV)
            // Never let bw fall back to an interactive master-password prompt.
            .env("BW_NOINTERACTION", "true")
            .stdin(if invocation.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(session) = invocation.session {
            command.env(BW_SESSION_ENV, session.expose_for_child_env());
        }

        let mut child = command.spawn().map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => RunError::NotFound,
            _ => RunError::Spawn(err),
        })?;

        let stdin_writer = match (invocation.stdin, child.stdin.take()) {
            (Some(payload), Some(mut pipe)) => {
                let bytes = Zeroizing::new(payload.expose_secret().as_bytes().to_vec());
                Some(thread::spawn(move || {
                    // A write error surfaces as a non-zero exit of bw itself.
                    let _ignored = pipe.write_all(&bytes);
                }))
            }
            _ => None,
        };
        let stdout_reader = child.stdout.take().map(|pipe| {
            thread::spawn(move || {
                let mut buf = Zeroizing::new(Vec::new());
                let _ignored = pipe.take(MAX_STDOUT_BYTES).read_to_end(&mut buf);
                buf
            })
        });
        let stderr_reader = child.stderr.take().map(|pipe| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ignored = pipe.take(MAX_STDERR_BYTES).read_to_end(&mut buf);
                buf
            })
        });

        let deadline = Instant::now() + invocation.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _killed = child.kill();
                    let _reaped = child.wait();
                    return Err(RunError::Timeout(invocation.timeout));
                }
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(err) => {
                    let _killed = child.kill();
                    let _reaped = child.wait();
                    return Err(RunError::Spawn(err));
                }
            }
        };

        if let Some(handle) = stdin_writer {
            let _joined = handle.join();
        }
        let stdout_bytes = stdout_reader
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stderr_bytes = stderr_reader
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        Ok(BwOutput {
            code: status.code(),
            stdout: Zeroizing::new(String::from_utf8_lossy(&stdout_bytes).into_owned()),
            stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
        })
    }
}

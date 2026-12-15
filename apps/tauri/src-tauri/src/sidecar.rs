#![forbid(unsafe_code)]

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub const DEFAULT_TELEMETRY_CAPACITY: usize = 256;
const GRACEFUL_STOP_TIMEOUT_MS: u64 = 300;
const FORBIDDEN_SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "fish",
    "csh",
    "ksh",
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
];

/// Allowlisted local sidecar roles supervised by `HuntDesktopHost`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidecarKind {
    HuntMcp,
    AntigravityOrchestrator,
}

/// Validated launch specification for a supervised local sidecar process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarLaunchSpec {
    pub kind: SidecarKind,
    pub executable: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub working_dir: Option<PathBuf>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Origin stream of a captured sidecar output line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryStream {
    Stdout,
    Stderr,
}

/// Single captured output line from a supervised sidecar (with parsed NDJSON when applicable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryLine {
    pub stream: TelemetryStream,
    pub raw: String,
    pub parsed: Option<Value>,
    pub is_safety_pause: bool,
}

/// Lifecycle state of the supervised sidecar process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SidecarState {
    Stopped,
    Running {
        pid: u32,
        kind: SidecarKind,
    },
    Exited {
        code: Option<i32>,
        kind: SidecarKind,
    },
}

/// Serializable snapshot of sidecar liveness and buffered NDJSON telemetry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarStatusSnapshot {
    pub state: SidecarState,
    pub telemetry_buffered: usize,
    pub safety_pause_count: usize,
    pub recent_telemetry: Vec<TelemetryLine>,
}

/// Typed errors raised by `SidecarSupervisor`.
#[derive(Debug, Error)]
pub enum SidecarError {
    #[error("rejected disallowed sidecar executable {executable:?}: {reason}")]
    DisallowedExecutable { executable: PathBuf, reason: String },
    #[error("rejected disallowed sidecar argument {arg:?}: {reason}")]
    DisallowedArgument { arg: String, reason: String },
    #[error("sidecar is already running (pid={pid})")]
    AlreadyRunning { pid: u32 },
    #[error("no running sidecar process")]
    NotRunning,
    #[error("failed to spawn sidecar {executable:?}: {source}")]
    Spawn {
        executable: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("sidecar I/O error: {0}")]
    Io(#[from] std::io::Error),
}

struct RunningSidecar {
    kind: SidecarKind,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout_thread: Option<JoinHandle<()>>,
    stderr_thread: Option<JoinHandle<()>>,
}

/// Supervised local child-process manager for `hunt-mcp` and the Python Antigravity SDK sidecar.
/// Guarantees allowlisted executables (no arbitrary shells), bounded NDJSON telemetry capture,
/// and deterministic child cleanup on `stop()` and `Drop`.
pub struct SidecarSupervisor {
    ring_capacity: usize,
    telemetry: Arc<Mutex<VecDeque<TelemetryLine>>>,
    running: Option<RunningSidecar>,
    last_exited: Option<(SidecarKind, Option<i32>)>,
}

impl fmt::Debug for SidecarSupervisor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SidecarSupervisor")
            .field("ring_capacity", &self.ring_capacity)
            .field("has_running", &self.running.is_some())
            .field("last_exited", &self.last_exited)
            .finish()
    }
}

impl Default for SidecarSupervisor {
    fn default() -> Self {
        Self::new(DEFAULT_TELEMETRY_CAPACITY)
    }
}

impl SidecarSupervisor {
    pub fn new(ring_capacity: usize) -> Self {
        Self {
            ring_capacity: ring_capacity.max(1),
            telemetry: Arc::new(Mutex::new(VecDeque::with_capacity(ring_capacity.max(1)))),
            running: None,
            last_exited: None,
        }
    }

    /// Validates `spec` against the strict non-shell allowlist and spawns the child process.
    pub fn start(
        &mut self,
        spec: SidecarLaunchSpec,
    ) -> Result<SidecarStatusSnapshot, SidecarError> {
        self.poll_exit();
        if let Some(ref active) = self.running {
            return Err(SidecarError::AlreadyRunning {
                pid: active.child.id(),
            });
        }

        validate_launch_spec(&spec)?;

        let mut cmd = Command::new(&spec.executable);
        cmd.args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(ref dir) = spec.working_dir {
            cmd.current_dir(dir);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn().map_err(|source| SidecarError::Spawn {
            executable: spec.executable.clone(),
            source,
        })?;

        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        if let Ok(mut buf) = self.telemetry.lock() {
            buf.clear();
        }
        self.last_exited = None;

        let stdout_thread = stdout.map(|out| {
            let ring = Arc::clone(&self.telemetry);
            let cap = self.ring_capacity;
            thread::spawn(move || {
                capture_stream(BufReader::new(out), TelemetryStream::Stdout, ring, cap);
            })
        });

        let stderr_thread = stderr.map(|err_stream| {
            let ring = Arc::clone(&self.telemetry);
            let cap = self.ring_capacity;
            thread::spawn(move || {
                capture_stream(
                    BufReader::new(err_stream),
                    TelemetryStream::Stderr,
                    ring,
                    cap,
                );
            })
        });

        self.running = Some(RunningSidecar {
            kind: spec.kind,
            child,
            stdin,
            stdout_thread,
            stderr_thread,
        });

        Ok(self.status())
    }

    /// Sends a single newline-delimited message to the running sidecar's stdin (e.g. JSON-RPC to `hunt-mcp`).
    pub fn send_stdin_line(&mut self, line: &str) -> Result<(), SidecarError> {
        self.poll_exit();
        let Some(ref mut active) = self.running else {
            return Err(SidecarError::NotRunning);
        };
        let Some(ref mut stdin) = active.stdin else {
            return Err(SidecarError::NotRunning);
        };
        writeln!(stdin, "{line}")?;
        stdin.flush()?;
        Ok(())
    }

    /// Non-blockingly refreshes process state and returns a snapshot of telemetry & safety pauses.
    pub fn status(&mut self) -> SidecarStatusSnapshot {
        self.poll_exit();
        let state = if let Some(ref active) = self.running {
            SidecarState::Running {
                pid: active.child.id(),
                kind: active.kind,
            }
        } else if let Some((kind, code)) = self.last_exited {
            SidecarState::Exited { code, kind }
        } else {
            SidecarState::Stopped
        };

        let recent_telemetry = self.recent_telemetry();
        let safety_pause_count = recent_telemetry
            .iter()
            .filter(|line| line.is_safety_pause)
            .count();

        SidecarStatusSnapshot {
            state,
            telemetry_buffered: recent_telemetry.len(),
            safety_pause_count,
            recent_telemetry,
        }
    }

    /// Returns a cloned snapshot of buffered telemetry lines in chronological order.
    pub fn recent_telemetry(&self) -> Vec<TelemetryLine> {
        self.telemetry
            .lock()
            .map(|guard| guard.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Gracefully stops the supervised sidecar (closing stdin, waiting briefly, then killing and
    /// reaping the child process + joining reader threads so zero processes leak).
    pub fn stop(&mut self) -> Result<SidecarStatusSnapshot, SidecarError> {
        let Some(mut active) = self.running.take() else {
            return Ok(self.status());
        };

        // Close stdin first so stdio servers like `hunt-mcp` exit cleanly on EOF.
        drop(active.stdin.take());

        let deadline = Instant::now() + Duration::from_millis(GRACEFUL_STOP_TIMEOUT_MS);
        let mut exit_code: Option<i32> = None;
        let mut exited = false;

        while Instant::now() < deadline {
            match active.child.try_wait() {
                Ok(Some(status)) => {
                    exit_code = status.code();
                    exited = true;
                    break;
                }
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }

        if !exited {
            let _ = active.child.kill();
            if let Ok(status) = active.child.wait() {
                exit_code = status.code();
            }
        }

        if let Some(handle) = active.stdout_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = active.stderr_thread.take() {
            let _ = handle.join();
        }

        self.last_exited = Some((active.kind, exit_code));
        Ok(self.status())
    }

    fn poll_exit(&mut self) {
        let exited = if let Some(ref mut active) = self.running {
            match active.child.try_wait() {
                Ok(Some(status)) => Some((active.kind, status.code())),
                _ => None,
            }
        } else {
            None
        };

        if let Some((kind, code)) = exited {
            if let Some(mut active) = self.running.take() {
                drop(active.stdin.take());
                if let Some(handle) = active.stdout_thread.take() {
                    let _ = handle.join();
                }
                if let Some(handle) = active.stderr_thread.take() {
                    let _ = handle.join();
                }
            }
            self.last_exited = Some((kind, code));
        }
    }
}

impl Drop for SidecarSupervisor {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Validates that `spec` targets an allowlisted HuntOS sidecar binary (never an arbitrary shell).
pub fn validate_launch_spec(spec: &SidecarLaunchSpec) -> Result<(), SidecarError> {
    let raw_name = spec
        .executable
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SidecarError::DisallowedExecutable {
            executable: spec.executable.clone(),
            reason: "executable path has no valid file name".to_owned(),
        })?;
    let lower = raw_name.to_ascii_lowercase();

    if FORBIDDEN_SHELLS.contains(&lower.as_str()) {
        return Err(SidecarError::DisallowedExecutable {
            executable: spec.executable.clone(),
            reason: "shell interpreters are forbidden for supervised sidecars".to_owned(),
        });
    }

    let allowed = match spec.kind {
        SidecarKind::HuntMcp => {
            lower == "hunt-mcp" || lower == "hunt-mcp.exe" || lower.starts_with("hunt_mcp-")
        }
        SidecarKind::AntigravityOrchestrator => {
            lower == "python3"
                || lower == "python"
                || lower == "python3.exe"
                || lower == "python.exe"
                || lower.starts_with("python3.")
                || lower == "hunt-orchestrator"
        }
    };

    if !allowed {
        return Err(SidecarError::DisallowedExecutable {
            executable: spec.executable.clone(),
            reason: format!(
                "binary {raw_name:?} is not allowlisted for sidecar kind {:?}",
                spec.kind
            ),
        });
    }

    for arg in &spec.args {
        if arg.contains('\0') {
            return Err(SidecarError::DisallowedArgument {
                arg: arg.clone(),
                reason: "null bytes are forbidden".to_owned(),
            });
        }
        if spec.kind == SidecarKind::AntigravityOrchestrator && arg == "-c" {
            return Err(SidecarError::DisallowedArgument {
                arg: arg.clone(),
                reason: "inline '-c' code execution is forbidden; launch a module or file"
                    .to_owned(),
            });
        }
    }

    Ok(())
}

fn capture_stream<R: BufRead>(
    mut reader: R,
    stream: TelemetryStream,
    ring: Arc<Mutex<VecDeque<TelemetryLine>>>,
    capacity: usize,
) {
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim_end_matches(['\r', '\n']).to_owned();
                if trimmed.is_empty() {
                    continue;
                }
                let parsed = serde_json::from_str::<Value>(&trimmed).ok();
                let is_safety_pause = parsed.as_ref().is_some_and(detect_safety_pause_json);
                let entry = TelemetryLine {
                    stream,
                    raw: trimmed,
                    parsed,
                    is_safety_pause,
                };
                if let Ok(mut guard) = ring.lock() {
                    while guard.len() >= capacity {
                        let _ = guard.pop_front();
                    }
                    guard.push_back(entry);
                }
            }
        }
    }
}

fn detect_safety_pause_json(val: &Value) -> bool {
    if val
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("safety_pause"))
    {
        return true;
    }
    if val
        .get("event_type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("safety_pause"))
    {
        return true;
    }
    if val.get("pause_reason").is_some() {
        return true;
    }
    val.get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("paused"))
}

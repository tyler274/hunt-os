#![forbid(unsafe_code)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use crate::integrations::patch::{plan, Plan};
use crate::integrations::{Scope, Target};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
    pub fix: Option<String>,
}

#[derive(Debug)]
pub struct DoctorReport {
    pub checks: Vec<Check>,
}

impl DoctorReport {
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|check| check.ok)
    }

    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        for check in &self.checks {
            let state = if check.ok { "ok" } else { "fail" };
            lines.push(format!("{state}  {}  {}", check.name, check.detail));
            if let Some(fix) = &check.fix {
                lines.push(format!("     fix: {fix}"));
            }
        }
        lines.join("\n")
    }
}

/// Run every doctor check against `project` and `home`.
///
/// `binary` is the agent-board executable under test. MCP stdio is probed with
/// an `initialize` handshake against a temporary board database.
pub fn run(binary: &Path, project: &Path, home: &Path) -> DoctorReport {
    let mut checks = vec![
        binary_on_path(),
        board_health(project),
        mcp_handshake(binary),
    ];
    if let Some(check) = vscode_extension(project) {
        checks.push(check);
    }
    checks.extend(registrations(project, home));
    DoctorReport { checks }
}

/// The shipped VS Code extension must pass `--board-db`. A missing file is not
/// a failure: most projects never vendor the extension.
fn vscode_extension(project: &Path) -> Option<Check> {
    let path = project.join("integrations/agent-board/vscode-extension/extension.js");
    let source = fs::read_to_string(&path).ok()?;
    let passes_board_db = source.contains("--board-db");
    let stub_status_only = source.contains(r#"["status"]"#) || source.contains("['status']");
    if passes_board_db && !stub_status_only {
        Some(Check {
            name: "vscode-extension",
            ok: true,
            detail: format!("{} passes --board-db", path.display()),
            fix: None,
        })
    } else {
        Some(Check {
            name: "vscode-extension",
            ok: false,
            detail: format!(
                "{} still calls agent-board status without --board-db",
                path.display()
            ),
            fix: Some(
                "update integrations/agent-board/vscode-extension/extension.js to pass --board-db"
                    .into(),
            ),
        })
    }
}

fn binary_on_path() -> Check {
    match which("agent-board") {
        Some(path) => Check {
            name: "binary",
            ok: true,
            detail: format!("agent-board on PATH ({})", path.display()),
            fix: None,
        },
        None => Check {
            name: "binary",
            ok: false,
            detail: "agent-board is not on PATH".into(),
            fix: Some("cargo install agent-board-cli --locked".into()),
        },
    }
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        let candidate = dir.join(name);
        candidate.is_file().then_some(candidate)
    })
}

fn board_health(project: &Path) -> Check {
    let dir = project.join(".agent-board");
    let db = dir.join("board.db");
    if !db.is_file() {
        return Check {
            name: "board",
            ok: false,
            detail: "no .agent-board/board.db in the project".into(),
            fix: Some("agent-board init".into()),
        };
    }
    let mut problems = Vec::new();
    if let Ok(meta) = fs::metadata(&dir) {
        if !mode_private(&meta, 0o077) {
            problems.push("directory is group or world accessible".to_owned());
        }
    }
    if let Ok(meta) = fs::metadata(&db) {
        if !mode_private(&meta, 0o077) {
            problems.push("database is group or world accessible".to_owned());
        }
    }
    match fs::read(&db) {
        Ok(bytes) if bytes.starts_with(b"SQLite format 3\0") => {}
        Ok(_) => problems.push("database header is not SQLite".to_owned()),
        Err(error) => problems.push(format!("database is unreadable: {error}")),
    }
    // WAL sidecars appear after the first write. A missing sidecar is healthy;
    // a sidecar that is group or world accessible is not.
    for sidecar in [db.with_extension("db-wal"), db.with_extension("db-shm")] {
        if let Ok(meta) = fs::metadata(&sidecar) {
            if !mode_private(&meta, 0o077) {
                problems.push(format!(
                    "{} is group or world accessible",
                    sidecar.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
    }
    if problems.is_empty() {
        Check {
            name: "board",
            ok: true,
            detail: "SQLite header present and private permissions".into(),
            fix: None,
        }
    } else {
        Check {
            name: "board",
            ok: false,
            detail: problems.join("; "),
            fix: Some("agent-board init".into()),
        }
    }
}

fn mode_private(meta: &fs::Metadata, mask: u32) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & mask == 0
    }
    #[cfg(not(unix))]
    {
        let _ = (meta, mask);
        true
    }
}

fn mcp_handshake(binary: &Path) -> Check {
    let help = Command::new(binary).arg("--help").output();
    match help {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            if !text.contains("mcp") {
                return Check {
                    name: "mcp",
                    ok: false,
                    detail: "binary help does not list the mcp subcommand".into(),
                    fix: Some("reinstall agent-board-cli".into()),
                };
            }
        }
        Ok(output) => {
            return Check {
                name: "mcp",
                ok: false,
                detail: format!("binary --help exited {}", output.status),
                fix: Some("reinstall agent-board-cli".into()),
            }
        }
        Err(error) => {
            return Check {
                name: "mcp",
                ok: false,
                detail: format!("could not run binary: {error}"),
                fix: Some("reinstall agent-board-cli".into()),
            }
        }
    }
    handshake_initialize(binary)
}

/// Send one `initialize` request over stdio and require the agent-board reply.
/// The child is killed on timeout so a hung server cannot stall doctor.
/// The handshake uses a temporary database so doctor does not need a project board.
fn handshake_initialize(binary: &Path) -> Check {
    let dir = match tempfile_dir() {
        Ok(dir) => dir,
        Err(error) => {
            return Check {
                name: "mcp",
                ok: false,
                detail: format!("could not create a temporary board directory: {error}"),
                fix: Some("reinstall agent-board-cli".into()),
            }
        }
    };
    let board = dir.join("board.db");
    let mut child = match Command::new(binary)
        .args(["mcp", "--board-db"])
        .arg(&board)
        .env_remove("HUNT_BOARD_DB")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            let _ = fs::remove_dir_all(&dir);
            return Check {
                name: "mcp",
                ok: false,
                detail: format!("could not start mcp: {error}"),
                fix: Some("reinstall agent-board-cli".into()),
            };
        }
    };
    let request = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
    let wrote = child
        .stdin
        .take()
        .and_then(|mut stdin| stdin.write_all(request.as_bytes()).ok());
    if wrote.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&dir);
        return Check {
            name: "mcp",
            ok: false,
            detail: "could not write the initialize request".into(),
            fix: Some("reinstall agent-board-cli".into()),
        };
    }
    let reply = child.stdout.take().and_then(|stdout| {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let _ = sender.send(line);
        });
        receiver.recv_timeout(Duration::from_secs(5)).ok()
    });
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&dir);
    match reply {
        Some(line) if line.contains("\"agent-board\"") && line.contains("\"protocolVersion\"") => {
            Check {
                name: "mcp",
                ok: true,
                detail: "stdio initialize handshake succeeded".into(),
                fix: None,
            }
        }
        Some(_) => Check {
            name: "mcp",
            ok: false,
            detail: "stdio initialize handshake returned an unexpected reply".into(),
            fix: Some("reinstall agent-board-cli".into()),
        },
        None => Check {
            name: "mcp",
            ok: false,
            detail: "stdio initialize handshake timed out".into(),
            fix: Some("reinstall agent-board-cli".into()),
        },
    }
}

fn registrations(project: &Path, home: &Path) -> Vec<Check> {
    let mut checks = Vec::new();
    for target in Target::ALL {
        for scope in [Scope::Project, Scope::User] {
            let installed = target.installed(scope, project, home);
            for reg in target.files(scope, project, home) {
                let current = fs::read_to_string(&reg.path).ok();
                // An absent harness with no registration file is not drift.
                if current.is_none() && !installed {
                    continue;
                }
                let board_db = crate::integrations::board_db_path(project);
                let drifted = match plan(&reg, current.as_deref(), &board_db) {
                    Plan::Unchanged => None,
                    Plan::Write { .. } => Some("missing or incomplete".to_owned()),
                    Plan::Invalid { reason, .. } => Some(reason),
                };
                if let Some(reason) = drifted {
                    checks.push(Check {
                        name: registration_name(target),
                        ok: false,
                        detail: format!("{} ({reason})", reg.path.display()),
                        fix: Some(format!(
                            "agent-board setup --target {} --scope {} --yes",
                            target.name(),
                            scope_name(scope)
                        )),
                    });
                } else {
                    checks.push(Check {
                        name: registration_name(target),
                        ok: true,
                        detail: format!("{} matches", reg.path.display()),
                        fix: None,
                    });
                }
            }
        }
    }
    if checks.is_empty() {
        checks.push(Check {
            name: "registration",
            ok: true,
            detail: "no IDE or harness registration to verify".into(),
            fix: None,
        });
    }
    checks
}

fn registration_name(target: Target) -> &'static str {
    match target {
        Target::Antigravity => "registration:antigravity",
        Target::Claude => "registration:claude",
        Target::Cursor => "registration:cursor",
        Target::Vscode => "registration:vscode",
        Target::Codex => "registration:codex",
        Target::Opencode => "registration:opencode",
        Target::Windsurf => "registration:windsurf",
        Target::Zed => "registration:zed",
        Target::Gemini => "registration:gemini",
        Target::Hermes => "registration:hermes",
        Target::Orca => "registration:orca",
    }
}

fn scope_name(scope: Scope) -> &'static str {
    match scope {
        Scope::Project => "project",
        Scope::User => "user",
    }
}

fn tempfile_dir() -> std::io::Result<PathBuf> {
    let mut dir = std::env::temp_dir();
    dir.push(format!(
        "agent-board-doctor-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir(&dir)?;
    Ok(dir)
}

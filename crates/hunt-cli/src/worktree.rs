//! Claim a git worktree on the board and run a command inside it.
//!
//! The board records who holds `worktree:<absolute-path>`. The run refuses to
//! start unless that agent holds the claim, and on Linux it confines writes
//! with bubblewrap. Reads of the system toolchain stay visible. If `bwrap` is
//! not on `PATH`, the command exits before the child starts.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use agent_board::{board_db_path, AgentId, BoardCommand, BoardReply, BoardStore, ResourceKey};

use crate::{CliError, CommandOutcome};

const WORKTREE_PREFIX: &str = "worktree:";

/// `hunt board worktree add|run|remove`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeAction {
    Add {
        db_path: Option<PathBuf>,
        agent: String,
        path: PathBuf,
        ttl_secs: u32,
    },
    Run {
        db_path: Option<PathBuf>,
        agent: String,
        path: PathBuf,
        command: Vec<OsString>,
    },
    Remove {
        db_path: Option<PathBuf>,
        agent: String,
        path: PathBuf,
    },
}

pub(super) fn parse(args: &[String]) -> Result<WorktreeAction, CliError> {
    let Some((verb, rest)) = args.split_first() else {
        return Err(CliError::InvalidArgs(
            "usage: hunt board worktree add|run|remove --agent ID --path PATH".into(),
        ));
    };
    let mut agent = None;
    let mut path = None;
    let mut db_path = None;
    let mut ttl_secs = 900_u32;
    let mut command = Vec::new();
    let mut args = rest.iter();
    while let Some(flag) = args.next() {
        if flag == "--" {
            command.extend(args.map(OsString::from));
            break;
        }
        let value = args
            .next()
            .ok_or_else(|| CliError::InvalidArgs(format!("missing value for {flag}")))?;
        match flag.as_str() {
            "--agent" => agent = Some(value.clone()),
            "--path" => path = Some(PathBuf::from(value)),
            "--board-db" => db_path = Some(PathBuf::from(value)),
            "--ttl-secs" if verb == "add" => {
                ttl_secs = value.parse().map_err(|error| {
                    CliError::InvalidArgs(format!("invalid --ttl-secs: {error}"))
                })?;
            }
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for board worktree {verb}: {other}"
                )))
            }
        }
    }
    let agent = agent
        .ok_or_else(|| CliError::InvalidArgs(format!("board worktree {verb} requires --agent")))?;
    let path = path
        .ok_or_else(|| CliError::InvalidArgs(format!("board worktree {verb} requires --path")))?;
    match verb.as_str() {
        "add" => Ok(WorktreeAction::Add {
            db_path,
            agent,
            path,
            ttl_secs,
        }),
        "run" => {
            if command.is_empty() {
                return Err(CliError::InvalidArgs(
                    "board worktree run requires -- <cmd...>".into(),
                ));
            }
            Ok(WorktreeAction::Run {
                db_path,
                agent,
                path,
                command,
            })
        }
        "remove" => Ok(WorktreeAction::Remove {
            db_path,
            agent,
            path,
        }),
        other => Err(CliError::InvalidArgs(format!(
            "unknown board worktree action {other}; expected add, run, or remove"
        ))),
    }
}

pub(super) fn execute(action: WorktreeAction) -> Result<CommandOutcome, CliError> {
    match action {
        WorktreeAction::Add {
            db_path,
            agent,
            path,
            ttl_secs,
        } => add(db_path, &agent, &path, ttl_secs),
        WorktreeAction::Run {
            db_path,
            agent,
            path,
            command,
        } => run(db_path, &agent, &path, &command),
        WorktreeAction::Remove {
            db_path,
            agent,
            path,
        } => remove(db_path, &agent, &path),
    }
}

fn add(
    db_path: Option<PathBuf>,
    agent: &str,
    path: &Path,
    ttl_secs: u32,
) -> Result<CommandOutcome, CliError> {
    let worktree = require_worktree(path)?;
    let reply = store(db_path)?.execute(BoardCommand::Claim {
        agent: AgentId::parse(agent)?,
        resources: vec![worktree_key(&worktree)?],
        ttl_secs,
        note: String::new(),
    })?;
    outcome(reply)
}

fn run(
    db_path: Option<PathBuf>,
    agent: &str,
    path: &Path,
    command: &[OsString],
) -> Result<CommandOutcome, CliError> {
    let sandbox = sandbox_program()?;
    let worktree = require_worktree(path)?;
    let agent_id = AgentId::parse(agent)?;
    let key = worktree_key(&worktree)?;
    let reply = store(db_path)?.execute(BoardCommand::Status)?;
    let BoardReply::Status { claims, .. } = reply else {
        return Err(CliError::InvalidArgs(
            "board status did not return a roster".into(),
        ));
    };
    let held = claims
        .iter()
        .any(|claim| claim.agent == agent_id && claim.resource.as_str() == key.as_str());
    if !held {
        // The command never starts. A missing or foreign lease is not a sandbox.
        return Ok(CommandOutcome::ClaimDenied(format!(
            "{agent} does not hold {}",
            key.as_str()
        )));
    }
    let output = Command::new(sandbox)
        .args(sandbox_args(&worktree))
        .arg("--")
        .args(command)
        .output()
        .map_err(|error| CliError::InvalidArgs(format!("failed to start sandbox: {error}")))?;
    if output.status.success() {
        Ok(CommandOutcome::Ok(String::new()))
    } else {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim();
        Err(CliError::InvalidArgs(format!(
            "sandboxed command exited {}{}",
            output.status,
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        )))
    }
}

fn remove(db_path: Option<PathBuf>, agent: &str, path: &Path) -> Result<CommandOutcome, CliError> {
    let worktree = require_linked_worktree(path)?;
    let agent_id = AgentId::parse(agent)?;
    let key = worktree_key(&worktree)?;
    let board = store(db_path)?;
    let BoardReply::Status {
        claims,
        stale_claims,
        ..
    } = board.execute(BoardCommand::Status)?
    else {
        return Err(CliError::InvalidArgs(
            "board status did not return a roster".into(),
        ));
    };
    let live = claims
        .iter()
        .find(|claim| claim.resource.as_str() == key.as_str());
    if let Some(claim) = live {
        if claim.agent != agent_id {
            return Ok(CommandOutcome::ClaimDenied(format!(
                "{} holds {}",
                claim.agent,
                key.as_str()
            )));
        }
        board.execute(BoardCommand::Release {
            agent: agent_id,
            resources: vec![key],
        })?;
    } else if stale_claims
        .iter()
        .any(|claim| claim.resource.as_str() == key.as_str())
    {
        board.execute(BoardCommand::Reap {
            agent: agent_id,
            resources: vec![key],
        })?;
    } else {
        return Err(CliError::InvalidArgs(format!(
            "no claim on {}; release or reap it before removing the worktree",
            key.as_str()
        )));
    }
    // The process cwd is not this worktree's repository. Ask git to resolve
    // the repo from the worktree itself so remove does not touch another checkout.
    let status = Command::new("git")
        .args(["-C"])
        .arg(&worktree)
        .args(["worktree", "remove", "--force"])
        .arg(&worktree)
        .status()
        .map_err(|error| CliError::InvalidArgs(format!("git worktree remove failed: {error}")))?;
    if status.success() {
        Ok(CommandOutcome::Ok(format!(
            "removed {}",
            worktree.display()
        )))
    } else {
        Err(CliError::InvalidArgs(format!(
            "git worktree remove exited {status}"
        )))
    }
}

/// Absolute path of a linked worktree, never the primary checkout or a subdirectory of it.
fn require_worktree(path: &Path) -> Result<PathBuf, CliError> {
    require_linked_worktree(path)
}

fn require_linked_worktree(path: &Path) -> Result<PathBuf, CliError> {
    let worktree = std::fs::canonicalize(path).map_err(|error| {
        CliError::InvalidArgs(format!("cannot resolve {}: {error}", path.display()))
    })?;
    let Some(toplevel) = git_line(&worktree, &["rev-parse", "--show-toplevel"]) else {
        return Err(CliError::InvalidArgs(format!(
            "{} is not a git worktree",
            worktree.display()
        )));
    };
    let toplevel = std::fs::canonicalize(toplevel.trim())
        .map_err(|error| CliError::InvalidArgs(format!("cannot resolve worktree root: {error}")))?;
    if toplevel != worktree {
        return Err(CliError::InvalidArgs(format!(
            "{} is not a git worktree root",
            worktree.display()
        )));
    }
    let Some(common) = git_line(
        &worktree,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ) else {
        return Err(CliError::InvalidArgs(format!(
            "{} is not a git worktree",
            worktree.display()
        )));
    };
    let common = PathBuf::from(common.trim());
    // The primary checkout's common dir is `<checkout>/.git`. A linked worktree's
    // common dir is that same directory, so it does not live inside the worktree.
    if common.starts_with(&worktree) {
        return Err(CliError::InvalidArgs(
            "refusing to claim or remove the primary checkout".into(),
        ));
    }
    let Some(git_dir) = git_line(
        &worktree,
        &["rev-parse", "--path-format=absolute", "--git-dir"],
    ) else {
        return Err(CliError::InvalidArgs(format!(
            "{} is not a git worktree",
            worktree.display()
        )));
    };
    let git_dir = PathBuf::from(git_dir.trim());
    // A linked worktree records its git dir under the primary checkout's common dir.
    if !git_dir.starts_with(&common) {
        return Err(CliError::InvalidArgs(format!(
            "{} is outside the repository",
            worktree.display()
        )));
    }
    Ok(worktree)
}

/// First stdout line of a git query, or `None` when git rejects the path.
fn git_line(worktree: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(["-C"])
        .arg(worktree)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().next()?.trim();
    if line.is_empty() {
        None
    } else {
        Some(line.to_owned())
    }
}

fn worktree_key(worktree: &Path) -> Result<ResourceKey, CliError> {
    ResourceKey::parse(format!("{WORKTREE_PREFIX}{}", worktree.display())).map_err(|error| {
        CliError::InvalidArgs(format!("worktree path is not a resource key: {error}"))
    })
}

fn store(db_path: Option<PathBuf>) -> Result<BoardStore, CliError> {
    Ok(BoardStore::open(board_db_path(db_path))?)
}

fn outcome(reply: BoardReply) -> Result<CommandOutcome, CliError> {
    let json = serde_json::to_string(&reply)?;
    Ok(match reply {
        BoardReply::ClaimDenied { .. } => CommandOutcome::ClaimDenied(json),
        _ => CommandOutcome::Ok(json),
    })
}

/// Resolve `bwrap` before narrowing `PATH` for the child.
///
/// The sandbox is checked before any git lookup so a missing `bwrap` refuses
/// the run even when `git` is also absent. The child inherits the caller's
/// `PATH` unchanged; only this lookup uses the original path.
fn sandbox_program() -> Result<PathBuf, CliError> {
    let path = std::env::var_os("PATH");
    let found = path.as_ref().and_then(|path| {
        std::env::split_paths(path).find_map(|dir| {
            let candidate = dir.join("bwrap");
            candidate.is_file().then_some(candidate)
        })
    });
    match found {
        Some(program) => Ok(program),
        None => Err(CliError::InvalidArgs(
            "sandbox unavailable: bwrap is not on PATH; refusing to run unconfined".into(),
        )),
    }
}

/// Read the toolchain, write only the worktree.
///
/// Bubblewrap applies mounts in order and the last mount at a path wins, so a
/// read-only `/` is not enough: the Nix dev shell bind-mounts the user's home
/// and `/tmp` read-write after it. Rebinding those trees read-only, then
/// binding the worktree read-write, leaves the worktree as the only writable
/// path. The linked worktree's git dir is remounted read-only so git still
/// recognizes it. A write through a symlink or `..` fails inside the sandbox.
fn sandbox_args(worktree: &Path) -> Vec<OsString> {
    let mut args = Vec::new();
    // `--unshare-user` asks the kernel for an unprivileged user namespace. CI
    // blocks that, and bwrap then refuses before the command starts. The
    // setuid mode uses the same mounts without that namespace, and still
    // leaves the worktree as the only writable path.
    for arg in ["--die-with-parent", "--ro-bind", "/", "/"] {
        args.push(OsString::from(arg));
    }
    for tree in ["/home", "/tmp", "/var/tmp", "/dev/shm", "/run"] {
        let path = Path::new(tree);
        if path.is_dir() {
            args.push(OsString::from("--ro-bind"));
            args.push(OsString::from(tree));
            args.push(OsString::from(tree));
        }
    }
    args.push(OsString::from("--bind"));
    args.push(worktree.as_os_str().to_owned());
    args.push(worktree.as_os_str().to_owned());
    // A linked worktree's git dir lives in the primary checkout, which the
    // read-only home bind covers. Expose that directory read-only again so git
    // still recognizes the worktree. It is not a write path.
    if let Some(git_dir) = git_line(
        worktree,
        &["rev-parse", "--path-format=absolute", "--git-dir"],
    ) {
        let git_dir = PathBuf::from(git_dir.trim());
        if git_dir.is_dir() && !git_dir.starts_with(worktree) {
            args.push(OsString::from("--ro-bind"));
            args.push(git_dir.as_os_str().to_owned());
            args.push(git_dir.as_os_str().to_owned());
        }
    }
    args.push(OsString::from("--chdir"));
    args.push(worktree.as_os_str().to_owned());
    args
}

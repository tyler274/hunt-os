//! Opt-in worker supervisor. The default prints a command plan and stops.
//! `--run true` starts a harness that has a documented one-shot argv.
//! `orca` stays plan-only because it has no documented one-shot argv.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use agent_board::{AgentId, WorkspaceMode};

use crate::CliError;

/// Harnesses the supervisor knows how to format a command for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessKind {
    Antigravity,
    ClaudeCode,
    Codex,
    Hermes,
    Orca,
    GeminiCli,
    OpenCode,
}

impl HarnessKind {
    pub fn parse(raw: &str) -> Result<Self, CliError> {
        match raw {
            "antigravity" => Ok(Self::Antigravity),
            "claude" | "claude-code" => Ok(Self::ClaudeCode),
            "codex" => Ok(Self::Codex),
            "hermes" => Ok(Self::Hermes),
            "orca" => Ok(Self::Orca),
            "gemini" | "gemini-cli" => Ok(Self::GeminiCli),
            "opencode" => Ok(Self::OpenCode),
            _ => Err(CliError::InvalidArgs(format!(
                "unknown harness {raw}; expected antigravity, claude, codex, hermes, orca, gemini, or opencode"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Hermes => "hermes",
            Self::Orca => "orca",
            Self::GeminiCli => "gemini",
            Self::OpenCode => "opencode",
        }
    }

    /// Binary name only. The supervisor does not look the binary up.
    fn program(self) -> &'static str {
        match self {
            Self::Antigravity => "agy",
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Hermes => "hermes",
            Self::Orca => "orca",
            Self::GeminiCli => "gemini",
            Self::OpenCode => "opencode",
        }
    }
}

/// A command the supervisor would run. Nothing here is executed unless the
/// caller opts in with `spawn --run true` or a test calls [`launch_local`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Format the harness command for one worker. Launchable harnesses use each
/// tool's documented one-shot argv. Board identity stays in the environment;
/// a harness `--agent` flag selects a session agent, not a board member.
/// `orca` has no documented one-shot argv, so its plan carries no invented flags.
pub fn launch_spec(kind: HarnessKind, agent: &AgentId, prompt: &str) -> LaunchSpec {
    let args = match kind {
        HarnessKind::ClaudeCode => vec!["--print".to_owned(), prompt.to_owned()],
        HarnessKind::Codex => vec!["exec".to_owned(), prompt.to_owned()],
        HarnessKind::OpenCode => vec!["run".to_owned(), prompt.to_owned()],
        HarnessKind::GeminiCli | HarnessKind::Antigravity => {
            vec!["-p".to_owned(), prompt.to_owned()]
        }
        HarnessKind::Hermes => vec!["-z".to_owned(), prompt.to_owned()],
        HarnessKind::Orca => Vec::new(),
    };
    LaunchSpec {
        program: kind.program().to_owned(),
        args,
        env: vec![
            ("AGENT_BOARD_AGENT".to_owned(), agent.as_str().to_owned()),
            ("AGENT_BOARD_HARNESS".to_owned(), kind.as_str().to_owned()),
        ],
    }
}

/// Where a spawned worker does its editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePlan {
    pub mode: WorkspaceMode,
    pub path: PathBuf,
    pub branch: Option<String>,
}

/// One spawn request. Planning never starts a harness. Execution is opt-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnRequest {
    pub agent: AgentId,
    pub harness: HarnessKind,
    pub prompt: String,
    pub mode: WorkspaceMode,
    /// Repository `branch` mode adds a worktree to. Ignored otherwise.
    pub repo: PathBuf,
    /// Directory that holds the new worktree. Required for `branch`.
    pub worktree: Option<PathBuf>,
    pub branch: Option<String>,
    /// Shared checkout for `share`. Required for that mode.
    pub share_path: Option<PathBuf>,
    /// Inherit uses this directory. Defaults to the process current directory.
    pub inherit_path: Option<PathBuf>,
    /// Base revision for `git worktree add`. Defaults to `HEAD`.
    pub base: Option<String>,
}

/// What `spawn` prepared. `ran` is true only after a launched harness exits zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnPlan {
    pub workspace: WorkspacePlan,
    pub launch: LaunchSpec,
    pub ran: bool,
}

fn git(repo: &Path, args: &[&str]) -> Result<String, CliError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| CliError::InvalidArgs(format!("git failed to start: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(CliError::InvalidArgs(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or("command"),
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn prepare_workspace(request: &SpawnRequest) -> Result<WorkspacePlan, CliError> {
    match request.mode {
        WorkspaceMode::Inherit => {
            let path = request
                .inherit_path
                .clone()
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            Ok(WorkspacePlan {
                mode: WorkspaceMode::Inherit,
                path,
                branch: None,
            })
        }
        WorkspaceMode::Share => {
            let path = request.share_path.clone().ok_or_else(|| {
                CliError::InvalidArgs("workspace share requires --share-path".into())
            })?;
            if !path.is_dir() {
                return Err(CliError::InvalidArgs(format!(
                    "shared workspace does not exist: {}",
                    path.display()
                )));
            }
            Ok(WorkspacePlan {
                mode: WorkspaceMode::Share,
                path,
                branch: None,
            })
        }
        WorkspaceMode::Branch => {
            let worktree = request.worktree.clone().ok_or_else(|| {
                CliError::InvalidArgs("workspace branch requires --worktree".into())
            })?;
            let branch = request.branch.clone().ok_or_else(|| {
                CliError::InvalidArgs("workspace branch requires --branch".into())
            })?;
            if !request.repo.join(".git").exists() && !request.repo.is_dir() {
                return Err(CliError::InvalidArgs(format!(
                    "not a git checkout: {}",
                    request.repo.display()
                )));
            }
            let base = request.base.as_deref().unwrap_or("HEAD");
            git(
                &request.repo,
                &[
                    "worktree",
                    "add",
                    "-b",
                    &branch,
                    &worktree.to_string_lossy(),
                    base,
                ],
            )?;
            Ok(WorkspacePlan {
                mode: WorkspaceMode::Branch,
                path: worktree,
                branch: Some(branch),
            })
        }
    }
}

/// Prepare the workspace and the harness command. Does not start the harness.
pub fn plan_spawn(request: &SpawnRequest) -> Result<SpawnPlan, CliError> {
    let workspace = prepare_workspace(request)?;
    let launch = launch_spec(request.harness, &request.agent, &request.prompt);
    Ok(SpawnPlan {
        workspace,
        launch,
        ran: false,
    })
}

/// Start the planned harness process and wait for it. `orca` is refused before
/// a process starts because it has no documented one-shot argv. A missing
/// binary or a non-zero exit is an error; the caller must not report `ran: true`.
pub fn execute_spawn(plan: &SpawnPlan, kind: HarnessKind) -> Result<(), CliError> {
    if matches!(kind, HarnessKind::Orca) {
        return Err(CliError::InvalidArgs(
            "spawn --run true: orca stays plan-only because it has no documented one-shot argv"
                .to_owned(),
        ));
    }
    let mut command = Command::new(&plan.launch.program);
    command
        .args(&plan.launch.args)
        .current_dir(&plan.workspace.path);
    for (key, value) in &plan.launch.env {
        command.env(key, value);
    }
    command.env("AGENT_BOARD_WORKSPACE", &plan.workspace.path);
    let status = command.status().map_err(|error| {
        CliError::InvalidArgs(format!("failed to start {}: {error}", plan.launch.program))
    })?;
    if !status.success() {
        return Err(CliError::InvalidArgs(format!(
            "{} exited {status}",
            plan.launch.program
        )));
    }
    Ok(())
}

/// Run a caller-supplied program with the planned environment. Used by tests
/// so no harness binary is required. The program runs in the planned workspace.
pub fn launch_local(plan: &SpawnPlan, program: &Path, args: &[OsString]) -> Result<(), CliError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(&plan.workspace.path)
        .env(
            "AGENT_BOARD_AGENT",
            plan.launch.env_value("AGENT_BOARD_AGENT"),
        )
        .env(
            "AGENT_BOARD_HARNESS",
            plan.launch.env_value("AGENT_BOARD_HARNESS"),
        )
        .env("AGENT_BOARD_WORKSPACE", &plan.workspace.path);
    let status = command
        .status()
        .map_err(|e| CliError::InvalidArgs(format!("failed to start local worker: {e}")))?;
    if !status.success() {
        return Err(CliError::InvalidArgs(format!(
            "local worker exited {status}"
        )));
    }
    Ok(())
}

impl LaunchSpec {
    fn env_value(&self, key: &str) -> String {
        self.env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }
}

/// Why `kill` refused to remove a worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KillRefusal {
    Dirty,
    Unmerged,
}

/// Remove a branch-mode worktree. A dirty tree or a branch that is not merged
/// into `base` is left in place unless `force` is set.
pub fn kill_worktree(
    repo: &Path,
    worktree: &Path,
    branch: &str,
    base: &str,
    force: bool,
) -> Result<(), CliError> {
    if !worktree.is_dir() {
        return Err(CliError::InvalidArgs(format!(
            "worktree does not exist: {}",
            worktree.display()
        )));
    }
    let porcelain = git(worktree, &["status", "--porcelain"])?;
    let dirty = !porcelain.is_empty();
    let merged = git(repo, &["branch", "--merged", base])?;
    let unmerged = !merged
        .lines()
        .any(|line| line.trim().trim_start_matches('*').trim() == branch);
    if !force && dirty {
        return Err(CliError::InvalidArgs(format!(
            "refusing to remove dirty worktree {} (pass --force)",
            worktree.display()
        )));
    }
    if !force && unmerged {
        return Err(CliError::InvalidArgs(format!(
            "refusing to remove unmerged branch {branch} (pass --force)"
        )));
    }
    git(
        repo,
        &["worktree", "remove", "--force", &worktree.to_string_lossy()],
    )?;
    let _ = git(repo, &["branch", "-D", branch]);
    Ok(())
}

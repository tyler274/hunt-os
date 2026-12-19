#![forbid(unsafe_code)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::integrations::patch::{plan, Plan};
use crate::integrations::{Registration, Scope, Target};

#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("{0}")]
    InvalidArgs(String),
    #[error("setup needs a project directory and a home directory")]
    MissingRoot,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug)]
pub struct SetupRequest {
    pub targets: Vec<Target>,
    pub scope: Scope,
    pub dry_run: bool,
    pub yes: bool,
    pub project: PathBuf,
    pub home: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupReport {
    pub lines: Vec<String>,
    pub wrote: usize,
}

/// Parse `setup [--all | --target NAME ...] [--scope project|user] [--dry-run] [--yes]`.
pub fn parse_setup(
    args: &[String],
    project: PathBuf,
    home: PathBuf,
) -> Result<SetupRequest, SetupError> {
    let mut targets = Vec::new();
    let mut all = false;
    let mut scope = Scope::Project;
    let mut dry_run = false;
    let mut yes = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--all" => all = true,
            "--dry-run" => dry_run = true,
            "--yes" => yes = true,
            "--scope" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    SetupError::InvalidArgs("setup --scope needs project or user".into())
                })?;
                scope = Scope::parse(value).ok_or_else(|| {
                    SetupError::InvalidArgs("setup --scope needs project or user".into())
                })?;
            }
            "--target" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    SetupError::InvalidArgs("setup --target needs a harness name".into())
                })?;
                let target = Target::parse(value).ok_or_else(|| {
                    SetupError::InvalidArgs(format!("unknown setup target {value}"))
                })?;
                if !targets.contains(&target) {
                    targets.push(target);
                }
            }
            "-h" | "--help" => {
                return Err(SetupError::InvalidArgs(HELP.into()));
            }
            other => {
                return Err(SetupError::InvalidArgs(format!(
                    "unknown setup flag {other}"
                )))
            }
        }
        index += 1;
    }
    if all && !targets.is_empty() {
        return Err(SetupError::InvalidArgs(
            "pass either --all or --target, not both".into(),
        ));
    }
    if all {
        targets = Target::ALL.to_vec();
    }
    if targets.is_empty() {
        targets = Target::ALL
            .into_iter()
            .filter(|target| target.installed(scope, &project, &home))
            .collect();
    }
    Ok(SetupRequest {
        targets,
        scope,
        dry_run,
        yes,
        project,
        home,
    })
}

pub const HELP: &str = "\
agent-board setup [--all | --target NAME ...] [--scope project|user] [--dry-run] [--yes]
  Register agent-board with IDEs and harnesses already installed.
  --all writes every target. With no target, only detected installs are planned.
  --dry-run prints the planned files and writes nothing.
  --yes applies the plan. Without it, setup only previews.
  Targets: antigravity, claude, cursor, vscode, codex, opencode, windsurf, zed, gemini, hermes, orca.";

pub fn run(request: &SetupRequest) -> Result<SetupReport, SetupError> {
    if request.targets.is_empty() {
        return Ok(SetupReport {
            lines: vec!["no IDE or harness detected; pass --target NAME or --all".into()],
            wrote: 0,
        });
    }
    let mut lines = Vec::new();
    let mut writes = Vec::new();
    for target in &request.targets {
        let files = target.files(request.scope, &request.project, &request.home);
        if files.is_empty() {
            lines.push(format!(
                "{target}: no project file for this scope (vscode user config is not written)"
            ));
            continue;
        }
        for reg in &files {
            match classify(reg, &request.project)? {
                Classified::Unchanged => lines.push(format!("{}: unchanged", reg.path.display())),
                Classified::Invalid { reason } => {
                    lines.push(format!("{}: skipped ({reason})", reg.path.display()))
                }
                Classified::Write { next } => {
                    lines.push(format!("{}: write", reg.path.display()));
                    writes.push((reg.path.clone(), next));
                }
            }
        }
    }
    if request.dry_run || !request.yes {
        lines.insert(
            0,
            if request.dry_run {
                "dry-run: no files written".into()
            } else {
                "preview: pass --yes to apply (a .bak is kept beside each replaced file)".into()
            },
        );
        return Ok(SetupReport { lines, wrote: 0 });
    }
    for (path, next) in &writes {
        write_with_backup(path, next)?;
    }
    lines.insert(0, format!("applied {} file(s)", writes.len()));
    Ok(SetupReport {
        lines,
        wrote: writes.len(),
    })
}

enum Classified {
    Unchanged,
    Invalid { reason: String },
    Write { next: String },
}

fn classify(reg: &Registration, project: &Path) -> Result<Classified, SetupError> {
    let current = match fs::read_to_string(&reg.path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let board_db = crate::integrations::board_db_path(project);
    Ok(match plan(reg, current.as_deref(), &board_db) {
        Plan::Unchanged => Classified::Unchanged,
        Plan::Invalid { reason, .. } => Classified::Invalid { reason },
        Plan::Write { next, .. } => Classified::Write { next },
    })
}

fn write_with_backup(path: &Path, next: &str) -> Result<(), SetupError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    if path.is_file() {
        let backup = backup_path(path);
        fs::copy(path, &backup)?;
    }
    let mut file = fs::File::create(path)?;
    file.write_all(next.as_bytes())?;
    Ok(())
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(".bak");
    path.with_file_name(name)
}

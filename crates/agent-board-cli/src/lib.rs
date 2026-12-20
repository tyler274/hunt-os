#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

pub mod mcp;
pub mod runtime;
pub mod wait;

use agent_board::{
    AgentId, AgentState, ArtifactKind, BoardCommand, ChannelOp, CoordinatorPlan, GroupId,
    GroupStatus, MemberAuthority, MessageKind, ResourceKey, Seq, TaskId, TaskPriority, TaskStatus,
    Topic, WorkspaceMode,
};
pub use runtime::{HarnessKind, SpawnRequest};
pub use wait::{WaitFilter, WaitRequest};

pub mod doctor;
pub mod integrations;
pub mod setup;

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    InvalidArgs(String),
    #[error(transparent)]
    Board(#[from] agent_board::BoardError),
    #[error(transparent)]
    Store(#[from] agent_board::StoreError),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Help,
    Setup,
    Doctor,
    Board {
        db_path: Option<PathBuf>,
        command: Box<BoardCommand>,
    },
    /// Several board commands from one argv, such as a sharded brief.
    Batch {
        db_path: Option<PathBuf>,
        commands: Vec<BoardCommand>,
    },
    Wait {
        db_path: Option<PathBuf>,
        request: WaitRequest,
    },
    /// Print the spawn plan. `run` starts a harness with a documented one-shot argv.
    Spawn {
        request: SpawnRequest,
        run: bool,
    },
    /// Serve the nineteen board tools over stdio MCP.
    /// `db_path` is set only when `--board-db` was passed. The binary also
    /// accepts `HUNT_BOARD_DB`.
    Mcp {
        db_path: Option<PathBuf>,
    },
    /// Remove a supervisor worktree after the dirty and merged checks.
    KillWorktree {
        repo: PathBuf,
        worktree: PathBuf,
        branch: String,
        base: String,
        force: bool,
    },
    /// Repeat the stall check and nudge quiet owners. `--once` runs one tick.
    MonitorWatch {
        db_path: Option<PathBuf>,
        silence_secs: u32,
        mention_secs: u32,
        interval_secs: u64,
        once: bool,
    },
    /// Print the narrator `view.json` subset. Does not write the board.
    NarratorView {
        db_path: Option<PathBuf>,
    },
    /// Print the narrator `view.html` snapshot. Does not write the board.
    NarratorHtml {
        db_path: Option<PathBuf>,
    },
    /// Stream the remote swarm board, or print one roster line per swarm id.
    /// The command only reads the board.
    Swarm {
        db_path: Option<PathBuf>,
        watch: bool,
        roster_only: bool,
        swarm_ids: Vec<String>,
    },
}

fn member_authority(raw: &str) -> Result<MemberAuthority, CliError> {
    if raw == "coordinator" {
        return Ok(MemberAuthority::parse(None));
    }
    Ok(MemberAuthority::parse(Some(AgentId::parse(raw)?)))
}

fn sequence(value: &str) -> Result<Seq, CliError> {
    let n = value
        .parse::<i64>()
        .map_err(|e| CliError::InvalidArgs(format!("expected a sequence number: {e}")))?;
    Ok(Seq::try_from(n)?)
}

/// Parse board actions without choosing a host-specific default database.
pub fn parse(args: &[String]) -> Result<Action, CliError> {
    let Some((action, args)) = args.split_first() else {
        return Err(CliError::InvalidArgs(
            "expected a board action; see hunt board --help".into(),
        ));
    };
    let action = action.as_str();
    if matches!(action, "help" | "-h" | "--help") {
        return Ok(Action::Help);
    }
    if action == "setup" {
        // Flag shape is checked here so library callers stay free of a home directory.
        // The binary resolves project and home and parses again before applying.
        setup::parse_setup(args, PathBuf::new(), PathBuf::new())
            .map(|_| Action::Setup)
            .map_err(|error| CliError::InvalidArgs(error.to_string()))?;
        return Ok(Action::Setup);
    }
    if action == "doctor" {
        if args.iter().any(|flag| flag == "-h" || flag == "--help") {
            return Ok(Action::Help);
        }
        if !args.is_empty() {
            return Err(CliError::InvalidArgs("usage: agent-board doctor".into()));
        }
        return Ok(Action::Doctor);
    }
    if action == "monitor" {
        return parse_monitor(args);
    }
    if action == "swarm" {
        return parse_swarm(args);
    }
    let mut flags = BTreeMap::new();
    let mut resources = Vec::new();
    for pair in args.chunks(2) {
        let flag = pair[0].as_str();
        if matches!(flag, "-h" | "--help") {
            return Ok(Action::Help);
        }
        let value = pair
            .get(1)
            .filter(|s| !s.starts_with("--"))
            .ok_or_else(|| CliError::InvalidArgs(format!("missing value for {flag}")))?;
        if flag == "--resource" && matches!(action, "claim" | "release" | "reap") {
            resources.push(ResourceKey::parse(value)?);
        } else if flags.insert(flag, value.as_str()).is_some() {
            return Err(CliError::InvalidArgs(format!("duplicate flag {flag}")));
        }
    }
    let db_path = flags.remove("--board-db").map(PathBuf::from);
    if action == "mcp" {
        reject_unknown("mcp", &flags)?;
        return Ok(Action::Mcp { db_path });
    }
    if action == "wait" {
        return parse_wait(db_path, &mut flags);
    }
    if action == "spawn" {
        return parse_spawn(&mut flags);
    }
    if action == "worktree" {
        return parse_worktree(&mut flags);
    }
    if action == "brief" {
        return parse_brief(db_path, &mut flags);
    }
    if action == "task" {
        return parse_task(db_path, &mut flags);
    }
    if action == "overview" {
        return parse_overview(db_path, &mut flags);
    }
    if action == "channel" {
        return parse_channel(db_path, &mut flags);
    }
    let mut required = |flag: &str| {
        flags
            .remove(flag)
            .ok_or_else(|| CliError::InvalidArgs(format!("board {action} requires {flag}")))
    };
    let command = match action {
        "join" => BoardCommand::Join {
            agent: AgentId::parse(required("--agent")?)?,
            harness: required("--harness")?.into(),
            role: required("--role")?.into(),
            state: flags
                .remove("--state")
                .map(AgentState::parse)
                .transpose()?
                .unwrap_or_default(),
            model: flags.remove("--model").map(str::to_owned),
            workspace_mode: flags
                .remove("--workspace")
                .map(WorkspaceMode::parse)
                .transpose()?,
            workspace_path: flags.remove("--workspace-path").map(str::to_owned),
            spawned_by: flags
                .remove("--spawned-by")
                .map(AgentId::parse)
                .transpose()?,
            fork_from: flags
                .remove("--fork-from")
                .map(AgentId::parse)
                .transpose()?,
            parked_on: flags.remove("--parked-on").map(sequence).transpose()?,
        },
        "title" => BoardCommand::SetTitle {
            title: required("--title")?.into(),
        },
        "model" => BoardCommand::SetModel {
            authority: member_authority(required("--authority")?)?,
            target: AgentId::parse(required("--target")?)?,
            model: required("--model")?.into(),
        },
        "kill" => BoardCommand::Kill {
            authority: member_authority(required("--authority")?)?,
            target: AgentId::parse(required("--target")?)?,
        },
        "roster" => BoardCommand::Status,
        "brief" => BoardCommand::Brief {
            agent: AgentId::parse(required("--agent")?)?,
            worker: AgentId::parse(required("--worker")?)?,
            role: required("--role")?.into(),
            body: required("--body")?.into(),
        },
        "post" => BoardCommand::Post {
            from: AgentId::parse(required("--from")?)?,
            topic: Topic::parse(required("--topic")?)?,
            body: required("--body")?.into(),
            to: flags.remove("--to").map(AgentId::parse).transpose()?,
            kind: match (flags.remove("--kind"), flags.remove("--reply-to")) {
                (None | Some("note"), None) => MessageKind::Note,
                (Some("request"), None) => MessageKind::Request,
                (None, Some(seq)) => MessageKind::Reply { to: sequence(seq)? },
                _ => {
                    return Err(CliError::InvalidArgs(
                        "use --kind note|request or --reply-to SEQ".into(),
                    ))
                }
            },
            dedupe_key: flags.remove("--dedupe-key").map(str::to_owned),
            channel: flags.remove("--channel").map(str::to_owned),
        },
        "read" => BoardCommand::Read {
            agent: AgentId::parse(required("--agent")?)?,
            topic: flags.remove("--topic").map(Topic::parse).transpose()?,
            ack_through: flags.remove("--ack-through").map(sequence).transpose()?,
            limit: flags
                .remove("--limit")
                .unwrap_or("50")
                .parse()
                .map_err(|e| CliError::InvalidArgs(format!("invalid --limit: {e}")))?,
            since: flags.remove("--since").map(sequence).transpose()?,
            seqs: flags
                .remove("--seqs")
                .map(parse_seqs)
                .transpose()?
                .unwrap_or_default(),
            mentions_only: flags
                .remove("--mentions-only")
                .is_some_and(|v| v != "false"),
            channel: flags.remove("--channel").map(str::to_owned),
        },
        "claim" => BoardCommand::Claim {
            agent: AgentId::parse(required("--agent")?)?,
            resources,
            ttl_secs: flags
                .remove("--ttl-secs")
                .unwrap_or("900")
                .parse()
                .map_err(|e| CliError::InvalidArgs(format!("invalid --ttl-secs: {e}")))?,
            note: flags.remove("--note").unwrap_or_default().into(),
        },
        "release" => BoardCommand::Release {
            agent: AgentId::parse(required("--agent")?)?,
            resources,
        },
        "reap" => BoardCommand::Reap {
            agent: AgentId::parse(required("--agent")?)?,
            resources,
        },
        "status" => BoardCommand::Status,
        "graph" => BoardCommand::Graph,
        "export" => BoardCommand::Export,
        _ => {
            return Err(CliError::InvalidArgs(format!(
                "unknown board action {action}"
            )))
        }
    };
    if let Some(flag) = flags.keys().next() {
        return Err(CliError::InvalidArgs(format!(
            "unknown flag for board {action}: {flag}"
        )));
    }
    Ok(Action::Board {
        db_path,
        command: Box::new(command),
    })
}

fn reject_unknown(action: &str, flags: &BTreeMap<&str, &str>) -> Result<(), CliError> {
    if let Some(flag) = flags.keys().next() {
        return Err(CliError::InvalidArgs(format!(
            "unknown flag for board {action}: {flag}"
        )));
    }
    Ok(())
}

fn take<'a>(
    flags: &mut BTreeMap<&'a str, &'a str>,
    action: &str,
    flag: &'a str,
) -> Result<&'a str, CliError> {
    flags
        .remove(flag)
        .ok_or_else(|| CliError::InvalidArgs(format!("board {action} requires {flag}")))
}

fn parse_channel<'a>(
    db_path: Option<PathBuf>,
    flags: &mut BTreeMap<&'a str, &'a str>,
) -> Result<Action, CliError> {
    let agent = AgentId::parse(take(flags, "channel", "--agent")?)?;
    let op = ChannelOp::parse(take(flags, "channel", "--op")?)?;
    let command = BoardCommand::Channel {
        agent,
        op,
        channel: flags.remove("--channel").map(str::to_owned),
        topic: flags.remove("--topic").map(str::to_owned),
        member: flags.remove("--member").map(AgentId::parse).transpose()?,
    };
    if let Some(flag) = flags.keys().next() {
        return Err(CliError::InvalidArgs(format!(
            "unknown flag for board channel: {flag}"
        )));
    }
    command.validate()?;
    Ok(Action::Board {
        db_path,
        command: Box::new(command),
    })
}

fn parse_seqs(raw: &str) -> Result<Vec<Seq>, CliError> {
    if raw.is_empty() {
        return Err(CliError::InvalidArgs(
            "--seqs requires at least one sequence".into(),
        ));
    }
    raw.split(',').map(|part| sequence(part.trim())).collect()
}

fn parse_wait<'a>(
    db_path: Option<PathBuf>,
    flags: &mut BTreeMap<&'a str, &'a str>,
) -> Result<Action, CliError> {
    let agent = AgentId::parse(take(flags, "wait", "--agent")?)?;
    let since = sequence(take(flags, "wait", "--since")?)?;
    let mentions = flags.remove("--mentions-only");
    let all = flags.remove("--all");
    let filter = match (mentions.is_some(), all.is_some()) {
        (false, false) | (true, false) => WaitFilter::Mentions,
        (false, true) => WaitFilter::All,
        (true, true) => {
            return Err(CliError::InvalidArgs(
                "pass only one of --mentions-only or --all".into(),
            ))
        }
    };
    let timeout_secs: u64 = flags
        .remove("--timeout-secs")
        .unwrap_or("30")
        .parse()
        .map_err(|e| CliError::InvalidArgs(format!("invalid --timeout-secs: {e}")))?;
    reject_unknown("wait", flags)?;
    Ok(Action::Wait {
        db_path,
        request: WaitRequest {
            agent,
            since,
            filter,
            timeout: Duration::from_secs(timeout_secs),
        },
    })
}

fn parse_brief<'a>(
    db_path: Option<PathBuf>,
    flags: &mut BTreeMap<&'a str, &'a str>,
) -> Result<Action, CliError> {
    let agent = AgentId::parse(take(flags, "brief", "--agent")?)?;
    let role = take(flags, "brief", "--role")?.to_owned();
    let body = take(flags, "brief", "--body")?.to_owned();
    let tasks = flags.remove("--tasks").map(str::to_owned);
    let shards = flags.remove("--n").map(|raw| {
        raw.parse::<u32>()
            .map_err(|e| CliError::InvalidArgs(format!("invalid --n: {e}")))
    });
    let worker = flags.remove("--worker").map(str::to_owned);
    let commands = if let Some(tasks) = tasks {
        if shards.is_some() || worker.is_some() {
            return Err(CliError::InvalidArgs(
                "brief --tasks cannot combine with --worker or --n".into(),
            ));
        }
        let ids: Vec<&str> = tasks
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if ids.is_empty() {
            return Err(CliError::InvalidArgs(
                "--tasks requires at least one id".into(),
            ));
        }
        ids.into_iter()
            .map(|id| {
                Ok(BoardCommand::Brief {
                    agent: agent.clone(),
                    worker: AgentId::parse(id)?,
                    role: role.clone(),
                    body: body.clone(),
                })
            })
            .collect::<Result<Vec<_>, CliError>>()?
    } else if let Some(shards) = shards.transpose()? {
        if !(1..=32).contains(&shards) {
            return Err(CliError::InvalidArgs("--n must be from 1 to 32".into()));
        }
        let name = worker.ok_or_else(|| {
            CliError::InvalidArgs("brief --n requires --worker as the name prefix".into())
        })?;
        (1..=shards)
            .map(|index| {
                Ok(BoardCommand::Brief {
                    agent: agent.clone(),
                    worker: AgentId::parse(format!("{name}-{index}"))?,
                    role: role.clone(),
                    body: body.clone(),
                })
            })
            .collect::<Result<Vec<_>, CliError>>()?
    } else {
        vec![BoardCommand::Brief {
            agent,
            worker: AgentId::parse(&worker.ok_or_else(|| {
                CliError::InvalidArgs("board brief requires --worker, --tasks, or --n".into())
            })?)?,
            role,
            body,
        }]
    };
    reject_unknown("brief", flags)?;
    if commands.len() == 1 {
        Ok(Action::Board {
            db_path,
            command: Box::new(commands.into_iter().next().expect("one brief")),
        })
    } else {
        Ok(Action::Batch { db_path, commands })
    }
}

fn parse_task<'a>(
    db_path: Option<PathBuf>,
    flags: &mut BTreeMap<&'a str, &'a str>,
) -> Result<Action, CliError> {
    let verb = take(flags, "task", "--op")?;
    let command = match verb {
        "create" => BoardCommand::UpsertTask {
            agent: AgentId::parse(take(flags, "task create", "--agent")?)?,
            id: TaskId::parse(take(flags, "task create", "--id")?)?,
            title: take(flags, "task create", "--title")?.to_owned(),
            group: flags.remove("--group").map(GroupId::parse).transpose()?,
            owner: flags.remove("--owner").map(AgentId::parse).transpose()?,
            depends_on: flags
                .remove("--depends-on")
                .map(parse_task_ids)
                .transpose()?
                .unwrap_or_default(),
            status: TaskStatus::Pending,
            priority: flags
                .remove("--priority")
                .map(|raw| {
                    raw.parse::<i32>()
                        .map_err(|e| CliError::InvalidArgs(format!("invalid --priority: {e}")))
                        .and_then(|value| Ok(TaskPriority::new(value)?))
                })
                .transpose()?
                .unwrap_or_default(),
            claimed_resources: flags
                .remove("--resources")
                .map(|raw| {
                    raw.split(',')
                        .map(|part| ResourceKey::parse(part.trim()))
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?
                .unwrap_or_default(),
        },
        "claim" => BoardCommand::UpsertTask {
            agent: AgentId::parse(take(flags, "task claim", "--agent")?)?,
            id: TaskId::parse(take(flags, "task claim", "--id")?)?,
            title: take(flags, "task claim", "--title")?.to_owned(),
            group: flags.remove("--group").map(GroupId::parse).transpose()?,
            owner: Some(AgentId::parse(take(flags, "task claim", "--owner")?)?),
            status: TaskStatus::Pending,
            depends_on: Vec::new(),
            priority: TaskPriority::default(),
            claimed_resources: Vec::new(),
        },
        "update" => BoardCommand::SetTaskStatus {
            agent: AgentId::parse(take(flags, "task update", "--agent")?)?,
            id: TaskId::parse(take(flags, "task update", "--id")?)?,
            status: TaskStatus::parse(take(flags, "task update", "--status")?)?,
        },
        "list" => BoardCommand::Tasks,
        "dag" => BoardCommand::Graph,
        other => {
            return Err(CliError::InvalidArgs(format!(
                "unknown task op {other}; expected create, claim, update, list, or dag"
            )))
        }
    };
    reject_unknown("task", flags)?;
    Ok(Action::Board {
        db_path,
        command: Box::new(command),
    })
}

fn parse_task_ids(raw: &str) -> Result<Vec<TaskId>, CliError> {
    raw.split(',')
        .filter(|part| !part.trim().is_empty())
        .map(|part| Ok(TaskId::parse(part.trim())?))
        .collect()
}

fn parse_overview<'a>(
    db_path: Option<PathBuf>,
    flags: &mut BTreeMap<&'a str, &'a str>,
) -> Result<Action, CliError> {
    let verb = take(flags, "overview", "--op")?;
    let command = match verb {
        "set-goal" => BoardCommand::SetGoal {
            agent: AgentId::parse(take(flags, "overview set-goal", "--agent")?)?,
            goal: Some(take(flags, "overview set-goal", "--goal")?.to_owned()),
        },
        "set-plan" => BoardCommand::SetPlan {
            agent: AgentId::parse(take(flags, "overview set-plan", "--agent")?)?,
            plan: parse_plan_flags(flags)?,
        },
        "upsert-group" => BoardCommand::UpsertGroup {
            agent: AgentId::parse(take(flags, "overview upsert-group", "--agent")?)?,
            id: GroupId::parse(take(flags, "overview upsert-group", "--id")?)?,
            title: take(flags, "overview upsert-group", "--title")?.to_owned(),
            position: flags
                .remove("--position")
                .unwrap_or("0")
                .parse()
                .map_err(|e| CliError::InvalidArgs(format!("invalid --position: {e}")))?,
            status: flags
                .remove("--status")
                .map(GroupStatus::parse)
                .transpose()?
                .unwrap_or_default(),
            owner: flags.remove("--owner").map(AgentId::parse).transpose()?,
            summary: flags.remove("--summary").unwrap_or("").to_owned(),
        },
        "add-artifact" => BoardCommand::AddArtifact {
            agent: AgentId::parse(take(flags, "overview add-artifact", "--agent")?)?,
            id: take(flags, "overview add-artifact", "--id")?.to_owned(),
            kind: ArtifactKind::parse(take(flags, "overview add-artifact", "--kind")?)?,
            title: take(flags, "overview add-artifact", "--title")?.to_owned(),
            target: take(flags, "overview add-artifact", "--target")?.to_owned(),
            task: flags.remove("--task").map(TaskId::parse).transpose()?,
            group: flags.remove("--group").map(GroupId::parse).transpose()?,
        },
        "show" => BoardCommand::Overview,
        "view" => {
            reject_unknown("overview", flags)?;
            return Ok(Action::NarratorView { db_path });
        }
        "html" => {
            reject_unknown("overview", flags)?;
            return Ok(Action::NarratorHtml { db_path });
        }
        other => {
            return Err(CliError::InvalidArgs(format!(
                "unknown overview op {other}; expected set-goal, set-plan, upsert-group, add-artifact, show, view, or html"
            )));
        }
    };
    reject_unknown("overview", flags)?;
    Ok(Action::Board {
        db_path,
        command: Box::new(command),
    })
}

fn parse_plan_flags(flags: &mut BTreeMap<&str, &str>) -> Result<Option<CoordinatorPlan>, CliError> {
    let clear = flags.remove("--clear");
    let plan = flags.remove("--plan");
    let plan_file = flags.remove("--plan-file");
    match (clear, plan, plan_file) {
        (Some(value), None, None) if value == "true" || value.is_empty() => Ok(None),
        (Some(_), None, None) => Err(CliError::InvalidArgs(
            "overview set-plan --clear expects true".into(),
        )),
        (None, Some(raw), None) => parse_plan_json(raw),
        (None, None, Some(path)) => {
            let raw = std::fs::read_to_string(path).map_err(|err| {
                CliError::InvalidArgs(format!("overview set-plan --plan-file: {err}"))
            })?;
            parse_plan_json(&raw)
        }
        _ => Err(CliError::InvalidArgs(
            "overview set-plan requires exactly one of --plan, --plan-file, or --clear true".into(),
        )),
    }
}

fn parse_plan_json(raw: &str) -> Result<Option<CoordinatorPlan>, CliError> {
    serde_json::from_str(raw)
        .map(Some)
        .map_err(|err| CliError::InvalidArgs(format!("invalid --plan JSON: {err}")))
}

fn parse_spawn<'a>(flags: &mut BTreeMap<&'a str, &'a str>) -> Result<Action, CliError> {
    let request = SpawnRequest {
        agent: AgentId::parse(take(flags, "spawn", "--agent")?)?,
        harness: HarnessKind::parse(take(flags, "spawn", "--harness")?)?,
        prompt: take(flags, "spawn", "--prompt")?.to_owned(),
        mode: flags
            .remove("--workspace")
            .map(WorkspaceMode::parse)
            .transpose()?
            .unwrap_or(WorkspaceMode::Inherit),
        repo: flags
            .remove("--repo")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".")),
        worktree: flags.remove("--worktree").map(PathBuf::from),
        branch: flags.remove("--branch").map(str::to_owned),
        share_path: flags.remove("--share-path").map(PathBuf::from),
        inherit_path: flags.remove("--inherit-path").map(PathBuf::from),
        base: flags.remove("--base").map(str::to_owned),
    };
    let run = flags
        .remove("--run")
        .map(|raw| match raw {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => Err(CliError::InvalidArgs(format!(
                "invalid --run {raw}; expected true or false"
            ))),
        })
        .transpose()?
        .unwrap_or(false);
    reject_unknown("spawn", flags)?;
    Ok(Action::Spawn { request, run })
}

/// `swarm` mixes bare flags and positional swarm ids, so it cannot use `chunks(2)`.
fn parse_swarm(args: &[String]) -> Result<Action, CliError> {
    let mut json = false;
    let mut watch = false;
    let mut roster_only = false;
    let mut db_path = None;
    let mut swarm_ids = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        if matches!(flag, "-h" | "--help") {
            return Ok(Action::Help);
        }
        match flag {
            "--json" => {
                if json {
                    return Err(CliError::InvalidArgs("duplicate flag --json".into()));
                }
                json = true;
                index += 1;
            }
            "--watch" => {
                if watch {
                    return Err(CliError::InvalidArgs("duplicate flag --watch".into()));
                }
                watch = true;
                index += 1;
            }
            "--roster-only" => {
                if roster_only {
                    return Err(CliError::InvalidArgs("duplicate flag --roster-only".into()));
                }
                roster_only = true;
                index += 1;
            }
            "--db" | "--board-db" => {
                let value = args
                    .get(index + 1)
                    .filter(|value| !value.starts_with("--"))
                    .ok_or_else(|| CliError::InvalidArgs(format!("missing value for {flag}")))?;
                if db_path.is_some() {
                    return Err(CliError::InvalidArgs(format!("duplicate flag {flag}")));
                }
                db_path = Some(PathBuf::from(value));
                index += 2;
            }
            other if other.starts_with('-') => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for board swarm: {other}"
                )));
            }
            other => {
                if other.is_empty() {
                    return Err(CliError::InvalidArgs("swarm id must not be empty".into()));
                }
                swarm_ids.push(other.to_owned());
                index += 1;
            }
        }
    }
    if !json {
        return Err(CliError::InvalidArgs("swarm requires --json".into()));
    }
    if watch == roster_only {
        return Err(CliError::InvalidArgs(
            "swarm requires exactly one of --watch or --roster-only".into(),
        ));
    }
    if watch && swarm_ids.len() != 1 {
        return Err(CliError::InvalidArgs(
            "swarm --watch requires exactly one swarm id".into(),
        ));
    }
    if roster_only && swarm_ids.is_empty() {
        return Err(CliError::InvalidArgs(
            "swarm --roster-only requires at least one swarm id".into(),
        ));
    }
    Ok(Action::Swarm {
        db_path,
        watch,
        roster_only,
        swarm_ids,
    })
}

/// `monitor` accepts bare `--watch` and `--once`, so it cannot use `chunks(2)`.
fn parse_monitor(args: &[String]) -> Result<Action, CliError> {
    let mut db_path = None;
    let mut silence_secs = None;
    let mut mention_secs = None;
    let mut interval_secs = None;
    let mut watch = false;
    let mut once = false;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        if matches!(flag, "-h" | "--help") {
            return Ok(Action::Help);
        }
        match flag {
            "--watch" => {
                if watch {
                    return Err(CliError::InvalidArgs("duplicate flag --watch".into()));
                }
                watch = true;
                index += 1;
            }
            "--once" => {
                if once {
                    return Err(CliError::InvalidArgs("duplicate flag --once".into()));
                }
                once = true;
                index += 1;
            }
            "--board-db" | "--silence-secs" | "--mention-secs" | "--interval-secs" => {
                let value = args
                    .get(index + 1)
                    .filter(|value| !value.starts_with("--"))
                    .ok_or_else(|| CliError::InvalidArgs(format!("missing value for {flag}")))?;
                match flag {
                    "--board-db" => {
                        if db_path.is_some() {
                            return Err(CliError::InvalidArgs("duplicate flag --board-db".into()));
                        }
                        db_path = Some(PathBuf::from(value));
                    }
                    "--silence-secs" => {
                        if silence_secs.is_some() {
                            return Err(CliError::InvalidArgs(
                                "duplicate flag --silence-secs".into(),
                            ));
                        }
                        silence_secs = Some(value.parse().map_err(|e| {
                            CliError::InvalidArgs(format!("invalid --silence-secs: {e}"))
                        })?);
                    }
                    "--mention-secs" => {
                        if mention_secs.is_some() {
                            return Err(CliError::InvalidArgs(
                                "duplicate flag --mention-secs".into(),
                            ));
                        }
                        mention_secs = Some(value.parse().map_err(|e| {
                            CliError::InvalidArgs(format!("invalid --mention-secs: {e}"))
                        })?);
                    }
                    "--interval-secs" => {
                        if interval_secs.is_some() {
                            return Err(CliError::InvalidArgs(
                                "duplicate flag --interval-secs".into(),
                            ));
                        }
                        interval_secs = Some(value.parse().map_err(|e| {
                            CliError::InvalidArgs(format!("invalid --interval-secs: {e}"))
                        })?);
                    }
                    _ => unreachable!("flag matched the value arm"),
                }
                index += 2;
            }
            other => {
                return Err(CliError::InvalidArgs(format!(
                    "unknown flag for board monitor: {other}"
                )));
            }
        }
    }
    let silence_secs = silence_secs.unwrap_or(300);
    let mention_secs = mention_secs.unwrap_or(300);
    if !watch {
        if once {
            return Err(CliError::InvalidArgs("--once requires --watch".into()));
        }
        if interval_secs.is_some() {
            return Err(CliError::InvalidArgs(
                "--interval-secs requires --watch".into(),
            ));
        }
        return Ok(Action::Board {
            db_path,
            command: Box::new(BoardCommand::CheckStall {
                silence_secs,
                mention_secs,
            }),
        });
    }
    let interval_secs = interval_secs.unwrap_or(180);
    if interval_secs == 0 {
        return Err(CliError::InvalidArgs(
            "invalid --interval-secs: must be at least 1".into(),
        ));
    }
    Ok(Action::MonitorWatch {
        db_path,
        silence_secs,
        mention_secs,
        interval_secs,
        once,
    })
}

fn parse_worktree<'a>(flags: &mut BTreeMap<&'a str, &'a str>) -> Result<Action, CliError> {
    let verb = take(flags, "worktree", "--op")?;
    if verb != "kill" {
        return Err(CliError::InvalidArgs("worktree supports --op kill".into()));
    }
    let force = flags.remove("--force").is_some();
    let action = Action::KillWorktree {
        repo: PathBuf::from(take(flags, "worktree kill", "--repo")?),
        worktree: PathBuf::from(take(flags, "worktree kill", "--worktree")?),
        branch: take(flags, "worktree kill", "--branch")?.to_owned(),
        base: flags.remove("--base").unwrap_or("HEAD").to_owned(),
        force,
    };
    reject_unknown("worktree", flags)?;
    Ok(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn monitor_watch_defaults_to_the_sourced_interval() {
        let action = parse(&args(&["monitor", "--watch"])).unwrap();
        assert_eq!(
            action,
            Action::MonitorWatch {
                db_path: None,
                silence_secs: 300,
                mention_secs: 300,
                interval_secs: 180,
                once: false,
            }
        );
        let action = parse(&args(&[
            "monitor",
            "--watch",
            "--interval-secs",
            "45",
            "--once",
            "--silence-secs",
            "12",
            "--mention-secs",
            "15",
        ]))
        .unwrap();
        assert_eq!(
            action,
            Action::MonitorWatch {
                db_path: None,
                silence_secs: 12,
                mention_secs: 15,
                interval_secs: 45,
                once: true,
            }
        );
    }

    #[test]
    fn monitor_without_watch_stays_a_single_stall_check() {
        let action = parse(&args(&["monitor", "--silence-secs", "1"])).unwrap();
        assert_eq!(
            action,
            Action::Board {
                db_path: None,
                command: Box::new(BoardCommand::CheckStall {
                    silence_secs: 1,
                    mention_secs: 300,
                }),
            }
        );
        assert!(parse(&args(&["monitor", "--once"])).is_err());
        assert!(parse(&args(&["monitor", "--interval-secs", "180"])).is_err());
        assert!(parse(&args(&["monitor", "--watch", "--interval-secs", "0"])).is_err());
    }

    #[test]
    fn overview_view_prints_the_narrator_subset() {
        let action = parse(&args(&["overview", "--op", "view"])).unwrap();
        assert_eq!(action, Action::NarratorView { db_path: None });
        assert!(parse(&args(&["overview", "--op", "view", "--goal", "x"])).is_err());
        let html = parse(&args(&["overview", "--op", "html"])).unwrap();
        assert_eq!(html, Action::NarratorHtml { db_path: None });
        assert!(parse(&args(&["overview", "--op", "html", "--goal", "x"])).is_err());
    }

    #[test]
    fn swarm_watch_and_roster_only_parse_the_pane_argv() {
        let watch = parse(&args(&[
            "swarm",
            "--json",
            "--watch",
            "--db",
            "/tmp/board.db",
            "swarm-1",
        ]))
        .unwrap();
        assert_eq!(
            watch,
            Action::Swarm {
                db_path: Some(PathBuf::from("/tmp/board.db")),
                watch: true,
                roster_only: false,
                swarm_ids: vec!["swarm-1".into()],
            }
        );
        let roster = parse(&args(&[
            "swarm",
            "--json",
            "--roster-only",
            "--board-db",
            "/tmp/board.db",
            "id-1",
            "id-2",
        ]))
        .unwrap();
        assert_eq!(
            roster,
            Action::Swarm {
                db_path: Some(PathBuf::from("/tmp/board.db")),
                watch: false,
                roster_only: true,
                swarm_ids: vec!["id-1".into(), "id-2".into()],
            }
        );
        assert!(parse(&args(&["swarm", "--watch", "swarm-1"])).is_err());
        assert!(parse(&args(&["swarm", "--json", "swarm-1"])).is_err());
        assert!(parse(&args(&[
            "swarm",
            "--json",
            "--watch",
            "--roster-only",
            "swarm-1"
        ]))
        .is_err());
        assert!(parse(&args(&["swarm", "--json", "--watch"])).is_err());
        assert!(parse(&args(&["swarm", "--json", "--watch", "a", "b"])).is_err());
        assert!(parse(&args(&["swarm", "--json", "--roster-only"])).is_err());
    }
}

#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

use std::collections::BTreeMap;
use std::path::PathBuf;

use agent_board::{AgentId, AgentState, BoardCommand, MessageKind, ResourceKey, Seq, Topic};

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    InvalidArgs(String),
    #[error(transparent)]
    Board(#[from] agent_board::BoardError),
}

#[derive(Debug)]
pub enum Action {
    Help,
    Board {
        db_path: Option<PathBuf>,
        command: Box<BoardCommand>,
    },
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
            model: None,
            workspace_mode: None,
            workspace_path: None,
            spawned_by: None,
            fork_from: None,
            parked_on: None,
        },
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
            since: None,
            seqs: Vec::new(),
            mentions_only: false,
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

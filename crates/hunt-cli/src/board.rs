use std::collections::BTreeMap;
use std::path::PathBuf;

use hunt_domain::board::{AgentId, BoardCommand, BoardReply, MessageKind, ResourceKey, Seq, Topic};
use hunt_store::board::{board_db_path, BoardStore};

use crate::{parse_u16_flag, CliError, Command, CommandOutcome};

fn sequence(value: &str) -> Result<Seq, CliError> {
    let n = value
        .parse::<i64>()
        .map_err(|e| CliError::InvalidArgs(format!("expected a sequence number: {e}")))?;
    Ok(Seq::try_from(n)?)
}

pub(super) fn parse(args: &[String]) -> Result<Command, CliError> {
    let Some((action, args)) = args.split_first() else {
        return Err(CliError::InvalidArgs(
            "expected a board action; see hunt board --help".into(),
        ));
    };
    let action = action.as_str();
    if matches!(action, "help" | "-h" | "--help") {
        return Ok(Command::Help);
    }
    let mut flags = BTreeMap::new();
    let mut resources = Vec::new();
    for pair in args.chunks(2) {
        let flag = pair[0].as_str();
        if matches!(flag, "-h" | "--help") {
            return Ok(Command::Help);
        }
        let value = pair
            .get(1)
            .filter(|s| !s.starts_with("--"))
            .ok_or_else(|| CliError::InvalidArgs(format!("missing value for {flag}")))?;
        if flag == "--resource" && matches!(action, "claim" | "release") {
            resources.push(ResourceKey::parse(value)?);
        } else if flags.insert(flag, value.as_str()).is_some() {
            return Err(CliError::InvalidArgs(format!("duplicate flag {flag}")));
        }
    }
    let db_path = board_db_path(flags.remove("--board-db").map(PathBuf::from));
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
            limit: parse_u16_flag(flags.remove("--limit").unwrap_or("50"), "--limit")?,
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
        "status" => BoardCommand::Status,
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
    Ok(Command::Board { db_path, command })
}

pub(super) fn execute(db_path: PathBuf, command: BoardCommand) -> Result<CommandOutcome, CliError> {
    let reply = BoardStore::open(db_path)?.execute(command)?;
    let json = serde_json::to_string(&reply)?;
    Ok(match reply {
        BoardReply::ClaimDenied { .. } => CommandOutcome::ClaimDenied(json),
        _ => CommandOutcome::Ok(json),
    })
}

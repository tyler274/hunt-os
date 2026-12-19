use crate::{CliError, Command, CommandOutcome};
use agent_board::{board_db_path, BoardCommand, BoardReply, BoardStore};
use agent_board_cli::Action;
use std::path::PathBuf;

pub(super) fn parse(args: &[String]) -> Result<Command, CliError> {
    if args.first().is_some_and(|action| action == "worktree") {
        return Ok(Command::BoardWorktree(super::worktree::parse(&args[1..])?));
    }
    match agent_board_cli::parse(args).map_err(|e| match e {
        agent_board_cli::CliError::InvalidArgs(message) => CliError::InvalidArgs(message),
        agent_board_cli::CliError::Board(error) => CliError::Board(error),
        agent_board_cli::CliError::Store(error) => CliError::BoardStore(error),
    })? {
        Action::Help => Ok(Command::Help),
        Action::Board { db_path, command } => Ok(Command::Board {
            db_path: board_db_path(db_path),
            command,
        }),
        Action::Batch { .. }
        | Action::Wait { .. }
        | Action::Spawn { .. }
        | Action::KillWorktree { .. }
        | Action::Mcp { .. }
        | Action::MonitorWatch { .. }
        | Action::NarratorView { .. }
        | Action::NarratorHtml { .. }
        | Action::Swarm { .. } => Err(CliError::InvalidArgs(
            "wait, batch, spawn, worktree kill, mcp, monitor watch, narrator view, narrator html, and swarm run through agent-board, not hunt board"
                .into(),
        )),
        Action::Setup | Action::Doctor => Err(CliError::InvalidArgs(
            "setup and doctor run through `agent-board`, not `hunt board`".to_owned(),
        )),
    }
}

pub(super) fn execute(db_path: PathBuf, command: BoardCommand) -> Result<CommandOutcome, CliError> {
    let reply = BoardStore::open(db_path)?.execute(command)?;
    let json = serde_json::to_string(&reply)?;
    Ok(match reply {
        BoardReply::ClaimDenied { .. } => CommandOutcome::ClaimDenied(json),
        _ => CommandOutcome::Ok(json),
    })
}

//! Blocking low-CPU wait. The agent parks as `Waiting` and returns to `Active`
//! when a matching post arrives or the timeout elapses.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use agent_board::{AgentId, AgentState, BoardCommand, BoardReply, BoardStore, Seq};

use crate::CliError;

/// How a parked agent decides a post is worth waking for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitFilter {
    /// Wake on a message that names this agent or `@all`.
    Mentions,
    /// Wake on any new message.
    All,
}

/// One blocking wait. `since` is exclusive, matching `BoardCommand::Read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitRequest {
    pub agent: AgentId,
    pub since: Seq,
    pub filter: WaitFilter,
    pub timeout: Duration,
}

/// What ended the wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitOutcome {
    /// At least one matching message arrived.
    Woke,
    /// The deadline passed with nothing matching.
    TimedOut,
}

/// Messages that woke the agent, or an empty page when the wait timed out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitResult {
    pub outcome: WaitOutcome,
    pub reply: BoardReply,
}

const POLL_FLOOR: Duration = Duration::from_millis(50);
const POLL_CEILING: Duration = Duration::from_millis(250);

fn park(
    store: &BoardStore,
    agent: &AgentId,
    state: AgentState,
    parked_on: Option<Seq>,
) -> Result<(), CliError> {
    // SetState keeps harness, role, model, and workspace. Join would overwrite them.
    store.execute(BoardCommand::SetState {
        agent: agent.clone(),
        state,
        parked_on,
    })?;
    Ok(())
}

fn poll_once(store: &BoardStore, request: &WaitRequest) -> Result<BoardReply, CliError> {
    let reply = store.execute(BoardCommand::Read {
        agent: request.agent.clone(),
        ack_through: None,
        topic: None,
        since: Some(request.since),
        seqs: Vec::new(),
        mentions_only: request.filter == WaitFilter::Mentions,
        limit: 50,
        channel: None,
    })?;
    Ok(reply)
}

fn has_messages(reply: &BoardReply) -> bool {
    match reply {
        BoardReply::Messages { messages, .. } => !messages.is_empty(),
        _ => false,
    }
}

/// Park `request.agent` as waiting, poll until a match or the timeout, then
/// mark the agent active again. A fresh database is not created: the agent
/// must already be registered.
pub fn wait(db: &Path, request: &WaitRequest) -> Result<WaitResult, CliError> {
    let store = BoardStore::open(db)?;
    park(
        &store,
        &request.agent,
        AgentState::Waiting,
        Some(request.since),
    )?;
    let started = Instant::now();
    let mut delay = POLL_FLOOR;
    let result = loop {
        let reply = poll_once(&store, request)?;
        if has_messages(&reply) {
            break WaitResult {
                outcome: WaitOutcome::Woke,
                reply,
            };
        }
        let elapsed = started.elapsed();
        if elapsed >= request.timeout {
            break WaitResult {
                outcome: WaitOutcome::TimedOut,
                reply,
            };
        }
        let remaining = request.timeout - elapsed;
        thread::sleep(delay.min(remaining));
        delay = (delay * 2).min(POLL_CEILING);
    };
    park(&store, &request.agent, AgentState::Active, None)?;
    Ok(result)
}

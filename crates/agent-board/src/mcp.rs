//! Typed MCP tools for the local board. Both `agent-board mcp` and `hunt-mcp`
//! call [`command`] and [`execute`]; neither reimplements the protocol.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::store::BoardStore;
use crate::{
    AgentId, AgentState, ArtifactKind, BoardCommand, BoardError, BoardReply, ChannelOp,
    CoordinatorPlan, GroupId, GroupStatus, MemberAuthority, MessageKind, ResourceKey, Seq,
    StoreError, TaskId, TaskPriority, TaskStatus, Topic, WorkspaceMode,
};

const POLL_FLOOR: Duration = Duration::from_millis(50);
const POLL_CEILING: Duration = Duration::from_millis(250);

/// JSON Schema and description for one board MCP tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardTool {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

/// A tool call that did not match its schema or the board protocol.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("invalid board arguments; check the tool input schema")]
    InvalidArguments,
    #[error("invalid coordinator plan")]
    InvalidPlan(#[source] serde_json::Error),
    #[error("{0}")]
    Board(#[from] BoardError),
    #[error("board database operation failed")]
    Store(#[source] StoreError),
    #[error("{0}")]
    SchemaNewerThanBinary(String),
    #[error("board reply could not be encoded")]
    Encode(#[source] serde_json::Error),
}

/// The nineteen board tools. Schemas reject unknown fields.
pub fn tools() -> [BoardTool; 19] {
    let agent = json!({
        "type": "string",
        "pattern": "^[A-Za-z0-9._-]+$",
        "minLength": 1,
        "maxLength": 64
    });
    let topic = json!({
        "type": "string",
        "pattern": "^[A-Za-z0-9._:/-]+$",
        "minLength": 1,
        "maxLength": 128
    });
    let seq = json!({"type": "integer", "minimum": 1, "maximum": i64::MAX});
    let label = json!({
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "description": "1–128 UTF-8 bytes"
    });
    let resources = json!({
        "type": "array",
        "uniqueItems": true,
        "minItems": 1,
        "maxItems": 64,
        "items": {
            "type": "string",
            "pattern": "^[A-Za-z0-9._:/-]+$",
            "minLength": 1,
            "maxLength": 512
        }
    });
    let id = json!({
        "type": "string",
        "pattern": "^[A-Za-z0-9._-]+$",
        "minLength": 1,
        "maxLength": 64
    });
    [
        tool(
            "board_post",
            "Post a broadcast or direct message. Use a dedupe key for retries.",
            &["from", "topic", "body"],
            json!({
                "from": agent.clone(),
                "topic": topic.clone(),
                "to": {"anyOf": [agent, {"type": "null"}]},
                "kind": {
                    "default": "note",
                    "oneOf": [
                        {"type": "string", "enum": ["note", "request"]},
                        {
                            "type": "object",
                            "required": ["reply"],
                            "additionalProperties": false,
                            "properties": {
                                "reply": {
                                    "type": "object",
                                    "required": ["to"],
                                    "additionalProperties": false,
                                    "properties": {"to": seq.clone()}
                                }
                            }
                        }
                    ]
                },
                "body": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 8192,
                    "description": "1–8192 UTF-8 bytes"
                },
                "dedupe_key": {"anyOf": [label.clone(), {"type": "null"}]},
                "channel": {"anyOf": [
                    {"type": "string", "minLength": 1, "maxLength": 24},
                    {"type": "null"}
                ]}
            }),
        ),
        read_tool(agent.clone(), topic.clone(), seq.clone()),
        tool(
            "board_wait",
            "Park a registered agent until a new message arrives or the timeout elapses. The reply records wake_reason as mention, broadcast, or timeout. Does not launch a process.",
            &["agent"],
            json!({
                "agent": agent.clone(),
                "since": {"anyOf": [seq.clone(), {"type": "null"}]},
                "mentions_only": {"type": "boolean", "default": true},
                "all": {"type": "boolean", "default": false},
                "timeout_secs": {"type": "integer", "minimum": 0, "maximum": 120, "default": 30}
            }),
        ),
        tool(
            "board_status",
            "List registered agents, active claims, and expired stale claims.",
            &[],
            json!({}),
        ),
        tool(
            "board_roster",
            "List registered agents and their lifecycle state. Registration does not prove an agent is online.",
            &[],
            json!({}),
        ),
        tool(
            "board_brief",
            "Post a public brief on topic `brief` naming a registered worker. Does not launch it.",
            &["agent", "worker", "role", "body"],
            json!({
                "agent": agent.clone(),
                "worker": agent.clone(),
                "role": label.clone(),
                "body": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 8192,
                    "description": "1–8192 UTF-8 bytes including the `@worker (role): ` prefix"
                }
            }),
        ),
        tool(
            "board_claim",
            "Claim or renew all resource keys together, or return claim_denied.",
            &["agent", "resources"],
            json!({
                "agent": agent.clone(),
                "resources": resources.clone(),
                "ttl_secs": {"type": "integer", "minimum": 1, "maximum": 14400, "default": 900},
                "note": {
                    "type": "string",
                    "maxLength": 512,
                    "default": "",
                    "description": "At most 512 UTF-8 bytes"
                }
            }),
        ),
        tool(
            "board_release",
            "Release the agent's listed resource claims.",
            &["agent", "resources"],
            json!({"agent": agent.clone(), "resources": resources.clone()}),
        ),
        tool(
            "board_reap",
            "Delete the listed claims whose lease has expired. Live claims are never deleted.",
            &["agent", "resources"],
            json!({"agent": agent.clone(), "resources": resources.clone()}),
        ),
        tool(
            "board_task",
            "Create, claim, update, list, or graph tasks. Does not schedule work.",
            &["op"],
            json!({
                "op": {"type": "string", "enum": ["create", "claim", "update", "list", "dag"]},
                "agent": agent.clone(),
                "id": id.clone(),
                "title": {"type": "string", "minLength": 1, "maxLength": 256},
                "group": {"anyOf": [id.clone(), {"type": "null"}]},
                "owner": {"anyOf": [agent.clone(), {"type": "null"}]},
                "depends_on": {"type": "array", "maxItems": 64, "items": id.clone()},
                "priority": {"type": "integer", "minimum": 0, "maximum": 100},
                "resources": resources.clone(),
                "status": {
                    "type": "string",
                    "enum": ["pending", "in_progress", "blocked", "done", "failed", "canceled"]
                }
            }),
        ),
        tool(
            "board_overview",
            "Set the swarm goal, store the coordinator plan, upsert a group, add an artifact, or show the overview.",
            &["op"],
            json!({
                "op": {
                    "type": "string",
                    "enum": ["set_goal", "set_plan", "upsert_group", "add_artifact", "show"]
                },
                "agent": agent.clone(),
                "goal": {"anyOf": [{"type": "string", "minLength": 1, "maxLength": 1024}, {"type": "null"}]},
                "plan": {"anyOf": [{"type": "object"}, {"type": "null"}]},
                "id": {"type": "string", "minLength": 1, "maxLength": 64},
                "title": {"type": "string", "minLength": 1, "maxLength": 256},
                "position": {"type": "integer", "minimum": 0, "maximum": 10000},
                "status": {"type": "string", "enum": ["pending", "active", "blocked", "done"]},
                "owner": {"anyOf": [agent.clone(), {"type": "null"}]},
                "summary": {"type": "string", "maxLength": 1024},
                "kind": {"type": "string", "enum": ["note", "link", "file", "screenshot"]},
                "target": {"type": "string", "minLength": 1, "maxLength": 1024},
                "task": {"anyOf": [id.clone(), {"type": "null"}]},
                "group": {"anyOf": [id.clone(), {"type": "null"}]}
            }),
        ),
        tool(
            "board_monitor",
            "Report silence, stale claims, unacknowledged mentions, and ready-but-blocked tasks.",
            &[],
            json!({
                "silence_secs": {"type": "integer", "minimum": 1, "maximum": 86400, "default": 300},
                "mention_secs": {"type": "integer", "minimum": 1, "maximum": 86400, "default": 300}
            }),
        ),
        tool(
            "board_join",
            "Register or refresh an agent on the local board, as active (default), waiting, or stopped.",
            &["agent", "harness", "role"],
            json!({
                "agent": agent.clone(),
                "harness": label.clone(),
                "role": label.clone(),
                "state": {"type": "string", "enum": ["active", "waiting", "stopped"], "default": "active"},
                "model": {"anyOf": [label.clone(), {"type": "null"}]},
                "workspace_mode": {
                    "anyOf": [
                        {"type": "string", "enum": ["inherit", "share", "branch"]},
                        {"type": "null"}
                    ]
                },
                "workspace_path": {
                    "anyOf": [
                        {"type": "string", "minLength": 1, "maxLength": 512},
                        {"type": "null"}
                    ]
                },
                "spawned_by": {"anyOf": [agent.clone(), {"type": "null"}]},
                "fork_from": {"anyOf": [agent.clone(), {"type": "null"}]},
                "parked_on": {"anyOf": [seq.clone(), {"type": "null"}]}
            }),
        ),
        tool(
            "board_title",
            "Set the board title returned by status, join, and export.",
            &["title"],
            json!({
                "title": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 128,
                    "description": "1–128 UTF-8 bytes"
                }
            }),
        ),
        tool(
            "board_model",
            "Change a member's model. Only the coordinator, the target, or the recorded owner may do so.",
            &["authority", "target", "model"],
            json!({
                "authority": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 64,
                    "description": "coordinator, or the calling agent id"
                },
                "target": agent.clone(),
                "model": label.clone()
            }),
        ),
        tool(
            "board_kill",
            "End a member. Only the coordinator, the target, or the recorded owner may do so. Terminal.",
            &["authority", "target"],
            json!({
                "authority": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 64,
                    "description": "coordinator, or the calling agent id"
                },
                "target": agent.clone()
            }),
        ),
        tool(
            "board_graph",
            "Return who mentioned whom, weighted by post count, plus task edges and live claims.",
            &[],
            json!({}),
        ),
        tool(
            "board_export",
            "Return agents, live claims, stale claims, every message, and mention edges as one document. It contains no database path.",
            &[],
            json!({}),
        ),
        tool(
            "board_channel",
            "Create, subscribe, unsubscribe, list, or archive a board channel.",
            &["agent", "op"],
            json!({
                "agent": agent.clone(),
                "op": {"type": "string", "enum": ["create", "subscribe", "unsubscribe", "list", "archive"]},
                "channel": {"anyOf": [
                    {"type": "string", "minLength": 1, "maxLength": 24},
                    {"type": "null"}
                ]},
                "topic": {"anyOf": [
                    {"type": "string", "maxLength": 256},
                    {"type": "null"}
                ]},
                "member": {"anyOf": [agent, {"type": "null"}]}
            }),
        ),
    ]
}

/// Look up one of the nineteen tools by name.
pub fn find(name: &str) -> Option<BoardTool> {
    tools().into_iter().find(|spec| spec.name == name)
}

/// Parse one tool call into a board command, or a blocking wait.
/// Unknown fields and values outside the schema are rejected before the store runs.
pub fn command(name: &str, args: &Value) -> Result<ToolCall, ToolError> {
    let spec = find(name).ok_or(ToolError::InvalidArguments)?;
    let fields = object(args)?;
    if fields
        .keys()
        .any(|key| spec.input_schema["properties"].get(key).is_none())
    {
        return Err(ToolError::InvalidArguments);
    }
    let call = match name {
        "board_post" => ToolCall::Command(BoardCommand::Post {
            from: required(fields, "from", agent_id)?,
            topic: required(fields, "topic", topic_id)?,
            to: optional(fields, "to", agent_id)?,
            kind: kind(fields.get("kind"))?,
            body: required_text(fields, "body", 8192)?,
            dedupe_key: optional_text(fields, "dedupe_key", 128)?,
            channel: optional_text(fields, "channel", 24)?,
        }),
        "board_read" => ToolCall::Command(BoardCommand::Read {
            agent: required(fields, "agent", agent_id)?,
            ack_through: optional_seq(fields, "ack_through")?,
            topic: optional(fields, "topic", topic_id)?,
            since: optional_seq(fields, "since")?,
            seqs: seqs(fields.get("seqs"))?,
            mentions_only: flag(fields, "mentions_only")?,
            limit: limit(fields)?,
            channel: optional_text(fields, "channel", 24)?,
        }),
        "board_wait" => ToolCall::Wait(WaitRequest {
            agent: required(fields, "agent", agent_id)?,
            since: optional_seq(fields, "since")?,
            mentions_only: mentions_only(fields)?,
            timeout: Duration::from_secs(u64_field(fields, "timeout_secs", 30, 120)?),
        }),
        "board_status" => ToolCall::Command(BoardCommand::Status),
        "board_roster" => ToolCall::Roster,
        "board_brief" => ToolCall::Command(BoardCommand::Brief {
            agent: required(fields, "agent", agent_id)?,
            worker: required(fields, "worker", agent_id)?,
            role: required_text(fields, "role", 128)?,
            body: required_text(fields, "body", 8192)?,
        }),
        "board_claim" => ToolCall::Command(BoardCommand::Claim {
            agent: required(fields, "agent", agent_id)?,
            resources: keys(fields.get("resources"))?,
            ttl_secs: u32_field(fields, "ttl_secs", 900, 1, 14_400)?,
            note: text(fields, "note", 512)?.unwrap_or_default(),
        }),
        "board_release" => ToolCall::Command(BoardCommand::Release {
            agent: required(fields, "agent", agent_id)?,
            resources: keys(fields.get("resources"))?,
        }),
        "board_reap" => ToolCall::Command(BoardCommand::Reap {
            agent: required(fields, "agent", agent_id)?,
            resources: keys(fields.get("resources"))?,
        }),
        "board_task" => ToolCall::Command(task(fields)?),
        "board_overview" => ToolCall::Command(overview(fields)?),
        "board_monitor" => ToolCall::Command(BoardCommand::CheckStall {
            silence_secs: u32_field(fields, "silence_secs", 300, 1, 86_400)?,
            mention_secs: u32_field(fields, "mention_secs", 300, 1, 86_400)?,
        }),
        "board_join" => ToolCall::Command(BoardCommand::Join {
            agent: required(fields, "agent", agent_id)?,
            harness: required_text(fields, "harness", 128)?,
            role: required_text(fields, "role", 128)?,
            state: optional_state(fields)?.unwrap_or_default(),
            model: optional_text(fields, "model", 128)?,
            workspace_mode: optional_workspace_mode(fields)?,
            workspace_path: optional_text(fields, "workspace_path", 512)?,
            spawned_by: optional(fields, "spawned_by", agent_id)?,
            fork_from: optional(fields, "fork_from", agent_id)?,
            parked_on: optional_seq(fields, "parked_on")?,
        }),
        "board_title" => ToolCall::Command(BoardCommand::SetTitle {
            title: required_text(fields, "title", 128)?,
        }),
        "board_model" => ToolCall::Command(BoardCommand::SetModel {
            authority: member_authority(fields)?,
            target: required(fields, "target", agent_id)?,
            model: required_text(fields, "model", 128)?,
        }),
        "board_kill" => ToolCall::Command(BoardCommand::Kill {
            authority: member_authority(fields)?,
            target: required(fields, "target", agent_id)?,
        }),
        "board_graph" => ToolCall::Command(BoardCommand::Graph),
        "board_export" => ToolCall::Command(BoardCommand::Export),
        "board_channel" => ToolCall::Command(BoardCommand::Channel {
            agent: required(fields, "agent", agent_id)?,
            op: ChannelOp::parse(required_str(fields, "op")?).map_err(ToolError::from)?,
            channel: optional_text(fields, "channel", 24)?,
            topic: optional_text(fields, "topic", 256)?,
            member: optional(fields, "member", agent_id)?,
        }),
        _ => return Err(ToolError::InvalidArguments),
    };
    if let ToolCall::Command(command) = &call {
        command.validate()?;
    }
    Ok(call)
}

/// One validated tool call. `Wait` parks the agent; the rest run in one store transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCall {
    Command(BoardCommand),
    /// Status restricted to the agent roster.
    Roster,
    Wait(WaitRequest),
}

/// Arguments for [`ToolCall::Wait`]. `since` is exclusive, matching `BoardCommand::Read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitRequest {
    pub agent: AgentId,
    pub since: Option<Seq>,
    pub mentions_only: bool,
    pub timeout: Duration,
}

/// Run a validated call against an open store and return the JSON reply.
pub fn execute(store: &BoardStore, call: ToolCall) -> Result<Value, ToolError> {
    match call {
        ToolCall::Command(command) => reply(store.execute(command).map_err(store_error)?),
        ToolCall::Roster => {
            let BoardReply::Status { agents, .. } =
                store.execute(BoardCommand::Status).map_err(store_error)?
            else {
                return Err(ToolError::InvalidArguments);
            };
            serde_json::to_value(json!({"agents": agents})).map_err(ToolError::Encode)
        }
        ToolCall::Wait(request) => wait(store, &request),
    }
}

/// Open `db`, run one tool call, and return the JSON reply.
pub fn call(db: &Path, name: &str, args: &Value) -> Result<Value, ToolError> {
    let parsed = command(name, args)?;
    let store = BoardStore::open(db).map_err(store_error)?;
    execute(&store, parsed)
}

fn wait(store: &BoardStore, request: &WaitRequest) -> Result<Value, ToolError> {
    park(store, &request.agent, AgentState::Waiting, request.since)?;
    let started = Instant::now();
    let mut delay = POLL_FLOOR;
    let (outcome, reply) = loop {
        let reply = store
            .execute(BoardCommand::Read {
                agent: request.agent.clone(),
                ack_through: None,
                topic: None,
                since: request.since,
                seqs: Vec::new(),
                mentions_only: request.mentions_only,
                limit: 50,
                channel: None,
            })
            .map_err(store_error)?;
        let woke = matches!(&reply, BoardReply::Messages { messages, .. } if !messages.is_empty());
        if woke {
            break ("woke", reply);
        }
        let elapsed = started.elapsed();
        if elapsed >= request.timeout {
            break ("timed_out", reply);
        }
        thread::sleep(delay.min(request.timeout - elapsed));
        delay = (delay * 2).min(POLL_CEILING);
    };
    park(store, &request.agent, AgentState::Active, None)?;
    let wake_reason = match &reply {
        BoardReply::Messages { messages, .. } => store
            .wake_reason(&request.agent, messages)
            .map_err(store_error)?,
        _ => "timeout",
    };
    let mut value = serde_json::to_value(reply).map_err(ToolError::Encode)?;
    if let Some(object) = value.as_object_mut() {
        object.insert("outcome".into(), Value::from(outcome));
        object.insert("wake_reason".into(), Value::from(wake_reason));
    }
    Ok(value)
}

fn park(
    store: &BoardStore,
    agent: &AgentId,
    state: AgentState,
    parked_on: Option<Seq>,
) -> Result<(), ToolError> {
    store
        .execute(BoardCommand::SetState {
            agent: agent.clone(),
            state,
            parked_on,
        })
        .map_err(store_error)?;
    Ok(())
}

fn task(fields: &serde_json::Map<String, Value>) -> Result<BoardCommand, ToolError> {
    match required_str(fields, "op")? {
        "create" | "claim" => Ok(BoardCommand::UpsertTask {
            agent: required(fields, "agent", agent_id)?,
            id: required(fields, "id", task_id)?,
            title: required_text(fields, "title", 256)?,
            group: optional(fields, "group", group_id)?,
            owner: match required_str(fields, "op")? {
                "claim" => Some(required(fields, "owner", agent_id)?),
                _ => optional(fields, "owner", agent_id)?,
            },
            depends_on: ids(fields.get("depends_on"), task_id).unwrap_or_default(),
            status: TaskStatus::Pending,
            priority: fields
                .get("priority")
                .map(number)
                .transpose()?
                .map(|value| {
                    i32_in(value, "priority", 0, 100)
                        .and_then(|priority| TaskPriority::new(priority).map_err(ToolError::from))
                })
                .transpose()?
                .unwrap_or_else(|| TaskPriority::new(0).expect("zero is a valid priority")),
            claimed_resources: fields
                .get("resources")
                .map(|value| keys(Some(value)))
                .transpose()?
                .unwrap_or_default(),
        }),
        "update" => Ok(BoardCommand::SetTaskStatus {
            agent: required(fields, "agent", agent_id)?,
            id: required(fields, "id", task_id)?,
            status: TaskStatus::parse(required_str(fields, "status")?).map_err(ToolError::from)?,
        }),
        "list" => Ok(BoardCommand::Tasks),
        "dag" => Ok(BoardCommand::Graph),
        _ => Err(ToolError::InvalidArguments),
    }
}

fn overview(fields: &serde_json::Map<String, Value>) -> Result<BoardCommand, ToolError> {
    match required_str(fields, "op")? {
        "set_goal" => Ok(BoardCommand::SetGoal {
            agent: required(fields, "agent", agent_id)?,
            goal: optional_text(fields, "goal", 1024)?,
        }),
        "set_plan" => Ok(BoardCommand::SetPlan {
            agent: required(fields, "agent", agent_id)?,
            plan: match fields.get("plan") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    serde_json::from_value::<CoordinatorPlan>(value.clone())
                        .map_err(ToolError::InvalidPlan)?,
                ),
            },
        }),
        "upsert_group" => Ok(BoardCommand::UpsertGroup {
            agent: required(fields, "agent", agent_id)?,
            id: required(fields, "id", group_id)?,
            title: required_text(fields, "title", 256)?,
            position: fields
                .get("position")
                .map(number)
                .transpose()?
                .map(|value| i32_in(value, "position", 0, 10_000))
                .transpose()?
                .unwrap_or(0),
            status: fields
                .get("status")
                .map(|value| {
                    GroupStatus::parse(text_value(value, "status", 32)?).map_err(ToolError::from)
                })
                .transpose()?
                .unwrap_or_default(),
            owner: optional(fields, "owner", agent_id)?,
            summary: text(fields, "summary", 1024)?.unwrap_or_default(),
        }),
        "add_artifact" => Ok(BoardCommand::AddArtifact {
            agent: required(fields, "agent", agent_id)?,
            id: required_text(fields, "id", 64)?,
            kind: ArtifactKind::parse(required_str(fields, "kind")?).map_err(ToolError::from)?,
            title: required_text(fields, "title", 256)?,
            target: required_text(fields, "target", 1024)?,
            task: optional(fields, "task", task_id)?,
            group: optional(fields, "group", group_id)?,
        }),
        "show" => Ok(BoardCommand::Overview),
        _ => Err(ToolError::InvalidArguments),
    }
}

fn reply(value: BoardReply) -> Result<Value, ToolError> {
    serde_json::to_value(value).map_err(ToolError::Encode)
}

fn store_error(error: StoreError) -> ToolError {
    match error {
        StoreError::Board(reason) => ToolError::Board(reason),
        schema @ StoreError::SchemaNewerThanBinary { .. } => {
            ToolError::SchemaNewerThanBinary(schema.to_string())
        }
        other => ToolError::Store(other),
    }
}

fn read_tool(agent: Value, topic: Value, seq: Value) -> BoardTool {
    let mut spec = tool(
        "board_read",
        "Read messages visible to an agent. Acknowledge through a sequence only on unfiltered reads.",
        &["agent"],
        json!({
            "agent": agent,
            "ack_through": {"anyOf": [seq, {"type": "null"}]},
            "topic": {"anyOf": [topic, {"type": "null"}]},
            "since": {"anyOf": [seq, {"type": "null"}]},
            "seqs": {"type": "array", "maxItems": 200, "items": seq},
            "mentions_only": {"type": "boolean", "default": false},
            "limit": {"type": "integer", "minimum": 1, "maximum": 200, "default": 50},
            "channel": {"anyOf": [
                {"type": "string", "minLength": 1, "maxLength": 24},
                {"type": "null"}
            ]}
        }),
    );
    spec.input_schema["not"] = json!({
        "required": ["ack_through", "topic"],
        "properties": {"ack_through": seq, "topic": topic}
    });
    spec
}

fn tool(
    name: &'static str,
    description: &'static str,
    required: &[&str],
    properties: Value,
) -> BoardTool {
    BoardTool {
        name,
        description,
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": required,
            "properties": properties
        }),
    }
}

fn object(args: &Value) -> Result<&serde_json::Map<String, Value>, ToolError> {
    args.as_object().ok_or(ToolError::InvalidArguments)
}

fn agent_id(raw: &str) -> Result<AgentId, BoardError> {
    AgentId::parse(raw)
}

fn topic_id(raw: &str) -> Result<Topic, BoardError> {
    Topic::parse(raw)
}

fn task_id(raw: &str) -> Result<TaskId, BoardError> {
    TaskId::parse(raw)
}

fn group_id(raw: &str) -> Result<GroupId, BoardError> {
    GroupId::parse(raw)
}

fn resource_key(raw: &str) -> Result<ResourceKey, BoardError> {
    ResourceKey::parse(raw)
}

fn required<T>(
    fields: &serde_json::Map<String, Value>,
    key: &'static str,
    parse: fn(&str) -> Result<T, BoardError>,
) -> Result<T, ToolError> {
    parse(required_str(fields, key)?).map_err(ToolError::from)
}

fn optional<T>(
    fields: &serde_json::Map<String, Value>,
    key: &'static str,
    parse: fn(&str) -> Result<T, BoardError>,
) -> Result<Option<T>, ToolError> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => parse(text_value(value, key, 512)?)
            .map(Some)
            .map_err(ToolError::from),
    }
}

fn required_str<'a>(
    fields: &'a serde_json::Map<String, Value>,
    key: &'static str,
) -> Result<&'a str, ToolError> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(ToolError::InvalidArguments)
}

fn required_text(
    fields: &serde_json::Map<String, Value>,
    key: &'static str,
    max: usize,
) -> Result<String, ToolError> {
    text(fields, key, max)?.ok_or(ToolError::InvalidArguments)
}

fn optional_text(
    fields: &serde_json::Map<String, Value>,
    key: &'static str,
    max: usize,
) -> Result<Option<String>, ToolError> {
    text(fields, key, max)
}

fn text(
    fields: &serde_json::Map<String, Value>,
    key: &'static str,
    max: usize,
) -> Result<Option<String>, ToolError> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => Ok(Some(text_value(value, key, max)?.to_owned())),
    }
}

fn text_value<'a>(value: &'a Value, key: &'static str, max: usize) -> Result<&'a str, ToolError> {
    let text = value.as_str().ok_or(ToolError::InvalidArguments)?;
    if text.is_empty() || text.len() > max {
        return Err(ToolError::Board(BoardError::Invalid(key)));
    }
    Ok(text)
}

fn kind(value: Option<&Value>) -> Result<MessageKind, ToolError> {
    match value {
        None => Ok(MessageKind::Note),
        Some(Value::String(raw)) if raw == "note" => Ok(MessageKind::Note),
        Some(Value::String(raw)) if raw == "request" => Ok(MessageKind::Request),
        Some(value) => {
            let seq = value
                .get("reply")
                .and_then(|reply| reply.get("to"))
                .ok_or(ToolError::InvalidArguments)?;
            Ok(MessageKind::Reply { to: sequence(seq)? })
        }
    }
}

fn sequence(value: &Value) -> Result<Seq, ToolError> {
    let number = value.as_i64().ok_or(ToolError::InvalidArguments)?;
    Seq::try_from(number).map_err(ToolError::from)
}

fn optional_seq(
    fields: &serde_json::Map<String, Value>,
    key: &'static str,
) -> Result<Option<Seq>, ToolError> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => sequence(value).map(Some),
    }
}

fn seqs(value: Option<&Value>) -> Result<Vec<Seq>, ToolError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    value
        .as_array()
        .ok_or(ToolError::InvalidArguments)?
        .iter()
        .map(sequence)
        .collect()
}

fn keys(value: Option<&Value>) -> Result<Vec<ResourceKey>, ToolError> {
    ids(value, resource_key)
}

fn ids<T>(
    value: Option<&Value>,
    parse: fn(&str) -> Result<T, BoardError>,
) -> Result<Vec<T>, ToolError> {
    let Some(value) = value else {
        return Err(ToolError::InvalidArguments);
    };
    value
        .as_array()
        .ok_or(ToolError::InvalidArguments)?
        .iter()
        .map(|item| {
            let text = text_value(item, "id", 512)?;
            parse(text).map_err(ToolError::from)
        })
        .collect()
}

fn flag(fields: &serde_json::Map<String, Value>, key: &str) -> Result<bool, ToolError> {
    match fields.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(ToolError::InvalidArguments),
    }
}

fn member_authority(fields: &serde_json::Map<String, Value>) -> Result<MemberAuthority, ToolError> {
    let raw = required_str(fields, "authority")?;
    if raw.len() > 64 {
        return Err(ToolError::Board(BoardError::Invalid("authority")));
    }
    if raw == "coordinator" {
        return Ok(MemberAuthority::parse(None));
    }
    Ok(MemberAuthority::parse(Some(
        AgentId::parse(raw).map_err(ToolError::from)?,
    )))
}

fn optional_state(
    fields: &serde_json::Map<String, Value>,
) -> Result<Option<AgentState>, ToolError> {
    match fields.get("state") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let raw = value.as_str().ok_or(ToolError::InvalidArguments)?;
            let state = AgentState::parse(raw).map_err(ToolError::from)?;
            if !matches!(
                state,
                AgentState::Active | AgentState::Waiting | AgentState::Stopped
            ) {
                return Err(ToolError::Board(BoardError::Invalid("state")));
            }
            Ok(Some(state))
        }
    }
}

fn optional_workspace_mode(
    fields: &serde_json::Map<String, Value>,
) -> Result<Option<WorkspaceMode>, ToolError> {
    match fields.get("workspace_mode") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let raw = value.as_str().ok_or(ToolError::InvalidArguments)?;
            WorkspaceMode::parse(raw).map(Some).map_err(ToolError::from)
        }
    }
}

fn mentions_only(fields: &serde_json::Map<String, Value>) -> Result<bool, ToolError> {
    let mentions = match fields.get("mentions_only") {
        None => true,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(ToolError::InvalidArguments),
    };
    let all = flag(fields, "all")?;
    if mentions && all {
        return Err(ToolError::InvalidArguments);
    }
    Ok(mentions && !all)
}

fn limit(fields: &serde_json::Map<String, Value>) -> Result<u16, ToolError> {
    match fields.get("limit") {
        None => Ok(50),
        Some(value) => {
            let number = value.as_u64().ok_or(ToolError::InvalidArguments)?;
            u16::try_from(number)
                .ok()
                .filter(|limit| (1..=200).contains(limit))
                .ok_or(ToolError::InvalidArguments)
        }
    }
}

fn number(value: &Value) -> Result<i64, ToolError> {
    value.as_i64().ok_or(ToolError::InvalidArguments)
}

fn i32_in(value: i64, field: &'static str, min: i32, max: i32) -> Result<i32, ToolError> {
    i32::try_from(value)
        .ok()
        .filter(|value| (min..=max).contains(value))
        .ok_or(ToolError::Board(BoardError::Invalid(field)))
}

fn u32_field(
    fields: &serde_json::Map<String, Value>,
    key: &'static str,
    default: u32,
    min: u32,
    max: u32,
) -> Result<u32, ToolError> {
    let Some(value) = fields.get(key) else {
        return Ok(default);
    };
    let number = value.as_u64().ok_or(ToolError::InvalidArguments)?;
    u32::try_from(number)
        .ok()
        .filter(|value| (min..=max).contains(value))
        .ok_or(ToolError::Board(BoardError::Invalid(key)))
}

fn u64_field(
    fields: &serde_json::Map<String, Value>,
    key: &'static str,
    default: u64,
    max: u64,
) -> Result<u64, ToolError> {
    let Some(value) = fields.get(key) else {
        return Ok(default);
    };
    value
        .as_u64()
        .filter(|value| *value <= max)
        .ok_or(ToolError::InvalidArguments)
}

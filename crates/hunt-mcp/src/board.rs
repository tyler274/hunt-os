//! Agent-board tools exposed by `hunt-mcp`.
//!
//! The twelve coordination tools parse and execute through `agent_board::mcp`.
//! `board_join`, `board_graph`, and `board_export` keep their existing schemas
//! and still become a `BoardCommand` before that same executor runs them.

use agent_board::mcp::{self, ToolCall, ToolError};
use agent_board::{BoardCommand, BoardStore};
use serde_json::{json, Value};

use crate::{McpToolSpec, ToolCapability};

fn spec(
    name: &'static str,
    description: &'static str,
    required: &[&str],
    properties: Value,
) -> McpToolSpec {
    McpToolSpec {
        name,
        description,
        capability: ToolCapability::AgentCoordination,
        requires_human_approval: false,
        input_schema: json!({
            "type": "object", "additionalProperties": false,
            "required": required, "properties": properties
        }),
    }
}

fn shared(tool: mcp::BoardTool) -> McpToolSpec {
    McpToolSpec {
        name: tool.name,
        description: tool.description,
        capability: ToolCapability::AgentCoordination,
        requires_human_approval: false,
        input_schema: tool.input_schema,
    }
}

pub(super) fn specs() -> Vec<McpToolSpec> {
    let agent =
        json!({"type":"string", "pattern":"^[A-Za-z0-9._-]+$", "minLength":1, "maxLength":64});
    let label =
        json!({"type":"string", "minLength":1, "maxLength":128, "description":"1–128 UTF-8 bytes"});
    let mut specs: Vec<McpToolSpec> = mcp::tools().into_iter().map(shared).collect();
    specs.extend([
        spec(
            "board_join",
            "Register or refresh an agent on the local board, as active (default) or waiting.",
            &["agent", "harness", "role"],
            json!({
                "agent":agent, "harness":label, "role":label,
                "state":{"type":"string", "enum":["active","waiting"], "default":"active"}
            }),
        ),
        spec(
            "board_graph",
            "Return who mentioned whom, weighted by post count.",
            &[],
            json!({}),
        ),
        spec(
            "board_export",
            "Return agents, live claims, stale claims, every message and mention edges as one document. It contains no database path.",
            &[],
            json!({}),
        ),
    ]);
    specs
}

pub(super) fn command(spec: &McpToolSpec, args: Value) -> Result<ToolCall, String> {
    if mcp::find(spec.name).is_some() {
        return mcp::command(spec.name, &args).map_err(public_error);
    }
    legacy(spec, args.clone()).map(ToolCall::Command)
}

/// Run a parsed board call on the store `hunt-mcp` already opened.
pub(super) fn execute(store: &BoardStore, call: ToolCall) -> Result<Value, String> {
    mcp::execute(store, call).map_err(public_error)
}

fn legacy(spec: &McpToolSpec, mut args: Value) -> Result<BoardCommand, String> {
    let invalid = "invalid board arguments; check the tool input schema";
    let fields = args.as_object_mut().ok_or(invalid)?;
    if fields
        .keys()
        .any(|key| spec.input_schema["properties"].get(key).is_none())
    {
        return Err(invalid.into());
    }
    let action = spec.name.strip_prefix("board_").ok_or(invalid)?;
    fields.insert("action".into(), Value::from(action));
    let command: BoardCommand = serde_json::from_value(args).map_err(|_private_input| invalid)?;
    command.validate().map_err(|error| error.to_string())?;
    Ok(command)
}

fn public_error(error: ToolError) -> String {
    match error {
        ToolError::Store(_) => "board database operation failed".into(),
        other => other.to_string(),
    }
}

//! Agent-board tools exposed by `hunt-mcp`.
//!
//! Every board tool parses and executes through `agent_board::mcp`.

use agent_board::mcp::{self, ToolCall, ToolError};
use agent_board::BoardStore;
use serde_json::Value;

use crate::{McpToolSpec, ToolCapability};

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
    mcp::tools().into_iter().map(shared).collect()
}

pub(super) fn command(spec: &McpToolSpec, args: Value) -> Result<ToolCall, String> {
    mcp::command(spec.name, &args).map_err(public_error)
}

/// Run a parsed board call on the store `hunt-mcp` already opened.
pub(super) fn execute(store: &BoardStore, call: ToolCall) -> Result<Value, String> {
    mcp::execute(store, call).map_err(public_error)
}

fn public_error(error: ToolError) -> String {
    match error {
        ToolError::SchemaNewerThanBinary(message) => message,
        ToolError::Store(_) => "board database operation failed".into(),
        other => other.to_string(),
    }
}

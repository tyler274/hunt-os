//! Stdio MCP server for one local board. Tool names, schemas, and execution
//! live in `agent_board::mcp` so `hunt-mcp` calls the same handler.

use std::io::{BufRead, Write};
use std::path::Path;

use agent_board::mcp::{self, ToolError};
use serde_json::{json, Value};

use crate::CliError;

const PROTOCOL_VERSION: &str = "2025-03-26";
const PROTOCOL_VERSION_COMPAT: &str = "2024-11-05";

/// Serve newline-delimited JSON-RPC 2.0 on `reader` and `writer` for `db`.
/// The database is opened on the first tool call, not at startup.
pub fn serve<R: BufRead, W: Write>(db: &Path, reader: R, mut writer: W) -> Result<(), CliError> {
    for line in reader.lines() {
        let line = line.map_err(|error| CliError::InvalidArgs(error.to_string()))?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(db, &line) {
            writeln!(writer, "{response}")
                .map_err(|error| CliError::InvalidArgs(error.to_string()))?;
            writer
                .flush()
                .map_err(|error| CliError::InvalidArgs(error.to_string()))?;
        }
    }
    Ok(())
}

fn handle_line(db: &Path, line: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(error) => {
            return Some(error_response(
                Value::Null,
                -32700,
                format!("Parse error: {error}"),
            ))
        }
    };
    let id = request.get("id").cloned();
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return Some(error_response(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: missing string 'method'".into(),
        ));
    };
    if method == "notifications/initialized"
        || (id.is_none() && method.starts_with("notifications/"))
    {
        return None;
    }
    let id = id.unwrap_or(Value::Null);
    let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
    Some(match method {
        "initialize" => initialize(id, &params),
        "ping" => ok(id, json!({})),
        "tools/list" => list_tools(id),
        "tools/call" => call_tool(db, id, &params),
        other => error_response(id, -32601, format!("Method not found: {other}")),
    })
}

fn initialize(id: Value, params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(PROTOCOL_VERSION);
    let version = if requested == PROTOCOL_VERSION_COMPAT {
        PROTOCOL_VERSION_COMPAT
    } else {
        PROTOCOL_VERSION
    };
    ok(
        id,
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "agent-board", "version": env!("CARGO_PKG_VERSION")}
        }),
    )
}

fn list_tools(id: Value) -> Value {
    let tools: Vec<Value> = mcp::tools()
        .into_iter()
        .map(|spec| {
            json!({
                "name": spec.name,
                "description": spec.description,
                "inputSchema": spec.input_schema
            })
        })
        .collect();
    ok(id, json!({"tools": tools}))
}

fn call_tool(db: &Path, id: Value, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error_response(id, -32602, "Invalid params: missing string 'name'".into());
    };
    if mcp::find(name).is_none() {
        return error_response(id, -32602, format!("unknown tool: {name}"));
    }
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    match mcp::call(db, name, &arguments) {
        Ok(payload) => ok(id, content(&payload, false)),
        Err(error) => ok(id, content(&error_payload(name, &error), true)),
    }
}

fn error_payload(name: &str, error: &ToolError) -> Value {
    json!({
        "status": "error",
        "tool": name,
        "error": error.to_string()
    })
}

fn content(payload: &Value, is_error: bool) -> Value {
    json!({
        "content": [{"type": "text", "text": payload.to_string()}],
        "isError": is_error
    })
}

fn ok(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error_response(id: Value, code: i64, message: String) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

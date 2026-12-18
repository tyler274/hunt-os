use agent_board::BoardCommand;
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

pub(super) fn specs() -> [McpToolSpec; 10] {
    let agent =
        json!({"type":"string", "pattern":"^[A-Za-z0-9._-]+$", "minLength":1, "maxLength":64});
    let topic =
        json!({"type":"string", "pattern":"^[A-Za-z0-9._:/-]+$", "minLength":1, "maxLength":128});
    let seq = json!({"type":"integer", "minimum":1, "maximum":i64::MAX});
    let label =
        json!({"type":"string", "minLength":1, "maxLength":128, "description":"1–128 UTF-8 bytes"});
    let resources = json!({
        "type":"array", "uniqueItems":true, "minItems":1, "maxItems":64,
        "items":{"type":"string", "pattern":"^[A-Za-z0-9._:/-]+$", "minLength":1, "maxLength":512}
    });
    let mut read = spec(
        "board_read",
        "Read pending messages and whether any unacknowledged one mentions the reader. Acknowledge through a sequence only on unfiltered reads.",
        &["agent"],
        json!({
            "agent":agent, "topic":{"anyOf":[topic, {"type":"null"}]},
            "ack_through":{"anyOf":[seq, {"type":"null"}]},
            "limit":{"type":"integer", "minimum":1, "maximum":200, "default":50}
        }),
    );
    read.input_schema["not"] = json!({
        "required":["ack_through","topic"],
        "properties":{"ack_through":seq, "topic":topic}
    });
    [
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
            "board_brief",
            "Post a public brief on topic `brief` naming a registered worker. Does not launch it.",
            &["agent", "worker", "role", "body"],
            json!({
                "agent":agent, "worker":agent, "role":label,
                "body":{"type":"string", "minLength":1, "maxLength":8192, "description":"1–8192 UTF-8 bytes including the `@worker (role): ` prefix"}
            }),
        ),
        spec(
            "board_post",
            "Post a broadcast or direct message. Use a dedupe key for retries.",
            &["from", "topic", "body"],
            json!({
                "from":agent, "topic":topic, "to":{"anyOf":[agent, {"type":"null"}]},
                "kind":{"default":"note", "oneOf":[
                    {"type":"string", "enum":["note","request"]},
                    {"type":"object", "required":["reply"], "additionalProperties":false, "properties":{
                        "reply":{"type":"object", "required":["to"], "additionalProperties":false, "properties":{"to":seq}}
                    }}
                ]},
                "body":{"type":"string", "minLength":1, "maxLength":8192, "description":"1–8192 UTF-8 bytes"},
                "dedupe_key":{"anyOf":[label, {"type":"null"}]}
            }),
        ),
        read,
        spec(
            "board_claim",
            "Claim or renew all resource keys together, or return claim_denied.",
            &["agent", "resources"],
            json!({
                "agent":agent, "resources":resources,
                "ttl_secs":{"type":"integer", "minimum":1, "maximum":14400, "default":900},
                "note":{"type":"string", "maxLength":512, "default":"", "description":"At most 512 UTF-8 bytes"}
            }),
        ),
        spec(
            "board_release",
            "Release the agent's listed resource claims.",
            &["agent", "resources"],
            json!({
                "agent":agent, "resources":resources
            }),
        ),
        spec(
            "board_reap",
            "Delete the listed claims whose lease has expired. Live claims are never deleted.",
            &["agent", "resources"],
            json!({
                "agent":agent, "resources":resources
            }),
        ),
        spec(
            "board_status",
            "List registered agents, active claims, and expired stale_claims.",
            &[],
            json!({}),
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
    ]
}

pub(super) fn command(spec: &McpToolSpec, mut args: Value) -> Result<BoardCommand, String> {
    let invalid = "invalid board arguments; check the tool input schema";
    let fields = args.as_object_mut().ok_or(invalid)?;
    // Serde ignores extra fields on unit variants and accepts tuple forms for structs.
    if fields
        .keys()
        .any(|key| spec.input_schema["properties"].get(key).is_none())
        || fields
            .get("kind")
            .is_some_and(|kind| !kind.is_string() && !kind["reply"].is_object())
    {
        return Err(invalid.into());
    }
    let action = spec.name.strip_prefix("board_").ok_or(invalid)?;
    fields.insert("action".into(), Value::from(action));
    // Serde errors can quote private input, including malformed message bodies.
    let command: BoardCommand = serde_json::from_value(args).map_err(|_private_input| invalid)?;
    command.validate().map_err(|e| e.to_string())?;
    Ok(command)
}

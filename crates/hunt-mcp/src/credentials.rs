#![forbid(unsafe_code)]

//! Career-site credential tools over the operator-unlocked Bitwarden vault. Lookups, reveals and
//! creates go through `hunt_credentials::AuditedCredentials`, so every use writes a secret-free
//! audit row. The vault is never unlocked here: a locked vault returns the operator unlock hint.

use hunt_credentials::{AuditedCredentials, CredentialProvider, OperatorApproval};
use hunt_domain::{AgentId, SiteDomain};
use hunt_store::SqliteStore;
use serde_json::{json, Value};

use crate::{McpToolSpec, ToolCapability};

pub(crate) const STATUS: &str = "credential_status";
pub(crate) const GET: &str = "credential_get";
pub(crate) const CREATE: &str = "credential_create";

/// Agent id recorded when the caller omits `agent`.
const DEFAULT_MCP_AGENT: &str = "hunt-mcp";

fn agent_schema() -> Value {
    json!({
        "type": "string", "pattern": "^[A-Za-z0-9._:-]+$", "minLength": 1, "maxLength": 64,
        "description": "Calling agent id, recorded in the credential audit log."
    })
}

fn site_schema() -> Value {
    json!({
        "type": "string", "minLength": 3, "maxLength": 253,
        "description": "Career-site host or URL, e.g. nvidia.wd5.myworkdayjobs.com."
    })
}

pub(crate) fn specs() -> [McpToolSpec; 3] {
    [
        McpToolSpec {
            name: STATUS,
            description: "Report whether the operator has unlocked the Bitwarden vault for HuntOS (locked, unlocked or unauthenticated) and where the session came from. Never returns secrets; never unlocks.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object", "additionalProperties": false, "properties": {}
            }),
        },
        McpToolSpec {
            name: GET,
            description: "SENSITIVE. Find the single Bitwarden login whose URI host matches a career site. Returns the username and whether a password exists; returns the password only when reveal=true. Every call is written to the credential audit log.",
            capability: ToolCapability::SensitiveCredentialRead,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object", "additionalProperties": false,
                "required": ["site"],
                "properties": {
                    "site": site_schema(),
                    "reveal": { "type": "boolean", "default": false },
                    "agent": agent_schema()
                }
            }),
        },
        McpToolSpec {
            name: CREATE,
            description: "Create a career-site login in Bitwarden with a bw-generated password (>= 24 chars, all classes), saved and verified in the vault before success is reported. Requires explicit operator approval (human_approved=true). Never returns the password; use credential_get with reveal=true.",
            capability: ToolCapability::CredentialCreation,
            requires_human_approval: true,
            input_schema: json!({
                "type": "object", "additionalProperties": false,
                "required": ["site", "username", "human_approved"],
                "properties": {
                    "human_approved": { "type": "boolean" },
                    "site": site_schema(),
                    "username": { "type": "string", "minLength": 1, "maxLength": 320 },
                    "agent": agent_schema()
                }
            }),
        },
    ]
}

fn reject_unknown_fields(spec: &McpToolSpec, args: &Value) -> Result<(), String> {
    let fields = args
        .as_object()
        .ok_or_else(|| "arguments must be an object".to_owned())?;
    match fields
        .keys()
        .find(|key| spec.input_schema["properties"].get(key.as_str()).is_none())
    {
        Some(key) => Err(format!("unknown argument {key:?} for {}", spec.name)),
        None => Ok(()),
    }
}

fn site(args: &Value) -> Result<SiteDomain, String> {
    let raw = args
        .get("site")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing string 'site'".to_owned())?;
    SiteDomain::parse(raw).map_err(|e| e.to_string())
}

fn agent(args: &Value) -> Result<AgentId, String> {
    match args.get("agent") {
        None | Some(Value::Null) => AgentId::parse(DEFAULT_MCP_AGENT),
        Some(Value::String(raw)) => AgentId::parse(raw),
        Some(_) => return Err("'agent' must be a string".to_owned()),
    }
    .map_err(|e| e.to_string())
}

fn bool_arg(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("'{key}' must be a boolean")),
    }
}

/// Dispatches one credential tool. Error strings come from typed errors that never carry secrets.
pub(crate) fn call(
    spec: &McpToolSpec,
    provider: &dyn CredentialProvider,
    store: &SqliteStore,
    args: &Value,
) -> Result<Value, String> {
    reject_unknown_fields(spec, args)?;
    match spec.name {
        STATUS => {
            let report = provider.status().map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        GET => {
            let site = site(args)?;
            let creds = AuditedCredentials::new(provider, store, agent(args)?);
            if bool_arg(args, "reveal")? {
                let (summary, secret) = creds.reveal(&site).map_err(|e| e.to_string())?;
                Ok(json!({
                    "status": "ok",
                    "site": summary.site,
                    "item_ref": summary.item_ref,
                    "username": summary.username,
                    "has_password": summary.has_password,
                    "password": secret.as_ref().map(|s| s.expose()),
                }))
            } else {
                let summary = creds.lookup(&site).map_err(|e| e.to_string())?;
                Ok(json!({
                    "status": "ok",
                    "site": summary.site,
                    "item_ref": summary.item_ref,
                    "username": summary.username,
                    "has_password": summary.has_password,
                }))
            }
        }
        CREATE => {
            // The server already paused the call unless human_approved=true; check again here so
            // this function can never create a login without an explicit approval.
            if !bool_arg(args, "human_approved")? {
                return Err("credential_create requires human_approved=true".to_owned());
            }
            let site = site(args)?;
            let username = args
                .get("username")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing string 'username'".to_owned())?;
            let creds = AuditedCredentials::new(provider, store, agent(args)?);
            let summary = creds
                .create(&site, username, OperatorApproval::granted_by_operator())
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "status": "created",
                "site": summary.site,
                "item_ref": summary.item_ref,
                "username": summary.username,
                "has_password": summary.has_password,
                "message": "Login saved to Bitwarden. Read the password with credential_get reveal=true at the point of use."
            }))
        }
        other => Err(format!("unhandled credential tool: {other}")),
    }
}

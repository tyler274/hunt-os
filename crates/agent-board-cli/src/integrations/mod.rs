#![forbid(unsafe_code)]
//! First-class IDE and harness registrations for `agent-board`.
//!
//! Every snippet this module writes is a local command registration. None of
//! them embed a credential, a token, or a personal contact detail.

use std::fmt;
use std::path::{Path, PathBuf};

pub mod patch;

/// One installable registration. Order is the stable `--all` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Antigravity,
    Claude,
    Cursor,
    Vscode,
    Codex,
    Opencode,
    Windsurf,
    Zed,
    Gemini,
    Hermes,
    Orca,
}

impl Target {
    pub const ALL: [Target; 11] = [
        Target::Antigravity,
        Target::Claude,
        Target::Cursor,
        Target::Vscode,
        Target::Codex,
        Target::Opencode,
        Target::Windsurf,
        Target::Zed,
        Target::Gemini,
        Target::Hermes,
        Target::Orca,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "antigravity" => Target::Antigravity,
            "claude" | "claude-code" => Target::Claude,
            "cursor" => Target::Cursor,
            "vscode" | "copilot" => Target::Vscode,
            "codex" => Target::Codex,
            "opencode" => Target::Opencode,
            "windsurf" => Target::Windsurf,
            "zed" => Target::Zed,
            "gemini" => Target::Gemini,
            "hermes" => Target::Hermes,
            "orca" => Target::Orca,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Target::Antigravity => "antigravity",
            Target::Claude => "claude",
            Target::Cursor => "cursor",
            Target::Vscode => "vscode",
            Target::Codex => "codex",
            Target::Opencode => "opencode",
            Target::Windsurf => "windsurf",
            Target::Zed => "zed",
            Target::Gemini => "gemini",
            Target::Hermes => "hermes",
            Target::Orca => "orca",
        }
    }

    /// Files whose presence means the harness is installed for this scope.
    fn markers(self, scope: Scope, root: &Path, home: &Path) -> Vec<PathBuf> {
        match (self, scope) {
            (Target::Antigravity, Scope::Project) => vec![root.join(".antigravity")],
            (Target::Antigravity, Scope::User) => vec![home.join(".gemini/antigravity")],
            (Target::Claude, Scope::Project) => vec![root.join(".claude"), root.join(".mcp.json")],
            (Target::Claude, Scope::User) => vec![home.join(".claude"), home.join(".claude.json")],
            (Target::Cursor, Scope::Project) => vec![root.join(".cursor")],
            (Target::Cursor, Scope::User) => vec![home.join(".cursor")],
            (Target::Vscode, Scope::Project) => vec![root.join(".vscode")],
            (Target::Vscode, Scope::User) => vec![
                home.join(".vscode"),
                home.join(".config/Code"),
                home.join("Library/Application Support/Code"),
            ],
            (Target::Codex, Scope::Project) => vec![root.join(".codex")],
            (Target::Codex, Scope::User) => vec![home.join(".codex")],
            (Target::Opencode, Scope::Project) => vec![root.join("opencode.json")],
            (Target::Opencode, Scope::User) => vec![home.join(".config/opencode")],
            (Target::Windsurf, Scope::Project) => vec![root.join(".windsurf")],
            (Target::Windsurf, Scope::User) => vec![home.join(".codeium/windsurf")],
            (Target::Zed, Scope::Project) => vec![root.join(".zed")],
            (Target::Zed, Scope::User) => vec![home.join(".config/zed")],
            (Target::Gemini, Scope::Project) => vec![root.join(".gemini")],
            (Target::Gemini, Scope::User) => vec![home.join(".gemini")],
            (Target::Hermes, Scope::Project) => vec![root.join(".hermes")],
            (Target::Hermes, Scope::User) => vec![home.join(".hermes")],
            (Target::Orca, Scope::Project) => vec![root.join(".orca")],
            (Target::Orca, Scope::User) => vec![home.join(".orca")],
        }
    }

    pub fn installed(self, scope: Scope, root: &Path, home: &Path) -> bool {
        self.markers(scope, root, home)
            .iter()
            .any(|path| path.exists())
    }

    /// Files this target owns, in write order.
    pub fn files(self, scope: Scope, root: &Path, home: &Path) -> Vec<Registration> {
        let base = match scope {
            Scope::Project => root.to_path_buf(),
            Scope::User => home.to_path_buf(),
        };
        match (self, scope) {
            (Target::Antigravity, Scope::Project) => vec![Registration::json(
                base.join(".antigravity/mcp.json"),
                "mcpServers",
            )],
            (Target::Antigravity, Scope::User) => vec![Registration::json(
                base.join(".gemini/antigravity/mcp.json"),
                "mcpServers",
            )],
            (Target::Claude, Scope::Project) => vec![
                Registration::json(base.join(".mcp.json"), "mcpServers"),
                Registration::markdown(
                    base.join(".claude/skills/agent-board/SKILL.md"),
                    CLAUDE_SKILL,
                ),
                Registration::markdown(base.join(".claude/commands/board.md"), CLAUDE_COMMAND),
            ],
            (Target::Claude, Scope::User) => vec![
                Registration::json(base.join(".claude.json"), "mcpServers"),
                Registration::markdown(
                    base.join(".claude/skills/agent-board/SKILL.md"),
                    CLAUDE_SKILL,
                ),
                Registration::markdown(base.join(".claude/commands/board.md"), CLAUDE_COMMAND),
            ],
            (Target::Cursor, _) => vec![
                Registration::json(base.join(".cursor/mcp.json"), "mcpServers"),
                Registration::markdown(base.join(".cursor/rules/agent-board.mdc"), CURSOR_RULE),
            ],
            (Target::Vscode, Scope::Project) => {
                vec![Registration::json(base.join(".vscode/mcp.json"), "servers")]
            }
            (Target::Vscode, Scope::User) => Vec::new(),
            (Target::Codex, Scope::Project) => vec![
                Registration::toml(base.join(".codex/config.toml")),
                Registration::markdown(base.join("AGENTS.md"), AGENTS_SNIPPET),
            ],
            (Target::Codex, Scope::User) => vec![
                Registration::toml(base.join(".codex/config.toml")),
                Registration::markdown(base.join(".codex/AGENTS.md"), AGENTS_SNIPPET),
            ],
            (Target::Opencode, Scope::Project) => {
                vec![Registration::json(base.join("opencode.json"), "mcp")]
            }
            (Target::Opencode, Scope::User) => vec![Registration::json(
                base.join(".config/opencode/opencode.json"),
                "mcp",
            )],
            (Target::Windsurf, Scope::Project) => vec![Registration::json(
                base.join(".windsurf/mcp_config.json"),
                "mcpServers",
            )],
            (Target::Windsurf, Scope::User) => vec![Registration::json(
                base.join(".codeium/windsurf/mcp_config.json"),
                "mcpServers",
            )],
            (Target::Zed, Scope::Project) => {
                vec![Registration::json(
                    base.join(".zed/settings.json"),
                    "context_servers",
                )]
            }
            (Target::Zed, Scope::User) => vec![Registration::json(
                base.join(".config/zed/settings.json"),
                "context_servers",
            )],
            (Target::Gemini, Scope::Project) => vec![
                Registration::json(base.join(".gemini/settings.json"), "mcpServers"),
                Registration::markdown(base.join("GEMINI.md"), GEMINI_SNIPPET),
            ],
            (Target::Gemini, Scope::User) => vec![
                Registration::json(base.join(".gemini/settings.json"), "mcpServers"),
                Registration::markdown(base.join(".gemini/GEMINI.md"), GEMINI_SNIPPET),
            ],
            (Target::Hermes, Scope::Project) => vec![
                Registration::yaml(base.join(".hermes/mcp.yaml")),
                Registration::markdown(
                    base.join(".hermes/skills/agent-board/SKILL.md"),
                    HERMES_SKILL,
                ),
            ],
            (Target::Hermes, Scope::User) => vec![
                Registration::yaml(base.join(".hermes/mcp.yaml")),
                Registration::markdown(
                    base.join(".hermes/skills/agent-board/SKILL.md"),
                    HERMES_SKILL,
                ),
            ],
            (Target::Orca, Scope::Project) => {
                vec![Registration::json(base.join(".orca/mcp.json"), "servers")]
            }
            (Target::Orca, Scope::User) => {
                vec![Registration::json(base.join(".orca/mcp.json"), "servers")]
            }
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Project,
    User,
}

impl Scope {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "project" => Some(Scope::Project),
            "user" => Some(Scope::User),
            _ => None,
        }
    }
}

/// Where one registration lives and how its body is merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub path: PathBuf,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Merge `server_entry(key)` under `table` inside a JSON object.
    Json { table: &'static str },
    /// Merge the `[mcp_servers.agent_board]` table into a TOML document.
    Toml,
    /// Merge the `mcp_servers` list into a YAML document.
    Yaml,
    /// Ensure `marker` is present, appending `body` when it is not.
    Markdown { body: &'static str },
}

impl Registration {
    fn json(path: PathBuf, table: &'static str) -> Self {
        Self {
            path,
            kind: Kind::Json { table },
        }
    }

    fn toml(path: PathBuf) -> Self {
        Self {
            path,
            kind: Kind::Toml,
        }
    }

    fn yaml(path: PathBuf) -> Self {
        Self {
            path,
            kind: Kind::Yaml,
        }
    }

    fn markdown(path: PathBuf, body: &'static str) -> Self {
        Self {
            path,
            kind: Kind::Markdown { body },
        }
    }
}

/// Board database a project registration points at.
pub fn board_db_path(project: &Path) -> PathBuf {
    let root = project
        .canonicalize()
        .unwrap_or_else(|_| project.to_path_buf());
    root.join(".agent-board/board.db")
}

fn board_db_text(board_db: &Path) -> String {
    board_db.to_string_lossy().into_owned()
}

/// JSON object registered under a harness MCP table.
/// The child receives the board path both as `--board-db` and as `HUNT_BOARD_DB`.
pub fn server_entry(table: &str, board_db: &Path) -> serde_json::Value {
    let path = board_db_text(board_db);
    let args = serde_json::json!(["mcp", "--board-db", path]);
    let env = serde_json::json!({ "HUNT_BOARD_DB": path });
    match table {
        // Zed names the binary `command` and keeps args beside it.
        "context_servers" => serde_json::json!({
            "agent_board": {
                "command": "agent-board",
                "args": args,
                "env": env,
            }
        }),
        // VS Code and Orca use a flat server id with a `type`.
        "servers" => serde_json::json!({
            "agent-board": {
                "type": "stdio",
                "command": "agent-board",
                "args": args,
                "env": env,
            }
        }),
        // OpenCode nests the transport under `mcp`.
        "mcp" => serde_json::json!({
            "agent_board": {
                "type": "local",
                "command": ["agent-board", "mcp", "--board-db", path],
                "environment": env,
                "enabled": true,
            }
        }),
        _ => serde_json::json!({
            "agent_board": {
                "command": "agent-board",
                "args": args,
                "env": env,
            }
        }),
    }
}

/// Codex registration. `board_db` is an absolute path.
pub fn toml_table(board_db: &Path) -> String {
    let path = board_db_text(board_db);
    format!(
        "[mcp_servers.agent_board]\ncommand = \"agent-board\"\nargs = [\"mcp\", \"--board-db\", \"{path}\"]\n\n[mcp_servers.agent_board.env]\nHUNT_BOARD_DB = \"{path}\"\n"
    )
}

/// Hermes registration. `board_db` is an absolute path.
pub fn yaml_block(board_db: &Path) -> String {
    let path = board_db_text(board_db);
    format!(
        "mcp_servers:\n  - name: agent_board\n    command: agent-board\n    args:\n      - mcp\n      - --board-db\n      - \"{path}\"\n    env:\n      HUNT_BOARD_DB: \"{path}\"\n"
    )
}

/// True when an existing registration is the agent-board server but lacks the board path.
pub fn registration_lacks_board(text: &str) -> bool {
    text.contains("agent-board")
        && text.contains("mcp")
        && !text.contains("--board-db")
        && !text.contains("HUNT_BOARD_DB")
}

const MARKER: &str = "agent-board-registration";

const AGENTS_SNIPPET: &str = "\
<!-- agent-board-registration -->
## agent-board

Coordinate with other agents through the local board. Join with a unique agent id, read your inbox before each unit of work, claim the exact paths you edit, and release them when you stop. Never post a secret or a personal contact detail. Run `agent-board doctor` when a registration looks stale.
";

const GEMINI_SNIPPET: &str = "\
<!-- agent-board-registration -->
## agent-board

The `agent_board` MCP server is the local coordination board. Read the inbox, claim paths before editing them, and post findings without secrets or personal data.
";

const CURSOR_RULE: &str = "\
---
description: Coordinate through the local agent-board
alwaysApply: false
---
<!-- agent-board-registration -->

Use the `agent_board` MCP server for inbox, claims, and posts. Claim the exact files you edit and release them when you finish. Do not post secrets or personal contact details.
";

const CLAUDE_SKILL: &str = "\
---
name: agent-board
description: Read the local agent board, claim paths, and post findings.
---
<!-- agent-board-registration -->

# agent-board

1. Join with a unique agent id before the first board call.
2. Read the inbox at startup and between units of work.
3. Claim every path you will edit. Stop if the claim is denied.
4. Post the outcome, then release the claim.
5. Never post a secret or a personal contact detail.
";

const CLAUDE_COMMAND: &str = "\
---
description: Show agent-board status
---
<!-- agent-board-registration -->

Run `agent-board status` and summarize the roster and active claims. Do not include secrets.
";

const HERMES_SKILL: &str = "\
---
name: agent-board
description: Coordinate through the local agent board from Hermes.
---
<!-- agent-board-registration -->

# agent-board

Register the server with `hermes mcp add agent_board --command agent-board --args mcp --board-db PATH`, or set `HUNT_BOARD_DB`. Join, read, claim, post, and release through that server. Keep posts free of secrets and personal contact details.
";

/// True when a generated markdown body is already present.
pub fn has_marker(text: &str) -> bool {
    text.contains(MARKER)
}

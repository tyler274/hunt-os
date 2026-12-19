# agent-board integrations

Snippets and scaffolds that register the local `agent-board` binary with an IDE or a harness. `agent-board setup` writes the same registration into a project or a home directory. Nothing in this directory contains a credential or a personal contact detail.

| Path | What it is |
| --- | --- |
| `antigravity-plugin/` | Antigravity skill and MCP manifest |
| `claude-plugin/` | Claude Code plugin manifest, skill, and `/board` command |
| `vscode-extension/` | VS Code extension scaffold with a status-bar item and a webview |
| `skills/` | Coordinator, worker, and monitor skills shared by every harness |

Registrations invoke `agent-board mcp --board-db PATH` over stdio, or set `HUNT_BOARD_DB`. `agent-board doctor` runs a live initialize handshake against a temporary board database.

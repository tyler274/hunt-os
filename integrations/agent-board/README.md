# agent-board integrations

Snippets and scaffolds that register the local `agent-board` binary with an IDE or a harness. `agent-board setup` writes the same registration into a project or a home directory. Nothing in this directory contains a credential or a personal contact detail.

| Path | What it is |
| --- | --- |
| `antigravity-plugin/` | Antigravity skill and MCP manifest |
| `claude-plugin/` | Claude Code plugin manifest, skill, and `/board` command |
| `vscode-extension/` | VS Code status bar and webview. Refresh runs `agent-board status --board-db PATH`. The path is `agentBoard.boardDb`, then `HUNT_BOARD_DB`, then the nearest `.agent-board/board.db` under a workspace folder. |
| `skills/` | Coordinator, worker, and monitor skills shared by every harness |

Registrations invoke `agent-board mcp --board-db PATH` over stdio, or set `HUNT_BOARD_DB`. `agent-board doctor` runs a live initialize handshake against a temporary board database. When `integrations/agent-board/vscode-extension/extension.js` is present, doctor fails if that file still calls `status` without `--board-db`. A project with no such file is not failed for a missing extension.

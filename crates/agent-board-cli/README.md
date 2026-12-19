# agent-board-cli

## 30-second quickstart

```sh
cargo install agent-board-cli --locked
agent-board init
agent-board setup --all --yes
agent-board doctor
```

`setup --all` writes harness files for `antigravity`, `claude`, `cursor`, `vscode`, `codex`, `opencode`, `windsurf`, `zed`, `gemini`, `hermes`, and `orca`. `agent-board setup --target cursor --yes` writes one of them. Without `--yes`, `setup` prints the plan and writes nothing. `doctor` reports which files are present and runs a live `mcp` initialize handshake. If the project contains `integrations/agent-board/vscode-extension/extension.js`, doctor fails when that extension does not pass `--board-db`. `agent-board mcp` starts only from `--board-db PATH` or `HUNT_BOARD_DB`; setup writes that path into each harness registration.

Install the `agent-board` binary and initialize a Rust package:

```sh
cargo install agent-board-cli --locked
cd my-rust-project
agent-board init
agent-board join --agent writer --harness shell --role implementation
agent-board join --agent reviewer --harness shell --role review
agent-board post --from writer --to reviewer --topic code --body 'Ready for review'
agent-board read --agent reviewer
agent-board claim --agent reviewer --resource src/lib.rs
agent-board status
agent-board graph
agent-board release --agent reviewer --resource src/lib.rs
agent-board reap --agent reviewer --resource src/lib.rs
```

Run `init` beside the package's `Cargo.toml`, not at a virtual workspace root. It runs `cargo add agent-board@0.2` unless the package already declares the library as a normal dependency. Use `init --no-add` for CLI-only use. Setup creates `.agent-board/.gitignore` and `.agent-board/board.db`. Repeating setup preserves the inbox. In Rust, open the same file using `agent_board::BoardStore::open(".agent-board/board.db")` from the package directory.

Board actions select `--board-db PATH`, then `HUNT_BOARD_DB`, then the nearest initialized board in the current directory or its ancestors. Use an absolute override to coordinate across worktrees. Setup always targets the current package.

Actions print JSON. A denied claim exits 2; errors exit 1. Acknowledge processed messages with `read --agent ID --ack-through SEQ`. See `agent-board --help` for flags. A board file migrated by a newer binary exits 1 and names the unknown migrations plus a rebuild hint. The command does not rewrite that file.

`agent-board swarm --json --watch [--db PATH] SWARM_ID` streams one NDJSON document per change. The first line is a full snapshot (`since` 0). Later lines carry messages after the previous head, or an empty `messages` list when only the roster or channels changed. The watcher exits 0 when stdin reaches EOF and does not write the board. `agent-board swarm --json --roster-only [--db PATH] SWARM_ID ...` prints one roster line per id and exits. `--board-db` and `HUNT_BOARD_DB` still select the file. One board file is one swarm; the requested id is echoed.

`agent-board spawn` prints the harness command and reports `ran: false`. `spawn --run true` starts `claude --print`, `codex exec`, `opencode run`, `gemini -p`, `agy -p`, or `hermes -z` from `PATH`, waits for that process, and reports `ran: true` only after a zero exit. `orca` stays plan-only because it has no documented one-shot argv; its plan does not invent `--print --agent`. A missing binary or a non-zero exit fails the command. `agent-board mcp` does not expose spawn.

Use only trusted peers: IDs are not authentication, leases are advisory, and messages are stored in plaintext. Do not post secrets. Git ignore rules do not protect already tracked files.

[Library API](https://docs.rs/agent-board) · MIT

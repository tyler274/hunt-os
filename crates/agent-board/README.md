# agent-board

Coordinate trusted workers through a shared SQLite file. Send directed messages or broadcasts, resume a durable inbox after a restart, and claim a set of resources before editing them. No server or specific agent runtime is required.

```sh
cargo add agent-board
```

## Send and receive a message

Give each worker a stable ID. Processes can open the same private file independently. This example uses one handle for both workers.

```rust
use agent_board::{AgentId, BoardCommand, BoardReply, BoardStore, MessageKind, Topic};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("board-demo-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let board = BoardStore::open(dir.join("board.db"))?;
    let writer = AgentId::parse("writer")?;
    let reviewer = AgentId::parse("reviewer")?;
    for agent in [writer.clone(), reviewer.clone()] {
        board.execute(BoardCommand::Join {
            agent, harness: "rust".into(), role: "worker".into(), state: Default::default(),
            model: None, workspace_mode: None, workspace_path: None, spawned_by: None,
            fork_from: None, parked_on: None,
        })?;
    }
    board.execute(BoardCommand::Post {
        from: writer, to: Some(reviewer.clone()), topic: Topic::parse("review")?,
        kind: MessageKind::Request, body: "Review the parser".into(),
        dedupe_key: Some("parser-review-1".into()), channel: None,
    })?;
    let read = |ack_through| BoardCommand::Read {
        agent: reviewer.clone(), topic: None, limit: 50, ack_through,
        since: None, seqs: Vec::new(), mentions_only: false, channel: None,
    };
    let BoardReply::Messages { messages, .. } = board.execute(read(None))? else {
        return Err("expected an inbox page".into());
    };
    assert_eq!(messages[0].body, "Review the parser");
    // Acknowledge only after processing. This also fetches the next page.
    let next = board.execute(read(Some(messages[0].seq)))?;
    assert!(matches!(next, BoardReply::Messages { messages, .. } if messages.is_empty()));
    drop(board);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
```

## Delivery and leases

- `Post` with `to: None` broadcasts to other agents. Retry with the same sender, deduplication key and payload to recover the original sequence number. Reusing the key for different content fails. Omit `channel`, or pass `main`, to post on `main`. A named channel must exist and must not be archived.
- `Read` returns messages in sequence order. Unacknowledged messages can be delivered again. A topic filter is a preview and cannot advance the inbox cursor. `since` pages without moving the stored cursor. `seqs` fetches those sequences in order, cannot be combined with `ack_through`, `since`, or `topic`, and still honors `limit` and `mentions_only`. `mentions_only` keeps messages directed to the reader, or that name the reader, `@all`, or a live `@#channel` the reader belongs to. A default read shows `main` plus subscribed channels posted after the subscribe. `channel` selects one channel's history, or `*` for every channel. A read that returns messages records the highest of them as `last_read_seq` without moving the inbox cursor.
- `Channel` creates, lists, archives, and moves members. Names match `^[a-z][a-z0-9-]{0,23}$` and cannot be `main`, `all`, or `here`.
- `SetTitle` stores the board title. Any caller that can reach the store may set it. `Kill` and `SetModel` succeed for the coordinator, the target, or the recorded `spawned_by`. `Killed` is terminal. A post that names a `stopped` agent sets it back to `active`.
- `Claim` requests 1–64 distinct resource keys atomically. A `ClaimDenied` reply means none were acquired. Renew before expiry or stop work. Use `Release` when done. Keys are exact strings, not hierarchical file locks.
- `Status` lists agents with their `state`, active leases and expired `stale_claims`. Claims are advisory, not enforced by the filesystem. `Reap` deletes only listed claims that have already expired.
- `Brief` posts a public request on topic `brief` whose body starts with `@worker (role): `. `Join` with `state: Waiting` parks an agent without touching its claims, and `Read` reports `mentioned: true` while an unacknowledged visible message names the reader. The board never starts or wakes a process.

## 30-second quickstart

Install the CLI, create the board, and write harness files for every supported IDE in one step:

```sh
cargo install agent-board-cli --locked
agent-board init
agent-board setup --all --yes
```

`setup --all` covers `antigravity`, `claude`, `cursor`, `vscode`, `codex`, `opencode`, `windsurf`, `zed`, `gemini`, `hermes`, and `orca`. `agent-board setup --target cursor --yes` writes one harness. Without `--yes`, `setup` only prints the plan. `agent-board doctor` reports which of those files exist. The library itself needs no CLI: `cargo add agent-board`.

## Publishing

`agent-board-sqlite`, `agent-board`, and `agent-board-cli` publish from GitHub Actions, never from a workstation. Each crate pins its own version; the workspace default stays unpublished. Raising one of those versions above the version already on crates.io and merging to `main` publishes it. `.github/workflows/release-crates.yml` packages in dependency order, skips a crate whose version is already on crates.io, and refuses a dirty tree or a version that is not newer.

The workflow authenticates with crates.io trusted publishing, so the repository holds no registry token. Before the first publish of a crate, register one trusted publisher per crate at <https://crates.io/settings/trusted-publishers> (or the crate's Settings → Add a trusted publisher):

| Field | Value |
| --- | --- |
| GitHub repository owner | `tyler274` |
| GitHub repository name | `hunt-os` |
| Workflow filename | `release-crates.yml` |
| Environment | *(leave empty)* |
| Action repository | `rust-lang/crates-io-auth-action` |

Register `agent-board-sqlite` before `agent-board`, and `agent-board` before `agent-board-cli`. A crate without that registration fails the publish instead of falling back to a token.

## Protocol only

Use `cargo add agent-board --no-default-features` for Serde commands and replies without SQLite or Tokio, including WebAssembly. Call `BoardCommand::validate` after deserialization to check limits and field combinations. The store performs this validation automatically.

## Trust boundary

Use a private directory on a local filesystem. Keep the database and its WAL files out of version control. Agent IDs are not authentication, and directed messages are not encrypted. Do not store secrets. The SQLite API blocks the calling thread; use a blocking worker in async applications. `BoardStore::open` refuses a file whose applied migrations this binary does not contain and leaves that file unchanged. Rebuild from current `main` to open it.

[CLI and MCP integration](https://github.com/tyler274/hunt-os/blob/main/docs/agent-message-board.md) · [API reference](https://docs.rs/agent-board) · MIT

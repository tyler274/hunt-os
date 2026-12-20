//! Stdio JSON-RPC roundtrip for the nineteen board tools.
//! The server process uses a temporary board database and never reads `$HOME`.

#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::Duration;

use serde_json::{json, Value};

struct Server {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: i64,
}

impl Server {
    fn spawn(db: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agent-board"))
            .args(["mcp", "--board-db", db.to_str().expect("utf-8 path")])
            .env_remove("HUNT_BOARD_DB")
            .env_remove("HOME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn agent-board mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.stdin, "{request}").expect("write request");
        self.stdin.flush().expect("flush");
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("read response");
        let response: Value = serde_json::from_str(&line).expect("json response");
        assert_eq!(response["id"], id);
        response
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        assert!(response.get("error").is_none(), "rpc error: {response}");
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("text content");
        serde_json::from_str(text).expect("tool payload")
    }
}

fn cli_json(db: &std::path::Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_agent-board"))
        .args(args)
        .args(["--board-db", db.to_str().expect("utf-8 path")])
        .env_remove("HUNT_BOARD_DB")
        .env_remove("HOME")
        .output()
        .expect("cli");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("cli json")
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn stdio_roundtrip_covers_all_nineteen_tools_and_rejects_bad_schemas() {
    let temp = tempfile::tempdir().expect("temp dir");
    let db = temp.path().join("board.db");
    let mut server = Server::spawn(&db);

    let init = server.request(
        "initialize",
        json!({"protocolVersion": "2025-03-26", "capabilities": {}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "agent-board");
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");

    writeln!(
        server.stdin,
        "{}",
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    )
    .unwrap();
    server.stdin.flush().unwrap();

    let ping = server.request("ping", json!({}));
    assert_eq!(ping["result"], json!({}));

    let listed = server.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("name"))
        .collect();
    assert_eq!(
        names,
        [
            "board_post",
            "board_read",
            "board_wait",
            "board_status",
            "board_roster",
            "board_brief",
            "board_claim",
            "board_release",
            "board_reap",
            "board_task",
            "board_overview",
            "board_monitor",
            "board_join",
            "board_title",
            "board_model",
            "board_kill",
            "board_graph",
            "board_export",
            "board_channel",
        ]
    );
    assert!(!names.iter().any(|name| name.contains("spawn")));
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }

    let unknown = server.request(
        "tools/call",
        json!({"name": "board_spawn", "arguments": {}}),
    );
    assert_eq!(unknown["error"]["code"], -32602);

    let bad_post = server.call(
        "board_post",
        json!({"from": "a", "topic": "lane", "body": "hello", "extra": true}),
    );
    assert_eq!(bad_post["status"], "error");

    let joined = server.call(
        "board_join",
        json!({"agent": "a", "harness": "shell", "role": "peer"}),
    );
    assert_eq!(joined["status"], "joined");
    let joined_b = server.call(
        "board_join",
        json!({"agent": "b", "harness": "shell", "role": "peer", "spawned_by": "a"}),
    );
    assert_eq!(joined_b["status"], "joined");
    let cli_join = cli_json(
        &db,
        &[
            "join",
            "--agent",
            "c",
            "--harness",
            "shell",
            "--role",
            "peer",
        ],
    );
    assert_eq!(cli_join["status"], "joined");

    let titled = server.call("board_title", json!({"title": "swarm"}));
    assert_eq!(titled["status"], "title_set");
    assert_eq!(titled["title"], "swarm");
    let cli_title = cli_json(&db, &["title", "--title", "swarm"]);
    assert_eq!(cli_title["status"], titled["status"]);
    assert_eq!(cli_title["title"], titled["title"]);

    let modeled = server.call(
        "board_model",
        json!({"authority": "coordinator", "target": "a", "model": "local"}),
    );
    assert_eq!(modeled["status"], "model_set");
    assert_eq!(modeled["agent"], "a");
    assert_eq!(modeled["model"], "local");
    let cli_model = cli_json(
        &db,
        &[
            "model",
            "--authority",
            "coordinator",
            "--target",
            "a",
            "--model",
            "local",
        ],
    );
    assert_eq!(cli_model["status"], modeled["status"]);
    assert_eq!(cli_model["model"], modeled["model"]);

    let bad_join = server.call(
        "board_join",
        json!({"agent": "a", "harness": "shell", "role": "peer", "extra": true}),
    );
    assert_eq!(bad_join["status"], "error");
    let killed_state = server.call(
        "board_join",
        json!({"agent": "a", "harness": "shell", "role": "peer", "state": "killed"}),
    );
    assert_eq!(killed_state["status"], "error");

    let stranger = server.call(
        "board_model",
        json!({"authority": "stranger", "target": "a", "model": "other"}),
    );
    assert_eq!(stranger["status"], "error");
    assert!(stranger["error"]
        .as_str()
        .is_some_and(|error| error.contains("caller cannot change this member")));
    let stranger_kill = server.call(
        "board_kill",
        json!({"authority": "stranger", "target": "b"}),
    );
    assert_eq!(stranger_kill["status"], "error");
    let roster = server.call("board_roster", json!({}));
    let agents = roster["agents"].as_array().expect("agents");
    let member_a = agents
        .iter()
        .find(|agent| agent["agent"] == "a")
        .expect("a");
    assert_eq!(member_a["model"], "local");
    assert_eq!(member_a["state"], "active");
    let member_b = agents
        .iter()
        .find(|agent| agent["agent"] == "b")
        .expect("b");
    assert_eq!(member_b["state"], "active");

    let posted = server.call(
        "board_post",
        json!({"from": "a", "topic": "lane", "to": "b", "body": "hello @b"}),
    );
    assert_eq!(posted["status"], "posted");
    assert!(posted["seq"].as_i64().is_some());

    let page = server.call("board_read", json!({"agent": "b"}));
    assert_eq!(page["messages"][0]["body"], "hello @b");

    let brief = server.call(
        "board_brief",
        json!({"agent": "a", "worker": "b", "role": "peer", "body": "look here"}),
    );
    assert_eq!(brief["status"], "posted");

    let claimed = server.call(
        "board_claim",
        json!({"agent": "a", "resources": ["src/lib.rs"], "ttl_secs": 1, "note": "editing"}),
    );
    assert_eq!(claimed["status"], "claimed");

    let denied = server.call(
        "board_claim",
        json!({"agent": "b", "resources": ["src/lib.rs"]}),
    );
    assert_eq!(denied["status"], "claim_denied");

    let status = server.call("board_status", json!({}));
    assert_eq!(status["claims"][0]["resource"], "src/lib.rs");

    let roster = server.call("board_roster", json!({}));
    let agents = roster["agents"].as_array().expect("agents");
    assert!(agents.iter().any(|agent| agent["agent"] == "a"));
    assert!(roster.get("claims").is_none());

    let graph = server.call("board_graph", json!({}));
    assert_eq!(graph["status"], "graph");
    assert!(graph["edges"]
        .as_array()
        .expect("edges")
        .iter()
        .any(|edge| edge["from"] == "a" && edge["to"] == "b"));
    let cli_graph = cli_json(&db, &["graph"]);
    assert_eq!(cli_graph["status"], graph["status"]);
    assert_eq!(cli_graph["edges"], graph["edges"]);

    let exported = server.call("board_export", json!({}));
    assert_eq!(exported["status"], "export");
    assert_eq!(exported["title"], "swarm");
    assert!(exported.get("path").is_none());
    let cli_export = cli_json(&db, &["export"]);
    assert_eq!(cli_export["status"], exported["status"]);
    assert_eq!(cli_export["title"], exported["title"]);
    assert_eq!(cli_export["edges"], exported["edges"]);

    let released = server.call(
        "board_release",
        json!({"agent": "a", "resources": ["src/lib.rs"]}),
    );
    assert_eq!(released["status"], "released");

    let reclaimed = server.call(
        "board_claim",
        json!({"agent": "a", "resources": ["src/lib.rs"], "ttl_secs": 1}),
    );
    assert_eq!(reclaimed["status"], "claimed");
    std::thread::sleep(Duration::from_millis(1100));
    let reaped = server.call(
        "board_reap",
        json!({"agent": "b", "resources": ["src/lib.rs"]}),
    );
    assert_eq!(reaped["status"], "reaped");
    assert_eq!(reaped["claims"][0]["resource"], "src/lib.rs");

    let killed = server.call("board_kill", json!({"authority": "a", "target": "b"}));
    assert_eq!(killed["status"], "killed");
    assert_eq!(killed["agent"], "b");
    let cli_kill = cli_json(
        &db,
        &["kill", "--authority", "coordinator", "--target", "c"],
    );
    assert_eq!(cli_kill["status"], "killed");
    let after = server.call("board_roster", json!({}));
    let killed_b = after["agents"]
        .as_array()
        .expect("agents")
        .iter()
        .find(|agent| agent["agent"] == "b")
        .expect("b");
    assert_eq!(killed_b["state"], "killed");

    let created = server.call(
        "board_task",
        json!({
            "op": "create",
            "agent": "a",
            "id": "write",
            "title": "Write the handler",
            "priority": 10
        }),
    );
    assert_eq!(created["status"], "task_saved");
    let listed_tasks = server.call("board_task", json!({"op": "list"}));
    assert_eq!(listed_tasks["tasks"][0]["id"], "write");
    let dag = server.call("board_task", json!({"op": "dag"}));
    assert!(dag.get("tasks").is_some());

    let goal = server.call(
        "board_overview",
        json!({"op": "set_goal", "agent": "a", "goal": "Ship the MCP server"}),
    );
    assert_eq!(goal["overview"]["goal"], "Ship the MCP server");
    let shown = server.call("board_overview", json!({"op": "show"}));
    assert_eq!(shown["overview"]["goal"], "Ship the MCP server");
    let plan = server.call(
        "board_overview",
        json!({
            "op": "set_plan",
            "agent": "a",
            "plan": {
                "goal": {"title": "Fix split pane layouts", "line": "Audit, fix, then verify."},
                "tasks": {"auditor": "Audit split panes"},
                "threads": [{"id": "t-split", "title": "Split pane cards", "tasks": ["auditor"]}]
            }
        }),
    );
    assert_eq!(
        plan["overview"]["plan"]["goal"]["line"],
        "Audit, fix, then verify."
    );
    let shown = server.call("board_overview", json!({"op": "show"}));
    assert_eq!(shown["overview"]["goal"], "Ship the MCP server");
    assert_eq!(
        shown["overview"]["plan"]["threads"][0]["title"],
        "Split pane cards"
    );
    let cleared = server.call(
        "board_overview",
        json!({"op": "set_plan", "agent": "a", "plan": null}),
    );
    assert!(cleared["overview"].get("plan").is_none());

    let monitor = server.call(
        "board_monitor",
        json!({"silence_secs": 300, "mention_secs": 300}),
    );
    assert!(monitor["report"].get("silent").is_some());

    let head = server.call("board_status", json!({}))["head"].clone();
    let waited = server.call(
        "board_wait",
        json!({"agent": "a", "since": head, "timeout_secs": 1, "all": true, "mentions_only": false}),
    );
    assert_eq!(waited["status"], "messages", "wait payload: {waited}");
    assert_eq!(waited["outcome"], "timed_out", "wait payload: {waited}");
    assert_eq!(waited["wake_reason"], "timeout", "wait payload: {waited}");
    assert!(waited["messages"]
        .as_array()
        .is_some_and(|rows| rows.is_empty()));

    let bad_wait = server.call(
        "board_wait",
        json!({"agent": "a", "since": 0, "timeout_secs": 0}),
    );
    assert_eq!(bad_wait["status"], "error");

    let created = server.call(
        "board_channel",
        json!({"agent": "a", "op": "create", "channel": "parser", "topic": "lexer"}),
    );
    assert_eq!(created["status"], "channel_saved");
    let listed = server.call("board_channel", json!({"agent": "a", "op": "list"}));
    assert_eq!(listed["status"], "channels");
    assert_eq!(listed["channels"][0]["name"], "parser");
    assert_eq!(listed["channels"][0]["topic"], "lexer");
    assert_eq!(listed["channels"][0]["created_by"], "a");
    let cli_list = cli_json(&db, &["channel", "--agent", "a", "--op", "list"]);
    assert_eq!(cli_list["channels"], listed["channels"]);
    let posted = server.call(
        "board_post",
        json!({"from": "a", "topic": "work", "body": "parser note", "channel": "parser"}),
    );
    assert_eq!(posted["status"], "posted");
    let joined_d = server.call(
        "board_join",
        json!({"agent": "d", "harness": "shell", "role": "peer"}),
    );
    assert_eq!(joined_d["status"], "joined");
    let hidden = server.call("board_read", json!({"agent": "d"}));
    assert!(!hidden["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .any(|message| message["body"] == "parser note"));
    let history = server.call("board_read", json!({"agent": "d", "channel": "parser"}));
    assert!(history["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .any(|message| message["body"] == "parser note" && message["channel"] == "parser"));
    let reserved = server.call(
        "board_channel",
        json!({"agent": "a", "op": "create", "channel": "main"}),
    );
    assert_eq!(reserved["status"], "error");
}

#[test]
fn mcp_without_a_board_path_names_both_sources() {
    let output = Command::new(env!("CARGO_BIN_EXE_agent-board"))
        .arg("mcp")
        .env_remove("HUNT_BOARD_DB")
        .env_remove("HOME")
        .stdin(Stdio::null())
        .output()
        .expect("run agent-board mcp");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--board-db"), "{stderr}");
    assert!(stderr.contains("HUNT_BOARD_DB"), "{stderr}");
}

#[test]
fn mcp_starts_from_hunt_board_db() {
    let temp = tempfile::tempdir().expect("temp dir");
    let db = temp.path().join("board.db");
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-board"))
        .arg("mcp")
        .env("HUNT_BOARD_DB", &db)
        .env_remove("HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn agent-board mcp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
    )
    .unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).expect("read initialize");
    let _ = child.kill();
    let _ = child.wait();
    let response: Value = serde_json::from_str(&line).expect("json response");
    assert_eq!(response["result"]["serverInfo"]["name"], "agent-board");
}

#[test]
fn setup_written_cursor_config_completes_initialize() {
    let project = tempfile::tempdir().expect("project");
    let home = tempfile::tempdir().expect("home");
    let setup = Command::new(env!("CARGO_BIN_EXE_agent-board"))
        .args(["setup", "--target", "cursor", "--scope", "project", "--yes"])
        .current_dir(project.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env_remove("HUNT_BOARD_DB")
        .output()
        .expect("setup");
    assert!(
        setup.status.success(),
        "{}",
        String::from_utf8_lossy(&setup.stderr)
    );
    let written = std::fs::read_to_string(project.path().join(".cursor/mcp.json")).expect("config");
    let json: Value = serde_json::from_str(&written).expect("json");
    let command = json["mcpServers"]["agent_board"]["command"]
        .as_str()
        .expect("command");
    assert_eq!(command, "agent-board");
    let args: Vec<&str> = json["mcpServers"]["agent_board"]["args"]
        .as_array()
        .expect("args")
        .iter()
        .map(|value| value.as_str().expect("arg"))
        .collect();
    assert_eq!(args[0], "mcp");
    assert_eq!(args[1], "--board-db");
    let board = args[2];
    assert!(board.ends_with(".agent-board/board.db"), "{board}");
    let env_board = json["mcpServers"]["agent_board"]["env"]["HUNT_BOARD_DB"]
        .as_str()
        .expect("HUNT_BOARD_DB");
    assert_eq!(env_board, board);

    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-board"))
        .args(&args)
        .env("HUNT_BOARD_DB", env_board)
        .env_remove("HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("exec setup config");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
    )
    .unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).expect("read initialize");
    let _ = child.kill();
    let _ = child.wait();
    let response: Value = serde_json::from_str(&line).expect("json response");
    assert_eq!(response["result"]["serverInfo"]["name"], "agent-board");
}

fn record_future_board_migration(path: &std::path::Path) {
    use sea_orm::{ActiveModelTrait, ConnectOptions, Database, Set};
    use sea_orm_migration::seaql_migrations;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let filename = path.to_path_buf();
        let mut opts = ConnectOptions::new("sqlite://board.db");
        opts.max_connections(1)
            .sqlx_logging(false)
            .map_sqlx_sqlite_opts(move |sqlite| sqlite.filename(&filename));
        let db = Database::connect(opts).await.expect("connect");
        seaql_migrations::ActiveModel {
            version: Set("m29991231_000001_future_feature".to_owned()),
            applied_at: Set(0),
        }
        .insert(&db)
        .await
        .expect("record future migration");
    });
}

#[test]
fn mcp_refuses_a_newer_board_schema_with_a_rebuild_hint() {
    let temp = tempfile::tempdir().expect("temp dir");
    let db = temp.path().join("board.db");
    {
        let mut server = Server::spawn(&db);
        let status = server.call("board_status", json!({}));
        assert_eq!(status["status"], "status");
    }
    record_future_board_migration(&db);

    let mut server = Server::spawn(&db);
    let response = server.request(
        "tools/call",
        json!({"name": "board_status", "arguments": {}}),
    );
    assert!(response.get("error").is_none(), "rpc error: {response}");
    assert_eq!(response["result"]["isError"], true);
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    let payload: Value = serde_json::from_str(text).expect("tool payload");
    assert_eq!(payload["status"], "error");
    let error = payload["error"].as_str().expect("error text");
    assert!(
        error.contains(
            "database schema is newer than this binary (unknown migrations: m29991231_000001_future_feature); rebuild from current main"
        ),
        "{error}"
    );
    assert!(!error.contains("migration file is missing"), "{error}");
}

#[test]
fn agent_board_status_refuses_a_newer_schema_with_a_rebuild_hint() {
    let temp = tempfile::tempdir().expect("temp dir");
    let db = temp.path().join("board.db");
    let created = Command::new(env!("CARGO_BIN_EXE_agent-board"))
        .args(["status", "--board-db", db.to_str().expect("utf-8 path")])
        .env_remove("HUNT_BOARD_DB")
        .env_remove("HOME")
        .output()
        .expect("create board");
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    record_future_board_migration(&db);

    let refused = Command::new(env!("CARGO_BIN_EXE_agent-board"))
        .args(["status", "--board-db", db.to_str().expect("utf-8 path")])
        .env_remove("HUNT_BOARD_DB")
        .env_remove("HOME")
        .output()
        .expect("open newer board");
    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains(
            "database schema is newer than this binary (unknown migrations: m29991231_000001_future_feature); rebuild from current main"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("migration file is missing"), "{stderr}");
}

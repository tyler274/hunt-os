#![forbid(unsafe_code)]

use std::process::Command;

use hunt_mcp::McpServer;
use serde_json::{json, Value};

fn call(server: &mut McpServer, tool: &str, arguments: Value) -> Value {
    let request = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
        "params":{"name":tool, "arguments":arguments}});
    let response = server.handle_line(&request.to_string()).expect("response");
    let result = &response["result"];
    assert_eq!(result["isError"], false, "{response}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn shell_and_mcp_agents_exchange_messages_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let board = dir.path().join("shared.db");
    let open = || McpServer::open_with_board(None, None, Some(&board)).unwrap();
    let shell = |args: &[&str]| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_hunt"))
            .arg("board")
            .args(args)
            .arg("--board-db")
            .arg(&board)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let mut server = open();
    call(
        &mut server,
        "board_join",
        json!({"agent":"lead","role":"planner","harness":"mcp"}),
    );
    shell(&[
        "join",
        "--agent",
        "worker",
        "--role",
        "review",
        "--harness",
        "shell",
    ]);
    let posted = call(
        &mut server,
        "board_post",
        json!({"from":"lead","topic":"check","to":"worker","kind":"request","body":"Check the migration"}),
    );
    let inbox = shell(&["read", "--agent", "worker"]);
    assert_eq!(inbox["messages"][0]["body"], "Check the migration");
    assert_eq!(inbox["messages"][0]["seq"], posted["seq"]);
    shell(&[
        "post",
        "--from",
        "worker",
        "--topic",
        "check",
        "--to",
        "lead",
        "--reply-to",
        &posted["seq"].to_string(),
        "--body",
        "Migration verified",
    ]);
    let response = call(&mut server, "board_read", json!({"agent":"lead"}));
    let reply = &response["messages"][0];
    assert_eq!(reply["body"], "Migration verified");
    assert_eq!(reply["kind"]["reply"]["to"], posted["seq"]);
    drop(server);
    let mut server = open();
    let replay = call(&mut server, "board_read", json!({"agent":"lead"}));
    assert_eq!(replay, response);
    call(
        &mut server,
        "board_read",
        json!({"agent":"lead","ack_through":reply["seq"]}),
    );
    assert_eq!(shell(&["read", "--agent", "lead"])["messages"], json!([]));
}

#[test]
fn shell_and_mcp_return_the_same_mention_graph() {
    let dir = tempfile::tempdir().unwrap();
    let board = dir.path().join("shared.db");
    let shell = |args: &[&str]| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_hunt"))
            .arg("board")
            .args(args)
            .arg("--board-db")
            .arg(&board)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    for agent in ["alpha", "beta"] {
        shell(&[
            "join",
            "--agent",
            agent,
            "--role",
            "worker",
            "--harness",
            "shell",
        ]);
    }
    for (from, body) in [
        ("alpha", "see @beta"),
        ("alpha", "see @beta"),
        ("beta", "@alpha once"),
    ] {
        shell(&["post", "--from", from, "--topic", "work", "--body", body]);
    }
    let mut server = McpServer::open_with_board(None, None, Some(&board)).unwrap();
    let graph = call(&mut server, "board_graph", json!({}));
    assert_eq!(shell(&["graph"]), graph);
    let edges: Vec<(&str, &str, u64)> = graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| {
            (
                edge["from"].as_str().unwrap(),
                edge["to"].as_str().unwrap(),
                edge["count"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(edges, [("alpha", "beta", 2), ("beta", "alpha", 1)]);
}

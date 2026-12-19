#![forbid(unsafe_code)]

use std::path::Path;
use std::process::{Command, Output};
use std::sync::Barrier;
use std::thread;

use serde_json::{json, Value};

fn run(db: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hunt"))
        .arg("board")
        .args(args)
        .arg("--board-db")
        .arg(db)
        .env("HUNT_BOARD_DB", db.with_extension("unused"))
        .output()
        .expect("spawn hunt board")
}

fn success(db: &Path, args: &[&str]) -> Value {
    let output = run(db, args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    serde_json::from_slice(&output.stdout).expect("one JSON reply")
}

fn join(db: &Path, agent: &str) {
    let reply = success(
        db,
        &[
            "join",
            "--agent",
            agent,
            "--harness",
            "shell",
            "--role",
            "worker",
        ],
    );
    assert_eq!(reply["status"], "joined");
}

#[test]
fn request_reply_and_ack_across_processes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db = tmp.path().join("board.db");
    join(&db, "alpha");
    join(&db, "beta");
    assert!(db.exists());
    assert!(!db.with_extension("unused").exists());
    let post = [
        "post",
        "--from",
        "alpha",
        "--topic",
        "work",
        "--to",
        "beta",
        "--kind",
        "request",
        "--body",
        "Ready?",
        "--dedupe-key",
        "task-1",
    ];
    let posted = success(&db, &post);
    assert_eq!(posted["status"], "posted");
    assert_eq!(success(&db, &post), posted);
    let seq = posted["seq"].to_string();
    let read = success(
        &db,
        &["read", "--agent", "beta", "--topic", "work", "--limit", "1"],
    );
    assert_eq!(read["messages"][0]["kind"], "request");
    assert_eq!(read["messages"][0]["seq"], posted["seq"]);
    success(
        &db,
        &[
            "post",
            "--from",
            "beta",
            "--topic",
            "work",
            "--reply-to",
            &seq,
            "--body",
            "Ready.",
        ],
    );
    let answer = success(&db, &["read", "--agent", "alpha"]);
    assert_eq!(
        answer["messages"][0]["kind"],
        json!({"reply": {"to": posted["seq"]}})
    );
    let ack = success(&db, &["read", "--agent", "beta", "--ack-through", &seq]);
    assert_eq!(ack["messages"], json!([]));
}

#[test]
fn multi_resource_claim_and_release() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db = tmp.path().join("board.db");
    join(&db, "alpha");
    let claimed = success(
        &db,
        &[
            "claim",
            "--agent",
            "alpha",
            "--resource",
            "task:a",
            "--resource",
            "task:b",
            "--ttl-secs",
            "300",
            "--note",
            "testing",
        ],
    );
    assert_eq!(claimed["claims"][1]["note"], "testing");
    let released = success(
        &db,
        &[
            "release",
            "--agent",
            "alpha",
            "--resource",
            "task:a",
            "--resource",
            "task:b",
        ],
    );
    assert_eq!(released, json!({"status": "released", "count": 2}));
    assert_eq!(success(&db, &["status"])["claims"], json!([]));
}

#[test]
fn eight_processes_have_one_winner_and_seven_json_denials() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db = tmp.path().join("board.db");
    let agents: Vec<_> = (0..8).map(|i| format!("worker-{i}")).collect();
    let gate = Barrier::new(agents.len());
    thread::scope(|scope| {
        for agent in &agents {
            scope.spawn(|| {
                gate.wait();
                join(&db, agent);
            });
        }
    });
    assert_eq!(
        success(&db, &["status"])["agents"]
            .as_array()
            .unwrap()
            .len(),
        agents.len()
    );
    let results = thread::scope(|scope| {
        let workers: Vec<_> = agents
            .iter()
            .map(|agent| {
                scope.spawn(|| {
                    gate.wait();
                    run(
                        &db,
                        &["claim", "--agent", agent, "--resource", "crate:hunt-store"],
                    )
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().expect("claim worker"))
            .collect::<Vec<_>>()
    });
    let status = success(&db, &["status"]);
    let claims = status["claims"].as_array().expect("claims");
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0]["resource"], "crate:hunt-store");
    let mut winners = 0;
    for (agent, output) in agents.iter().zip(results) {
        let reply: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("missing JSON: {output:?}"));
        match output.status.code() {
            Some(0) => {
                winners += 1;
                assert_eq!(reply["status"], "claimed");
                assert_eq!(claims[0]["agent"], agent.as_str());
            }
            Some(2) => assert_eq!(reply, json!({"status": "claim_denied", "held": claims})),
            _ => panic!("unexpected claim failure: {output:?}"),
        }
    }
    assert_eq!(winners, 1);
}

#[test]
fn invalid_arguments_are_not_claim_denials() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db = tmp.path().join("board.db");
    for args in [
        &["status", "--agent", "alpha"][..],
        &["read", "--agent", "alpha", "--ack-through", "0"],
        &[
            "post",
            "--from",
            "alpha",
            "--topic",
            "work",
            "--body",
            "test",
            "--kind",
            "note",
            "--reply-to",
            "1",
        ],
    ] {
        let output = run(&db, args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    assert!(!db.exists());
}

#[test]
fn hunt_board_refuses_swarm() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db = tmp.path().join("board.db");
    let output = run(&db, &["swarm", "--json", "--watch", "swarm-1"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "wait, batch, spawn, worktree kill, mcp, monitor watch, narrator view, narrator html, and swarm run through agent-board, not hunt board"
        ),
        "{stderr}"
    );
}

#[test]
fn hunt_board_refuses_narrator_html() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db = tmp.path().join("board.db");
    let output = run(&db, &["overview", "--op", "html"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "wait, batch, spawn, worktree kill, mcp, monitor watch, narrator view, narrator html, and swarm run through agent-board, not hunt board"
        ),
        "{stderr}"
    );
}

//! `board_wait` park, mentions-only default, and wake_reason.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use agent_board::mcp;
use agent_board::{
    AgentId, AgentState, BoardCommand, BoardReply, BoardStore, ChannelOp, MessageKind, Seq, Topic,
};
use serde_json::json;

struct BoardDir(PathBuf);

impl BoardDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("hunt-wait-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn db(&self) -> PathBuf {
        self.0.join("board.db")
    }

    fn open(&self) -> BoardStore {
        BoardStore::open(self.db()).unwrap()
    }
}

impl Drop for BoardDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn id(name: &str) -> AgentId {
    AgentId::parse(name).unwrap()
}

fn join(store: &BoardStore, name: &str) {
    store
        .apply(
            BoardCommand::Join {
                agent: id(name),
                harness: "shell".into(),
                role: "worker".into(),
                state: AgentState::Active,
                model: None,
                workspace_mode: None,
                workspace_path: None,
                spawned_by: None,
                fork_from: None,
                parked_on: None,
            },
            100,
        )
        .unwrap();
}

fn post(store: &BoardStore, from: &str, body: &str, channel: Option<&str>) -> Seq {
    let BoardReply::Posted { seq, .. } = store
        .apply(
            BoardCommand::Post {
                from: id(from),
                topic: Topic::parse("work").unwrap(),
                to: None,
                kind: MessageKind::Note,
                body: body.into(),
                dedupe_key: None,
                channel: channel.map(str::to_owned),
            },
            101,
        )
        .unwrap()
    else {
        panic!("expected posted sequence")
    };
    seq
}

fn agent(store: &BoardStore, name: &str) -> agent_board::BoardAgent {
    let BoardReply::Status { agents, .. } = store.apply(BoardCommand::Status, 102).unwrap() else {
        panic!("expected status")
    };
    agents
        .into_iter()
        .find(|row| row.agent.as_str() == name)
        .expect("registered")
}

fn wait_until_parked(store: &BoardStore, name: &str, since: Seq) {
    for _ in 0..50 {
        let row = agent(store, name);
        if row.state == AgentState::Waiting && row.parked_on == Some(since) {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("agent {name} did not park on {since:?}");
}

#[test]
fn board_wait_parks_then_clears_and_records_wake_reason() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "lead");
    join(&store, "worker");
    join(&store, "peer");
    let seed = post(&store, "lead", "seed", None);

    let db = dir.db();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let reply = mcp::call(
            &db,
            "board_wait",
            &json!({"agent": "worker", "since": seed.get(), "timeout_secs": 5}),
        )
        .expect("wait");
        tx.send(reply).unwrap();
    });
    wait_until_parked(&store, "worker", seed);

    post(&store, "lead", "nobody named", None);
    thread::sleep(Duration::from_millis(200));
    assert!(rx.try_recv().is_err(), "an unaddressed post must not wake");
    assert_eq!(agent(&store, "worker").state, AgentState::Waiting);

    post(&store, "lead", "hello @worker", None);
    let woke = rx.recv_timeout(Duration::from_secs(5)).expect("wake");
    assert_eq!(woke["status"], "messages");
    assert_eq!(woke["outcome"], "woke");
    assert_eq!(woke["wake_reason"], "mention");
    assert_eq!(woke["messages"][0]["body"], "hello @worker");
    let row = agent(&store, "worker");
    assert_eq!(row.state, AgentState::Active);
    assert!(row.parked_on.is_none());

    let head = match store.apply(BoardCommand::Status, 103).unwrap() {
        BoardReply::Status { head, .. } => head.expect("head"),
        _ => panic!("expected status"),
    };
    let db = dir.db();
    let since = head.get();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let reply = mcp::call(
            &db,
            "board_wait",
            &json!({"agent": "worker", "since": since, "timeout_secs": 5}),
        )
        .expect("wait");
        tx.send(reply).unwrap();
    });
    wait_until_parked(&store, "worker", head);
    store
        .apply(
            BoardCommand::Post {
                from: id("lead"),
                topic: Topic::parse("work").unwrap(),
                to: Some(id("worker")),
                kind: MessageKind::Note,
                body: "for you".into(),
                dedupe_key: None,
                channel: None,
            },
            104,
        )
        .unwrap();
    let woke = rx.recv_timeout(Duration::from_secs(5)).expect("directed");
    assert_eq!(woke["outcome"], "woke");
    assert_eq!(woke["wake_reason"], "mention");
    assert_eq!(woke["messages"][0]["body"], "for you");
    assert_eq!(agent(&store, "worker").state, AgentState::Active);

    let head = post(&store, "lead", "after mention", None);
    let all = mcp::call(
        dir.db().as_path(),
        "board_wait",
        &json!({"agent": "worker", "since": head.get(), "timeout_secs": 0}),
    )
    .unwrap();
    assert_eq!(all["outcome"], "timed_out");
    assert_eq!(all["wake_reason"], "timeout");
    assert!(all["messages"].as_array().unwrap().is_empty());
    let row = agent(&store, "worker");
    assert_eq!(row.state, AgentState::Active);
    assert!(row.parked_on.is_none());

    let db = dir.db();
    let since = head.get();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let reply = mcp::call(
            &db,
            "board_wait",
            &json!({"agent": "worker", "since": since, "timeout_secs": 5}),
        )
        .expect("wait");
        tx.send(reply).unwrap();
    });
    wait_until_parked(&store, "worker", head);
    post(&store, "lead", "@all standup", None);
    let woke = rx.recv_timeout(Duration::from_secs(5)).expect("broadcast");
    assert_eq!(woke["outcome"], "woke");
    assert_eq!(woke["wake_reason"], "broadcast");
    assert_eq!(agent(&store, "worker").state, AgentState::Active);

    let head = match store.apply(BoardCommand::Status, 105).unwrap() {
        BoardReply::Status { head, .. } => head.expect("head"),
        _ => panic!("expected status"),
    };
    let db = dir.db();
    let since = head.get();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let reply = mcp::call(
            &db,
            "board_wait",
            &json!({
                "agent": "worker",
                "since": since,
                "timeout_secs": 5,
                "mentions_only": false
            }),
        )
        .expect("wait");
        tx.send(reply).unwrap();
    });
    wait_until_parked(&store, "worker", head);
    post(&store, "lead", "open floor", None);
    let woke = rx.recv_timeout(Duration::from_secs(5)).expect("open post");
    assert_eq!(woke["outcome"], "woke");
    assert_eq!(woke["wake_reason"], "broadcast");

    store
        .apply(
            BoardCommand::Channel {
                agent: id("lead"),
                op: ChannelOp::Create,
                channel: Some("parser".into()),
                topic: Some("parser work".into()),
                member: None,
            },
            106,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::Channel {
                agent: id("worker"),
                op: ChannelOp::Subscribe,
                channel: Some("parser".into()),
                topic: None,
                member: None,
            },
            107,
        )
        .unwrap();
    let head = match store.apply(BoardCommand::Status, 108).unwrap() {
        BoardReply::Status { head, .. } => head.expect("head"),
        _ => panic!("expected status"),
    };
    let db = dir.db();
    let since = head.get();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let reply = mcp::call(
            &db,
            "board_wait",
            &json!({"agent": "worker", "since": since, "timeout_secs": 5}),
        )
        .expect("wait");
        tx.send(reply).unwrap();
    });
    wait_until_parked(&store, "worker", head);
    post(&store, "lead", "@#parser look", Some("parser"));
    let woke = rx.recv_timeout(Duration::from_secs(5)).expect("channel");
    assert_eq!(woke["outcome"], "woke");
    assert_eq!(woke["wake_reason"], "mention");
    assert_eq!(agent(&store, "worker").state, AgentState::Active);
}

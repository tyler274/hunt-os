#![forbid(unsafe_code)]

use std::path::PathBuf;

use agent_board::{
    AgentId, BoardClaim, BoardCommand, BoardEdge, BoardError, BoardMessage, BoardReply,
    MessageKind, ResourceKey, Seq, Topic,
};
use agent_board::{BoardStore, StoreError};

struct BoardDir(PathBuf);

impl BoardDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("hunt-board-{:x}", getrandom::u64().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn open(&self) -> BoardStore {
        BoardStore::open(self.0.join("board.db")).unwrap()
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
    let cmd = BoardCommand::Join {
        agent: id(name),
        harness: "shell".into(),
        role: "worker".into(),
    };
    assert!(matches!(
        store.apply(cmd, 100).unwrap(),
        BoardReply::Joined { .. }
    ));
}

fn post(from: &str, to: Option<&str>, topic: &str, body: &str, key: Option<&str>) -> BoardCommand {
    BoardCommand::Post {
        from: id(from),
        topic: Topic::parse(topic).unwrap(),
        to: to.map(id),
        kind: MessageKind::Note,
        body: body.into(),
        dedupe_key: key.map(String::from),
    }
}

fn send(store: &BoardStore, cmd: BoardCommand) -> Seq {
    let BoardReply::Posted { seq } = store.apply(cmd, 101).unwrap() else {
        panic!("expected posted sequence")
    };
    seq
}

fn read(ack_through: Option<Seq>, topic: Option<&str>) -> BoardCommand {
    BoardCommand::Read {
        agent: id("reader"),
        ack_through,
        topic: topic.map(|t| Topic::parse(t).unwrap()),
        limit: 50,
    }
}

fn inbox(store: &BoardStore, cmd: BoardCommand) -> Vec<BoardMessage> {
    let BoardReply::Messages { messages, .. } = store.apply(cmd, 102).unwrap() else {
        panic!("expected inbox")
    };
    messages
}

#[test]
fn inbox_is_private_ordered_and_redelivered_until_acknowledged() {
    let dir = BoardDir::new();
    let writer = dir.open();
    let reader = dir.open();
    for name in ["writer", "reader", "other"] {
        join(&writer, name);
    }
    let first = send(&writer, post("writer", None, "work", "task-1", None));
    send(&writer, post("reader", None, "work", "own post", None));
    send(
        &writer,
        post("writer", Some("other"), "work", "private", None),
    );
    let last = send(
        &writer,
        post("writer", Some("reader"), "review", "ready", None),
    );
    let messages = inbox(&reader, read(None, None));
    assert_eq!(
        messages.iter().map(|m| m.seq).collect::<Vec<_>>(),
        [first, last]
    );
    assert_eq!(messages[0].body, "task-1");
    assert_eq!(messages[1].to, Some(id("reader")));
    drop(reader);
    drop(writer);

    let reopened = dir.open();
    assert_eq!(inbox(&reopened, read(None, None)), messages);
    assert_eq!(inbox(&reopened, read(Some(first), None)), messages[1..]);
    assert!(inbox(&reopened, read(Some(last), None)).is_empty());
    join(&reopened, "reader");
    assert!(inbox(&reopened, read(Some(first), None)).is_empty());
}

#[test]
fn topic_preview_cannot_skip_unread_messages() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "writer");
    join(&store, "reader");
    send(&store, post("writer", None, "work", "first", None));
    let last = send(&store, post("writer", None, "review", "second", None));
    let preview = inbox(&store, read(None, Some("review")));
    assert_eq!(preview.len(), 1);
    assert_eq!(preview[0].seq, last);
    assert!(matches!(
        store.apply(read(Some(last), Some("review")), 102),
        Err(StoreError::Board(BoardError::Invalid(_)))
    ));
    assert_eq!(inbox(&store, read(None, None)).len(), 2);
    // The next page size must not invalidate the previous page's acknowledgment.
    let mut next = read(Some(last), None);
    if let BoardCommand::Read { limit, .. } = &mut next {
        *limit = 1;
    }
    assert!(inbox(&store, next).is_empty());
}

#[test]
fn retries_are_deduplicated_per_sender_across_handles() {
    let dir = BoardDir::new();
    let store = dir.open();
    let other = dir.open();
    for name in ["writer", "other", "reader"] {
        join(&store, name);
    }
    let cmd = post("writer", None, "work", "ready", Some("task-1"));
    let first = send(&store, cmd.clone());
    assert_eq!(send(&other, cmd), first);
    assert!(matches!(
        store.apply(post("writer", None, "work", "changed", Some("task-1")), 101),
        Err(StoreError::Board(BoardError::DedupeConflict))
    ));
    let second = send(&other, post("other", None, "work", "ready", Some("task-1")));
    assert!(second > first);
    assert_eq!(inbox(&store, read(None, None)).len(), 2);
}

fn keys(resources: &[&str]) -> Vec<ResourceKey> {
    resources
        .iter()
        .map(|key| ResourceKey::parse(key).unwrap())
        .collect()
}

fn claim(name: &str, resources: &[&str]) -> BoardCommand {
    BoardCommand::Claim {
        agent: id(name),
        resources: keys(resources),
        ttl_secs: 60,
        note: "editing".into(),
    }
}

fn edges(store: &BoardStore) -> Vec<BoardEdge> {
    let BoardReply::Graph { edges } = store.apply(BoardCommand::Graph, 200).unwrap() else {
        panic!("expected mention graph")
    };
    edges
}

#[test]
fn mentions_weight_registered_agents_and_survive_replay() {
    let dir = BoardDir::new();
    let store = dir.open();
    for name in ["lead", "worker", "reviewer"] {
        join(&store, name);
    }
    let first = send(
        &store,
        post(
            "lead",
            None,
            "work",
            "@worker and @worker, @reviewer, @lead, @missing, email@host",
            Some("brief-1"),
        ),
    );
    let recorded = edges(&store);
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].from, id("lead"));
    assert_eq!(recorded[0].to, id("reviewer"));
    assert_eq!(recorded[0].count, 1);
    assert_eq!(recorded[0].last_seq, first);
    assert_eq!(recorded[1].to, id("worker"));
    assert_eq!(
        send(
            &store,
            post(
                "lead",
                None,
                "work",
                "@worker and @worker, @reviewer, @lead, @missing, email@host",
                Some("brief-1"),
            )
        ),
        first
    );
    assert_eq!(edges(&store), recorded);
    assert!(matches!(
        store.apply(
            post("lead", None, "work", "@reviewer only", Some("brief-1")),
            101
        ),
        Err(StoreError::Board(BoardError::DedupeConflict))
    ));
    assert_eq!(edges(&store), recorded);

    let second = send(
        &store,
        post("worker", None, "work", "cc @all and @ghost", None),
    );
    let weighted = edges(&store);
    assert_eq!(
        weighted
            .iter()
            .map(|edge| (edge.from.as_str(), edge.to.as_str(), edge.count))
            .collect::<Vec<_>>(),
        vec![
            ("lead", "reviewer", 1),
            ("lead", "worker", 1),
            ("worker", "lead", 1),
            ("worker", "reviewer", 1),
        ]
    );
    assert_eq!(weighted[2].last_seq, second);
    assert_eq!(weighted[3].last_seq, second);
}

#[test]
fn denied_batch_leaves_free_keys_unclaimed_and_renewal_extends_expiry() {
    let dir = BoardDir::new();
    let owner = dir.open();
    let contender = dir.open();
    join(&owner, "a");
    join(&contender, "b");
    let held = "crate:hunt-store";
    let free = "crate:hunt-cli";
    for now in [100, 120] {
        assert!(
            matches!(owner.apply(claim("a", &[held]), now).unwrap(), BoardReply::Claimed { claims } if claims.len() == 1 && claims[0].expires_at == now + 60)
        );
    }
    assert!(
        matches!(contender.apply(claim("b", &[free, held]), 160).unwrap(), BoardReply::ClaimDenied { held } if held.len() == 1 && held[0].agent == id("a"))
    );
    assert!(
        matches!(owner.apply(BoardCommand::Status, 160).unwrap(), BoardReply::Status { claims, .. } if claims.len() == 1 && claims[0].resource.as_str() == held)
    );
    assert!(
        matches!(contender.apply(BoardCommand::Status, 180).unwrap(), BoardReply::Status { claims, .. } if claims.is_empty())
    );
    assert!(
        matches!(contender.apply(claim("b", &[held, free]), 180).unwrap(), BoardReply::Claimed { claims } if claims.len() == 2)
    );
    for (name, count) in [("a", 0), ("b", 2), ("b", 0)] {
        let release = BoardCommand::Release {
            agent: id(name),
            resources: keys(&[held, free]),
        };
        assert_eq!(
            owner.apply(release, 181).unwrap(),
            BoardReply::Released { count }
        );
    }
}

fn status(store: &BoardStore, now: i64) -> (Vec<BoardClaim>, Vec<BoardClaim>) {
    let BoardReply::Status {
        claims,
        stale_claims,
        ..
    } = store.apply(BoardCommand::Status, now).unwrap()
    else {
        panic!("expected status")
    };
    (claims, stale_claims)
}

fn reap(store: &BoardStore, name: &str, resources: &[&str], now: i64) -> Vec<BoardClaim> {
    let cmd = BoardCommand::Reap {
        agent: id(name),
        resources: keys(resources),
    };
    let BoardReply::Reaped { claims } = store.apply(cmd, now).unwrap() else {
        panic!("expected reaped claims")
    };
    claims
}

#[test]
fn expired_claims_are_stale_until_reclaimed_or_reaped() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "holder");
    join(&store, "next");
    let key = "apply:example";
    let short = BoardCommand::Claim {
        agent: id("holder"),
        resources: keys(&[key, "tracker"]),
        ttl_secs: 1,
        note: "apply run".into(),
    };
    assert!(matches!(
        store.apply(short, 100).unwrap(),
        BoardReply::Claimed { .. }
    ));

    let (live, stale) = status(&store, 100);
    assert_eq!(live.len(), 2);
    assert!(stale.is_empty());
    let (live, stale) = status(&store, 101);
    assert!(live.is_empty());
    assert_eq!(
        stale
            .iter()
            .map(|row| (row.resource.as_str(), row.agent.as_str(), row.expires_at))
            .collect::<Vec<_>>(),
        [(key, "holder", 101), ("tracker", "holder", 101)]
    );

    // Expiry frees the key without a manual delete.
    assert!(
        matches!(store.apply(claim("next", &[key]), 102).unwrap(), BoardReply::Claimed { claims } if claims[0].agent == id("next"))
    );
    let (live, stale) = status(&store, 102);
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].agent, id("next"));
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].resource.as_str(), "tracker");

    // Reaping deletes only the expired row it names, once.
    let reaped = reap(&store, "next", &[key, "tracker"], 103);
    assert_eq!(reaped.len(), 1);
    assert_eq!(reaped[0].resource.as_str(), "tracker");
    assert_eq!(reaped[0].agent, id("holder"));
    assert!(reap(&store, "next", &[key, "tracker"], 103).is_empty());
    let (live, stale) = status(&store, 103);
    assert_eq!(live.len(), 1);
    assert!(stale.is_empty());
}

#[test]
fn reap_never_deletes_a_live_claim() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "holder");
    join(&store, "other");
    let key = "db:hunt.db";
    let BoardReply::Claimed { claims } = store.apply(claim("holder", &[key]), 100).unwrap() else {
        panic!("expected claim")
    };
    // The holder was seen at 100 and its lease runs to 160.
    for (name, now) in [("other", 101), ("holder", 130), ("other", 159)] {
        assert!(reap(&store, name, &[key], now).is_empty());
    }
    let (live, stale) = status(&store, 159);
    assert_eq!(live, claims);
    assert!(stale.is_empty());
    assert!(
        matches!(store.apply(claim("other", &[key]), 159).unwrap(), BoardReply::ClaimDenied { held } if held == claims)
    );
    assert!(matches!(
        store.apply(
            BoardCommand::Reap {
                agent: id("ghost"),
                resources: keys(&[key]),
            },
            200
        ),
        Err(StoreError::Board(BoardError::UnknownAgent))
    ));
    assert_eq!(status(&store, 200).1, claims);
}

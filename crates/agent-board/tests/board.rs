#![forbid(unsafe_code)]

use std::path::PathBuf;

use agent_board::{
    project_narrator_view, render_narrator_html, AgentId, AgentState, ArtifactKind, BoardAgent,
    BoardClaim, BoardCommand, BoardEdge, BoardError, BoardMessage, BoardReply, ChannelOp,
    CoordinatorPlan, CoordinatorPlanGoal, CoordinatorPlanThread, GroupId, GroupStatus, MessageKind,
    NarratorAttentionKind, NarratorWorkstreamState, ResourceKey, Seq, StallKind, TaskId,
    TaskPriority, TaskStatus, Topic, WorkspaceMode,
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
    join_as(store, name, AgentState::Active, 100);
}

#[test]
fn set_state_parks_without_rewriting_the_roster_row() {
    let dir = BoardDir::new();
    let store = dir.open();
    store
        .apply(
            BoardCommand::Join {
                agent: id("worker"),
                harness: "claude".into(),
                role: "review".into(),
                state: AgentState::Active,
                model: Some("opus".into()),
                workspace_mode: Some(WorkspaceMode::Branch),
                workspace_path: Some("/tmp/wt".into()),
                spawned_by: None,
                fork_from: None,
                parked_on: None,
            },
            10,
        )
        .unwrap();
    let BoardReply::Joined { agents, .. } = store
        .apply(
            BoardCommand::SetState {
                agent: id("worker"),
                state: AgentState::Waiting,
                parked_on: Some(Seq::try_from(4).unwrap()),
            },
            11,
        )
        .unwrap()
    else {
        panic!("expected joined")
    };
    let agent = agents
        .iter()
        .find(|a| a.agent.as_str() == "worker")
        .unwrap();
    assert_eq!(agent.state, AgentState::Waiting);
    assert_eq!(agent.harness, "claude");
    assert_eq!(agent.role, "review");
    assert_eq!(agent.model.as_deref(), Some("opus"));
    assert_eq!(agent.workspace_mode, WorkspaceMode::Branch);
    assert_eq!(agent.parked_on.map(Seq::get), Some(4));
    assert!(matches!(
        store.apply(
            BoardCommand::SetState {
                agent: id("missing"),
                state: AgentState::Waiting,
                parked_on: None,
            },
            12,
        ),
        Err(StoreError::Board(BoardError::UnknownAgent))
    ));
}

fn join_as(store: &BoardStore, name: &str, state: AgentState, now: i64) {
    let cmd = BoardCommand::Join {
        agent: id(name),
        harness: "shell".into(),
        role: "worker".into(),
        state,
        model: None,
        workspace_mode: None,
        workspace_path: None,
        spawned_by: None,
        fork_from: None,
        parked_on: None,
    };
    assert!(matches!(
        store.apply(cmd, now).unwrap(),
        BoardReply::Joined { .. }
    ));
}

fn post(from: &str, to: Option<&str>, topic: &str, body: &str, key: Option<&str>) -> BoardCommand {
    post_on(from, to, topic, body, key, None)
}

fn post_on(
    from: &str,
    to: Option<&str>,
    topic: &str,
    body: &str,
    key: Option<&str>,
    channel: Option<&str>,
) -> BoardCommand {
    BoardCommand::Post {
        from: id(from),
        topic: Topic::parse(topic).unwrap(),
        to: to.map(id),
        kind: MessageKind::Note,
        body: body.into(),
        dedupe_key: key.map(String::from),
        channel: channel.map(str::to_owned),
    }
}

fn channel_cmd(
    agent: &str,
    op: ChannelOp,
    channel: Option<&str>,
    member: Option<&str>,
) -> BoardCommand {
    BoardCommand::Channel {
        agent: id(agent),
        op,
        channel: channel.map(str::to_owned),
        topic: if op == ChannelOp::Create {
            Some("area work".into())
        } else {
            None
        },
        member: member.map(id),
    }
}

fn join_role(store: &BoardStore, name: &str, role: &str) {
    store
        .apply(
            BoardCommand::Join {
                agent: id(name),
                harness: "shell".into(),
                role: role.into(),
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

fn read_channel(agent: &str, channel: Option<&str>) -> BoardCommand {
    BoardCommand::Read {
        agent: id(agent),
        ack_through: None,
        topic: None,
        since: None,
        seqs: Vec::new(),
        mentions_only: false,
        limit: 50,
        channel: channel.map(str::to_owned),
    }
}

fn send(store: &BoardStore, cmd: BoardCommand) -> Seq {
    let BoardReply::Posted { seq, .. } = store.apply(cmd, 101).unwrap() else {
        panic!("expected posted sequence")
    };
    seq
}

fn read(ack_through: Option<Seq>, topic: Option<&str>) -> BoardCommand {
    BoardCommand::Read {
        agent: id("reader"),
        ack_through,
        topic: topic.map(|t| Topic::parse(t).unwrap()),
        since: None,
        seqs: Vec::new(),
        mentions_only: false,
        limit: 50,
        channel: None,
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

fn task(name: &str) -> TaskId {
    TaskId::parse(name).unwrap()
}

fn group(name: &str) -> GroupId {
    GroupId::parse(name).unwrap()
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
    let BoardReply::Graph { edges, .. } = store.apply(BoardCommand::Graph, 200).unwrap() else {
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

fn agents(store: &BoardStore, now: i64) -> Vec<BoardAgent> {
    let BoardReply::Status { agents, .. } = store.apply(BoardCommand::Status, now).unwrap() else {
        panic!("expected status")
    };
    agents
}

fn read_as(
    store: &BoardStore,
    name: &str,
    topic: Option<&str>,
    now: i64,
) -> (Vec<BoardMessage>, bool) {
    let cmd = BoardCommand::Read {
        agent: id(name),
        ack_through: None,
        topic: topic.map(|t| Topic::parse(t).unwrap()),
        since: None,
        seqs: Vec::new(),
        mentions_only: false,
        limit: 1,
        channel: None,
    };
    let BoardReply::Messages {
        messages,
        mentioned,
        ..
    } = store.apply(cmd, now).unwrap()
    else {
        panic!("expected inbox")
    };
    (messages, mentioned)
}

#[test]
fn brief_is_a_public_request_that_mentions_the_worker() {
    let dir = BoardDir::new();
    let store = dir.open();
    for name in ["lead", "verifier", "bystander"] {
        join(&store, name);
    }
    let brief = |worker: &str| BoardCommand::Brief {
        agent: id("lead"),
        worker: id(worker),
        role: "verify".into(),
        body: "run the full check".into(),
    };
    assert!(matches!(
        store.apply(brief("ghost"), 101),
        Err(StoreError::Board(BoardError::UnknownAgent))
    ));
    let BoardReply::Posted { seq, .. } = store.apply(brief("verifier"), 101).unwrap() else {
        panic!("expected posted brief")
    };

    let (messages, mentioned) = read_as(&store, "verifier", None, 102);
    assert!(mentioned);
    assert_eq!(messages.len(), 1);
    let message = &messages[0];
    assert_eq!(message.seq, seq);
    assert_eq!(message.from, id("lead"));
    assert_eq!(message.topic.as_str(), "brief");
    assert_eq!(message.to, None);
    assert_eq!(message.kind, MessageKind::Request);
    assert_eq!(message.body, "@verifier (verify): run the full check");

    // The bystander sees the same public brief, not a private message, and is not mentioned.
    let (seen, mentioned) = read_as(&store, "bystander", None, 102);
    assert_eq!(seen, messages);
    assert!(!mentioned);
    assert_eq!(
        edges(&store),
        [BoardEdge {
            from: id("lead"),
            to: id("verifier"),
            count: 1,
            last_seq: seq,
        }]
    );
}

#[test]
fn waiting_agent_sees_a_later_mention_and_keeps_its_claims() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "lead");
    join(&store, "verifier");
    let BoardReply::Claimed { claims } = store
        .apply(claim("verifier", &["task:check"]), 100)
        .unwrap()
    else {
        panic!("expected claim")
    };
    join_as(&store, "verifier", AgentState::Waiting, 110);
    let roster = agents(&store, 110);
    assert_eq!(roster[1].agent, id("verifier"));
    assert_eq!(roster[1].state, AgentState::Waiting);
    assert_eq!(roster[0].state, AgentState::Active);
    // Waiting neither releases nor renews: the lease still ends at 160.
    assert_eq!(status(&store, 159).0, claims);
    assert_eq!(claims[0].expires_at, 160);

    send(&store, post("lead", None, "work", "no names here", None));
    let (messages, mentioned) = read_as(&store, "verifier", None, 120);
    assert_eq!(messages.len(), 1);
    assert!(!mentioned);

    // A private note to someone else that names the verifier is invisible to it.
    send(
        &store,
        post("verifier", Some("lead"), "work", "self note", None),
    );
    join(&store, "other");
    send(
        &store,
        post("lead", Some("other"), "work", "@verifier is slow", None),
    );
    assert!(!read_as(&store, "verifier", None, 121).1);

    // A mention beyond the returned page, and outside a topic filter, still counts.
    let mention = send(
        &store,
        post("lead", None, "review", "@verifier wake up", None),
    );
    let (page, mentioned) = read_as(&store, "verifier", Some("work"), 122);
    assert!(mentioned);
    assert!(page.iter().all(|m| m.seq < mention));
    assert_eq!(agents(&store, 122)[2].state, AgentState::Waiting);

    // Acknowledging past the mention clears it; rejoining active is the client's move.
    let first = page[0].seq;
    let ack = |through| BoardCommand::Read {
        agent: id("verifier"),
        ack_through: Some(through),
        topic: None,
        since: None,
        seqs: Vec::new(),
        mentions_only: false,
        limit: 50,
        channel: None,
    };
    let BoardReply::Messages { mentioned, .. } = store.apply(ack(first), 123).unwrap() else {
        panic!("expected inbox")
    };
    assert!(mentioned);
    let BoardReply::Messages { mentioned, .. } = store.apply(ack(mention), 124).unwrap() else {
        panic!("expected inbox")
    };
    assert!(!mentioned);
    join_as(&store, "verifier", AgentState::Active, 125);
    assert_eq!(agents(&store, 125)[2].state, AgentState::Active);
    assert_eq!(status(&store, 125).0, claims);
}

#[test]
fn cursor_reads_page_without_moving_the_stored_cursor() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "writer");
    join(&store, "reader");
    let first = send(&store, post("writer", None, "work", "one", None));
    let second = send(&store, post("writer", None, "work", "two", None));
    let third = send(&store, post("writer", None, "work", "three", None));
    let since = |cursor: Option<Seq>| BoardCommand::Read {
        agent: id("reader"),
        ack_through: None,
        topic: None,
        since: cursor,
        seqs: Vec::new(),
        mentions_only: false,
        limit: 50,
        channel: None,
    };
    let BoardReply::Messages { messages, head, .. } = store.apply(since(Some(first)), 110).unwrap()
    else {
        panic!("expected page")
    };
    assert_eq!(
        messages.iter().map(|m| m.seq).collect::<Vec<_>>(),
        [second, third]
    );
    assert_eq!(head, Some(third));
    // `since` does not acknowledge, so a cursor read still returns the first message.
    assert_eq!(inbox(&store, read(None, None))[0].seq, first);
    let BoardReply::Messages { messages, head, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("reader"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: vec![third, first],
                mentions_only: false,
                limit: 50,
                channel: None,
            },
            111,
        )
        .unwrap()
    else {
        panic!("expected random access")
    };
    assert_eq!(
        messages.iter().map(|m| m.seq).collect::<Vec<_>>(),
        [third, first]
    );
    assert_eq!(head, Some(third));
    let reader = agents(&store, 112)
        .into_iter()
        .find(|agent| agent.agent.as_str() == "reader")
        .expect("reader");
    assert_eq!(reader.last_read_seq, Some(third));
    // Random access records the highest returned sequence, not the inbox cursor.
    assert_eq!(inbox(&store, read(None, None))[0].seq, first);
}

#[test]
fn a_failed_read_writes_neither_cursor_nor_last_read_seq() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "writer");
    join(&store, "reader");
    let first = send(&store, post("writer", None, "work", "one", None));
    let missing = Seq::try_from(first.get() + 1).unwrap();
    assert!(matches!(
        store.apply(
            BoardCommand::Read {
                agent: id("reader"),
                ack_through: Some(missing),
                topic: None,
                since: None,
                seqs: Vec::new(),
                mentions_only: false,
                limit: 50,
                channel: None,
            },
            110,
        ),
        Err(StoreError::Board(BoardError::Invalid("ack_through")))
    ));
    let reader = agents(&store, 111)
        .into_iter()
        .find(|agent| agent.agent.as_str() == "reader")
        .expect("reader");
    assert_eq!(reader.last_read_seq, None);
    assert_eq!(inbox(&store, read(None, None))[0].seq, first);
}

#[test]
fn seqs_honors_limit_and_mentions_only() {
    let dir = BoardDir::new();
    let store = dir.open();
    for name in ["writer", "reader"] {
        join(&store, name);
    }
    let quiet = send(&store, post("writer", None, "work", "quiet", None));
    let named = send(&store, post("writer", None, "work", "@reader look", None));
    let BoardReply::Messages { messages, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("reader"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: vec![quiet, named],
                mentions_only: true,
                limit: 1,
                channel: None,
            },
            110,
        )
        .unwrap()
    else {
        panic!("expected filtered random access")
    };
    assert_eq!(
        messages
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        [named]
    );
}

#[test]
fn stopped_reader_wakes_when_an_unacknowledged_mention_is_still_unread() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "lead");
    join_as(&store, "worker", AgentState::Stopped, 100);
    send(&store, post("lead", None, "work", "@worker go", None));
    assert_eq!(agents(&store, 101)[1].state, AgentState::Active);
    join_as(&store, "worker", AgentState::Stopped, 102);
    assert_eq!(agents(&store, 102)[1].state, AgentState::Stopped);
    let BoardReply::Messages { mentioned, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("worker"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: Vec::new(),
                mentions_only: false,
                limit: 50,
                channel: None,
            },
            103,
        )
        .unwrap()
    else {
        panic!("expected inbox")
    };
    assert!(mentioned);
    assert_eq!(agents(&store, 103)[1].state, AgentState::Active);
}

#[test]
fn mentions_only_returns_indexed_mentions_including_all() {
    let dir = BoardDir::new();
    let store = dir.open();
    for name in ["writer", "reader", "other"] {
        join(&store, name);
    }
    send(&store, post("writer", None, "work", "quiet", None));
    let named = send(&store, post("writer", None, "work", "@reader look", None));
    let broadcast = send(&store, post("writer", None, "work", "@all decide", None));
    let directed = send(
        &store,
        post("writer", Some("reader"), "work", "for you", None),
    );
    let BoardReply::Messages { messages, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("reader"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: Vec::new(),
                mentions_only: true,
                limit: 50,
                channel: None,
            },
            110,
        )
        .unwrap()
    else {
        panic!("expected mentions")
    };
    assert_eq!(
        messages.iter().map(|m| m.seq).collect::<Vec<_>>(),
        [named, broadcast, directed]
    );
}

#[test]
fn stopped_wakes_on_mention_and_killed_is_terminal() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "lead");
    join_as(&store, "worker", AgentState::Stopped, 100);
    assert_eq!(agents(&store, 100)[1].state, AgentState::Stopped);
    send(&store, post("lead", None, "work", "quiet", None));
    assert_eq!(agents(&store, 101)[1].state, AgentState::Stopped);
    send(&store, post("lead", None, "work", "@worker go", None));
    assert_eq!(agents(&store, 102)[1].state, AgentState::Active);

    let killed = store
        .apply(
            BoardCommand::Kill {
                authority: agent_board::MemberAuthority::parse(None),
                target: id("worker"),
            },
            103,
        )
        .unwrap();
    assert!(matches!(killed, BoardReply::Killed { .. }));
    assert_eq!(agents(&store, 103)[1].state, AgentState::Killed);
    assert!(matches!(
        store.apply(
            BoardCommand::Join {
                agent: id("worker"),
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
            104,
        ),
        Err(StoreError::Board(BoardError::Killed))
    ));
    assert!(matches!(
        store.apply(post("worker", None, "work", "no", None), 105),
        Err(StoreError::Board(BoardError::Killed))
    ));
}

#[test]
fn kill_and_set_model_require_the_owner_or_coordinator() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "lead");
    store
        .apply(
            BoardCommand::Join {
                agent: id("helper"),
                harness: "shell".into(),
                role: "worker".into(),
                state: AgentState::Active,
                model: Some("fast".into()),
                workspace_mode: Some(WorkspaceMode::Branch),
                workspace_path: Some("/work/helper".into()),
                spawned_by: Some(id("lead")),
                fork_from: None,
                parked_on: None,
            },
            100,
        )
        .unwrap();
    let stranger = agent_board::MemberAuthority::parse(Some(id("stranger")));
    assert!(matches!(
        store.apply(
            BoardCommand::SetModel {
                authority: stranger.clone(),
                target: id("helper"),
                model: "other".into(),
            },
            101,
        ),
        Err(StoreError::Board(BoardError::NotAuthorized))
    ));
    store
        .apply(
            BoardCommand::SetModel {
                authority: agent_board::MemberAuthority::parse(Some(id("lead"))),
                target: id("helper"),
                model: "careful".into(),
            },
            102,
        )
        .unwrap();
    assert_eq!(agents(&store, 102)[0].model.as_deref(), Some("careful"));
    assert_eq!(agents(&store, 102)[0].workspace_mode, WorkspaceMode::Branch);
    store
        .apply(
            BoardCommand::Kill {
                authority: agent_board::MemberAuthority::parse(None),
                target: id("helper"),
            },
            103,
        )
        .unwrap();
    assert_eq!(agents(&store, 103)[0].state, AgentState::Killed);

    let BoardReply::TitleSet { title, .. } = store
        .apply(
            BoardCommand::SetTitle {
                title: "parser rewrite".into(),
            },
            104,
        )
        .unwrap()
    else {
        panic!("expected title")
    };
    assert_eq!(title, "parser rewrite");
    let BoardReply::Status { title, head, .. } = store.apply(BoardCommand::Status, 105).unwrap()
    else {
        panic!("expected status")
    };
    assert_eq!(title.as_deref(), Some("parser rewrite"));
    assert!(head.is_none());
}

#[test]
fn join_state_defaults_to_active_on_the_wire() {
    let cmd: BoardCommand = serde_json::from_value(serde_json::json!({
        "action": "join", "agent": "a", "harness": "h", "role": "r"
    }))
    .unwrap();
    assert!(matches!(
        cmd,
        BoardCommand::Join {
            state: AgentState::Active,
            ..
        }
    ));
    assert!(serde_json::from_value::<BoardCommand>(serde_json::json!({
        "action": "join", "agent": "a", "harness": "h", "role": "r", "state": "asleep"
    }))
    .is_err());
}

fn tasks(store: &BoardStore, now: i64) -> Vec<agent_board::Task> {
    let BoardReply::Tasks { tasks } = store.apply(BoardCommand::Tasks, now).unwrap() else {
        panic!("expected tasks")
    };
    tasks
}

#[test]
fn task_dag_rejects_cycles_and_unblocks_when_prerequisites_finish() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "alpha");
    join(&store, "beta");
    store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("alpha"),
                id: task("root"),
                title: "root".into(),
                group: None,
                owner: Some(id("alpha")),
                status: TaskStatus::InProgress,
                depends_on: Vec::new(),
                priority: TaskPriority::default(),
                claimed_resources: keys(&["src/lib.rs"]),
            },
            2,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("alpha"),
                id: task("child"),
                title: "child".into(),
                group: None,
                owner: Some(id("beta")),
                status: TaskStatus::Pending,
                depends_on: vec![task("root")],
                priority: TaskPriority::new(10).unwrap(),
                claimed_resources: Vec::new(),
            },
            3,
        )
        .unwrap();
    let blocked = tasks(&store, 4);
    let child = blocked
        .iter()
        .find(|task| task.id.as_str() == "child")
        .unwrap();
    assert_eq!(child.status, TaskStatus::Blocked);
    let err = store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("alpha"),
                id: task("root"),
                title: "root".into(),
                group: None,
                owner: Some(id("alpha")),
                status: TaskStatus::InProgress,
                depends_on: vec![task("child")],
                priority: TaskPriority::default(),
                claimed_resources: Vec::new(),
            },
            5,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Board(BoardError::TaskCycle)));
    let BoardReply::TaskSaved {
        task: saved,
        unblocked,
    } = store
        .apply(
            BoardCommand::SetTaskStatus {
                agent: id("alpha"),
                id: task("root"),
                status: TaskStatus::Done,
            },
            6,
        )
        .unwrap()
    else {
        panic!("expected task saved")
    };
    assert_eq!(saved.status, TaskStatus::Done);
    assert_eq!(unblocked, vec![task("child")]);
    let after = tasks(&store, 7);
    let child = after
        .iter()
        .find(|task| task.id.as_str() == "child")
        .unwrap();
    assert_eq!(child.status, TaskStatus::Pending);
    store.apply(claim("alpha", &["src/lib.rs"]), 8).unwrap();
    let BoardReply::Graph {
        edges: _,
        tasks: dag,
        claims,
    } = store.apply(BoardCommand::Graph, 9).unwrap()
    else {
        panic!("expected graph")
    };
    assert_eq!(dag.len(), 1);
    // `from` waits on `to`: the child cannot leave Blocked until root is Done.
    assert_eq!(dag[0].from.as_str(), "child");
    assert_eq!(dag[0].to.as_str(), "root");
    assert_eq!(claims.len(), 1);
}

#[test]
fn overview_keeps_goal_ordered_groups_and_artifact_timeline() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "alpha");
    store
        .apply(
            BoardCommand::SetGoal {
                agent: id("alpha"),
                goal: Some("ship the parser".into()),
            },
            1,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertGroup {
                agent: id("alpha"),
                id: group("later"),
                title: "later".into(),
                position: 2,
                status: GroupStatus::Pending,
                owner: None,
                summary: String::new(),
            },
            2,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertGroup {
                agent: id("alpha"),
                id: group("first"),
                title: "first".into(),
                position: 1,
                status: GroupStatus::Active,
                owner: Some(id("alpha")),
                summary: "parsing".into(),
            },
            3,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::AddArtifact {
                agent: id("alpha"),
                id: "shot-1".into(),
                kind: ArtifactKind::Screenshot,
                title: "pane".into(),
                target: "artifacts/pane.png".into(),
                task: None,
                group: Some(group("first")),
            },
            4,
        )
        .unwrap();
    let BoardReply::Overview { overview } = store.apply(BoardCommand::Overview, 5).unwrap() else {
        panic!("expected overview")
    };
    assert_eq!(overview.goal.as_deref(), Some("ship the parser"));
    assert_eq!(overview.groups[0].id.as_str(), "first");
    assert_eq!(overview.groups[1].id.as_str(), "later");
    assert_eq!(overview.artifacts.len(), 1);
    assert_eq!(overview.artifacts[0].kind, ArtifactKind::Screenshot);
    assert_eq!(overview.artifacts[0].created_at, 4);
    assert!(overview.plan.is_none());
}

fn sample_plan() -> CoordinatorPlan {
    let mut tasks = std::collections::BTreeMap::new();
    tasks.insert("auditor".into(), "Audit split panes".into());
    CoordinatorPlan {
        goal: CoordinatorPlanGoal {
            title: "Fix split pane layouts".into(),
            line: "Audit, fix, then verify.".into(),
        },
        tasks,
        threads: vec![CoordinatorPlanThread {
            id: "t-split".into(),
            title: "Split pane cards".into(),
            goal: "Panes share one card.".into(),
            tasks: vec!["auditor".into()],
        }],
    }
}

#[test]
fn overview_falls_back_to_the_coordinator_plan_until_board_facts_win() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "alpha");
    let plan = sample_plan();
    let BoardReply::Overview { overview } = store
        .apply(
            BoardCommand::SetPlan {
                agent: id("alpha"),
                plan: Some(plan.clone()),
            },
            1,
        )
        .unwrap()
    else {
        panic!("expected overview")
    };
    assert!(overview.goal.is_none());
    assert_eq!(overview.plan.as_ref(), Some(&plan));
    let view = project_narrator_view(&overview, &[], &[], &[], &[], None, 1);
    assert_eq!(view.headline, "Audit, fix, then verify.");

    store
        .apply(
            BoardCommand::SetGoal {
                agent: id("alpha"),
                goal: Some("ship the parser".into()),
            },
            2,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertGroup {
                agent: id("alpha"),
                id: group("parse"),
                title: "Parse".into(),
                position: 1,
                status: GroupStatus::Active,
                owner: Some(id("alpha")),
                summary: "parsing".into(),
            },
            3,
        )
        .unwrap();
    let BoardReply::Overview { overview } = store.apply(BoardCommand::Overview, 4).unwrap() else {
        panic!("expected overview")
    };
    assert_eq!(overview.goal.as_deref(), Some("ship the parser"));
    assert_eq!(overview.groups[0].id.as_str(), "parse");
    assert_eq!(overview.plan.as_ref(), Some(&plan));
    let view = project_narrator_view(&overview, &[], &[], &[], &[], None, 4);
    assert_eq!(view.headline, "ship the parser; phase: Parse");

    let err = store
        .apply(
            BoardCommand::SetPlan {
                agent: id("alpha"),
                plan: Some(CoordinatorPlan {
                    goal: CoordinatorPlanGoal {
                        title: String::new(),
                        line: String::new(),
                    },
                    tasks: Default::default(),
                    threads: Vec::new(),
                }),
            },
            5,
        )
        .unwrap_err();
    assert!(matches!(
        err,
        StoreError::Board(BoardError::Invalid("title"))
    ));
    let BoardReply::Overview { overview } = store.apply(BoardCommand::Overview, 6).unwrap() else {
        panic!("expected overview")
    };
    assert_eq!(overview.plan.as_ref(), Some(&plan));

    store
        .apply(
            BoardCommand::SetPlan {
                agent: id("alpha"),
                plan: None,
            },
            7,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::SetGoal {
                agent: id("alpha"),
                goal: None,
            },
            8,
        )
        .unwrap();
    let BoardReply::Overview { overview } = store.apply(BoardCommand::Overview, 9).unwrap() else {
        panic!("expected overview")
    };
    assert!(overview.plan.is_none());
    assert!(overview.goal.is_none());
    let view = project_narrator_view(&overview, &[], &[], &[], &[], None, 9);
    assert_eq!(view.headline, "No goal set.");
}

#[test]
fn narrator_view_export_does_not_write_an_empty_board() {
    let dir = BoardDir::new();
    let store = dir.open();
    let BoardReply::Export {
        overview,
        tasks,
        stale_claims,
        head,
        ..
    } = store.apply(BoardCommand::Export, 1).unwrap()
    else {
        panic!("expected export")
    };
    let view = project_narrator_view(&overview, &tasks, &stale_claims, &[], &[], head, 1);
    assert_eq!(view.headline, "No goal set.");
    assert!(view.attention.is_empty());
    assert!(view.workstreams.is_empty());
    assert!(view.milestones.is_empty());
    assert!(view.risks.is_empty());
    assert!(view.threads.is_empty());
    assert!(view.now.is_empty());
    assert!(view.feedback_ack.is_none());
    let json = serde_json::to_value(&view).unwrap();
    assert!(json.get("feedback_ack").is_none());
    let html = render_narrator_html(&view);
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.len() < 48 * 1024);
    let BoardReply::Export {
        overview: after,
        head: after_head,
        ..
    } = store.apply(BoardCommand::Export, 2).unwrap()
    else {
        panic!("expected export")
    };
    assert_eq!(after, overview);
    assert_eq!(after_head, head);
}

#[test]
fn narrator_view_reads_goal_groups_failed_tasks_and_stale_claims() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "alpha");
    join(&store, "beta");
    store
        .apply(
            BoardCommand::SetGoal {
                agent: id("alpha"),
                goal: Some("ship the parser".into()),
            },
            1,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertGroup {
                agent: id("alpha"),
                id: group("parse"),
                title: "Parse".into(),
                position: 1,
                status: GroupStatus::Active,
                owner: Some(id("alpha")),
                summary: "parsing".into(),
            },
            2,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertGroup {
                agent: id("alpha"),
                id: group("later"),
                title: "Later".into(),
                position: 2,
                status: GroupStatus::Pending,
                owner: None,
                summary: String::new(),
            },
            3,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("alpha"),
                id: task("broken"),
                title: "Broken parse".into(),
                group: None,
                owner: Some(id("alpha")),
                status: TaskStatus::Failed,
                depends_on: Vec::new(),
                priority: TaskPriority::default(),
                claimed_resources: Vec::new(),
            },
            4,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("beta"),
                id: task("wait"),
                title: "Wait on schema".into(),
                group: None,
                owner: Some(id("beta")),
                status: TaskStatus::Blocked,
                depends_on: Vec::new(),
                priority: TaskPriority::default(),
                claimed_resources: Vec::new(),
            },
            5,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::Claim {
                agent: id("alpha"),
                resources: keys(&["path:src/lib.rs"]),
                ttl_secs: 1,
                note: "editing".into(),
            },
            6,
        )
        .unwrap();
    let BoardReply::Export {
        overview,
        tasks,
        stale_claims,
        head,
        ..
    } = store.apply(BoardCommand::Export, 8).unwrap()
    else {
        panic!("expected export")
    };
    assert_eq!(stale_claims.len(), 1);
    let view = project_narrator_view(&overview, &tasks, &stale_claims, &[], &[], head, 8);
    assert_eq!(view.headline, "ship the parser; phase: Parse");
    let phase = view.phase.expect("phase");
    assert_eq!(phase.label, "Parse");
    assert_eq!(phase.index, 1);
    assert_eq!(phase.total, 2);
    assert_eq!(view.workstreams.len(), 1);
    assert_eq!(view.workstreams[0].state, NarratorWorkstreamState::Active);
    assert_eq!(view.workstreams[0].owners[0].as_str(), "alpha");
    assert_eq!(view.attention[0].kind, NarratorAttentionKind::Failure);
    assert!(view
        .attention
        .iter()
        .skip(1)
        .all(|item| item.kind == NarratorAttentionKind::Stuck));
    assert!(view
        .attention
        .iter()
        .all(|item| item.kind != NarratorAttentionKind::Quota));
    let BoardReply::Export {
        overview: after, ..
    } = store.apply(BoardCommand::Export, 9).unwrap()
    else {
        panic!("expected export")
    };
    assert_eq!(after.goal, overview.goal);
}

#[test]
fn narrator_view_reads_milestones_risks_roster_and_coordinator_feedback() {
    let dir = BoardDir::new();
    let store = dir.open();
    join_role(&store, "lead", "coordinator");
    join(&store, "alpha");
    join(&store, "beta");
    store
        .apply(
            BoardCommand::SetGoal {
                agent: id("alpha"),
                goal: Some("ship the parser".into()),
            },
            1,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertGroup {
                agent: id("alpha"),
                id: group("parse"),
                title: "Parse".into(),
                position: 1,
                status: GroupStatus::Active,
                owner: Some(id("alpha")),
                summary: "parsing".into(),
            },
            2,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertGroup {
                agent: id("beta"),
                id: group("ship"),
                title: "Ship".into(),
                position: 2,
                status: GroupStatus::Done,
                owner: Some(id("beta")),
                summary: "landed".into(),
            },
            3,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertGroup {
                agent: id("alpha"),
                id: group("orphan"),
                title: "Orphan done".into(),
                position: 3,
                status: GroupStatus::Done,
                owner: None,
                summary: String::new(),
            },
            4,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertGroup {
                agent: id("beta"),
                id: group("hold"),
                title: "Hold".into(),
                position: 4,
                status: GroupStatus::Blocked,
                owner: Some(id("beta")),
                summary: "waiting".into(),
            },
            5,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("alpha"),
                id: task("done"),
                title: "Landed parse".into(),
                group: None,
                owner: Some(id("alpha")),
                status: TaskStatus::Done,
                depends_on: Vec::new(),
                priority: TaskPriority::default(),
                claimed_resources: Vec::new(),
            },
            6,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("alpha"),
                id: task("unowned"),
                title: "Unowned done".into(),
                group: None,
                owner: None,
                status: TaskStatus::Done,
                depends_on: Vec::new(),
                priority: TaskPriority::default(),
                claimed_resources: Vec::new(),
            },
            7,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("alpha"),
                id: task("broken"),
                title: "Broken parse".into(),
                group: None,
                owner: Some(id("alpha")),
                status: TaskStatus::Failed,
                depends_on: Vec::new(),
                priority: TaskPriority::default(),
                claimed_resources: Vec::new(),
            },
            8,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("beta"),
                id: task("wait"),
                title: "Wait on schema".into(),
                group: None,
                owner: Some(id("beta")),
                status: TaskStatus::Blocked,
                depends_on: vec![task("broken")],
                priority: TaskPriority::default(),
                claimed_resources: Vec::new(),
            },
            9,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::Claim {
                agent: id("alpha"),
                resources: keys(&["path:src/lib.rs"]),
                ttl_secs: 1,
                note: "editing".into(),
            },
            10,
        )
        .unwrap();
    store
        .apply(
            post(
                "alpha",
                None,
                "work",
                "@narrator user feedback: worker copy",
                None,
            ),
            11,
        )
        .unwrap();
    store
        .apply(
            post(
                "lead",
                None,
                "work",
                "@narrator user feedback (default): Switched to a kanban",
                None,
            ),
            12,
        )
        .unwrap();
    store
        .apply(
            BoardCommand::Kill {
                authority: agent_board::MemberAuthority::parse(None),
                target: id("beta"),
            },
            13,
        )
        .unwrap();
    let BoardReply::Export {
        overview,
        tasks,
        stale_claims,
        agents,
        messages,
        head,
        ..
    } = store.apply(BoardCommand::Export, 14).unwrap()
    else {
        panic!("expected export")
    };
    let view = project_narrator_view(
        &overview,
        &tasks,
        &stale_claims,
        &agents,
        &messages,
        head,
        14,
    );
    assert!(view
        .milestones
        .iter()
        .any(|item| item.text.contains("Landed parse")));
    assert!(view
        .milestones
        .iter()
        .any(|item| item.text.contains("Ship")));
    assert!(view
        .milestones
        .iter()
        .all(|item| !item.text.contains("Unowned") && !item.text.contains("Orphan")));
    assert!(view
        .risks
        .iter()
        .any(|item| item.text.contains("Broken parse")));
    assert!(view
        .risks
        .iter()
        .any(|item| item.text.contains("Wait on schema")));
    assert!(view.risks.iter().any(|item| item.text.contains("Hold")));
    assert!(view
        .risks
        .iter()
        .any(|item| item.text.contains("stale claim")));
    let workstream_ids: Vec<_> = view
        .workstreams
        .iter()
        .map(|item| item.id.clone())
        .collect();
    let grouped: Vec<_> = view
        .threads
        .iter()
        .flat_map(|thread| thread.workstreams.iter().cloned())
        .collect();
    assert_eq!(grouped.len(), workstream_ids.len());
    for id in &workstream_ids {
        assert_eq!(grouped.iter().filter(|item| *item == id).count(), 1);
    }
    assert!(view.attention.iter().all(|item| item
        .short
        .as_ref()
        .is_some_and(|short| !short.title.is_empty())));
    assert!(view.workstreams.iter().all(|item| item
        .short
        .as_ref()
        .is_some_and(|short| !short.line.is_empty())));
    assert!(view.now.contains_key("lead"));
    assert!(view.now.contains_key("alpha"));
    assert_eq!(view.now.get("beta").map(String::as_str), Some("Retired"));
    let ack = view.feedback_ack.as_ref().expect("feedback ack");
    assert_eq!(ack.text, "Switched to a kanban");
    assert!(ack.through_seq.is_some());
    let html = render_narrator_html(&view);
    assert!(html.contains("Switched to a kanban"));
    let BoardReply::Export {
        overview: after,
        head: after_head,
        ..
    } = store.apply(BoardCommand::Export, 15).unwrap()
    else {
        panic!("expected export")
    };
    assert_eq!(after, overview);
    assert_eq!(after_head, head);
}

#[test]
fn stall_monitor_names_the_member_who_can_unstick_progress() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "alpha");
    store.apply(claim("alpha", &["src/lib.rs"]), 1).unwrap();
    let BoardReply::Stall { report } = store
        .apply(
            BoardCommand::CheckStall {
                silence_secs: 30,
                mention_secs: 30,
            },
            1_000,
        )
        .unwrap()
    else {
        panic!("expected stall")
    };
    assert_eq!(report.stale_claims.len(), 1);
    let recommendation = report.recommendation.expect("recommendation");
    assert_eq!(recommendation.kind, StallKind::StaleClaim);
    assert_eq!(recommendation.member.as_str(), "alpha");

    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "alpha");
    join(&store, "beta");
    send(
        &store,
        post("alpha", None, "work", "beta please look @beta", None),
    );
    let BoardReply::Stall { report } = store
        .apply(
            BoardCommand::CheckStall {
                silence_secs: 3_600,
                mention_secs: 1,
            },
            1_000,
        )
        .unwrap()
    else {
        panic!("expected stall")
    };
    assert_eq!(report.unacked_mentions.len(), 1);
    let recommendation = report.recommendation.expect("recommendation");
    assert_eq!(recommendation.kind, StallKind::UnackedMention);
    assert_eq!(recommendation.member.as_str(), "beta");

    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "alpha");
    store
        .apply(
            BoardCommand::UpsertTask {
                agent: id("alpha"),
                id: task("ready"),
                title: "ready".into(),
                group: None,
                owner: None,
                status: TaskStatus::Pending,
                depends_on: Vec::new(),
                priority: TaskPriority::default(),
                claimed_resources: Vec::new(),
            },
            100,
        )
        .unwrap();
    let BoardReply::Stall { report } = store
        .apply(
            BoardCommand::CheckStall {
                silence_secs: 3_600,
                mention_secs: 3_600,
            },
            100,
        )
        .unwrap()
    else {
        panic!("expected stall")
    };
    assert_eq!(report.ready_blocked.len(), 1);
    let recommendation = report.recommendation.expect("recommendation");
    assert_eq!(recommendation.kind, StallKind::ReadyBlocked);
    assert_eq!(recommendation.member.as_str(), "alpha");

    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "alpha");
    let BoardReply::Stall { report } = store
        .apply(
            BoardCommand::CheckStall {
                silence_secs: 5,
                mention_secs: 5,
            },
            200,
        )
        .unwrap()
    else {
        panic!("expected stall")
    };
    assert!(report.silent);
    assert_eq!(
        report.recommendation.expect("recommendation").kind,
        StallKind::Silence
    );
}

const FUTURE_MIGRATION: &str = "m29991231_000001_future_feature";

fn record_future_migration(path: &std::path::Path) {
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
            version: Set(FUTURE_MIGRATION.to_owned()),
            applied_at: Set(0),
        }
        .insert(&db)
        .await
        .expect("record future migration");
    });
}

fn delete_migration(path: &std::path::Path, version: &str) {
    use sea_orm::{ColumnTrait, ConnectOptions, Database, EntityTrait, QueryFilter};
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
        seaql_migrations::Entity::delete_many()
            .filter(seaql_migrations::Column::Version.eq(version))
            .exec(&db)
            .await
            .expect("delete migration row");
    });
}

fn applied_versions(path: &std::path::Path) -> Vec<String> {
    use sea_orm::{ConnectOptions, Database, EntityTrait, QueryOrder};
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
        seaql_migrations::Entity::find()
            .order_by_asc(seaql_migrations::Column::Version)
            .all(&db)
            .await
            .expect("read migrations")
            .into_iter()
            .map(|row| row.version)
            .collect()
    })
}

#[test]
fn newer_board_schema_is_refused_without_rewriting_the_file() {
    let dir = BoardDir::new();
    let path = dir.0.join("board.db");
    drop(dir.open());
    record_future_migration(&path);

    match BoardStore::open(&path) {
        Err(StoreError::SchemaNewerThanBinary { unknown }) => {
            assert_eq!(unknown, vec![FUTURE_MIGRATION.to_owned()]);
            let message = StoreError::SchemaNewerThanBinary {
                unknown: unknown.clone(),
            }
            .to_string();
            assert!(message.contains("database schema is newer than this binary"));
            assert!(message.contains(FUTURE_MIGRATION));
            assert!(message.contains("rebuild from current main"));
            assert!(!message.contains("migration file is missing"));
        }
        other => panic!("expected SchemaNewerThanBinary, got {other:?}"),
    }

    let versions = applied_versions(&path);
    assert!(
        versions.iter().any(|version| version == FUTURE_MIGRATION),
        "unknown migration row was rewritten: {versions:?}"
    );
    match BoardStore::open(&path) {
        Err(StoreError::SchemaNewerThanBinary { unknown }) => {
            assert_eq!(unknown, vec![FUTURE_MIGRATION.to_owned()]);
        }
        other => panic!("second open rewrote the schema: {other:?}"),
    }
}

#[test]
fn current_board_schema_still_opens_and_applies_known_migrations() {
    let dir = BoardDir::new();
    let path = dir.0.join("board.db");
    drop(dir.open());
    let known = applied_versions(&path);
    assert!(!known.is_empty(), "fresh board records its migrations");
    let pending = known.last().expect("at least one migration").clone();
    delete_migration(&path, &pending);
    assert!(
        !applied_versions(&path)
            .iter()
            .any(|version| version == &pending),
        "test fixture still lists {pending}"
    );

    BoardStore::open(&path).expect("current schema opens and applies known migrations");
    assert_eq!(applied_versions(&path), known);
}

#[test]
fn channels_gate_default_reads_and_keep_history_after_archive() {
    let dir = BoardDir::new();
    let store = dir.open();
    join_role(&store, "lead", "coordinator");
    join_role(&store, "parser", "worker");
    join_role(&store, "ui", "worker");
    join_role(&store, "voice", "narrator");

    let BoardReply::ChannelSaved { channel, .. } = store
        .apply(
            channel_cmd("lead", ChannelOp::Create, Some("parser"), None),
            110,
        )
        .unwrap()
    else {
        panic!("expected channel saved")
    };
    assert_eq!(channel.as_deref(), Some("parser"));
    store
        .apply(
            channel_cmd("lead", ChannelOp::Subscribe, Some("parser"), Some("parser")),
            111,
        )
        .unwrap();

    let BoardReply::Channels { channels } = store
        .apply(channel_cmd("lead", ChannelOp::List, None, None), 112)
        .unwrap()
    else {
        panic!("expected channel list")
    };
    assert_eq!(channels.len(), 1);
    assert_eq!(channels[0].name, "parser");
    assert_eq!(channels[0].topic, "area work");
    assert_eq!(channels[0].created_by, "lead");
    assert_eq!(channels[0].subscribers, 2);
    assert!(!channels[0].archived);

    let early = send(
        &store,
        post_on(
            "lead",
            None,
            "work",
            "early parser note",
            None,
            Some("parser"),
        ),
    );
    let main = send(&store, post("lead", None, "work", "main note", None));
    let later_hidden = inbox(&store, read_channel("ui", None));
    assert!(later_hidden.iter().any(|message| message.seq == main));
    assert!(!later_hidden.iter().any(|message| message.seq == early));
    let history = inbox(&store, read_channel("ui", Some("parser")));
    assert_eq!(
        history
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        [early]
    );
    let all = inbox(&store, read_channel("ui", Some("*")));
    assert!(all.iter().any(|message| message.seq == early));
    assert!(all.iter().any(|message| message.seq == main));
    let narrator = inbox(&store, read_channel("voice", None));
    assert!(narrator.iter().any(|message| message.seq == early));

    store
        .apply(
            channel_cmd("ui", ChannelOp::Subscribe, Some("parser"), None),
            113,
        )
        .unwrap();
    let still_hidden = inbox(&store, read_channel("ui", None));
    assert!(!still_hidden.iter().any(|message| message.seq == early));
    let later = send(
        &store,
        post_on(
            "lead",
            None,
            "work",
            "later parser note",
            None,
            Some("parser"),
        ),
    );
    let after = inbox(&store, read_channel("ui", None));
    assert!(after.iter().any(|message| message.seq == later));
    assert!(!after.iter().any(|message| message.seq == early));

    let unknown = store.apply(
        post_on("lead", None, "work", "missing", None, Some("ghost")),
        114,
    );
    assert!(matches!(
        unknown,
        Err(StoreError::Board(BoardError::Invalid("channel")))
    ));
    store
        .apply(
            channel_cmd("lead", ChannelOp::Archive, Some("parser"), None),
            115,
        )
        .unwrap();
    let archived = store.apply(
        post_on("lead", None, "work", "after archive", None, Some("parser")),
        116,
    );
    assert!(matches!(
        archived,
        Err(StoreError::Board(BoardError::Invalid("channel")))
    ));
    let kept = inbox(&store, read_channel("ui", Some("parser")));
    assert!(kept.iter().any(|message| message.seq == early));
    assert!(kept.iter().any(|message| message.seq == later));
    let BoardReply::Export { messages, .. } = store.apply(BoardCommand::Export, 117).unwrap()
    else {
        panic!("expected export")
    };
    assert!(!messages.iter().any(|message| message.body == "missing"));
    assert!(!messages
        .iter()
        .any(|message| message.body == "after archive"));
}

#[test]
fn unsubscribe_hides_later_channel_posts_and_all_still_crosses_channels() {
    let dir = BoardDir::new();
    let store = dir.open();
    join_role(&store, "lead", "coordinator");
    join_role(&store, "parser", "worker");
    join_role(&store, "ui", "worker");
    store
        .apply(
            channel_cmd("lead", ChannelOp::Create, Some("parser"), None),
            110,
        )
        .unwrap();
    store
        .apply(
            channel_cmd("ui", ChannelOp::Subscribe, Some("parser"), None),
            111,
        )
        .unwrap();
    let seen = send(
        &store,
        post_on(
            "lead",
            None,
            "work",
            "while subscribed",
            None,
            Some("parser"),
        ),
    );
    assert!(inbox(&store, read_channel("ui", None))
        .iter()
        .any(|message| message.seq == seen));
    store
        .apply(
            channel_cmd("ui", ChannelOp::Unsubscribe, Some("parser"), None),
            112,
        )
        .unwrap();
    let hidden = send(
        &store,
        post_on(
            "lead",
            None,
            "work",
            "after unsubscribe",
            None,
            Some("parser"),
        ),
    );
    assert!(!inbox(&store, read_channel("ui", None))
        .iter()
        .any(|message| message.seq == hidden));
    let history = inbox(&store, read_channel("ui", Some("parser")));
    assert!(history.iter().any(|message| message.seq == hidden));

    let named = send(
        &store,
        post_on(
            "lead",
            None,
            "work",
            "@ui look at parser",
            None,
            Some("parser"),
        ),
    );
    let BoardReply::Messages {
        mentioned,
        messages,
        ..
    } = store.apply(read_channel("ui", None), 120).unwrap()
    else {
        panic!("expected inbox")
    };
    assert!(mentioned);
    assert!(messages.iter().any(|message| message.seq == named));

    let everyone = send(
        &store,
        post_on("lead", None, "work", "@all decide", None, Some("parser")),
    );
    let BoardReply::Messages {
        mentioned,
        messages,
        ..
    } = store.apply(read_channel("ui", None), 121).unwrap()
    else {
        panic!("expected inbox")
    };
    assert!(mentioned);
    assert!(messages.iter().any(|message| message.seq == everyone));
}

#[test]
fn channel_mentions_wake_subscribers_and_roles_that_see_every_channel() {
    let dir = BoardDir::new();
    let store = dir.open();
    join_role(&store, "lead", "coordinator");
    join_role(&store, "parser", "worker");
    join_role(&store, "ui", "worker");
    join_role(&store, "voice", "monitor");
    store
        .apply(
            channel_cmd("lead", ChannelOp::Create, Some("parser"), None),
            110,
        )
        .unwrap();
    store
        .apply(
            channel_cmd("lead", ChannelOp::Subscribe, Some("parser"), Some("parser")),
            111,
        )
        .unwrap();

    send(
        &store,
        post("ui", None, "work", "@parser look at this", None),
    );
    let named = store.apply(read_channel("parser", None), 120).unwrap();
    let BoardReply::Messages {
        mentioned,
        messages,
        ..
    } = named
    else {
        panic!("expected inbox")
    };
    assert!(mentioned);
    assert!(messages
        .iter()
        .any(|message| message.body.contains("@parser")));

    let channel_call = send(
        &store,
        post("ui", None, "work", "@#parser is the AST stable?", None),
    );
    for agent in ["parser", "lead", "voice"] {
        let BoardReply::Messages { mentioned, .. } =
            store.apply(read_channel(agent, None), 121).unwrap()
        else {
            panic!("expected inbox")
        };
        assert!(mentioned, "{agent} should be called by @#parser");
    }
    let BoardReply::Messages { mentioned, .. } =
        store.apply(read_channel("ui", None), 121).unwrap()
    else {
        panic!("expected inbox")
    };
    assert!(!mentioned);

    // `mentioned` stays true until the channel call is acknowledged.
    store
        .apply(
            BoardCommand::Read {
                agent: id("parser"),
                ack_through: Some(channel_call),
                topic: None,
                since: None,
                seqs: Vec::new(),
                mentions_only: false,
                limit: 50,
                channel: None,
            },
            121,
        )
        .unwrap();

    send(&store, post("ui", None, "work", "@#ghost nobody", None));
    let BoardReply::Messages { mentioned, .. } =
        store.apply(read_channel("parser", None), 122).unwrap()
    else {
        panic!("expected inbox")
    };
    assert!(!mentioned);

    store
        .apply(
            channel_cmd("lead", ChannelOp::Archive, Some("parser"), None),
            123,
        )
        .unwrap();
    send(
        &store,
        post("ui", None, "work", "@#parser after archive", None),
    );
    let BoardReply::Messages { mentioned, .. } =
        store.apply(read_channel("parser", None), 124).unwrap()
    else {
        panic!("expected inbox")
    };
    assert!(!mentioned);
}

#[test]
fn wake_reason_tells_a_personal_call_from_a_broadcast() {
    let dir = BoardDir::new();
    let store = dir.open();
    join(&store, "lead");
    join(&store, "worker");
    join(&store, "peer");

    assert_eq!(store.wake_reason(&id("worker"), &[]).unwrap(), "timeout");

    let named = send(&store, post("lead", None, "work", "hello @worker", None));
    let BoardReply::Messages { messages, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("worker"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: vec![named],
                mentions_only: false,
                limit: 50,
                channel: None,
            },
            200,
        )
        .unwrap()
    else {
        panic!("expected inbox")
    };
    assert_eq!(
        store.wake_reason(&id("worker"), &messages).unwrap(),
        "mention"
    );

    let directed = send(
        &store,
        post("lead", Some("worker"), "work", "for you", None),
    );
    let BoardReply::Messages { messages, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("worker"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: vec![directed],
                mentions_only: false,
                limit: 50,
                channel: None,
            },
            201,
        )
        .unwrap()
    else {
        panic!("expected inbox")
    };
    assert_eq!(
        store.wake_reason(&id("worker"), &messages).unwrap(),
        "mention"
    );

    let everyone = send(&store, post("lead", None, "work", "@all standup", None));
    let BoardReply::Messages { messages, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("worker"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: vec![everyone],
                mentions_only: false,
                limit: 50,
                channel: None,
            },
            202,
        )
        .unwrap()
    else {
        panic!("expected inbox")
    };
    assert_eq!(
        store.wake_reason(&id("worker"), &messages).unwrap(),
        "broadcast"
    );

    let open = send(&store, post("lead", None, "work", "status please", None));
    let BoardReply::Messages { messages, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("worker"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: vec![open],
                mentions_only: false,
                limit: 50,
                channel: None,
            },
            203,
        )
        .unwrap()
    else {
        panic!("expected inbox")
    };
    assert_eq!(
        store.wake_reason(&id("worker"), &messages).unwrap(),
        "broadcast"
    );

    store
        .apply(
            channel_cmd("lead", ChannelOp::Create, Some("parser"), None),
            204,
        )
        .unwrap();
    store
        .apply(
            channel_cmd("worker", ChannelOp::Subscribe, Some("parser"), None),
            205,
        )
        .unwrap();
    let channel_call = send(
        &store,
        post_on("lead", None, "work", "@#parser look", None, Some("parser")),
    );
    let BoardReply::Messages { messages, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("worker"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: vec![channel_call],
                mentions_only: false,
                limit: 50,
                channel: Some("parser".into()),
            },
            206,
        )
        .unwrap()
    else {
        panic!("expected inbox")
    };
    assert_eq!(
        store.wake_reason(&id("worker"), &messages).unwrap(),
        "mention"
    );
    assert_eq!(
        store.wake_reason(&id("peer"), &messages).unwrap(),
        "broadcast"
    );

    let mixed = send(&store, post("lead", None, "work", "@all and @worker", None));
    let BoardReply::Messages { messages, .. } = store
        .apply(
            BoardCommand::Read {
                agent: id("worker"),
                ack_through: None,
                topic: None,
                since: None,
                seqs: vec![mixed],
                mentions_only: false,
                limit: 50,
                channel: None,
            },
            207,
        )
        .unwrap()
    else {
        panic!("expected inbox")
    };
    assert_eq!(
        store.wake_reason(&id("worker"), &messages).unwrap(),
        "mention"
    );
}

#![forbid(unsafe_code)]

use agent_board::{
    channel_mention_calls, channel_mentions, channel_name_grammar, default_channel_visible,
    format_iso8601_utc, project_narrator_view, render_narrator_html, sees_every_channel, AgentId,
    AgentState, BoardAgent, BoardClaim, BoardCommand, BoardError, BoardMessage, ChannelName,
    ChannelSight, CoordinatorPlan, CoordinatorPlanGoal, CoordinatorPlanThread, GroupId,
    GroupStatus, MessageKind, NarratorAttentionKind, NarratorWorkstreamState, Overview,
    OverviewGroup, ResourceKey, Seq, Task, TaskId, TaskPriority, TaskStatus, Topic, WorkspaceMode,
};
use serde_json::{json, Value};

fn validate(input: Value) -> Result<(), BoardError> {
    serde_json::from_value::<BoardCommand>(input)
        .expect("command")
        .validate()
}

#[test]
fn board_keys_are_exact_and_sequences_are_positive() {
    assert_eq!(AgentId::parse("A_1").unwrap().as_str(), "A_1");
    assert!(Topic::parse("work/one").is_ok());
    assert!(ResourceKey::parse("path:src/main.rs").is_ok());
    for bad in ["", "a b", "\n", "*", "../x", &"a".repeat(65)] {
        assert!(AgentId::parse(bad).is_err());
    }
    assert!(Seq::try_from(0).is_err());
    assert!(Seq::try_from(-1).is_err());
    assert!(serde_json::from_value::<BoardCommand>(
        json!({"action":"post","from":"a","topic":"t","kind":{"reply":{"to":0}},"body":"hello"})
    )
    .is_err());
}

#[test]
fn seqs_cannot_share_a_cursor_or_topic_filter() {
    let base = json!({"action":"read","agent":"a","seqs":[1,2]});
    assert_eq!(validate(base.clone()), Ok(()));
    for (field, value) in [
        ("ack_through", json!(1)),
        ("since", json!(1)),
        ("topic", json!("work")),
    ] {
        let mut read = base.clone();
        read[field] = value;
        assert_eq!(validate(read), Err(BoardError::Invalid("seqs")));
    }
    let mut too_many = base;
    too_many["seqs"] = json!((1..=201).collect::<Vec<_>>());
    assert_eq!(validate(too_many), Err(BoardError::Invalid("seqs")));
}

#[test]
fn a_filtered_preview_cannot_advance_the_global_cursor() {
    let mut read = json!({"action":"read","agent":"a","topic":"changes"});
    assert_eq!(validate(read.clone()), Ok(()));
    read["ack_through"] = json!(3);
    assert_eq!(validate(read), Err(BoardError::Invalid("ack_through")));
}

#[test]
fn commands_bound_payloads_and_lease_duration() {
    let mut claim = json!({"action":"claim","agent":"a","resources":["task:one"]});
    let parsed: BoardCommand = serde_json::from_value(claim.clone()).unwrap();
    assert!(matches!(parsed, BoardCommand::Claim { ttl_secs: 900, .. }));
    for ttl in [0, 14401] {
        claim["ttl_secs"] = json!(ttl);
        assert_eq!(
            validate(claim.clone()),
            Err(BoardError::Invalid("ttl_secs"))
        );
    }
    claim["ttl_secs"] = json!(14400);
    assert_eq!(validate(claim.clone()), Ok(()));
    for invalid in [json!([]), json!(["x", "x"])] {
        claim["resources"] = invalid;
        assert_eq!(
            validate(claim.clone()),
            Err(BoardError::Invalid("resources"))
        );
    }
    for body in [" ".to_owned(), "é".repeat(4097)] {
        assert_eq!(
            validate(json!({"action":"post","from":"a","topic":"t","body":body})),
            Err(BoardError::Invalid("body"))
        );
    }
}

#[test]
fn channel_names_follow_the_native_grammar_and_refuse_reserved_names() {
    for name in ["parser", "ui", "a", "a1", "parser-2"] {
        assert!(channel_name_grammar(name), "{name}");
        assert_eq!(ChannelName::parse(name).unwrap().as_str(), name);
    }
    for name in [
        "",
        "Parser",
        "1parser",
        "parser_ui",
        "parser.ui",
        &"a".repeat(25),
    ] {
        assert!(
            !channel_name_grammar(name) || ChannelName::parse(name).is_err(),
            "{name}"
        );
        assert!(ChannelName::parse(name).is_err(), "{name}");
    }
    for reserved in ["main", "all", "here"] {
        assert!(channel_name_grammar(reserved), "{reserved}");
        assert_eq!(
            ChannelName::parse(reserved),
            Err(BoardError::Invalid("channel"))
        );
        assert_eq!(
            validate(json!({"action":"channel","agent":"lead","op":"create","channel":reserved})),
            Err(BoardError::Invalid("channel"))
        );
    }
    assert_eq!(
        validate(json!({"action":"post","from":"a","topic":"t","body":"hi","channel":"main"})),
        Ok(())
    );
    assert_eq!(
        validate(json!({"action":"post","from":"a","topic":"t","body":"hi @#main"})),
        Err(BoardError::Invalid("channel_mention"))
    );
    assert_eq!(
        validate(json!({"action":"read","agent":"a","channel":"*"})),
        Ok(())
    );
}

#[test]
fn channel_mentions_match_the_native_extraction_and_call_rules() {
    assert_eq!(
        channel_mentions("see @#Parser and @#ui, then @#parser again"),
        ["parser", "ui"]
    );
    assert_eq!(channel_mentions("ask @#main"), ["main"]);
    assert!(channel_mentions("x@#parser").is_empty());
    assert_eq!(channel_mentions("@#all @#here @#Parser"), ["parser"]);
    assert!(channel_mention_calls(
        "@#parser is the AST stable?",
        &["parser".into()],
        false,
        |name| name == "parser"
    ));
    assert!(!channel_mention_calls(
        "@#parser is the AST stable?",
        &[],
        false,
        |name| name == "parser"
    ));
    assert!(channel_mention_calls(
        "@#parser is the AST stable?",
        &[],
        true,
        |name| name == "parser"
    ));
    assert!(!channel_mention_calls(
        "@#main",
        &["parser".into()],
        true,
        |_| true
    ));
    assert!(!channel_mention_calls(
        "@#parser",
        &["parser".into()],
        false,
        |_| false
    ));
}

#[test]
fn default_reads_hide_unsubscribed_channel_posts_until_subscribe() {
    assert!(sees_every_channel("coordinator", "lead"));
    assert!(sees_every_channel("narrator", "voice"));
    assert!(sees_every_channel("monitor", "watch"));
    assert!(sees_every_channel("worker", "narrator-2"));
    assert!(!sees_every_channel("worker", "parser"));
    assert!(default_channel_visible(ChannelSight {
        reader: "reader",
        role: "worker",
        sender: "writer",
        recipient: None,
        channel: "main",
        seq: 2,
        subscribed_seq: None,
        mentioned: false,
    }));
    assert!(!default_channel_visible(ChannelSight {
        reader: "reader",
        role: "worker",
        sender: "writer",
        recipient: None,
        channel: "parser",
        seq: 2,
        subscribed_seq: None,
        mentioned: false,
    }));
    assert!(!default_channel_visible(ChannelSight {
        reader: "reader",
        role: "worker",
        sender: "writer",
        recipient: None,
        channel: "parser",
        seq: 2,
        subscribed_seq: Some(2),
        mentioned: false,
    }));
    assert!(default_channel_visible(ChannelSight {
        reader: "reader",
        role: "worker",
        sender: "writer",
        recipient: None,
        channel: "parser",
        seq: 3,
        subscribed_seq: Some(2),
        mentioned: false,
    }));
    assert!(default_channel_visible(ChannelSight {
        reader: "reader",
        role: "worker",
        sender: "writer",
        recipient: None,
        channel: "parser",
        seq: 2,
        subscribed_seq: None,
        mentioned: true,
    }));
    assert!(default_channel_visible(ChannelSight {
        reader: "lead",
        role: "coordinator",
        sender: "writer",
        recipient: None,
        channel: "parser",
        seq: 2,
        subscribed_seq: None,
        mentioned: false,
    }));
}

fn group(
    id: &str,
    title: &str,
    position: i32,
    status: GroupStatus,
    owner: Option<&str>,
    summary: &str,
) -> OverviewGroup {
    OverviewGroup {
        id: GroupId::parse(id).unwrap(),
        title: title.into(),
        position,
        status,
        owner: owner.map(|name| AgentId::parse(name).unwrap()),
        summary: summary.into(),
    }
}

fn owned_task(id: &str, title: &str, owner: Option<&str>, status: TaskStatus) -> Task {
    Task {
        id: TaskId::parse(id).unwrap(),
        title: title.into(),
        group: None,
        owner: owner.map(|name| AgentId::parse(name).unwrap()),
        status,
        depends_on: Vec::new(),
        priority: TaskPriority::default(),
        artifact_refs: Vec::new(),
        claimed_resources: Vec::new(),
        updated_at: 1,
    }
}

fn id_ok(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 40
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

#[test]
fn narrator_view_covers_goal_phase_owned_work_and_ranked_attention() {
    let overview = Overview {
        goal: Some("ship the parser".into()),
        groups: vec![
            group(
                "parse",
                "Parse",
                1,
                GroupStatus::Active,
                Some("alpha"),
                "parsing",
            ),
            group("later", "Later", 2, GroupStatus::Pending, None, ""),
            group("ship", "Ship", 3, GroupStatus::Done, Some("beta"), "landed"),
        ],
        artifacts: Vec::new(),
        plan: None,
    };
    let tasks = vec![
        owned_task("broken", "Broken parse", Some("alpha"), TaskStatus::Failed),
        owned_task("wait", "Wait on schema", Some("beta"), TaskStatus::Blocked),
        owned_task("orphan", "Unowned fail", None, TaskStatus::Failed),
    ];
    let stale = vec![BoardClaim {
        resource: ResourceKey::parse("path:src/lib.rs").unwrap(),
        agent: AgentId::parse("alpha").unwrap(),
        expires_at: 1,
        note: String::new(),
    }];
    let view = project_narrator_view(
        &overview,
        &tasks,
        &stale,
        &[],
        &[],
        Some(Seq::try_from(4).unwrap()),
        0,
    );
    assert_eq!(view.version, 1);
    assert_eq!(view.as_of_seq.unwrap().get(), 4);
    assert_eq!(view.updated_at, "1970-01-01T00:00:00Z");
    assert_eq!(view.headline, "ship the parser; phase: Parse");
    let phase = view.phase.as_ref().expect("phase");
    assert_eq!(phase.label, "Parse");
    assert_eq!(phase.index, 1);
    assert_eq!(phase.total, 3);
    assert_eq!(view.workstreams.len(), 2);
    assert_eq!(view.workstreams[0].id, "ws-parse");
    assert_eq!(view.workstreams[0].state, NarratorWorkstreamState::Active);
    assert_eq!(view.workstreams[0].owners[0].as_str(), "alpha");
    assert_eq!(
        view.workstreams[0].refs[0]
            .member
            .as_ref()
            .unwrap()
            .as_str(),
        "alpha"
    );
    assert_eq!(view.workstreams[0].note, "parsing");
    assert_eq!(view.workstreams[1].id, "ws-ship");
    assert_eq!(view.workstreams[1].state, NarratorWorkstreamState::Done);
    assert!(view
        .workstreams
        .iter()
        .all(|item| id_ok(&item.id) && !item.refs.is_empty()));
    assert_eq!(view.attention.len(), 3);
    assert_eq!(view.attention[0].kind, NarratorAttentionKind::Failure);
    assert_eq!(view.attention[0].id, "att-task-broken");
    assert_eq!(
        view.attention[0].refs[0].member.as_ref().unwrap().as_str(),
        "alpha"
    );
    assert_eq!(view.attention[1].kind, NarratorAttentionKind::Stuck);
    assert_eq!(view.attention[1].id, "att-task-wait");
    assert_eq!(
        view.attention[1].refs[0].member.as_ref().unwrap().as_str(),
        "beta"
    );
    assert_eq!(view.attention[2].kind, NarratorAttentionKind::Stuck);
    assert_eq!(view.attention[2].id, "att-claim-path-src-lib-rs");
    assert_eq!(
        view.attention[2].refs[0].member.as_ref().unwrap().as_str(),
        "alpha"
    );
    assert!(view
        .attention
        .iter()
        .all(|item| item.kind != NarratorAttentionKind::Quota && id_ok(&item.id)));
    let json = serde_json::to_value(&view).unwrap();
    assert!(json.get("headline").is_some());
    assert!(json.get("phase").is_some());
    assert!(json.get("attention").is_some());
    assert!(json.get("workstreams").is_some());
    assert!(json.get("milestones").is_some());
    assert!(json.get("risks").is_some());
    assert!(json.get("threads").is_some());
    assert!(json.get("now").is_some());
    assert!(json.get("view.html").is_none());
    assert!(json.get("feedback_ack").is_none());
}

#[test]
fn narrator_cites_punctuation_only_ids_without_collisions() {
    let mut overview = Overview {
        goal: Some("ship".into()),
        groups: vec![
            group("___", "One", 1, GroupStatus::Done, Some("alpha"), ""),
            group("...", "Two", 2, GroupStatus::Done, Some("beta"), ""),
        ],
        artifacts: Vec::new(),
        plan: None,
    };
    let project = |overview: &Overview| {
        project_narrator_view(overview, &[], &[], &[], &[], None, 0).milestones
    };
    let items = project(&overview);
    assert_eq!(items.len(), 2);
    assert_ne!(items[0].id, items[1].id);
    assert_eq!(items[0].refs[0].member.as_ref().unwrap().as_str(), "alpha");
    overview.groups.reverse();
    assert_eq!(items[0].id, project(&overview)[1].id);
}

#[test]
fn narrator_without_a_goal_still_cites_completed_and_at_risk_work() {
    let overview = Overview {
        goal: None,
        groups: vec![
            group("one", "One", 1, GroupStatus::Done, Some("alpha"), ""),
            group("two", "Two", 2, GroupStatus::Blocked, Some("beta"), ""),
        ],
        artifacts: Vec::new(),
        plan: None,
    };
    let tasks = vec![owned_task(
        "broken",
        "Broken parse",
        Some("alpha"),
        TaskStatus::Failed,
    )];
    let view = project_narrator_view(&overview, &tasks, &[], &[], &[], None, 1_700_000_000);
    assert_eq!(view.headline, "No goal set.");
    assert!(view.phase.is_none());
    assert!(view.attention.is_empty());
    assert!(view.workstreams.is_empty());
    assert_eq!(view.milestones[0].id, "m-group-one");
    assert_eq!(view.risks[0].id, "r-task-broken");
    assert_eq!(view.risks[1].id, "r-group-two");
    assert_eq!(
        view.risks[1].refs[0].member.as_ref().unwrap().as_str(),
        "beta"
    );
    assert!(view.threads.is_empty());
    assert!(view.now.is_empty());
    assert!(view.feedback_ack.is_none());
    assert!(view.as_of_seq.is_none());
    assert_eq!(view.updated_at, format_iso8601_utc(1_700_000_000));
    assert_eq!(format_iso8601_utc(0), "1970-01-01T00:00:00Z");
}

#[test]
fn narrator_phase_falls_back_to_blocked_then_the_last_done_group() {
    let blocked = Overview {
        goal: Some("ship".into()),
        groups: vec![
            group("one", "One", 1, GroupStatus::Done, Some("alpha"), ""),
            group("two", "Two", 2, GroupStatus::Blocked, Some("beta"), ""),
        ],
        artifacts: Vec::new(),
        plan: None,
    };
    let view = project_narrator_view(&blocked, &[], &[], &[], &[], None, 0);
    let phase = view.phase.expect("phase");
    assert_eq!(phase.label, "Two");
    assert_eq!(phase.index, 2);
    assert_eq!(view.headline, "ship; phase: Two");

    let done = Overview {
        goal: Some("ship".into()),
        groups: vec![
            group("one", "One", 1, GroupStatus::Done, Some("alpha"), ""),
            group("two", "Two", 2, GroupStatus::Done, Some("beta"), ""),
        ],
        artifacts: Vec::new(),
        plan: None,
    };
    let view = project_narrator_view(&done, &[], &[], &[], &[], None, 0);
    let phase = view.phase.expect("phase");
    assert_eq!(phase.label, "Two");
    assert_eq!(phase.index, 2);
    assert_eq!(phase.total, 2);
}

fn static_markup(html: &str) -> &str {
    let start = html
        .find("<script type=\"application/json\" id=\"narrator-data\">")
        .expect("data block");
    let end = html[start..]
        .find("</script>")
        .map(|offset| start + offset)
        .expect("data close");
    assert!(start < end);
    // Labels live in the markup before the data block; facts live in the JSON.
    &html[..start]
}

#[test]
fn narrator_html_is_a_data_driven_single_column_snapshot() {
    let overview = Overview {
        goal: Some("ship the parser".into()),
        groups: vec![group(
            "parse",
            "Parse",
            1,
            GroupStatus::Active,
            Some("alpha"),
            "parsing",
        )],
        artifacts: Vec::new(),
        plan: None,
    };
    let tasks = vec![owned_task(
        "broken",
        "Broken parse",
        Some("alpha"),
        TaskStatus::Failed,
    )];
    let view = project_narrator_view(
        &overview,
        &tasks,
        &[],
        &[],
        &[],
        Some(Seq::try_from(4).unwrap()),
        0,
    );
    let html = render_narrator_html(&view);
    assert!(html.len() < 48 * 1024, "{}", html.len());
    assert!(html.contains("max-width: 360px"));
    for token in [
        "--background",
        "--foreground",
        "--card",
        "--border",
        "--primary",
        "--muted-foreground",
    ] {
        assert!(html.contains(token), "{token}");
    }
    assert!(html.contains("narrator.onData"));
    assert!(html.contains("narrator.navigate"));
    assert!(html.contains("data-narrator-id"));
    assert!(html.contains("setAttribute(\"data-narrator-id\""));
    assert!(!html.contains("innerHTML"));
    let labels = static_markup(&html);
    for label in ["Headline", "Phase", "Attention", "Workstreams"] {
        assert!(labels.contains(label), "{label}");
    }
    for fact in [
        "ship the parser",
        "Broken parse",
        "Parse",
        "alpha",
        "att-task-broken",
        "ws-parse",
    ] {
        assert!(!labels.contains(fact), "{fact} leaked into markup");
        assert!(html.contains(fact), "{fact} missing from the page");
    }
    let json = serde_json::to_value(&view).unwrap();
    assert_eq!(json["headline"], "ship the parser; phase: Parse");
}

#[test]
fn narrator_html_escapes_embedded_json_and_stays_under_the_size_cap() {
    let overview = Overview {
        goal: Some("</script><img src=x>".into()),
        groups: vec![group(
            "parse",
            "Parse",
            1,
            GroupStatus::Active,
            Some("alpha"),
            "parsing",
        )],
        artifacts: Vec::new(),
        plan: None,
    };
    let view = project_narrator_view(&overview, &[], &[], &[], &[], None, 0);
    let html = render_narrator_html(&view);
    assert!(html.len() < 48 * 1024);
    assert!(!html.contains("</script><img"));
    assert!(html.contains("\\u003c/script\\u003e"));
    assert!(!static_markup(&html).contains("</script><img"));
}

#[test]
fn narrator_html_without_a_goal_is_valid_and_under_the_size_cap() {
    let overview = Overview {
        goal: None,
        groups: Vec::new(),
        artifacts: Vec::new(),
        plan: None,
    };
    let view = project_narrator_view(&overview, &[], &[], &[], &[], None, 0);
    let html = render_narrator_html(&view);
    assert!(html.len() < 48 * 1024);
    assert!(html.contains("No goal set."));
    assert!(!static_markup(&html).contains("No goal set."));
    assert!(html.contains("narrator.onData"));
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
fn narrator_headline_falls_back_to_the_plan_goal_line() {
    let overview = Overview {
        goal: None,
        groups: Vec::new(),
        artifacts: Vec::new(),
        plan: Some(sample_plan()),
    };
    let view = project_narrator_view(&overview, &[], &[], &[], &[], None, 0);
    assert_eq!(view.headline, "Audit, fix, then verify.");
    let json = serde_json::to_value(&overview).unwrap();
    assert_eq!(json["plan"]["goal"]["title"], "Fix split pane layouts");
    assert_eq!(json["plan"]["threads"][0]["tasks"][0], "auditor");

    let with_goal = Overview {
        goal: Some("ship the parser".into()),
        groups: Vec::new(),
        artifacts: Vec::new(),
        plan: Some(sample_plan()),
    };
    let view = project_narrator_view(&with_goal, &[], &[], &[], &[], None, 0);
    assert_eq!(view.headline, "ship the parser");
}

#[test]
fn coordinator_plan_rejects_empty_title_oversized_fields_and_missing_thread_tasks() {
    validate(json!({
        "action": "set_plan",
        "agent": "lead",
        "plan": {
            "goal": {"title": "Fix split pane layouts", "line": "Audit, fix, then verify."},
            "tasks": {"auditor": "Audit split panes"},
            "threads": [{"id": "t-split", "title": "Split pane cards", "tasks": ["auditor"]}]
        }
    }))
    .unwrap();

    assert_eq!(
        validate(json!({
            "action": "set_plan",
            "agent": "lead",
            "plan": {"goal": {"title": "   "}, "threads": []}
        })),
        Err(BoardError::Invalid("title"))
    );
    assert_eq!(
        validate(json!({
            "action": "set_plan",
            "agent": "lead",
            "plan": {
                "goal": {"title": "Fix split pane layouts", "line": "x".repeat(513)},
                "threads": []
            }
        })),
        Err(BoardError::Invalid("line"))
    );
    assert_eq!(
        validate(json!({
            "action": "set_plan",
            "agent": "lead",
            "plan": {
                "goal": {"title": "Fix split pane layouts"},
                "threads": [{"title": "Split pane cards"}]
            }
        })),
        Err(BoardError::Invalid("tasks"))
    );
    assert_eq!(
        validate(json!({
            "action": "set_plan",
            "agent": "lead",
            "plan": {
                "goal": {"title": "Fix split pane layouts"},
                "threads": [{"title": "", "tasks": ["auditor"]}]
            }
        })),
        Err(BoardError::Invalid("title"))
    );
}

fn roster_agent(name: &str, role: &str, state: AgentState) -> BoardAgent {
    BoardAgent {
        agent: AgentId::parse(name).unwrap(),
        harness: "shell".into(),
        role: role.into(),
        state,
        last_seen: 1,
        model: None,
        workspace_mode: WorkspaceMode::Inherit,
        workspace_path: None,
        spawned_by: None,
        fork_from: None,
        parked_on: None,
        last_read_seq: None,
        last_post_seq: None,
        last_post_time: None,
    }
}

fn board_post(seq: i64, from: &str, body: &str) -> BoardMessage {
    BoardMessage {
        seq: Seq::try_from(seq).unwrap(),
        from: AgentId::parse(from).unwrap(),
        sender_role: Some("worker".into()),
        topic: Topic::parse("work").unwrap(),
        to: None,
        kind: MessageKind::Note,
        body: body.into(),
        created_at: 1,
        channel: "main".into(),
    }
}

fn thread_ids(threads: &[agent_board::NarratorThread]) -> Vec<String> {
    threads
        .iter()
        .flat_map(|thread| thread.workstreams.iter().cloned())
        .collect()
}

fn thread_attention(threads: &[agent_board::NarratorThread]) -> Vec<String> {
    threads
        .iter()
        .flat_map(|thread| thread.attention.iter().cloned())
        .collect()
}

#[test]
fn narrator_view_exports_milestones_risks_threads_short_now_and_feedback() {
    let overview = Overview {
        goal: Some("ship the parser".into()),
        groups: vec![
            group(
                "parse",
                "Parse",
                1,
                GroupStatus::Active,
                Some("alpha"),
                "parsing",
            ),
            group("later", "Later", 2, GroupStatus::Pending, None, ""),
            group("ship", "Ship", 3, GroupStatus::Done, Some("beta"), "landed"),
            group(
                "orphan",
                "Orphan done",
                4,
                GroupStatus::Done,
                None,
                "unowned",
            ),
            group(
                "hold",
                "Hold",
                5,
                GroupStatus::Blocked,
                Some("beta"),
                "waiting",
            ),
        ],
        artifacts: Vec::new(),
        plan: None,
    };
    let tasks = vec![
        owned_task("done", "Landed parse", Some("alpha"), TaskStatus::Done),
        owned_task("unowned", "Unowned done", None, TaskStatus::Done),
        owned_task("broken", "Broken parse", Some("alpha"), TaskStatus::Failed),
        owned_task("wait", "Wait on schema", Some("beta"), TaskStatus::Blocked),
        owned_task("orphan", "Unowned fail", None, TaskStatus::Failed),
    ];
    let stale = vec![BoardClaim {
        resource: ResourceKey::parse("path:src/lib.rs").unwrap(),
        agent: AgentId::parse("alpha").unwrap(),
        expires_at: 1,
        note: String::new(),
    }];
    let agents = vec![
        roster_agent("coordinator", "coordinator", AgentState::Waiting),
        roster_agent("alpha", "worker", AgentState::Active),
        roster_agent("beta", "worker", AgentState::Killed),
    ];
    let messages = vec![
        board_post(1, "alpha", "@narrator user feedback: worker copy"),
        BoardMessage {
            sender_role: Some("coordinator".into()),
            ..board_post(
                2,
                "coordinator",
                "@narrator user feedback: Switched to a kanban",
            )
        },
        BoardMessage {
            sender_role: None,
            ..board_post(
                3,
                "coordinator",
                "@narrator user feedback: unknown provenance",
            )
        },
        board_post(4, "alpha", "@narrator user feedback: later worker copy"),
    ];
    let view = project_narrator_view(
        &overview,
        &tasks,
        &stale,
        &agents,
        &messages,
        Some(Seq::try_from(3).unwrap()),
        0,
    );

    assert_eq!(view.milestones.len(), 2);
    assert!(view
        .milestones
        .iter()
        .any(|item| item.text.contains("Landed parse")
            && item.refs[0].member.as_ref().unwrap().as_str() == "alpha"));
    assert!(view.milestones.iter().any(|item| item.text.contains("Ship")
        && item.refs[0].member.as_ref().unwrap().as_str() == "beta"));
    assert!(view
        .milestones
        .iter()
        .all(|item| !item.text.contains("Unowned") && !item.text.contains("Orphan")));

    assert!(view
        .risks
        .iter()
        .any(|item| item.text.contains("Broken parse") && item.text.contains("failed")));
    assert!(view
        .risks
        .iter()
        .any(|item| item.text.contains("Wait on schema") && item.text.contains("blocked")));
    assert!(view
        .risks
        .iter()
        .any(|item| item.text.contains("Hold") && item.text.contains("blocked")));
    assert!(view
        .risks
        .iter()
        .any(|item| item.text.contains("stale claim") && item.text.contains("path:src/lib.rs")));
    assert!(view
        .risks
        .iter()
        .all(|item| !item.text.contains("Unowned") && !item.refs.is_empty()));

    let workstream_ids: Vec<_> = view
        .workstreams
        .iter()
        .map(|item| item.id.clone())
        .collect();
    let grouped = thread_ids(&view.threads);
    assert_eq!(grouped.len(), workstream_ids.len());
    for id in &workstream_ids {
        assert_eq!(grouped.iter().filter(|item| *item == id).count(), 1);
    }
    let required_attention: Vec<_> = view
        .attention
        .iter()
        .filter(|item| item.kind != NarratorAttentionKind::Fyi)
        .map(|item| item.id.clone())
        .collect();
    let grouped_attention = thread_attention(&view.threads);
    assert_eq!(grouped_attention.len(), required_attention.len());
    for id in &required_attention {
        assert_eq!(
            grouped_attention.iter().filter(|item| *item == id).count(),
            1
        );
    }

    for item in &view.attention {
        let short = item.short.as_ref().expect("attention short");
        assert!(!short.title.is_empty() && short.title.chars().count() <= 60);
        assert!(!short.line.is_empty() && short.line.chars().count() <= 90);
        assert!(!short.title.ends_with('.'));
    }
    for item in &view.workstreams {
        let short = item.short.as_ref().expect("workstream short");
        assert!(!short.title.is_empty() && short.title.chars().count() <= 60);
        assert!(!short.line.is_empty() && short.line.chars().count() <= 90);
    }
    assert_eq!(
        view.now.get("coordinator").map(String::as_str),
        Some("Waiting")
    );
    assert_eq!(view.now.get("alpha").map(String::as_str), Some("Working"));
    assert_eq!(view.now.get("beta").map(String::as_str), Some("Retired"));
    for status in view.now.values() {
        assert!(status.chars().count() <= 48);
    }

    let ack = view.feedback_ack.as_ref().expect("feedback ack");
    assert_eq!(ack.through_seq.unwrap().get(), 2);
    assert_eq!(ack.text, "Switched to a kanban");

    let html = render_narrator_html(&view);
    assert!(html.contains("\"milestones\""));
    assert!(html.contains("\"risks\""));
    assert!(html.contains("\"threads\""));
    assert!(html.contains("\"now\""));
    assert!(html.contains("\"feedback_ack\""));
    assert!(html.contains("Switched to a kanban"));
    assert!(html.len() < 48 * 1024);
}

#[test]
fn narrator_threads_use_the_plan_when_it_names_the_workstreams() {
    let mut tasks = std::collections::BTreeMap::new();
    tasks.insert("alpha".into(), "Parse the input".into());
    let overview = Overview {
        goal: Some("ship the parser".into()),
        groups: vec![
            group(
                "parse",
                "Parse",
                1,
                GroupStatus::Active,
                Some("alpha"),
                "parsing",
            ),
            group(
                "ship",
                "Ship",
                2,
                GroupStatus::Pending,
                Some("beta"),
                "waiting",
            ),
        ],
        artifacts: Vec::new(),
        plan: Some(CoordinatorPlan {
            goal: CoordinatorPlanGoal {
                title: "Ship the parser".into(),
                line: "Parse, then ship.".into(),
            },
            tasks,
            threads: vec![CoordinatorPlanThread {
                id: "t-parse".into(),
                title: "Parse cards".into(),
                goal: "Finish the parse.".into(),
                tasks: vec!["alpha".into()],
            }],
        }),
    };
    let view = project_narrator_view(&overview, &[], &[], &[], &[], None, 0);
    assert!(view
        .threads
        .iter()
        .any(|thread| thread.id == "t-parse" && thread.workstreams == vec!["ws-parse".to_owned()]));
    assert!(view
        .threads
        .iter()
        .any(|thread| thread.workstreams == vec!["ws-ship".to_owned()]));
    let grouped = thread_ids(&view.threads);
    assert_eq!(grouped.len(), view.workstreams.len());
}

#[test]
fn worker_feedback_does_not_set_feedback_ack() {
    let overview = Overview {
        goal: Some("ship".into()),
        groups: Vec::new(),
        artifacts: Vec::new(),
        plan: None,
    };
    let agents = vec![roster_agent("alpha", "worker", AgentState::Active)];
    let messages = vec![board_post(
        1,
        "alpha",
        "@narrator user feedback: worker copy",
    )];
    let view = project_narrator_view(&overview, &[], &[], &agents, &messages, None, 0);
    assert!(view.feedback_ack.is_none());
    assert_eq!(view.now.get("alpha").map(String::as_str), Some("Working"));
}

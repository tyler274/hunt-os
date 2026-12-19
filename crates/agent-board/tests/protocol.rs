#![forbid(unsafe_code)]

use agent_board::{
    channel_mention_calls, channel_mentions, channel_name_grammar, default_channel_visible,
    sees_every_channel, AgentId, BoardCommand, BoardError, ChannelName, ChannelSight, ResourceKey,
    Seq, Topic,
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

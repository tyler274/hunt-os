#![forbid(unsafe_code)]

use agent_board::{AgentId, BoardCommand, BoardError, ResourceKey, Seq, Topic};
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

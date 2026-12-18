//! Round-trips one request and one response per transport through serde with
//! synthetic data, and checks that malformed bodies become typed errors.

use hunt_api::routes::{
    CreateAnswer, DeleteAnswer, GetHealth, GetStats, ListAnswers, ListApplications, ListThreads,
    PolicyCheck, Search, UpdateAssessment,
};
use hunt_api::{
    decode_http, decode_ipc, decode_snapshot, snapshot_file_for, AnswerCategory, AnswerFilter,
    AnswerStatus, AssessmentStatus, AssessmentUpdate, Endpoint, HealthResponse, HttpReply,
    HuntApiError, IpcRequest, IpcResponse, Method, NewCandidateAnswer, SchemaHealth,
    TrackerLedgerFile, WireFamily,
};
use serde_json::json;

fn ok(body: serde_json::Value) -> HttpReply {
    HttpReply {
        status: 200,
        body: body.to_string(),
    }
}

#[test]
fn loopback_http_round_trips_answer_create() {
    let endpoint = CreateAnswer(NewCandidateAnswer {
        id: None,
        question_pattern: "Are you authorized to work in the US?".to_owned(),
        category: Some(AnswerCategory::Compliance),
        status: Some(AnswerStatus::NeedsInput),
        answer_text: None,
        notes: None,
        hit_count: None,
    });
    let request = endpoint.http_request().expect("request encodes");
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.path, "/api/answers");
    let body: serde_json::Value =
        serde_json::from_str(request.body.as_deref().expect("body")).expect("body is JSON");
    assert_eq!(
        body,
        json!({
            "question_pattern": "Are you authorized to work in the US?",
            "category": "compliance",
            "status": "needs_input"
        })
    );

    let reply = ok(json!({
        "answer": {
            "id": "work-authorization",
            "category": "compliance",
            "question_pattern": "Are you authorized to work in the US?",
            "answer_text": "",
            "status": "needs_input",
            "notes": "",
            "hit_count": 1,
            "updated_at": "2026-12-17T00:00:00Z"
        }
    }));
    let decoded = decode_http(&endpoint, &reply).expect("response decodes");
    assert_eq!(decoded.answer.id, "work-authorization");
    assert_eq!(decoded.answer.status, AnswerStatus::NeedsInput);
    let reencoded = serde_json::to_value(&decoded).expect("re-encodes");
    assert_eq!(reencoded["answer"]["category"], "compliance");
}

#[test]
fn loopback_http_builds_query_and_path_segments() {
    let list = ListAnswers(AnswerFilter {
        category: Some(AnswerCategory::Engineering),
        status: Some(AnswerStatus::Verified),
    });
    assert_eq!(
        list.http_request().unwrap().path,
        "/api/answers?category=engineering&status=verified"
    );
    assert_eq!(
        ListAnswers::default().http_request().unwrap().path,
        "/api/answers"
    );

    let delete = DeleteAnswer {
        id: "a b/c".to_owned(),
    };
    let request = delete.http_request().unwrap();
    assert_eq!(request.method, Method::Delete);
    assert_eq!(request.path, "/api/answers/a%20b%2Fc");
    assert!(request.body.is_none());

    let policy = PolicyCheck {
        company: "acme".to_owned(),
        opportunity: "acme-1".to_owned(),
    };
    assert_eq!(
        policy.http_request().unwrap().path,
        "/api/policy-check?company=acme&opportunity=acme-1"
    );

    let search = Search {
        q: "rust gpu".to_owned(),
        kind: None,
        limit: Some(5),
    };
    assert_eq!(
        search.http_request().unwrap().path,
        "/api/search?q=rust%20gpu&limit=5"
    );

    let patch = UpdateAssessment {
        id: "oa-1".to_owned(),
        body: AssessmentUpdate {
            status: Some(AssessmentStatus::Completed),
            ..AssessmentUpdate::default()
        },
    };
    let request = patch.http_request().unwrap();
    assert_eq!(request.method, Method::Patch);
    assert_eq!(request.body.as_deref(), Some(r#"{"status":"completed"}"#));
}

#[test]
fn loopback_http_errors_are_typed() {
    let reply = HttpReply {
        status: 404,
        body: json!({ "error": "candidate answer 'x' not found" }).to_string(),
    };
    let err = decode_http(&DeleteAnswer { id: "x".to_owned() }, &reply).unwrap_err();
    assert_eq!(
        err,
        HuntApiError::Http {
            status: 404,
            message: "candidate answer 'x' not found".to_owned()
        }
    );
}

#[test]
fn health_decodes_the_typed_503_body() {
    let reply = HttpReply {
        status: 503,
        body: json!({
            "ok": false,
            "mode": "local_live",
            "schema": { "status": "newer_than_binary", "unknown": ["m20270101_000001_future"] },
            "error": "database schema is newer than this hunt binary"
        })
        .to_string(),
    };
    let health: HealthResponse = decode_http(&GetHealth, &reply).expect("503 body is typed");
    assert!(!health.ok);
    assert_eq!(
        health.schema,
        SchemaHealth::NewerThanBinary {
            unknown: vec!["m20270101_000001_future".to_owned()]
        }
    );

    let current = ok(json!({
        "ok": true,
        "mode": "local_live",
        "schema": { "status": "current", "applied": 6, "pending": [] }
    }));
    let health = decode_http(&GetHealth, &current).unwrap();
    assert_eq!(
        health.schema,
        SchemaHealth::Current {
            applied: 6,
            pending: vec![]
        }
    );
}

#[test]
fn malformed_http_response_is_a_decode_error_not_a_default() {
    let endpoint = CreateAnswer(NewCandidateAnswer {
        id: None,
        question_pattern: "q".to_owned(),
        category: None,
        status: None,
        answer_text: None,
        notes: None,
        hit_count: None,
    });
    let unknown_status = ok(json!({
        "answer": {
            "id": "x", "category": "custom", "question_pattern": "q", "answer_text": "",
            "status": "maybe", "notes": "", "hit_count": 1, "updated_at": "t"
        }
    }));
    match decode_http(&endpoint, &unknown_status) {
        Err(HuntApiError::Decode { what, .. }) => assert_eq!(what, "create_answer"),
        other => panic!("expected a decode error, got {other:?}"),
    }

    let truncated = HttpReply {
        status: 200,
        body: "{\"answers\":[".to_owned(),
    };
    assert!(matches!(
        decode_http(&ListAnswers::default(), &truncated),
        Err(HuntApiError::Decode { .. })
    ));
}

#[test]
fn desktop_ipc_round_trips_list_threads() {
    let request = ListThreads.ipc_request().expect("threads map to IPC");
    let wire = serde_json::to_value(&request).unwrap();
    assert_eq!(wire, json!({ "command": "list_threads" }));
    assert_eq!(request.command(), "list_threads");
    let back: IpcRequest = serde_json::from_value(wire).unwrap();
    assert_eq!(back, IpcRequest::ListThreads);

    let stats_request = GetStats.ipc_request().unwrap();
    assert_eq!(
        serde_json::to_value(&stats_request).unwrap(),
        json!({
            "command": "get_stats",
            "payload": { "daily_goal": null, "campaign_name": null, "updated_at": null }
        })
    );

    let envelope: IpcResponse<Vec<serde_json::Value>> = IpcResponse::ok(vec![]);
    let body = serde_json::to_string(&envelope).unwrap();
    let threads = decode_ipc::<ListThreads>(&body).expect("empty thread list decodes");
    assert!(threads.is_empty());
}

#[test]
fn desktop_ipc_errors_and_malformed_envelopes_are_typed() {
    let failure: IpcResponse<()> = IpcResponse::error("NOT_FOUND", "thread not found: t-1");
    let body = serde_json::to_string(&failure).unwrap();
    assert_eq!(
        decode_ipc::<ListThreads>(&body).unwrap_err(),
        HuntApiError::Ipc {
            code: "NOT_FOUND".to_owned(),
            message: "thread not found: t-1".to_owned()
        }
    );

    let ok_without_data = json!({ "ok": true, "data": null, "error": null }).to_string();
    assert!(matches!(
        decode_ipc::<ListThreads>(&ok_without_data),
        Err(HuntApiError::Decode { .. })
    ));

    let wrong_shape = json!({ "ok": true, "data": { "threads": [] }, "error": null }).to_string();
    assert!(matches!(
        decode_ipc::<ListThreads>(&wrong_shape),
        Err(HuntApiError::Decode {
            what: "list_threads",
            ..
        })
    ));
}

#[test]
fn static_snapshot_round_trips_the_ledger() {
    assert_eq!(
        snapshot_file_for(&ListApplications),
        Ok("applications.json")
    );
    assert_eq!(snapshot_file_for(&GetStats), Ok("stats.json"));

    let ledger = json!({
        "schemaVersion": 1,
        "updatedAt": "2026-12-17T12:00:00Z",
        "dailyGoal": 100,
        "campaignName": "Synthetic campaign",
        "applications": [{
            "id": "acme-1", "company": "Acme", "role": "Rust Engineer", "reqId": "R1",
            "ats": "Greenhouse", "track": "Rust & Systems", "location": "Remote",
            "remoteEligible": true, "compensation": "", "resume": "resume.pdf",
            "url": "https://boards.example.test/acme/1", "wave": "Day 1",
            "status": "submitted", "appliedDate": "2026-12-17", "submittedVia": "agent",
            "notes": ""
        }]
    });
    let decoded: TrackerLedgerFile =
        decode_snapshot::<ListApplications>(&ledger.to_string()).expect("snapshot decodes");
    assert_eq!(decoded.daily_goal, 100);
    assert_eq!(decoded.applications[0].company, "Acme");
    assert_eq!(serde_json::to_value(&decoded).unwrap(), ledger);

    assert!(matches!(
        decode_snapshot::<ListApplications>("{\"schemaVersion\":1}"),
        Err(HuntApiError::Decode {
            what: "list_applications",
            ..
        })
    ));
}

#[test]
fn static_snapshot_refuses_writes_and_live_only_reads() {
    let write = CreateAnswer(NewCandidateAnswer {
        id: None,
        question_pattern: "q".to_owned(),
        category: None,
        status: None,
        answer_text: None,
        notes: None,
        hit_count: None,
    });
    assert_eq!(
        snapshot_file_for(&write),
        Err(HuntApiError::ReadOnlySnapshot {
            operation: "create_answer"
        })
    );
    assert_eq!(
        snapshot_file_for(&ListAnswers::default()),
        Err(HuntApiError::ReadOnlySnapshot {
            operation: "list_answers"
        })
    );
}

#[test]
fn wire_enum_parse_errors_name_their_family() {
    let err = AnswerStatus::parse("maybe").unwrap_err();
    assert_eq!(err.family(), WireFamily::CandidateAnswer);
    assert!(err.message().contains("invalid answer status 'maybe'"));
    assert_eq!(
        AssessmentStatus::parse(" In_Progress "),
        Ok(AssessmentStatus::InProgress)
    );
}

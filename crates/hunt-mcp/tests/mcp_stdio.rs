#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use hunt_domain::{
    ApplicationStatus, AtsPlatform, CommunicationChannel, CompanyPolicy, CompanySlug, EmailEvent,
    EmailEventRecord, EmployerFact, FactGraph, InterviewPack, MessageDirection, Opportunity,
    OpportunityId, OpportunityKind, RecruiterChannel, RecruiterLock, RecruiterMessage,
    ReplyApprovalState, RoleTrack, SubmittedVia,
};
use hunt_store::SqliteStore;
use serde_json::{json, Value};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct McpStdioHarness {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl McpStdioHarness {
    fn spawn(db_path: &PathBuf, fact_graph_path: &PathBuf) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hunt-mcp"))
            .arg("--stdio")
            .arg("--db")
            .arg(db_path)
            .arg("--board-db")
            .arg(db_path.with_file_name("board.db"))
            .arg("--fact-graph")
            .arg(fact_graph_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn hunt-mcp binary");

        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        Self {
            child,
            stdin: Some(stdin),
            stdout,
        }
    }

    fn send_notification(&mut self, msg: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{}", serde_json::to_string(msg).expect("json")).expect("write notif");
        stdin.flush().expect("flush notif");
    }

    fn request(&mut self, msg: &Value) -> Value {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{}", serde_json::to_string(msg).expect("json")).expect("write req");
        stdin.flush().expect("flush req");

        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read resp");
        assert!(n > 0, "unexpected EOF from hunt-mcp");
        serde_json::from_str(line.trim()).expect("valid jsonrpc response")
    }

    fn call_tool(&mut self, id: u64, name: &str, arguments: Value) -> (Value, bool) {
        let resp = self.request(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        }));
        assert_eq!(resp["id"], json!(id));
        let result = &resp["result"];
        let is_error = result["isError"].as_bool().unwrap_or(false);
        let text = result["content"][0]["text"]
            .as_str()
            .expect("mcp text content");
        let parsed: Value = serde_json::from_str(text).expect("tool JSON payload");
        (parsed, is_error)
    }

    fn shutdown(mut self) {
        self.stdin.take();
        let status = self.child.wait().expect("wait hunt-mcp exit");
        assert!(status.success(), "hunt-mcp exited with {status}");
    }
}

#[test]
fn board_stdio_is_lazy_strict_and_independent_of_approval() {
    let tmp = TempDirGuard::new("hunt-mcp-board");
    let db = tmp.path.join("hunt.db");
    let board = tmp.path.join("board.db");
    let facts = tmp.path.join("facts.json");
    fs::write(&facts, serde_json::to_vec(&FactGraph::default()).unwrap()).unwrap();
    let mut mcp = McpStdioHarness::spawn(&db, &facts);
    assert!(!mcp.call_tool(1, "list_opportunities", json!({})).1);
    for (name, args) in [
        ("board_status", json!({"action":"join"})),
        ("board_status", json!({"human_approved":true})),
        ("board_status", json!([])),
        (
            "board_join",
            json!({"agent":"a","role":"a","harness":"h","extra":1}),
        ),
        (
            "board_post",
            json!({"from":"a","topic":"t","body":"private","kind":{"reply":[1]}}),
        ),
        (
            "board_post",
            json!({"from":"a","topic":"t","body":"private","kind":"private"}),
        ),
        (
            "board_read",
            json!({"agent":"a","topic":"t","ack_through":1}),
        ),
        ("board_claim", json!({"agent":"a","resources":["x","x"]})),
    ] {
        let (payload, error) = mcp.call_tool(2, name, args);
        assert!(error, "{name}");
        assert!(!payload.to_string().contains("private"));
    }
    assert!(!board.exists());
    for agent in ["a", "b"] {
        let (joined, err) = mcp.call_tool(
            3,
            "board_join",
            json!({"agent":agent,"harness":"shell","role":"worker"}),
        );
        assert!(!err, "{joined}");
        assert_eq!(joined["status"], "joined");
    }
    assert!(board.is_file());
    let (posted, err) = mcp.call_tool(
        4,
        "board_post",
        json!({"from":"a","topic":"t","to":"b","kind":"request","body":"ready?"}),
    );
    assert!(!err, "{posted}");
    let reply = json!({"reply":{"to":posted["seq"]}});
    let (posted, err) = mcp.call_tool(
        5,
        "board_post",
        json!({"from":"b","topic":"t","to":"a","kind":reply,"body":"yes"}),
    );
    assert!(!err, "{posted}");
    let (read, err) = mcp.call_tool(6, "board_read", json!({"agent":"a"}));
    assert!(!err, "{read}");
    assert_eq!(read["messages"][0]["kind"], reply);
    for (name, agent, status) in [
        ("board_claim", "a", "claimed"),
        ("board_claim", "b", "claim_denied"),
        ("board_release", "a", "released"),
    ] {
        let (payload, err) =
            mcp.call_tool(7, name, json!({"agent":agent,"resources":["crate:test"]}));
        assert!(!err, "{payload}");
        assert_eq!(payload["status"], status);
    }
    let (status, err) = mcp.call_tool(8, "board_status", json!({}));
    assert!(!err, "{status}");
    assert_eq!(status["claims"], json!([]));
    let (paused, _) = mcp.call_tool(9, "send_outbound_message", json!({}));
    assert_eq!(paused["pause_reason"], "HUMAN_APPROVAL_REQUIRED");
    mcp.shutdown();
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
fn hunt_mcp_board_tools_refuse_a_newer_schema_with_a_rebuild_hint() {
    let tmp = TempDirGuard::new("hunt-mcp-newer-board");
    let db = tmp.path.join("hunt.db");
    let board = tmp.path.join("board.db");
    let facts = tmp.path.join("facts.json");
    fs::write(&facts, serde_json::to_vec(&FactGraph::default()).unwrap()).unwrap();
    {
        let mut mcp = McpStdioHarness::spawn(&db, &facts);
        let (status, err) = mcp.call_tool(1, "board_status", json!({}));
        assert!(!err, "{status}");
        mcp.shutdown();
    }
    record_future_board_migration(&board);

    let mut mcp = McpStdioHarness::spawn(&db, &facts);
    let (payload, err) = mcp.call_tool(1, "board_status", json!({}));
    assert!(err, "{payload}");
    let error = payload["error"].as_str().expect("error text");
    assert!(
        error.contains(
            "database schema is newer than this binary (unknown migrations: m29991231_000001_future_feature); rebuild from current main"
        ),
        "{error}"
    );
    assert!(!error.contains("migration file is missing"), "{error}");
    assert!(
        !error.contains("board database operation failed"),
        "{error}"
    );
    assert!(!error.contains("failed to open board database"), "{error}");
    mcp.shutdown();
}

#[test]
fn hunt_mcp_stdio_roundtrip_enforces_all_safety_gates_and_sqlite_persistence() {
    let tmp = TempDirGuard::new("hunt-mcp-stdio");
    let db_path = tmp.path.join("hunt.db");
    let fact_path = tmp.path.join("facts.json");

    // Seed an active RecruiterLock policy on Tower Research Capital directly in SQLite.
    {
        let mut store = SqliteStore::open(&db_path).expect("open temp db");
        let tower = CompanySlug::parse("tower-research-capital").expect("slug");
        let policy = CompanyPolicy::new(
            tower,
            None,
            RecruiterLock::Locked {
                channel: RecruiterChannel::AgencyOutreach,
                reason: "Active agency representation".to_owned(),
            },
        );
        store
            .upsert_company_policy(&policy)
            .expect("seed recruiter lock");
    }

    // Seed a grounded FactGraph file.
    let fact_graph = FactGraph {
        skills: vec!["Rust".to_owned(), "CUDA".to_owned(), "TLA+".to_owned()],
        employers: vec![EmployerFact {
            organization: "Coda Health".to_owned(),
            title: "Founding Senior Software Engineer".to_owned(),
            date_range: "2026-10..2026-11".to_owned(),
            verified_claims: vec!["TLA+ verified clinical platform".to_owned()],
        }],
        projects: vec![],
        verified_claims: vec![],
    };
    fs::write(
        &fact_path,
        serde_json::to_string_pretty(&fact_graph).expect("serialize fact graph"),
    )
    .expect("write fact graph");

    let mut mcp = McpStdioHarness::spawn(&db_path, &fact_path);

    // 1. initialize + notifications/initialized + ping
    let init = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "test-client", "version": "0.1.0" }
        }
    }));
    assert_eq!(init["result"]["protocolVersion"], json!("2025-03-26"));
    assert_eq!(init["result"]["serverInfo"]["name"], json!("hunt-mcp"));

    mcp.send_notification(&json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    }));

    let ping = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "ping"
    }));
    assert_eq!(ping["result"], json!({}));

    // 2. tools/list returns every Python-identifier tool, including the nineteen board tools
    let list_resp = mcp.request(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/list"
    }));
    let tools = list_resp["result"]["tools"]
        .as_array()
        .expect("tools array");
    assert_eq!(tools.len(), 45);
    let names: BTreeSet<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().expect("tool name"))
        .collect();
    for expected in [
        "board_join",
        "board_post",
        "board_read",
        "board_wait",
        "board_claim",
        "board_release",
        "board_status",
        "board_roster",
        "board_graph",
        "board_reap",
        "board_brief",
        "board_task",
        "board_overview",
        "board_monitor",
        "board_export",
        "board_title",
        "board_model",
        "board_kill",
        "board_channel",
        "list_opportunities",
        "get_opportunity",
        "check_company_policy",
        "check_recruiter_lock",
        "check_candidate_home_dedupe",
        "search_ats_openings",
        "verify_opening_liveness",
        "get_fact_graph",
        "verify_resume_pdf",
        "list_inbox_events",
        "reconcile_receipts",
        "get_interview_pack",
        "upsert_opportunity",
        "compile_tailored_resume",
        "prepare_application_draft",
        "record_application_submission",
        "reconcile_email_event",
        "save_interview_pack",
        "send_outbound_message",
        "assessment_start_session",
        "assessment_submit_response",
        "assessment_get_report",
        "assessment_list_history",
    ] {
        assert!(names.contains(expected), "missing tool {expected}");
    }

    // 3. get_fact_graph returns loaded graph
    let (fg_payload, fg_err) = mcp.call_tool(4, "get_fact_graph", json!({}));
    assert!(!fg_err);
    assert_eq!(fg_payload["skills"][0], json!("Rust"));

    // 4. upsert_opportunity WITHOUT human_approved -> paused, DB untouched
    let opp = Opportunity {
        id: OpportunityId::parse("nvidia-jr2029015").expect("id"),
        company_slug: CompanySlug::parse("nvidia").expect("slug"),
        company_name: "NVIDIA".to_owned(),
        role: "Senior Compiler Engineer".to_owned(),
        req_id: "JR2029015".to_owned(),
        ats: AtsPlatform::Workday,
        track: RoleTrack::GpuAndSilicon,
        kind: OpportunityKind::FullTime {
            level: Some("IC4".to_owned()),
            compensation_range: Some("$180k-$290k".to_owned()),
        },
        location: "Santa Clara, CA".to_owned(),
        remote_eligible: true,
        resume: "resume-nvidia-gpu-cuda.pdf".to_owned(),
        url: "https://nvidia.wd5.myworkdayjobs.com/en-US/NVIDIAExternalCareerSite".to_owned(),
        wave: "Wave 1".to_owned(),
        status: ApplicationStatus::Queued,
        applied_date: None,
        submitted_via: SubmittedVia::Pending,
        notes: "MCP integration test".to_owned(),
    };

    let (paused_upsert, paused_err) =
        mcp.call_tool(5, "upsert_opportunity", json!({ "opportunity": opp }));
    assert!(!paused_err);
    assert_eq!(paused_upsert["status"], json!("paused"));
    assert_eq!(
        paused_upsert["pause_reason"],
        json!("HUMAN_APPROVAL_REQUIRED")
    );

    let (empty_list, _) = mcp.call_tool(6, "list_opportunities", json!({}));
    assert_eq!(empty_list["count"], json!(0));

    // 5. upsert_opportunity WITH human_approved=true -> persisted and queryable
    let (ok_upsert, ok_err) = mcp.call_tool(
        7,
        "upsert_opportunity",
        json!({ "human_approved": true, "opportunity": opp }),
    );
    assert!(!ok_err);
    assert_eq!(ok_upsert["outcome"], json!("inserted"));

    let (listed, _) = mcp.call_tool(8, "list_opportunities", json!({ "company_slug": "nvidia" }));
    assert_eq!(listed["count"], json!(1));

    let (fetched, _) = mcp.call_tool(
        9,
        "get_opportunity",
        json!({ "opportunity_id": "nvidia-jr2029015" }),
    );
    assert_eq!(fetched["req_id"], json!("JR2029015"));

    let (dedupe, _) = mcp.call_tool(
        10,
        "check_candidate_home_dedupe",
        json!({ "company_slug": "nvidia", "req_id": "jr2029015" }),
    );
    assert_eq!(dedupe["duplicate"], json!(true));

    // 6. check_company_policy & check_recruiter_lock block locked Tower Research Capital
    let (pol_block, pol_err) = mcp.call_tool(
        11,
        "check_company_policy",
        json!({
            "company_slug": "tower-research-capital",
            "opportunity_id": "tower-8099780"
        }),
    );
    assert!(!pol_err);
    assert_eq!(pol_block["status"], json!("paused"));
    assert_eq!(pol_block["pause_reason"], json!("RECRUITER_LOCK"));

    let (lock_res, _) = mcp.call_tool(
        12,
        "check_recruiter_lock",
        json!({ "company_slug": "tower-research-capital" }),
    );
    assert_eq!(lock_res["locked"], json!(true));
    assert_eq!(lock_res["pause_reason"], json!("RECRUITER_LOCK"));

    // 7. prepare_application_draft on unlocked company stops at STOP_BEFORE_SUBMIT
    let (draft_res, draft_err) = mcp.call_tool(
        13,
        "prepare_application_draft",
        json!({
            "human_approved": true,
            "company_slug": "nvidia",
            "opportunity_id": "nvidia-jr9999999"
        }),
    );
    assert!(!draft_err);
    assert_eq!(draft_res["status"], json!("paused"));
    assert_eq!(draft_res["pause_reason"], json!("STOP_BEFORE_SUBMIT"));

    // 8. save_interview_pack + get_interview_pack + reconcile_email_event + list_inbox_events
    let pack = InterviewPack {
        opportunity_id: OpportunityId::parse("nvidia-jr2029015").expect("id"),
        company_slug: CompanySlug::parse("nvidia").expect("slug"),
        resume_artifact: "resume-nvidia-gpu-cuda.pdf".to_owned(),
        jd_summary: "CUDA & LLVM compiler engineering".to_owned(),
        company_brief: "Accelerated computing leader".to_owned(),
        prep_topics: vec!["ElyMalloc".to_owned(), "CUDA kernels".to_owned()],
    };
    let (save_pack, pack_err) = mcp.call_tool(
        14,
        "save_interview_pack",
        json!({ "human_approved": true, "pack": pack }),
    );
    assert!(!pack_err);
    assert_eq!(save_pack["status"], json!("ok"));

    let (got_pack, _) = mcp.call_tool(
        15,
        "get_interview_pack",
        json!({ "opportunity_id": "nvidia-jr2029015" }),
    );
    assert_eq!(
        got_pack["resume_artifact"],
        json!("resume-nvidia-gpu-cuda.pdf")
    );

    let ev_record = EmailEventRecord {
        opportunity_id: Some(OpportunityId::parse("nvidia-jr2029015").expect("id")),
        company_slug: CompanySlug::parse("nvidia").expect("slug"),
        received_at_epoch: 1_797_300_123,
        event: EmailEvent::InterviewInvite {
            stage: "Technical Screen".to_owned(),
            scheduled_at: None,
        },
    };
    let (rec_ev, ev_err) = mcp.call_tool(
        16,
        "reconcile_email_event",
        json!({ "human_approved": true, "record": ev_record }),
    );
    assert!(!ev_err);
    assert_eq!(rec_ev["updated_status"], json!("interview"));

    let (inbox, _) = mcp.call_tool(17, "list_inbox_events", json!({ "company_slug": "nvidia" }));
    assert_eq!(inbox["count"], json!(1));

    // 8b. reconcile_receipts is read-only over a saved Gmail MCP export + tracker ledger
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../hunt-comms/tests/fixtures");
    let (receipts, receipts_err) = mcp.call_tool(
        30,
        "reconcile_receipts",
        json!({
            "account": "candidate@example.test",
            "ledger_path": fixtures.join("receipt-ledger.json"),
            "gmail_json_path": fixtures.join("receipt-gmail-mcp.json"),
            "day": "2026-12-15"
        }),
    );
    assert!(!receipts_err, "{receipts}");
    assert_eq!(receipts["counts"]["matched"], json!(1));
    assert_eq!(
        receipts["missing_receipt"][0]["opportunity_id"],
        json!("globex-2002")
    );
    assert_eq!(
        receipts["orphan_receipts"].as_array().map(Vec::len),
        Some(1)
    );

    let (bad, bad_err) = mcp.call_tool(
        31,
        "reconcile_receipts",
        json!({ "account": "candidate@example.test", "gmail_json": [{ "messages": [{ "id": "m1", "sender": "a@example.test", "subject": "s" }] }] }),
    );
    assert!(bad_err, "missing date must be a typed tool error: {bad}");

    // 9. send_outbound_message refuses Draft even when human_approved=true, succeeds when Approved
    let mut msg = RecruiterMessage {
        id: "msg-1".to_owned(),
        company_slug: CompanySlug::parse("nvidia").expect("slug"),
        opportunity_id: Some(OpportunityId::parse("nvidia-jr2029015").expect("id")),
        sender_label: "Candidate".to_owned(),
        channel: CommunicationChannel::LinkedInChat,
        direction: MessageDirection::Outbound,
        subject: None,
        body: "Happy to schedule the technical screen this week.".to_owned(),
        timestamp: "2026-12-14T21:00:00Z".to_owned(),
        approval_state: ReplyApprovalState::Draft,
    };

    let (draft_send, draft_send_err) = mcp.call_tool(
        18,
        "send_outbound_message",
        json!({
            "human_approved": true,
            "message": msg,
            "sent_at": "2026-12-14T21:05:00Z"
        }),
    );
    assert!(!draft_send_err);
    assert_eq!(draft_send["status"], json!("paused"));
    assert_eq!(draft_send["pause_reason"], json!("HUMAN_APPROVAL_REQUIRED"));

    msg.approve("2026-12-14T21:04:00Z").expect("approve draft");
    let (approved_send, approved_send_err) = mcp.call_tool(
        19,
        "send_outbound_message",
        json!({
            "human_approved": true,
            "message": msg,
            "sent_at": "2026-12-14T21:05:00Z",
            "external_message_id": "li-9988"
        }),
    );
    assert!(!approved_send_err);
    assert_eq!(approved_send["status"], json!("sent"));
    assert_eq!(
        approved_send["message"]["approval_state"]["state"],
        json!("sent")
    );

    mcp.shutdown();
}

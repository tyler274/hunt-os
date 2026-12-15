#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use hunt_desktop::{
    HuntDesktopHost, IpcRequest, OpportunityFilter, PublishPagesParams, SidecarError, SidecarKind,
    SidecarLaunchSpec, SidecarState, SidecarSupervisor,
};
use hunt_domain::{
    ApplicationStatus, AtsPlatform, CommunicationChannel, CompanyPolicy, CompanySlug,
    EngagementModel, InterviewPack, MessageDirection, Opportunity, OpportunityId, OpportunityKind,
    RecruiterChannel, RecruiterLock, RecruiterMessage, RecruiterThread, ReplyApprovalState,
    RoleTrack, SowStage, SubmittedVia,
};
use hunt_store::{decrypt_vault_json, EncryptedVaultEnvelope, SqliteStore, VaultSnapshotPayload};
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
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn seed_desktop_db(db_path: &PathBuf) {
    let mut store = SqliteStore::open(db_path).expect("open db");

    let w2 = Opportunity {
        id: OpportunityId::parse("acme-rust-1").expect("id"),
        company_slug: CompanySlug::parse("acme").expect("slug"),
        company_name: "Acme Systems".to_owned(),
        role: "Staff Rust Engineer".to_owned(),
        req_id: "REQ-001".to_owned(),
        ats: AtsPlatform::Greenhouse,
        track: RoleTrack::RustAndSystems,
        kind: OpportunityKind::FullTime {
            level: Some("Staff".to_owned()),
            compensation_range: Some("$210k-$290k".to_owned()),
        },
        location: "US Remote".to_owned(),
        remote_eligible: true,
        resume: "resume-rust-systems-agents.pdf".to_owned(),
        url: "https://example.org/jobs/1".to_owned(),
        wave: "Wave 1".to_owned(),
        status: ApplicationStatus::Interview,
        applied_date: Some("2026-12-14".to_owned()),
        submitted_via: SubmittedVia::User1Click,
        notes: "Clean public interview note".to_owned(),
    };
    store.upsert_opportunity(&w2).expect("seed w2");

    let b2b = Opportunity {
        id: OpportunityId::parse("nextdata-b2b-1").expect("id"),
        company_slug: CompanySlug::parse("nextdata").expect("slug"),
        company_name: "Nextdata".to_owned(),
        role: "Senior AI Platform Contract".to_owned(),
        req_id: "B2B-001".to_owned(),
        ats: AtsPlatform::Ashby,
        track: RoleTrack::B2bConsulting,
        kind: OpportunityKind::ContractB2B {
            billing_entity: "Dabney.moe".to_owned(),
            rate_range: Some("$200-$250/hr".to_owned()),
            engagement_model: EngagementModel::Retainer,
            sow_stage: SowStage::ProposalSent,
        },
        location: "US Remote".to_owned(),
        remote_eligible: true,
        resume: "resume-rust-systems-agents.pdf".to_owned(),
        url: "https://example.org/contracts/1".to_owned(),
        wave: "Dabney.moe B2B".to_owned(),
        status: ApplicationStatus::Queued,
        applied_date: None,
        submitted_via: SubmittedVia::Pending,
        notes: "Retainer scope".to_owned(),
    };
    store.upsert_opportunity(&b2b).expect("seed b2b");

    let tower = CompanySlug::parse("tower-research-capital").expect("slug");
    store
        .upsert_company_policy(&CompanyPolicy::new(
            tower,
            None,
            RecruiterLock::Locked {
                channel: RecruiterChannel::AgencyOutreach,
                reason: "Active agency representation".to_owned(),
            },
        ))
        .expect("seed recruiter lock");

    let thread = RecruiterThread {
        thread_id: "thread-acme-inmail".to_owned(),
        company_slug: w2.company_slug.clone(),
        opportunity_id: Some(w2.id.clone()),
        channel: CommunicationChannel::LinkedInInMail,
        counterpart_label: "Recruiter Lead".to_owned(),
        messages: vec![RecruiterMessage {
            id: "draft-1".to_owned(),
            company_slug: w2.company_slug.clone(),
            opportunity_id: Some(w2.id.clone()),
            sender_label: "Candidate".to_owned(),
            channel: CommunicationChannel::LinkedInInMail,
            direction: MessageDirection::Outbound,
            subject: Some("Re: Staff Rust Engineer".to_owned()),
            body: "PRIVATE-DESKTOP-DRAFT-777 Looking forward to speaking.".to_owned(),
            timestamp: "2026-12-15T09:00:00Z".to_owned(),
            approval_state: ReplyApprovalState::Draft,
        }],
    };
    store.upsert_recruiter_thread(&thread).expect("seed thread");

    let pack = InterviewPack {
        opportunity_id: w2.id.clone(),
        company_slug: w2.company_slug.clone(),
        resume_artifact: "resume-rust-systems-agents.pdf (sha256:abcdef01)".to_owned(),
        jd_summary: "Sandboxed Rust runtimes and verification".to_owned(),
        company_brief: "Acme Systems".to_owned(),
        prep_topics: vec!["ElyMalloc".to_owned(), "TLA+ formal proofs".to_owned()],
    };
    store.upsert_interview_pack(&pack).expect("seed pack");
}

#[test]
fn desktop_ipc_handlers_cover_all_commands_and_enforce_safety_gates() {
    let tmp = TempDirGuard::new("hunt-desktop-ipc");
    let db_path = tmp.path.join("hunt.db");
    let ui_dir = tmp.path.join("ui");
    let pages_out = tmp.path.join("pages-out");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(
        ui_dir.join("index.html"),
        "<!doctype html><title>HuntOS</title>",
    )
    .expect("index");
    fs::write(ui_dir.join("styles.css"), "body{}").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('ok');").expect("js");

    seed_desktop_db(&db_path);

    let mut host = HuntDesktopHost::open(Some(&db_path)).expect("open host");

    // 1. get_stats
    let stats_resp = host.handle_request(IpcRequest::GetStats {
        daily_goal: Some(100),
        campaign_name: None,
        updated_at: None,
    });
    assert!(stats_resp.ok);
    assert_eq!(stats_resp.data.expect("stats")["totals"]["all"], json!(2));

    // 2. list_opportunities (filtered by status & track)
    let opp_resp = host.handle_request(IpcRequest::ListOpportunities(OpportunityFilter {
        company_slug: Some("acme".to_owned()),
        status: Some("interview".to_owned()),
        track: Some("Rust & Systems".to_owned()),
        limit: Some(5),
    }));
    assert!(opp_resp.ok);
    assert_eq!(
        opp_resp.data.expect("opps").as_array().expect("arr").len(),
        1
    );

    // 3. list_contracts
    let contracts_resp = host.handle_request(IpcRequest::ListContracts);
    assert!(contracts_resp.ok);
    let contracts = contracts_resp.data.expect("contracts");
    assert_eq!(contracts.as_array().expect("arr").len(), 1);
    assert_eq!(contracts[0]["kind"]["billing_entity"], json!("Dabney.moe"));

    // 4. list_threads
    let threads_resp = host.handle_request(IpcRequest::ListThreads);
    assert!(threads_resp.ok);
    assert_eq!(
        threads_resp
            .data
            .expect("threads")
            .as_array()
            .expect("arr")
            .len(),
        1
    );

    // 5. get_interview_pack
    let pack_resp = host.handle_request(IpcRequest::GetInterviewPack {
        opportunity_id: "acme-rust-1".to_owned(),
    });
    assert!(pack_resp.ok);
    let pack_data = pack_resp.data.expect("pack");
    assert!(pack_data["markdown"]
        .as_str()
        .expect("md")
        .contains("Acme Systems"));
    assert!(pack_data["markdown"]
        .as_str()
        .expect("md")
        .contains("abcdef01"));

    // 6. check_policy (allowed vs RecruiterLock blocked)
    let allow_resp = host.handle_request(IpcRequest::CheckPolicy {
        company_slug: "acme".to_owned(),
        opportunity_id: "acme-rust-2".to_owned(),
    });
    assert!(allow_resp.ok);
    assert_eq!(allow_resp.data.expect("allow")["allowed"], json!(true));

    let block_resp = host.handle_request(IpcRequest::CheckPolicy {
        company_slug: "tower-research-capital".to_owned(),
        opportunity_id: "tower-99".to_owned(),
    });
    assert!(block_resp.ok);
    let block_data = block_resp.data.expect("block");
    assert_eq!(block_data["allowed"], json!(false));
    assert_eq!(block_data["pause_reason"], json!("RECRUITER_LOCK"));

    // 7. approve_reply succeeds Draft -> Approved (never Sent) and rejects second approval
    let approve_resp = host.handle_request(IpcRequest::ApproveReply {
        thread_id: "thread-acme-inmail".to_owned(),
        message_id: Some("draft-1".to_owned()),
        approved_at: "2026-12-15T09:30:00Z".to_owned(),
    });
    assert!(approve_resp.ok);
    assert_eq!(
        approve_resp.data.expect("approved")["approval_state"]["state"],
        json!("approved")
    );

    let repeat_approve = host.handle_request(IpcRequest::ApproveReply {
        thread_id: "thread-acme-inmail".to_owned(),
        message_id: Some("draft-1".to_owned()),
        approved_at: "2026-12-15T09:31:00Z".to_owned(),
    });
    assert!(!repeat_approve.ok);

    // 8. publish_pages writes zero-PII bundle + decryptable WebCrypto vault
    let vault_env_key = "HUNT_DESKTOP_TEST_VAULT_PASSPHRASE";
    let vault_pass = "desktop-ipc-vault-passphrase";
    // Test clean export using a subprocess or direct env check — verify clean non-encrypted publish first
    let clean_publish = host.handle_request(IpcRequest::PublishPages(PublishPagesParams {
        out_dir: pages_out.clone(),
        ui_dir: Some(ui_dir),
        encrypt_passphrase_env: None,
        daily_goal: Some(100),
        campaign_name: Some("Desktop Campaign".to_owned()),
        updated_at: Some("2026-12-15T10:00:00Z".to_owned()),
    }));
    assert!(clean_publish.ok);
    assert_eq!(
        clean_publish.data.expect("pub")["ui_assets_copied"],
        json!(3)
    );
    assert!(pages_out.join("index.html").is_file());
    assert!(pages_out.join("data/applications.json").is_file());
    assert!(pages_out.join("data/stats.json").is_file());

    // Encrypted vault export directly via SqliteStore + decrypt round-trip (avoids mutating process env in parallel tests)
    let vault_path = pages_out.join("data/encrypted-vault.json");
    host.store()
        .export_encrypted_vault(
            &vault_path,
            vault_pass,
            100,
            "Desktop Campaign",
            "2026-12-15T10:00:00Z",
        )
        .expect("export vault");
    let vault_raw = fs::read_to_string(&vault_path).expect("read vault");
    assert!(!vault_raw.contains("PRIVATE-DESKTOP-DRAFT-777"));
    let env_obj: EncryptedVaultEnvelope = serde_json::from_str(&vault_raw).expect("envelope");
    let decrypted = decrypt_vault_json(&env_obj, vault_pass).expect("decrypt");
    let payload: VaultSnapshotPayload = serde_json::from_str(&decrypted).expect("payload");
    assert_eq!(payload.threads.len(), 1);
    assert!(payload.threads[0].messages[0]
        .body
        .contains("PRIVATE-DESKTOP-DRAFT-777"));

    // Verify missing env var fails closed in IPC publish_pages
    let missing_env = host.handle_request(IpcRequest::PublishPages(PublishPagesParams {
        out_dir: tmp.path.join("no-write-missing-env"),
        ui_dir: None,
        encrypt_passphrase_env: Some(vault_env_key.to_owned()),
        daily_goal: None,
        campaign_name: None,
        updated_at: None,
    }));
    assert!(!missing_env.ok);
    assert!(!tmp.path.join("no-write-missing-env").exists());

    // 9. publish_pages fails closed BEFORE writing files when PII is present
    let mut leaky = host
        .store()
        .get_opportunity(&OpportunityId::parse("acme-rust-1").expect("id"))
        .expect("opp");
    leaky.notes = format!("Email {}@example.test immediately", "candidate");
    host.store_mut()
        .upsert_opportunity(&leaky)
        .expect("local upsert");

    let pii_out = tmp.path.join("pii-blocked-pages");
    let pii_resp = host.handle_request(IpcRequest::PublishPages(PublishPagesParams {
        out_dir: pii_out.clone(),
        ui_dir: None,
        encrypt_passphrase_env: None,
        daily_goal: None,
        campaign_name: None,
        updated_at: None,
    }));
    assert!(!pii_resp.ok);
    assert_eq!(pii_resp.error.expect("err").code, "PII_DETECTED");
    assert!(!pii_out.join("data/applications.json").exists());
}

#[test]
fn sidecar_supervisor_blocks_shells_captures_ndjson_and_reaps_children_cleanly() {
    let tmp = TempDirGuard::new("hunt-desktop-sidecar");
    let mut supervisor = SidecarSupervisor::new(32);

    // 1. Arbitrary shell interpreters and python -c are rejected fail-closed
    for bad_exec in ["sh", "bash", "/bin/sh", "cmd.exe", "powershell.exe"] {
        let err = supervisor
            .start(SidecarLaunchSpec {
                kind: SidecarKind::HuntMcp,
                executable: PathBuf::from(bad_exec),
                args: vec!["-c".to_owned(), "echo nope".to_owned()],
                working_dir: None,
                env: BTreeMap::new(),
            })
            .expect_err("shell must be rejected");
        assert!(matches!(err, SidecarError::DisallowedExecutable { .. }));
    }

    let py_inline_err = supervisor
        .start(SidecarLaunchSpec {
            kind: SidecarKind::AntigravityOrchestrator,
            executable: PathBuf::from("python3"),
            args: vec!["-c".to_owned(), "print('inline')".to_owned()],
            working_dir: None,
            env: BTreeMap::new(),
        })
        .expect_err("python -c must be rejected");
    assert!(matches!(
        py_inline_err,
        SidecarError::DisallowedArgument { .. }
    ));

    // 2. Spawn real supervised Python NDJSON sidecar script that emits telemetry + safety pause
    let script_path = tmp.path.join("mock_orchestrator.py");
    fs::write(
        &script_path,
        r#"import json, sys
print(json.dumps({"type": "thought", "role": "hunt_safe_drafting", "text": "Checking company policy"}), flush=True)
print(json.dumps({"type": "safety_pause", "pause_reason": "CAPTCHA", "detail": "Human verification detected"}), flush=True)
for line in sys.stdin:
    if line.strip() == "ping":
        print(json.dumps({"type": "pong"}), flush=True)
"#,
    )
    .expect("write mock sidecar script");

    let start_snap = supervisor
        .start(SidecarLaunchSpec {
            kind: SidecarKind::AntigravityOrchestrator,
            executable: PathBuf::from("python3"),
            args: vec!["-u".to_owned(), script_path.display().to_string()],
            working_dir: None,
            env: BTreeMap::new(),
        })
        .expect("start python sidecar");
    assert!(matches!(
        start_snap.state,
        SidecarState::Running {
            kind: SidecarKind::AntigravityOrchestrator,
            ..
        }
    ));

    supervisor
        .send_stdin_line("ping")
        .expect("send ping to sidecar stdin");

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut final_snap = supervisor.status();
    while Instant::now() < deadline {
        final_snap = supervisor.status();
        if final_snap.telemetry_buffered >= 3 && final_snap.safety_pause_count >= 1 {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }

    assert!(
        final_snap.telemetry_buffered >= 3,
        "expected >=3 NDJSON lines, got {:?}",
        final_snap.recent_telemetry
    );
    assert_eq!(final_snap.safety_pause_count, 1);
    assert!(final_snap
        .recent_telemetry
        .iter()
        .any(|line| line.is_safety_pause));

    // 3. Explicit stop cleanly terminates and reaps child
    let stopped = supervisor.stop().expect("stop sidecar");
    assert!(matches!(stopped.state, SidecarState::Exited { .. }));

    // 4. Dropping a supervisor with a live child also reaps it cleanly without leaking
    {
        let mut drop_supervisor = SidecarSupervisor::new(16);
        let snap = drop_supervisor
            .start(SidecarLaunchSpec {
                kind: SidecarKind::AntigravityOrchestrator,
                executable: PathBuf::from("python3"),
                args: vec!["-u".to_owned(), script_path.display().to_string()],
                working_dir: None,
                env: BTreeMap::new(),
            })
            .expect("start drop-test sidecar");
        assert!(matches!(snap.state, SidecarState::Running { .. }));
    }
}

#[test]
fn desktop_binary_healthcheck_and_stdio_ipc_roundtrip() {
    let tmp = TempDirGuard::new("hunt-desktop-bin");
    let db_path = tmp.path.join("hunt.db");
    seed_desktop_db(&db_path);

    // 1. --healthcheck
    let hc = Command::new(env!("CARGO_BIN_EXE_hunt-desktop"))
        .args(["--db", db_path.to_str().expect("utf8 db"), "--healthcheck"])
        .output()
        .expect("run hunt-desktop --healthcheck");
    assert!(hc.status.success());
    let hc_json: Value = serde_json::from_slice(&hc.stdout).expect("valid healthcheck JSON");
    assert_eq!(hc_json["ok"], json!(true));
    assert_eq!(hc_json["host"], json!("hunt-desktop"));
    assert_eq!(hc_json["schema_version"], json!(2));

    // 2. --stdio-ipc round-trip
    let mut child = Command::new(env!("CARGO_BIN_EXE_hunt-desktop"))
        .args(["--db", db_path.to_str().expect("utf8 db"), "--stdio-ipc"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hunt-desktop --stdio-ipc");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    for req in [
        json!({"command": "get_stats", "payload": {}}),
        json!({"command": "list_contracts"}),
        json!({"command": "sidecar_status"}),
    ] {
        writeln!(stdin, "{}", serde_json::to_string(&req).expect("json")).expect("write");
        stdin.flush().expect("flush");
        let mut line = String::new();
        let n = stdout.read_line(&mut line).expect("read");
        assert!(n > 0);
        let resp: Value = serde_json::from_str(line.trim()).expect("resp json");
        assert_eq!(resp["ok"], json!(true), "resp: {resp}");
    }

    drop(stdin);
    let status = child.wait().expect("wait exit");
    assert!(status.success());
}

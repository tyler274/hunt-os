#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Command;

use hunt_cli::{
    start_demo_server, start_local_server, DemoOptions, LocalServerConfig, DEMO_VAULT_PASSPHRASE,
};
use hunt_domain::{
    ApplicationStatus, AtsPlatform, CalendarDate, CommunicationChannel, CompanyPolicy, CompanySlug,
    EngagementModel, InterviewPack, MessageDirection, Opportunity, OpportunityId, OpportunityKind,
    RecruiterChannel, RecruiterLock, RecruiterMessage, RecruiterThread, ReplyApprovalState,
    RoleTrack, RollingCap, SowStage, SubmittedVia,
};
use hunt_store::{
    decrypt_vault_json, CampaignClock, EncryptedVaultEnvelope, SqliteStore, VaultSnapshotPayload,
    VAULT_CIPHER_ID, VAULT_ENVELOPE_VERSION, VAULT_KDF_ID, VAULT_PBKDF2_ITERATIONS,
};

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

fn hunt_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_hunt"))
}

#[test]
fn hunt_cli_imports_closed_rows_and_counts_them_apart_from_declines() {
    let tmp = TempDirGuard::new("hunt-cli-closed");
    let db_path = tmp.path.join("hunt.db");
    let input_json = tmp.path.join("applications.json");
    let row = |id: &str, status: &str, submitted_via: &str| {
        serde_json::json!({
            "id": id,
            "company": "Yacht Club Games",
            "role": "Gameplay Programmer",
            "reqId": id,
            "ats": "Ashby",
            "track": "Rust & Systems",
            "location": "Remote",
            "remoteEligible": true,
            "compensation": "",
            "resume": "resume.pdf",
            "url": format!("https://example.org/jobs/{id}"),
            "wave": "Wave 1",
            "status": status,
            "appliedDate": "2026-12-17",
            "submittedVia": submitted_via,
            "notes": "This position has been filled"
        })
    };
    let fixture = serde_json::json!({
        "schemaVersion": 1,
        "updatedAt": "2026-12-17T23:59:00Z",
        "dailyGoal": 100,
        "campaignName": "Closed Status",
        "applications": [
            row("ycg-closed-before-submit", "closed", "pending"),
            row("ycg-closed-after-submit", "closed", "user_submitted"),
            row("ycg-declined", "declined", "user_submitted"),
        ]
    });
    fs::write(&input_json, fixture.to_string()).expect("write fixture json");

    let import_out = hunt_bin()
        .arg("import")
        .arg(&input_json)
        .arg("--db")
        .arg(&db_path)
        .output()
        .expect("run hunt import");
    assert!(
        import_out.status.success(),
        "import failed: {}",
        String::from_utf8_lossy(&import_out.stderr)
    );

    let store = SqliteStore::open(&db_path).expect("open db");
    let closed = store
        .get_opportunity(&OpportunityId::parse("ycg-closed-before-submit").expect("valid id"))
        .expect("closed row imported");
    assert_eq!(closed.status, ApplicationStatus::Closed);
    drop(store);

    let stats_out = hunt_bin()
        .args(["stats", "--today", "2026-12-17", "--db"])
        .arg(&db_path)
        .output()
        .expect("run hunt stats");
    let stats_stdout = String::from_utf8_lossy(&stats_out.stdout);
    assert!(stats_out.status.success(), "stdout: {stats_stdout}");
    assert!(
        stats_stdout.contains("declined=1 closed=2"),
        "stdout: {stats_stdout}"
    );
    // The posting that closed before submission never counts as submitted.
    assert!(
        stats_stdout.contains("Campaign Progress: submitted=2 active_submitted=0"),
        "stdout: {stats_stdout}"
    );

    // The live JSON API loads `closed` rows instead of failing the whole ledger. Pin the
    // campaign day to the fixture's so "submitted today" holds at any wall-clock time.
    let mut config = LocalServerConfig::new(db_path.clone(), None, 0);
    config.clock = CampaignClock::Fixed(CalendarDate::parse("2026-12-17").expect("valid date"));
    let handle = start_local_server(config).expect("start loopback server");
    let addr = handle.addr();

    let (s_apps, b_apps) = tcp_http_request(
        addr,
        "GET /api/applications HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_apps, 200, "body: {b_apps}");
    let apps: serde_json::Value = serde_json::from_str(&b_apps).expect("apps json");
    let statuses: BTreeMap<String, String> = apps["applications"]
        .as_array()
        .expect("applications array")
        .iter()
        .map(|row| {
            (
                row["id"].as_str().expect("id").to_owned(),
                row["status"].as_str().expect("status").to_owned(),
            )
        })
        .collect();
    assert_eq!(statuses["ycg-closed-before-submit"], "closed");
    assert_eq!(statuses["ycg-closed-after-submit"], "closed");
    assert_eq!(statuses["ycg-declined"], "declined");

    let (s_stats, b_stats) =
        tcp_http_request(addr, "GET /api/stats HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_stats, 200, "body: {b_stats}");
    let stats: serde_json::Value = serde_json::from_str(&b_stats).expect("stats json");
    assert_eq!(stats["totals"]["all"], serde_json::json!(3));
    assert_eq!(stats["totals"]["closed"], serde_json::json!(2));
    assert_eq!(stats["totals"]["declined"], serde_json::json!(1));
    // The declined and closed-after-submission rows were campaign submissions today;
    // the posting that closed before submission was not.
    assert_eq!(stats["totals"]["submittedToday"], serde_json::json!(2));
    let closed_bucket = stats["byStatus"]
        .as_array()
        .expect("byStatus array")
        .iter()
        .find(|row| row["status"] == "closed")
        .expect("closed status bucket");
    assert_eq!(closed_bucket["count"], serde_json::json!(2));
}

#[test]
fn hunt_cli_import_stats_contracts_policy_and_publish_end_to_end() {
    let tmp = TempDirGuard::new("hunt-cli-e2e");
    let db_path = tmp.path.join("hunt.db");
    let input_json = tmp.path.join("applications.json");
    let out_dir = tmp.path.join("pages-data");

    let fixture = r#"{
      "schemaVersion": 1,
      "updatedAt": "2026-12-14T23:59:00Z",
      "dailyGoal": 100,
      "campaignName": "CLI E2E Campaign",
      "applications": [
        {
          "id": "nvidia-jr2029015",
          "company": "NVIDIA",
          "role": "Senior Compiler Engineer",
          "reqId": "JR2029015",
          "ats": "Workday",
          "track": "GPU & Silicon",
          "location": "Santa Clara, CA",
          "remoteEligible": true,
          "compensation": "$157.5k-$299k",
          "resume": "resume-nvidia-gpu-cuda.pdf",
          "url": "https://nvidia.wd5.myworkdayjobs.com/en-US/NVIDIAExternalCareerSite",
          "wave": "NVIDIA Wave 1",
          "status": "submitted",
          "appliedDate": "2026-12-14",
          "submittedVia": "agent_auto",
          "notes": "Verified Application Received"
        },
        {
          "id": "google-81025931946140358",
          "company": "Google",
          "role": "SWE III, Infrastructure",
          "reqId": "81025931946140358",
          "ats": "Google",
          "track": "Rust & Systems",
          "location": "Seattle, WA",
          "remoteEligible": false,
          "compensation": "$147k-$210k",
          "resume": "resume-google-rust-systems.pdf",
          "url": "https://www.google.com/about/careers/applications/jobs/results/81025931946140358",
          "wave": "Google Top 3",
          "status": "submitted",
          "appliedDate": "2026-12-14",
          "submittedVia": "user_submitted",
          "notes": "Submitted via Google Careers"
        }
      ]
    }"#;
    fs::write(&input_json, fixture).expect("write fixture json");

    // 1. hunt import
    let import_out = hunt_bin()
        .arg("import")
        .arg(&input_json)
        .arg("--db")
        .arg(&db_path)
        .output()
        .expect("run hunt import");
    assert!(
        import_out.status.success(),
        "import failed: {}",
        String::from_utf8_lossy(&import_out.stderr)
    );
    let import_stdout = String::from_utf8_lossy(&import_out.stdout);
    assert!(
        import_stdout.contains("inserted=2"),
        "stdout: {import_stdout}"
    );
    assert!(import_stdout.contains("total=2"), "stdout: {import_stdout}");

    // Seed a Dabney.moe ContractB2B opportunity and policies directly via SqliteStore.
    {
        let mut store = SqliteStore::open(&db_path).expect("open db");
        let b2b = Opportunity {
            id: OpportunityId::parse("nextdata-b2b-01").expect("valid id"),
            company_slug: CompanySlug::parse("nextdata").expect("valid slug"),
            company_name: "Nextdata".to_owned(),
            role: "Senior AI Platform Engineer Contract".to_owned(),
            req_id: "5ffeb13d".to_owned(),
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
            url: "https://jobs.ashbyhq.com/nextdata/5ffeb13d".to_owned(),
            wave: "Dabney.moe B2B".to_owned(),
            status: ApplicationStatus::Queued,
            applied_date: None,
            submitted_via: SubmittedVia::Pending,
            notes: "Fixed-scope retainer proposal".to_owned(),
        };
        store.upsert_opportunity(&b2b).expect("insert b2b");

        let tower_slug = CompanySlug::parse("tower-research-capital").expect("valid slug");
        let tower_policy = CompanyPolicy::new(
            tower_slug,
            None,
            RecruiterLock::Locked {
                channel: RecruiterChannel::AgencyOutreach,
                reason: "Active recruiter coordination".to_owned(),
            },
        );
        store
            .upsert_company_policy(&tower_policy)
            .expect("upsert tower lock");

        let google_slug = CompanySlug::parse("google").expect("valid slug");
        let google_policy = CompanyPolicy::new(
            google_slug,
            Some(RollingCap::new(1, 30).expect("cap")),
            RecruiterLock::Unlocked,
        );
        store
            .upsert_company_policy(&google_policy)
            .expect("upsert google cap");
    }

    // 2. hunt stats
    let stats_out = hunt_bin()
        .arg("stats")
        .arg("--db")
        .arg(&db_path)
        .output()
        .expect("run hunt stats");
    assert!(stats_out.status.success());
    let stats_stdout = String::from_utf8_lossy(&stats_out.stdout);
    assert!(
        stats_stdout.contains("Total: 3 opportunities"),
        "stdout: {stats_stdout}"
    );
    assert!(
        stats_stdout.contains("W-2 Full-Time=2 (submitted=2) | B2B Contract=1 (submitted=0)"),
        "stdout: {stats_stdout}"
    );
    assert!(
        stats_stdout.contains("GPU & Silicon"),
        "stdout: {stats_stdout}"
    );

    // 3. hunt contracts
    let contracts_out = hunt_bin()
        .arg("contracts")
        .arg("--db")
        .arg(&db_path)
        .output()
        .expect("run hunt contracts");
    assert!(contracts_out.status.success());
    let contracts_stdout = String::from_utf8_lossy(&contracts_out.stdout);
    assert!(
        contracts_stdout.contains("CONTRACTS (1):"),
        "stdout: {contracts_stdout}"
    );
    assert!(
        contracts_stdout.contains("entity=Dabney.moe"),
        "stdout: {contracts_stdout}"
    );
    assert!(
        contracts_stdout.contains("rate=$200-$250/hr"),
        "stdout: {contracts_stdout}"
    );
    assert!(
        contracts_stdout.contains("model=Retainer"),
        "stdout: {contracts_stdout}"
    );
    assert!(
        contracts_stdout.contains("sow=ProposalSent"),
        "stdout: {contracts_stdout}"
    );

    // 4a. hunt check-policy -> ALLOW (exit 0)
    let allow_out = hunt_bin()
        .args([
            "check-policy",
            "--db",
            db_path.to_str().expect("utf8 db path"),
            "--company",
            "nvidia",
            "--opportunity",
            "nvidia-jr9999999",
        ])
        .output()
        .expect("run hunt check-policy allow");
    assert_eq!(allow_out.status.code(), Some(0));
    let allow_stdout = String::from_utf8_lossy(&allow_out.stdout);
    assert!(allow_stdout.starts_with("ALLOW:"), "stdout: {allow_stdout}");

    // 4b. hunt check-policy -> BLOCK on RecruiterLock (exit 2)
    let lock_out = hunt_bin()
        .args([
            "check-policy",
            "--db",
            db_path.to_str().expect("utf8 db path"),
            "--company",
            "tower-research-capital",
            "--opportunity",
            "tower-8099780",
        ])
        .output()
        .expect("run hunt check-policy lock");
    assert_eq!(lock_out.status.code(), Some(2));
    let lock_stdout = String::from_utf8_lossy(&lock_out.stdout);
    assert!(lock_stdout.starts_with("BLOCK:"), "stdout: {lock_stdout}");
    assert!(
        lock_stdout.contains("recruiter lock"),
        "stdout: {lock_stdout}"
    );

    // 4c. hunt check-policy -> BLOCK on rolling cap (exit 2)
    let cap_out = hunt_bin()
        .args([
            "check-policy",
            "--db",
            db_path.to_str().expect("utf8 db path"),
            "--company",
            "google",
            "--opportunity",
            "google-123875894824444614",
        ])
        .output()
        .expect("run hunt check-policy cap");
    assert_eq!(cap_out.status.code(), Some(2));
    let cap_stdout = String::from_utf8_lossy(&cap_out.stdout);
    assert!(cap_stdout.starts_with("BLOCK:"), "stdout: {cap_stdout}");
    assert!(cap_stdout.contains("rolling cap"), "stdout: {cap_stdout}");

    // 5. hunt publish-pages
    let publish_out = hunt_bin()
        .arg("publish-pages")
        .arg("--db")
        .arg(&db_path)
        .arg("--out")
        .arg(&out_dir)
        .output()
        .expect("run hunt publish-pages");
    assert!(
        publish_out.status.success(),
        "publish failed: {}",
        String::from_utf8_lossy(&publish_out.stderr)
    );
    let publish_stdout = String::from_utf8_lossy(&publish_out.stdout);
    assert!(
        publish_stdout.contains("validated_zero_pii_records=3"),
        "stdout: {publish_stdout}"
    );
    assert!(out_dir.join("applications.json").is_file());
    assert!(out_dir.join("stats.json").is_file());
}

#[test]
fn resume_studio_matches_cli_and_rejects_cross_origin_or_unsafe_requests() {
    let tmp = TempDirGuard::new("hunt-studio");
    let server =
        start_local_server(LocalServerConfig::new(tmp.path.join("hunt.db"), None, 0)).unwrap();
    let addr = server.addr();
    let source = "\\begin{itemize} \\itemsep -2pt\n\\item Python\n\\item Rust\n\\end{itemize}";
    let body = serde_json::json!({"latex": source, "jd": "Rust Java"}).to_string();
    let request = format!("POST /api/resumes/tailor HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let (status, response) = tcp_http_request(addr, &request);
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(json["matches"], serde_json::json!(["rust"]));
    let tex = tmp.path.join("base.tex");
    let jd = tmp.path.join("jd.txt");
    fs::write(&tex, source).unwrap();
    fs::write(&jd, "Rust Java").unwrap();
    let cli = hunt_bin()
        .args(["resume", "tailor"])
        .arg(&tex)
        .arg(&jd)
        .output()
        .unwrap();
    assert!(cli.status.success());
    assert_eq!(
        json["latex"],
        String::from_utf8(cli.stdout).unwrap().trim_end()
    );
    assert_eq!(fs::read_to_string(&tex).unwrap(), source);
    let existing = tmp.path.join("existing.pdf");
    fs::write(&existing, b"original").unwrap();
    let result = hunt_bin()
        .args(["resume", "compile"])
        .arg(&tex)
        .arg(&existing)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read(&existing).unwrap(), b"original");
    for invalid in [
        request.replace(&format!("http://{addr}"), "https://external.invalid"),
        request.replace("application/json", "text/plain"),
        format!("GET /api/resumes/pdf/%2e%2e%2fsecret.pdf HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
    ] {
        assert_eq!(tcp_http_request(addr, &invalid).0, 400);
    }
}

#[test]
fn hunt_cli_verify_resume_and_discover_reject_invalid_inputs_cleanly() {
    let tmp = TempDirGuard::new("hunt-cli-ats-err");
    let missing_pdf = tmp.path.join("does-not-exist.pdf");

    // verify-resume fails closed on missing PDF with exit code 1
    let verify_missing = hunt_bin()
        .arg("verify-resume")
        .arg(&missing_pdf)
        .output()
        .expect("run hunt verify-resume missing");
    assert_eq!(verify_missing.status.code(), Some(1));
    let verify_stderr = String::from_utf8_lossy(&verify_missing.stderr);
    assert!(
        verify_stderr.contains("resume verification failed"),
        "stderr: {verify_stderr}"
    );

    // discover rejects unsupported ATS provider cleanly
    let bad_ats = hunt_bin()
        .args(["discover", "--ats", "unknown-ats", "--board", "demo"])
        .output()
        .expect("run hunt discover bad ats");
    assert_eq!(bad_ats.status.code(), Some(1));
    let bad_ats_stderr = String::from_utf8_lossy(&bad_ats.stderr);
    assert!(
        bad_ats_stderr.contains("unsupported --ats provider"),
        "stderr: {bad_ats_stderr}"
    );

    // discover rejects malformed workday board spec cleanly
    let bad_wd = hunt_bin()
        .args(["discover", "--ats", "workday", "--board", "nvidia"])
        .output()
        .expect("run hunt discover bad workday");
    assert_eq!(bad_wd.status.code(), Some(1));
    let bad_wd_stderr = String::from_utf8_lossy(&bad_wd.stderr);
    assert!(
        bad_wd_stderr.contains("<tenant>:<wdN>:<site>"),
        "stderr: {bad_wd_stderr}"
    );
}

#[test]
fn hunt_cli_threads_and_prep_render_unified_comms_and_interview_pack() {
    let tmp = TempDirGuard::new("hunt-cli-comms");
    let db_path = tmp.path.join("hunt.db");

    {
        let mut store = SqliteStore::open(&db_path).expect("open db");
        let opp = Opportunity {
            id: OpportunityId::parse("hippocratic-ai-16bc4536").expect("id"),
            company_slug: CompanySlug::parse("hippocratic-ai").expect("slug"),
            company_name: "Hippocratic AI".to_owned(),
            role: "Senior AI Systems Engineer".to_owned(),
            req_id: "16BC4536".to_owned(),
            ats: AtsPlatform::Ashby,
            track: RoleTrack::HealthcareAndGenomics,
            kind: OpportunityKind::FullTime {
                level: Some("Senior".to_owned()),
                compensation_range: None,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-health-bio-genomics.pdf".to_owned(),
            url: "https://example.org/jobs/16bc4536".to_owned(),
            wave: "Wave 2".to_owned(),
            status: ApplicationStatus::Interview,
            applied_date: Some("2026-12-13".to_owned()),
            submitted_via: SubmittedVia::User1Click,
            notes: "Recruiter screen scheduled".to_owned(),
        };
        store.upsert_opportunity(&opp).expect("seed opp");

        let thread = RecruiterThread {
            thread_id: "thread-hippocratic-inmail".to_owned(),
            company_slug: opp.company_slug.clone(),
            opportunity_id: Some(opp.id.clone()),
            channel: CommunicationChannel::LinkedInInMail,
            counterpart_label: "Recruiting Lead".to_owned(),
            messages: vec![RecruiterMessage {
                id: "m-1".to_owned(),
                company_slug: opp.company_slug.clone(),
                opportunity_id: Some(opp.id.clone()),
                sender_label: "Candidate".to_owned(),
                channel: CommunicationChannel::LinkedInInMail,
                direction: MessageDirection::Outbound,
                subject: Some("Re: Senior AI Systems Engineer".to_owned()),
                body: "Looking forward to our conversation.".to_owned(),
                timestamp: "2026-12-14T20:00:00Z".to_owned(),
                approval_state: ReplyApprovalState::Draft,
            }],
        };
        store.upsert_recruiter_thread(&thread).expect("seed thread");

        let pack = InterviewPack {
            opportunity_id: opp.id.clone(),
            company_slug: opp.company_slug.clone(),
            resume_artifact: "resume-health-bio-genomics.pdf (sha256:deadbeef)".to_owned(),
            jd_summary: "Zero-PHI clinical voice agents and tool-calling pipelines".to_owned(),
            company_brief: "Hippocratic AI — Senior AI Systems Engineer".to_owned(),
            prep_topics: vec!["Grounded Experience (Coda Health)".to_owned()],
        };
        store.upsert_interview_pack(&pack).expect("seed pack");
    }

    let threads_out = hunt_bin()
        .args(["threads", "--db", db_path.to_str().expect("utf8 db")])
        .output()
        .expect("run hunt threads");
    assert!(threads_out.status.success());
    let threads_stdout = String::from_utf8_lossy(&threads_out.stdout);
    assert!(
        threads_stdout.contains("THREADS (1):"),
        "stdout: {threads_stdout}"
    );
    assert!(
        threads_stdout.contains("channel=linkedin_inmail"),
        "stdout: {threads_stdout}"
    );
    assert!(
        threads_stdout.contains("latest_state=draft"),
        "stdout: {threads_stdout}"
    );
    assert!(
        threads_stdout.contains("unapproved_drafts=true"),
        "stdout: {threads_stdout}"
    );

    let prep_out = hunt_bin()
        .args([
            "prep",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--opportunity",
            "hippocratic-ai-16bc4536",
        ])
        .output()
        .expect("run hunt prep");
    assert!(prep_out.status.success());
    let prep_stdout = String::from_utf8_lossy(&prep_out.stdout);
    assert!(
        prep_stdout.contains("# Interview Prep Pack: Hippocratic AI"),
        "stdout: {prep_stdout}"
    );
    assert!(
        prep_stdout.contains("sha256:deadbeef"),
        "stdout: {prep_stdout}"
    );
    assert!(
        prep_stdout.contains("Grounded Experience (Coda Health)"),
        "stdout: {prep_stdout}"
    );
}

#[test]
fn hunt_cli_publish_pages_bundles_ui_and_decryptable_encrypted_vault() {
    let tmp = TempDirGuard::new("hunt-cli-vault-pages");
    let db_path = tmp.path.join("hunt.db");
    let ui_dir = tmp.path.join("ui-static");
    let out_dir = tmp.path.join("pages-dist");

    fs::create_dir_all(&ui_dir).expect("create mock ui dir");
    fs::write(
        ui_dir.join("index.html"),
        "<!doctype html><title>HuntOS</title>",
    )
    .expect("index");
    fs::write(ui_dir.join("styles.css"), "body { margin: 0; }").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('hunt-os');").expect("js");

    {
        let mut store = SqliteStore::open(&db_path).expect("open db");
        let opp = Opportunity {
            id: OpportunityId::parse("acme-rust-99").expect("id"),
            company_slug: CompanySlug::parse("acme").expect("slug"),
            company_name: "Acme Systems".to_owned(),
            role: "Staff Rust Engineer".to_owned(),
            req_id: "REQ-99".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: Some("Staff".to_owned()),
                compensation_range: Some("$210k-$290k".to_owned()),
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-rust-systems-agents.pdf".to_owned(),
            url: "https://example.org/jobs/99".to_owned(),
            wave: "Wave 1".to_owned(),
            status: ApplicationStatus::Interview,
            applied_date: Some("2026-12-14".to_owned()),
            submitted_via: SubmittedVia::User1Click,
            notes: "Clean public note".to_owned(),
        };
        store.upsert_opportunity(&opp).expect("seed opp");

        let thread = RecruiterThread {
            thread_id: "thread-acme-private".to_owned(),
            company_slug: opp.company_slug.clone(),
            opportunity_id: Some(opp.id.clone()),
            channel: CommunicationChannel::LinkedInInMail,
            counterpart_label: "Recruiter".to_owned(),
            messages: vec![RecruiterMessage {
                id: "priv-msg-1".to_owned(),
                company_slug: opp.company_slug.clone(),
                opportunity_id: Some(opp.id.clone()),
                sender_label: "Recruiter".to_owned(),
                channel: CommunicationChannel::LinkedInInMail,
                direction: MessageDirection::Inbound,
                subject: Some("Staff Rust Interview".to_owned()),
                body: "PRIVATE-THREAD-NOTE-98765 confidential scheduling detail".to_owned(),
                timestamp: "2026-12-14T21:00:00Z".to_owned(),
                approval_state: ReplyApprovalState::Draft,
            }],
        };
        store.upsert_recruiter_thread(&thread).expect("seed thread");

        let pack = InterviewPack {
            opportunity_id: opp.id.clone(),
            company_slug: opp.company_slug.clone(),
            resume_artifact: "resume-rust-systems-agents.pdf (sha256:cafebabe)".to_owned(),
            jd_summary: "Rust runtime internals".to_owned(),
            company_brief: "Acme Systems".to_owned(),
            prep_topics: vec!["ElyMalloc".to_owned()],
        };
        store.upsert_interview_pack(&pack).expect("seed pack");
    }

    let passphrase = "vault-integration-passphrase-test";
    let publish_out = hunt_bin()
        .args([
            "publish-pages",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--out",
            out_dir.to_str().expect("utf8 out"),
            "--ui-dir",
            ui_dir.to_str().expect("utf8 ui"),
            "--encrypt-passphrase-env",
            "HUNT_TEST_VAULT_KEY",
        ])
        .env("HUNT_TEST_VAULT_KEY", passphrase)
        .output()
        .expect("run hunt publish-pages encrypted");
    assert!(
        publish_out.status.success(),
        "publish-pages failed: {}",
        String::from_utf8_lossy(&publish_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&publish_out.stdout);
    assert!(stdout.contains("ui_assets_copied=3"), "stdout: {stdout}");
    assert!(stdout.contains("encrypted_vault="), "stdout: {stdout}");

    assert!(out_dir.join("index.html").is_file());
    assert!(out_dir.join("styles.css").is_file());
    assert!(out_dir.join("app.js").is_file());
    assert!(out_dir.join("data/applications.json").is_file());
    assert!(out_dir.join("data/stats.json").is_file());
    let vault_path = out_dir.join("data/encrypted-vault.json");
    assert!(vault_path.is_file());

    let vault_raw = fs::read_to_string(&vault_path).expect("read encrypted vault");
    assert!(!vault_raw.contains("PRIVATE-THREAD-NOTE-98765"));
    assert!(!vault_raw.contains("cafebabe"));

    let envelope: EncryptedVaultEnvelope =
        serde_json::from_str(&vault_raw).expect("parse vault envelope");
    assert_eq!(envelope.version, VAULT_ENVELOPE_VERSION);
    assert_eq!(envelope.kdf, VAULT_KDF_ID);
    assert_eq!(envelope.iterations, VAULT_PBKDF2_ITERATIONS);
    assert_eq!(envelope.cipher, VAULT_CIPHER_ID);

    let plaintext = decrypt_vault_json(&envelope, passphrase).expect("decrypt vault");
    let snapshot: VaultSnapshotPayload =
        serde_json::from_str(&plaintext).expect("parse vault payload");
    assert_eq!(snapshot.opportunities.len(), 1);
    assert_eq!(snapshot.threads.len(), 1);
    assert!(snapshot.threads[0].messages[0]
        .body
        .contains("PRIVATE-THREAD-NOTE-98765"));
    assert_eq!(snapshot.interview_packs.len(), 1);
    assert!(snapshot.interview_packs[0]
        .resume_artifact
        .contains("cafebabe"));

    let missing_env_out = hunt_bin()
        .args([
            "publish-pages",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--out",
            tmp.path.join("should-not-write").to_str().expect("utf8"),
            "--encrypt-passphrase-env",
            "HUNT_UNSET_VAULT_KEY_999",
        ])
        .env_remove("HUNT_UNSET_VAULT_KEY_999")
        .output()
        .expect("run publish-pages missing env");
    assert_eq!(missing_env_out.status.code(), Some(1));
    assert!(!tmp.path.join("should-not-write").exists());
}

const FUTURE_MIGRATION: &str = "m29991231_000001_future_feature";

/// Records a migration this binary does not know, as a newer `hunt` build would.
fn record_future_migration(db_path: &std::path::Path) {
    use sea_orm::{ActiveModelTrait, ConnectOptions, Database, Set};
    use sea_orm_migration::seaql_migrations;

    let path = db_path.to_path_buf();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("runtime")
        .block_on(async move {
            let mut opts = ConnectOptions::new("sqlite://future.db");
            opts.max_connections(1)
                .sqlx_logging(false)
                .map_sqlx_sqlite_opts(move |s| s.filename(&path));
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

#[test]
fn hunt_serve_health_reports_schema_and_refuses_a_newer_ledger() {
    let tmp = TempDirGuard::new("hunt-serve-schema");
    let db_path = tmp.path.join("hunt.db");
    let handle = start_local_server(LocalServerConfig::new(db_path.clone(), None, 0))
        .expect("start loopback server");
    let addr = handle.addr();

    let (status, body) =
        tcp_http_request(addr, "GET /api/health HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(status, 200);
    let health: serde_json::Value = serde_json::from_str(&body).expect("health json");
    assert_eq!(health["ok"], serde_json::json!(true));
    assert_eq!(health["mode"], serde_json::json!("local_live"));
    assert_eq!(health["schema"]["status"], serde_json::json!("current"));
    assert_eq!(health["schema"]["pending"], serde_json::json!([]));

    // A newer binary migrates the live ledger while this server keeps running.
    record_future_migration(&db_path);

    let (status, body) =
        tcp_http_request(addr, "GET /api/health HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(status, 503);
    let health: serde_json::Value = serde_json::from_str(&body).expect("health json");
    assert_eq!(health["ok"], serde_json::json!(false));
    assert_eq!(health["mode"], serde_json::json!("local_live"));
    assert_eq!(
        health["schema"]["status"],
        serde_json::json!("newer_than_binary")
    );
    assert_eq!(
        health["schema"]["unknown"],
        serde_json::json!([FUTURE_MIGRATION])
    );
    let error = health["error"].as_str().expect("error text");
    assert!(error.contains("database schema is newer than this hunt binary"));
    assert!(error.contains("rebuild and restart hunt serve"));

    let (status, body) = tcp_http_request(
        addr,
        "GET /api/applications HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(status, 500);
    assert!(body.contains("database schema is newer than this hunt binary"));
    handle.shutdown();

    // A fresh `hunt serve` refuses to start against the newer ledger.
    let out = hunt_bin()
        .args([
            "serve",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--port",
            "0",
        ])
        .output()
        .expect("run hunt serve");
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("database schema is newer than this hunt binary")
            && stderr.contains(FUTURE_MIGRATION)
            && stderr.contains("rebuild and restart hunt serve"),
        "unexpected stderr: {stderr}"
    );
}

fn tcp_http_request_raw(
    addr: SocketAddr,
    request: &str,
) -> (u16, BTreeMap<String, String>, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).expect("connect loopback server");
    stream
        .write_all(request.as_bytes())
        .expect("write http request");
    stream.flush().expect("flush http request");

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read http response");
    let split_idx = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("valid HTTP response framing");
    let head = std::str::from_utf8(&raw[..split_idx]).expect("utf8 HTTP headers");
    let body = raw[split_idx + 4..].to_vec();

    let mut lines = head.lines();
    let status_line = lines.next().expect("status line");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse::<u16>()
        .expect("numeric status code");

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    (status_code, headers, body)
}

fn tcp_http_request(addr: SocketAddr, request: &str) -> (u16, String) {
    let (status_code, _headers, body) = tcp_http_request_raw(addr, request);
    (
        status_code,
        String::from_utf8(body).expect("utf8 HTTP response body"),
    )
}

#[test]
fn hunt_cli_sync_gmail_reconciles_fixture_idempotently_and_supports_dry_run() {
    let tmp = TempDirGuard::new("hunt-cli-sync-gmail");
    let db_path = tmp.path.join("hunt.db");
    let fixture_path = tmp.path.join("gmail-fixture.json");

    {
        let mut store = SqliteStore::open(&db_path).expect("open db");
        let opp = Opportunity {
            id: OpportunityId::parse("hippocratic-ai-16bc4536").expect("id"),
            company_slug: CompanySlug::parse("hippocratic-ai").expect("slug"),
            company_name: "Hippocratic AI".to_owned(),
            role: "Senior AI Systems Engineer".to_owned(),
            req_id: "16BC4536".to_owned(),
            ats: AtsPlatform::Ashby,
            track: RoleTrack::HealthcareAndGenomics,
            kind: OpportunityKind::FullTime {
                level: Some("Senior".to_owned()),
                compensation_range: None,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-health-bio-genomics.pdf".to_owned(),
            url: "https://example.org/jobs/16bc4536".to_owned(),
            wave: "Wave 2".to_owned(),
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-13".to_owned()),
            submitted_via: SubmittedVia::User1Click,
            notes: "Initial submission".to_owned(),
        };
        store.upsert_opportunity(&opp).expect("seed opp");
    }

    let li_hit_reply = format!("{}@{}", "hit-reply", "linkedin.com");
    let fixture = serde_json::json!({
        "messages": [
            {
                "message_id": "gmail-invite-101",
                "from_address": format!("Recruiting <{}@{}>", "recruiting", "example.com"),
                "reply_to": null,
                "subject": "Interview invitation at Hippocratic AI",
                "snippet": "Schedule your recruiter screen via you.ashbyhq.com",
                "body_text": "We would love to invite you to interview for Senior AI Systems Engineer (Job ID: 16BC4536).",
                "received_at": "2026-12-15T09:00:00Z",
                "received_at_epoch": 1_797_354_000,
                "headers": {}
            },
            {
                "message_id": "gmail-li-reply-102",
                "from_address": format!("Recruiter Lead <{li_hit_reply}>"),
                "reply_to": li_hit_reply,
                "subject": "Message replied: Senior AI Systems Engineer at Hippocratic AI",
                "snippet": "Great connecting on LinkedIn!",
                "body_text": "Reply at https://www.linkedin.com/messaging/thread/2-xyz789/",
                "received_at": "2026-12-15T09:15:00Z",
                "received_at_epoch": 1_797_354_900,
                "headers": {}
            }
        ]
    });
    fs::write(
        &fixture_path,
        serde_json::to_string_pretty(&fixture).expect("json"),
    )
    .expect("write fixture");

    // 1. Dry-run classifies without mutating DB
    let dry_out = hunt_bin()
        .args([
            "sync-gmail",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--input-json",
            fixture_path.to_str().expect("utf8 fixture"),
            "--dry-run",
        ])
        .output()
        .expect("run sync-gmail dry-run");
    assert!(dry_out.status.success());
    let dry_stdout = String::from_utf8_lossy(&dry_out.stdout);
    assert!(
        dry_stdout
            .contains("SYNC DRY-RUN: scanned=2 reconciled=2 duplicates=0 interviews=1 threads=2"),
        "stdout: {dry_stdout}"
    );
    {
        let store = SqliteStore::open(&db_path).expect("reopen db");
        let opp = store
            .get_opportunity(&OpportunityId::parse("hippocratic-ai-16bc4536").expect("id"))
            .expect("opp");
        assert_eq!(opp.status, ApplicationStatus::Submitted);
        assert!(store.list_recruiter_threads().expect("threads").is_empty());
    }

    // 2. Live reconcile updates status, preserves applied_date, creates InterviewPack & threads
    let sync_out = hunt_bin()
        .args([
            "sync-gmail",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--input-json",
            fixture_path.to_str().expect("utf8 fixture"),
        ])
        .output()
        .expect("run sync-gmail");
    assert!(sync_out.status.success());
    let sync_stdout = String::from_utf8_lossy(&sync_out.stdout);
    assert!(
        sync_stdout.contains("SYNC OK: scanned=2 reconciled=2 duplicates=0 interviews=1 threads=2"),
        "stdout: {sync_stdout}"
    );
    {
        let store = SqliteStore::open(&db_path).expect("reopen db");
        let opp = store
            .get_opportunity(&OpportunityId::parse("hippocratic-ai-16bc4536").expect("id"))
            .expect("opp");
        assert_eq!(opp.status, ApplicationStatus::Interview);
        assert_eq!(opp.applied_date.as_deref(), Some("2026-12-13"));
        assert!(store.get_interview_pack(&opp.id).is_ok());
        assert_eq!(store.list_recruiter_threads().expect("threads").len(), 2);
    }

    // 3. Repeat sync is 100% idempotent
    let repeat_out = hunt_bin()
        .args([
            "sync-gmail",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--input-json",
            fixture_path.to_str().expect("utf8 fixture"),
        ])
        .output()
        .expect("run sync-gmail repeat");
    assert!(repeat_out.status.success());
    let repeat_stdout = String::from_utf8_lossy(&repeat_out.stdout);
    assert!(
        repeat_stdout
            .contains("SYNC OK: scanned=2 reconciled=0 duplicates=2 interviews=0 threads=0"),
        "stdout: {repeat_stdout}"
    );
}

#[test]
fn hunt_cli_sync_gmail_filters_newsletters_linkedin_impressions_and_self_sent() {
    let tmp = TempDirGuard::new("hunt-cli-sync-filter");
    let db_path = tmp.path.join("hunt.db");
    let fixture_path = tmp.path.join("mixed-inbox.json");

    {
        let mut store = SqliteStore::open(&db_path).expect("open db");
        let opp = Opportunity {
            id: OpportunityId::parse("databricks-6544383002").expect("id"),
            company_slug: CompanySlug::parse("databricks").expect("slug"),
            company_name: "Databricks".to_owned(),
            role: "Senior Database Engine SWE".to_owned(),
            req_id: "6544383002".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: Some("Senior".to_owned()),
                compensation_range: None,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-rust-systems-agents.pdf".to_owned(),
            url: "https://example.org/jobs/6544383002".to_owned(),
            wave: "Wave 2".to_owned(),
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-13".to_owned()),
            submitted_via: SubmittedVia::User1Click,
            notes: "Submitted".to_owned(),
        };
        store.upsert_opportunity(&opp).expect("seed databricks");
    }

    let candidate_acct = format!("{}@{}", "candidate", "example.com");
    let li_notif_addr = format!("{}@{}", "notifications-noreply", "linkedin.com");
    let li_hit_reply_addr = format!("{}@{}", "hit-reply", "linkedin.com");

    let fixture = serde_json::json!({
        "messages": [
            {
                "message_id": "m-newsletter-1",
                "from_address": format!("Recruiting Digest <{}@{}>", "newsletter", "example.org"),
                "reply_to": null,
                "subject": "Tech Recap: Databricks and Cloud Systems",
                "snippet": "Weekly roundup of engineering teams",
                "body_text": "Databricks is featured in this Tech Recap newsletter.",
                "received_at": "2026-12-15T08:00:00Z",
                "received_at_epoch": 1_797_350_400,
                "headers": {
                    "List-Unsubscribe": "<https://example.org/unsub>"
                }
            },
            {
                "message_id": "m-impressions-2",
                "from_address": format!("LinkedIn <{li_notif_addr}>"),
                "reply_to": null,
                "subject": "Your posts got 21 impressions",
                "snippet": "Your posts got 21 impressions this week",
                "body_text": "Check your LinkedIn analytics.",
                "received_at": "2026-12-15T08:10:00Z",
                "received_at_epoch": 1_797_351_000,
                "headers": {}
            },
            {
                "message_id": "m-self-3",
                "from_address": format!("Candidate <{candidate_acct}>"),
                "reply_to": null,
                "subject": "Re: Quick question about Databricks role",
                "snippet": "Sending my updated availability",
                "body_text": "Here is my availability for next week.",
                "received_at": "2026-12-15T08:20:00Z",
                "received_at_epoch": 1_797_351_600,
                "headers": {}
            },
            {
                "message_id": "m-real-reply-4",
                "from_address": format!("Recruiter <{li_hit_reply_addr}>"),
                "reply_to": li_hit_reply_addr,
                "subject": "Message replied: Senior Database Engine SWE at Databricks",
                "snippet": "Happy to chat this afternoon!",
                "body_text": "See https://www.linkedin.com/messaging/thread/2-valid42/",
                "received_at": "2026-12-15T08:30:00Z",
                "received_at_epoch": 1_797_352_200,
                "headers": {}
            }
        ]
    });
    fs::write(
        &fixture_path,
        serde_json::to_string_pretty(&fixture).expect("json"),
    )
    .expect("write fixture");

    let out = hunt_bin()
        .args([
            "sync-gmail",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--account",
            &candidate_acct,
            "--input-json",
            fixture_path.to_str().expect("utf8 fixture"),
        ])
        .output()
        .expect("run sync-gmail filtered");
    assert!(
        out.status.success(),
        "sync-gmail failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(
            "SYNC OK: scanned=4 reconciled=1 duplicates=0 interviews=0 threads=1 filtered=3"
        ),
        "stdout: {stdout}"
    );

    let store = SqliteStore::open(&db_path).expect("reopen db");
    let threads = store.list_recruiter_threads().expect("threads");
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].company_slug.as_str(), "databricks");
    assert_eq!(threads[0].channel, CommunicationChannel::LinkedInInMail);
}

#[test]
fn hunt_serve_loopback_serves_ui_and_all_live_json_apis() {
    let tmp = TempDirGuard::new("hunt-cli-serve");
    let db_path = tmp.path.join("hunt.db");
    let ui_dir = tmp.path.join("ui");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(
        ui_dir.join("index.html"),
        "<!doctype html><h1>HuntOS Local</h1>",
    )
    .expect("index");
    fs::write(ui_dir.join("styles.css"), "body { color: #111; }").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('live');").expect("js");

    {
        let mut store = SqliteStore::open(&db_path).expect("open db");
        let opp = Opportunity {
            id: OpportunityId::parse("acme-rust-99").expect("id"),
            company_slug: CompanySlug::parse("acme").expect("slug"),
            company_name: "Acme Systems".to_owned(),
            role: "Staff Rust Engineer".to_owned(),
            req_id: "REQ-99".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: Some("Staff".to_owned()),
                compensation_range: Some("$210k-$290k".to_owned()),
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-rust-systems-agents.pdf".to_owned(),
            url: "https://example.org/jobs/99".to_owned(),
            wave: "Wave 1".to_owned(),
            status: ApplicationStatus::Interview,
            applied_date: Some("2026-12-14".to_owned()),
            submitted_via: SubmittedVia::User1Click,
            notes: "Interviewing".to_owned(),
        };
        store.upsert_opportunity(&opp).expect("seed w2");

        let b2b = Opportunity {
            id: OpportunityId::parse("nextdata-b2b-01").expect("id"),
            company_slug: CompanySlug::parse("nextdata").expect("slug"),
            company_name: "Nextdata".to_owned(),
            role: "Senior AI Platform Contract".to_owned(),
            req_id: "B2B-01".to_owned(),
            ats: AtsPlatform::Ashby,
            track: RoleTrack::B2bConsulting,
            kind: OpportunityKind::ContractB2B {
                billing_entity: "Dabney.moe".to_owned(),
                rate_range: Some("$200-$250/hr".to_owned()),
                engagement_model: EngagementModel::Retainer,
                sow_stage: SowStage::DiscoveryCall,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-rust-systems-agents.pdf".to_owned(),
            url: "https://example.org/contracts/01".to_owned(),
            wave: "Dabney.moe B2B".to_owned(),
            status: ApplicationStatus::Queued,
            applied_date: None,
            submitted_via: SubmittedVia::Pending,
            notes: "B2B lead".to_owned(),
        };
        store.upsert_opportunity(&b2b).expect("seed b2b");

        let tower = CompanySlug::parse("tower-research-capital").expect("slug");
        store
            .upsert_company_policy(&CompanyPolicy::new(
                tower,
                None,
                RecruiterLock::Locked {
                    channel: RecruiterChannel::AgencyOutreach,
                    reason: "Active agency lock".to_owned(),
                },
            ))
            .expect("seed lock");

        let thread = RecruiterThread {
            thread_id: "thread-acme-inmail".to_owned(),
            company_slug: opp.company_slug.clone(),
            opportunity_id: Some(opp.id.clone()),
            channel: CommunicationChannel::LinkedInInMail,
            counterpart_label: "Recruiter".to_owned(),
            messages: vec![RecruiterMessage {
                id: "draft-1".to_owned(),
                company_slug: opp.company_slug.clone(),
                opportunity_id: Some(opp.id.clone()),
                sender_label: "Candidate".to_owned(),
                channel: CommunicationChannel::LinkedInInMail,
                direction: MessageDirection::Outbound,
                subject: Some("Re: Staff Rust Engineer".to_owned()),
                body: "Looking forward to speaking.".to_owned(),
                timestamp: "2026-12-15T09:00:00Z".to_owned(),
                approval_state: ReplyApprovalState::Draft,
            }],
        };
        store.upsert_recruiter_thread(&thread).expect("seed thread");

        let pack = InterviewPack {
            opportunity_id: opp.id.clone(),
            company_slug: opp.company_slug.clone(),
            resume_artifact: "resume-rust-systems-agents.pdf (sha256:01234567)".to_owned(),
            jd_summary: "Rust runtime systems".to_owned(),
            company_brief: "Acme Systems".to_owned(),
            prep_topics: vec!["ElyMalloc".to_owned()],
        };
        store.upsert_interview_pack(&pack).expect("seed pack");
    }

    let handle = start_local_server(LocalServerConfig::new(db_path, Some(ui_dir), 0))
        .expect("start loopback server");
    let addr = handle.addr();
    assert_eq!(addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));

    // Static UI + traversal block
    let (status_root, body_root) =
        tcp_http_request(addr, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(status_root, 200);
    assert!(body_root.contains("HuntOS Local"));

    let (status_trav, _) = tcp_http_request(
        addr,
        "GET /../Cargo.toml HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(status_trav, 403);

    // /api/health
    let (s_health, b_health) =
        tcp_http_request(addr, "GET /api/health HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_health, 200);
    let health: serde_json::Value = serde_json::from_str(&b_health).expect("health json");
    assert_eq!(health["ok"], serde_json::json!(true));
    assert_eq!(health["mode"], serde_json::json!("local_live"));

    // /api/stats
    let (s_stats, b_stats) =
        tcp_http_request(addr, "GET /api/stats HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_stats, 200);
    let stats: serde_json::Value = serde_json::from_str(&b_stats).expect("stats json");
    assert_eq!(stats["totals"]["all"], serde_json::json!(2));

    // /api/applications
    let (s_apps, b_apps) = tcp_http_request(
        addr,
        "GET /api/applications HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_apps, 200);
    let apps: serde_json::Value = serde_json::from_str(&b_apps).expect("apps json");
    assert_eq!(apps["applications"].as_array().expect("arr").len(), 2);

    // /api/contracts
    let (s_contracts, b_contracts) = tcp_http_request(
        addr,
        "GET /api/contracts HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_contracts, 200);
    let contracts: serde_json::Value = serde_json::from_str(&b_contracts).expect("contracts json");
    assert_eq!(contracts.as_array().expect("arr").len(), 1);
    assert_eq!(
        contracts[0]["kind"]["billing_entity"],
        serde_json::json!("Dabney.moe")
    );

    // /api/threads
    let (s_threads, b_threads) =
        tcp_http_request(addr, "GET /api/threads HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_threads, 200);
    let threads: serde_json::Value = serde_json::from_str(&b_threads).expect("threads json");
    assert_eq!(threads.as_array().expect("arr").len(), 1);
    assert_eq!(
        threads[0]["messages"][0]["approval_state"]["state"],
        serde_json::json!("draft")
    );

    // /api/prep/<id> (200 + 404)
    let (s_prep, b_prep) = tcp_http_request(
        addr,
        "GET /api/prep/acme-rust-99 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_prep, 200);
    let prep: serde_json::Value = serde_json::from_str(&b_prep).expect("prep json");
    assert!(prep["markdown"]
        .as_str()
        .expect("md")
        .contains("Acme Systems"));

    let (s_prep_404, _) = tcp_http_request(
        addr,
        "GET /api/prep/missing-opp HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_prep_404, 404);

    // /api/policy-check
    let (s_pol, b_pol) = tcp_http_request(
        addr,
        "GET /api/policy-check?company=tower-research-capital&opportunity=tower-1 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_pol, 200);
    let pol: serde_json::Value = serde_json::from_str(&b_pol).expect("policy json");
    assert_eq!(pol["allowed"], serde_json::json!(false));
    assert!(pol["violation"]
        .as_str()
        .expect("violation")
        .contains("recruiter lock"));

    // POST /api/threads/<id>/approve transitions Draft -> Approved (never auto-sends!)
    let approve_body = r#"{"approved_at":"2026-12-15T09:30:00Z"}"#;
    let approve_req = format!(
        "POST /api/threads/thread-acme-inmail/approve HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        approve_body.len(),
        approve_body
    );
    let (s_app, b_app) = tcp_http_request(addr, &approve_req);
    assert_eq!(s_app, 200);
    let approved: serde_json::Value = serde_json::from_str(&b_app).expect("approved json");
    assert_eq!(approved["ok"], serde_json::json!(true));
    assert_eq!(
        approved["message"]["approval_state"]["state"],
        serde_json::json!("approved")
    );

    handle.shutdown();
}

#[test]
fn hunt_demo_export_only_produces_zero_pii_bundle_and_decryptable_vault() {
    let tmp = TempDirGuard::new("hunt-demo-export");
    let ui_dir = tmp.path.join("ui");
    let out_dir = tmp.path.join("demo-dist");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(
        ui_dir.join("index.html"),
        "<!doctype html><h1>HuntOS Demo</h1>",
    )
    .expect("index");
    fs::write(ui_dir.join("styles.css"), "body{}").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('demo');").expect("js");

    let out = hunt_bin()
        .args([
            "demo",
            "--ui-dir",
            ui_dir.to_str().expect("utf8 ui"),
            "--export-only",
            out_dir.to_str().expect("utf8 out"),
        ])
        .output()
        .expect("run hunt demo --export-only");
    assert!(
        out.status.success(),
        "hunt demo --export-only failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("DEMO EXPORT OK:")
            && stdout.contains("records=18")
            && stdout.contains("contracts=5")
            && stdout.contains("threads=3")
            && stdout.contains("packs=2")
            && stdout.contains("vault_passphrase=huntos-demo-2026"),
        "stdout: {stdout}"
    );

    assert!(out_dir.join("index.html").is_file());
    assert!(out_dir.join("data/applications.json").is_file());
    assert!(out_dir.join("data/stats.json").is_file());
    let vault_path = out_dir.join("data/encrypted-vault.json");
    assert!(vault_path.is_file());

    let vault_raw = fs::read_to_string(&vault_path).expect("read demo vault");
    let envelope: EncryptedVaultEnvelope =
        serde_json::from_str(&vault_raw).expect("parse demo vault envelope");
    let plaintext =
        decrypt_vault_json(&envelope, DEMO_VAULT_PASSPHRASE).expect("decrypt demo vault");
    let snapshot: VaultSnapshotPayload =
        serde_json::from_str(&plaintext).expect("parse decrypted demo snapshot");
    assert_eq!(snapshot.opportunities.len(), 18);
    assert_eq!(snapshot.threads.len(), 3);
    assert_eq!(snapshot.interview_packs.len(), 2);
}

#[test]
fn hunt_demo_live_server_serves_demo_endpoints_vault_and_live_policy_blocks() {
    let tmp = TempDirGuard::new("hunt-demo-live");
    let ui_dir = tmp.path.join("ui");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(
        ui_dir.join("index.html"),
        "<!doctype html><h1>HuntOS Live Demo</h1>",
    )
    .expect("index");
    fs::write(ui_dir.join("styles.css"), "body{}").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('demo-live');").expect("js");

    let handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(tmp.path.join("demo.db")),
        export_only: None,
    })
    .expect("start demo server");
    let addr = handle.addr();
    assert_eq!(addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));

    // 1. Static UI root
    let (s_root, b_root) = tcp_http_request(addr, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_root, 200);
    assert!(b_root.contains("HuntOS Live Demo"));

    // 2. /api/health
    let (s_health, b_health) =
        tcp_http_request(addr, "GET /api/health HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_health, 200);
    let health: serde_json::Value = serde_json::from_str(&b_health).expect("health");
    assert_eq!(health["ok"], serde_json::json!(true));
    assert_eq!(health["mode"], serde_json::json!("local_live"));

    // 3. /api/demo/info
    let (s_info, b_info) = tcp_http_request(
        addr,
        "GET /api/demo/info HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_info, 200);
    let info: serde_json::Value = serde_json::from_str(&b_info).expect("demo info");
    assert_eq!(info["demo"], serde_json::json!(true));
    assert_eq!(
        info["vaultPassphrase"],
        serde_json::json!("huntos-demo-2026")
    );
    assert_eq!(
        info["recruiterLockCompany"],
        serde_json::json!("apex-quant-labs")
    );
    assert_eq!(info["capCompany"], serde_json::json!("nimbus-cloud"));
    assert_eq!(
        info["interviewOpportunityId"],
        serde_json::json!("helios-silicon-gpu-01")
    );

    // 4. /api/stats (18 opportunities, 13 W-2 + 5 B2B)
    let (s_stats, b_stats) =
        tcp_http_request(addr, "GET /api/stats HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_stats, 200);
    let stats: serde_json::Value = serde_json::from_str(&b_stats).expect("stats");
    assert_eq!(stats["totals"]["all"], serde_json::json!(18));
    assert_eq!(stats["byKind"]["fullTimeTotal"], serde_json::json!(13));
    assert_eq!(stats["byKind"]["contractB2bTotal"], serde_json::json!(5));

    // 5. /api/contracts (5 B2B contracts)
    let (s_contracts, b_contracts) = tcp_http_request(
        addr,
        "GET /api/contracts HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_contracts, 200);
    let contracts: serde_json::Value = serde_json::from_str(&b_contracts).expect("contracts");
    assert_eq!(contracts.as_array().expect("arr").len(), 5);

    // 6. /api/threads (3 unified threads)
    let (s_threads, b_threads) =
        tcp_http_request(addr, "GET /api/threads HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_threads, 200);
    let threads: serde_json::Value = serde_json::from_str(&b_threads).expect("threads");
    assert_eq!(threads.as_array().expect("arr").len(), 3);

    // 7. /api/prep/helios-silicon-gpu-01
    let (s_prep, b_prep) = tcp_http_request(
        addr,
        "GET /api/prep/helios-silicon-gpu-01 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_prep, 200);
    let prep: serde_json::Value = serde_json::from_str(&b_prep).expect("prep");
    assert!(prep["markdown"]
        .as_str()
        .expect("md")
        .contains("Helios Silicon"));

    // 8. /data/encrypted-vault.json decrypts with "huntos-demo-2026"
    let (s_vault, b_vault) = tcp_http_request(
        addr,
        "GET /data/encrypted-vault.json HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_vault, 200);
    let env_obj: EncryptedVaultEnvelope = serde_json::from_str(&b_vault).expect("vault env");
    let decrypted = decrypt_vault_json(&env_obj, DEMO_VAULT_PASSPHRASE).expect("decrypt");
    let snap: VaultSnapshotPayload = serde_json::from_str(&decrypted).expect("snap");
    assert_eq!(snap.opportunities.len(), 18);

    // 9a. Live /api/policy-check -> RecruiterLock block on apex-quant-labs
    let (s_lock, b_lock) = tcp_http_request(
        addr,
        "GET /api/policy-check?company=apex-quant-labs&opportunity=apex-quant-labs-direct-01 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_lock, 200);
    let lock_json: serde_json::Value = serde_json::from_str(&b_lock).expect("lock json");
    assert_eq!(lock_json["allowed"], serde_json::json!(false));
    assert!(lock_json["violation"]
        .as_str()
        .expect("violation")
        .contains("recruiter lock"));

    // 9b. Live /api/policy-check -> RollingCap block on nimbus-cloud (3/3 in 30d)
    let (s_cap, b_cap) = tcp_http_request(
        addr,
        "GET /api/policy-check?company=nimbus-cloud&opportunity=nimbus-cloud-4th-role HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_cap, 200);
    let cap_json: serde_json::Value = serde_json::from_str(&b_cap).expect("cap json");
    assert_eq!(cap_json["allowed"], serde_json::json!(false));
    assert!(cap_json["violation"]
        .as_str()
        .expect("violation")
        .contains("rolling cap"));

    handle.shutdown();
}

#[test]
fn hunt_serve_nested_brand_assets_mime_types_headers_and_traversal_defense() {
    let tmp = TempDirGuard::new("hunt-cli-brand-assets");
    let db_path = tmp.path.join("hunt.db");
    let ui_dir = tmp.path.join("ui");
    let brand_dir = ui_dir.join("assets").join("brand");
    fs::create_dir_all(&brand_dir).expect("create nested brand dir");

    let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><circle cx="32" cy="32" r="24"/></svg>"#;
    let png_bytes: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
    let jpg_bytes: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
    let ico_bytes: &[u8] = &[0x00, 0x00, 0x01, 0x00, 0x01, 0x00];
    let json_bytes = br#"{"brand":"HuntOS"}"#;

    fs::write(
        ui_dir.join("index.html"),
        "<!doctype html><title>HuntOS</title>",
    )
    .expect("index");
    fs::write(ui_dir.join("styles.css"), "body { background: #070b14; }").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('reignbow');").expect("js");
    fs::write(ui_dir.join("favicon.ico"), ico_bytes).expect("ico");
    fs::write(brand_dir.join("logo-mark.svg"), svg_bytes).expect("svg");
    fs::write(brand_dir.join("hunt-os-icon.png"), png_bytes).expect("png");
    fs::write(brand_dir.join("hunt-os-hero.jpg"), jpg_bytes).expect("jpg");
    fs::write(brand_dir.join("hunt-os-hero.jpeg"), jpg_bytes).expect("jpeg");
    fs::write(brand_dir.join("manifest.json"), json_bytes).expect("json");

    // Host secret file outside `ui_dir` to prove traversal and symlinks cannot escape.
    let outside_secret = tmp.path.join("outside-secret.txt");
    fs::write(&outside_secret, "TOP-SECRET-HOST-SENTINEL").expect("secret");

    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside_secret, brand_dir.join("escape.svg"))
        .expect("create escaping symlink");

    let handle = start_local_server(LocalServerConfig::new(db_path, Some(ui_dir), 0))
        .expect("start loopback server");
    let addr = handle.addr();

    let expected_assets: [(&str, &str, &[u8]); 9] = [
        (
            "/",
            "text/html; charset=utf-8",
            b"<!doctype html><title>HuntOS</title>",
        ),
        (
            "/styles.css",
            "text/css; charset=utf-8",
            b"body { background: #070b14; }",
        ),
        (
            "/app.js",
            "application/javascript; charset=utf-8",
            b"console.log('reignbow');",
        ),
        ("/favicon.ico", "image/x-icon", ico_bytes),
        (
            "/assets/brand/logo-mark.svg",
            "image/svg+xml; charset=utf-8",
            svg_bytes,
        ),
        ("/assets/brand/hunt-os-icon.png", "image/png", png_bytes),
        ("/assets/brand/hunt-os-hero.jpg", "image/jpeg", jpg_bytes),
        ("/assets/brand/hunt-os-hero.jpeg", "image/jpeg", jpg_bytes),
        (
            "/assets/brand/manifest.json",
            "application/json; charset=utf-8",
            json_bytes,
        ),
    ];

    for (path, expected_mime, expected_body) in expected_assets {
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        let (status, headers, body) = tcp_http_request_raw(addr, &req);
        assert_eq!(status, 200, "path={path}");
        assert_eq!(
            headers.get("content-type").map(String::as_str),
            Some(expected_mime),
            "path={path} headers={headers:?}"
        );
        assert_eq!(
            headers.get("x-content-type-options").map(String::as_str),
            Some("nosniff"),
            "path={path} headers={headers:?}"
        );
        assert_eq!(
            headers.get("cache-control").map(String::as_str),
            Some("no-store"),
            "path={path} headers={headers:?}"
        );
        assert_eq!(body.as_slice(), expected_body, "path={path}");
    }

    let blocked_paths = [
        "/assets/../../Cargo.toml",
        "/assets/%2e%2e/Cargo.toml",
        "/assets/%2e%2e%2f%2e%2e%2fCargo.toml",
        "/assets/brand/%2e%2e/%2e%2e/outside-secret.txt",
        "/assets/brand/..%5c..%5coutside-secret.txt",
        "/assets/brand/logo-mark.svg%00.png",
        "//etc/hosts",
        "/%2fetc/hosts",
        "/assets/brand",
    ];
    for path in blocked_paths {
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        let (status, headers, body) = tcp_http_request_raw(addr, &req);
        assert!(
            status == 403 || status == 404,
            "traversal path {path} must fail closed, got {status}"
        );
        assert_eq!(
            headers.get("x-content-type-options").map(String::as_str),
            Some("nosniff")
        );
        assert_eq!(
            headers.get("cache-control").map(String::as_str),
            Some("no-store")
        );
        let body_text = String::from_utf8_lossy(&body);
        assert!(
            !body_text.contains("TOP-SECRET-HOST-SENTINEL") && !body_text.contains("[workspace]"),
            "path {path} leaked host content: {body_text}"
        );
    }

    #[cfg(unix)]
    {
        let (status, _headers, body) = tcp_http_request_raw(
            addr,
            "GET /assets/brand/escape.svg HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert_eq!(status, 403, "escaping symlink must fail closed with 403");
        let body_text = String::from_utf8_lossy(&body);
        assert!(!body_text.contains("TOP-SECRET-HOST-SENTINEL"));
    }

    handle.shutdown();
}

#[test]
fn hunt_publish_pages_and_demo_export_recursively_copy_nested_brand_assets() {
    let tmp = TempDirGuard::new("hunt-cli-recursive-assets");
    let db_path = tmp.path.join("hunt.db");
    let ui_dir = tmp.path.join("ui");
    let brand_dir = ui_dir.join("assets").join("brand");
    let nested_dir = brand_dir.join("sub");
    fs::create_dir_all(&nested_dir).expect("create nested assets dirs");

    let svg_bytes = br#"<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0h10v10z"/></svg>"#;
    let png_bytes: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0xDE, 0xAD];
    let jpg_bytes: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0xBE, 0xEF];
    let nested_svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><circle r="4"/></svg>"#;

    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");
    fs::write(ui_dir.join("styles.css"), "body{}").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('ok');").expect("js");
    fs::write(brand_dir.join("logo-mark.svg"), svg_bytes).expect("svg");
    fs::write(brand_dir.join("hunt-os-icon.png"), png_bytes).expect("png");
    fs::write(brand_dir.join("hunt-os-hero.jpg"), jpg_bytes).expect("jpg");
    fs::write(nested_dir.join("crest.svg"), nested_svg).expect("nested svg");

    {
        let _store = SqliteStore::open(&db_path).expect("init empty db");
    }

    // 1. hunt publish-pages recursively copies ui_dir/assets -> out/assets
    let pages_out = tmp.path.join("pages-dist");
    let publish = hunt_bin()
        .args([
            "publish-pages",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--out",
            pages_out.to_str().expect("utf8 pages out"),
            "--ui-dir",
            ui_dir.to_str().expect("utf8 ui"),
        ])
        .output()
        .expect("run hunt publish-pages");
    assert!(
        publish.status.success(),
        "publish-pages failed: {}",
        String::from_utf8_lossy(&publish.stderr)
    );
    let publish_stdout = String::from_utf8_lossy(&publish.stdout);
    assert!(
        publish_stdout.contains("ui_assets_copied=7"),
        "stdout: {publish_stdout}"
    );
    assert_eq!(
        fs::read(pages_out.join("assets/brand/logo-mark.svg")).expect("read copied svg"),
        svg_bytes
    );
    assert_eq!(
        fs::read(pages_out.join("assets/brand/hunt-os-icon.png")).expect("read copied png"),
        png_bytes
    );
    assert_eq!(
        fs::read(pages_out.join("assets/brand/hunt-os-hero.jpg")).expect("read copied jpg"),
        jpg_bytes
    );
    assert_eq!(
        fs::read(pages_out.join("assets/brand/sub/crest.svg")).expect("read nested svg"),
        nested_svg
    );

    // 2. hunt demo --export-only recursively copies ui_dir/assets -> out/assets
    let demo_out = tmp.path.join("demo-dist");
    let demo = hunt_bin()
        .args([
            "demo",
            "--ui-dir",
            ui_dir.to_str().expect("utf8 ui"),
            "--export-only",
            demo_out.to_str().expect("utf8 demo out"),
        ])
        .output()
        .expect("run hunt demo --export-only");
    assert!(
        demo.status.success(),
        "hunt demo --export-only failed: {}",
        String::from_utf8_lossy(&demo.stderr)
    );
    assert_eq!(
        fs::read(demo_out.join("assets/brand/logo-mark.svg")).expect("read demo svg"),
        svg_bytes
    );
    assert_eq!(
        fs::read(demo_out.join("assets/brand/hunt-os-icon.png")).expect("read demo png"),
        png_bytes
    );
    assert_eq!(
        fs::read(demo_out.join("assets/brand/hunt-os-hero.jpg")).expect("read demo jpg"),
        jpg_bytes
    );
    assert_eq!(
        fs::read(demo_out.join("assets/brand/sub/crest.svg")).expect("read demo nested svg"),
        nested_svg
    );

    // 3. Fail-closed refusal on symlinked asset during recursive export
    #[cfg(unix)]
    {
        let secret = tmp.path.join("host-secret.txt");
        fs::write(&secret, "NEVER-EXPORT-ME").expect("secret");
        std::os::unix::fs::symlink(&secret, brand_dir.join("leak.svg")).expect("symlink");

        let blocked_out = tmp.path.join("blocked-demo-dist");
        let blocked = hunt_bin()
            .args([
                "demo",
                "--ui-dir",
                ui_dir.to_str().expect("utf8 ui"),
                "--export-only",
                blocked_out.to_str().expect("utf8 blocked out"),
            ])
            .output()
            .expect("run demo export with symlink");
        assert_eq!(
            blocked.status.code(),
            Some(1),
            "symlinked asset must fail closed"
        );
        assert!(!blocked_out.join("assets/brand/leak.svg").exists());
    }
}

#[test]
fn hunt_cli_sync_gmail_reconciles_ats_receipts_and_security_codes_without_inflating_threads() {
    let tmp = TempDirGuard::new("hunt-cli-sync-ats-filter");
    let db_path = tmp.path.join("hunt.db");
    let fixture_path = tmp.path.join("ats-and-human.json");

    {
        let mut store = SqliteStore::open(&db_path).expect("open db");
        let seed_opps = [
            (
                "anduril-gh-1",
                "anduril",
                "Anduril",
                "Senior Rust Engineer",
                "GH-1001",
                AtsPlatform::Greenhouse,
                ApplicationStatus::ReadyToSubmit,
            ),
            (
                "snorkel-ai-ash-2",
                "snorkel-ai",
                "Snorkel AI",
                "Staff Systems Engineer",
                "ASH-2002",
                AtsPlatform::Ashby,
                ApplicationStatus::ReadyToSubmit,
            ),
            (
                "acme-systems-gh-3",
                "acme-systems",
                "Acme Systems",
                "Staff Rust Engineer",
                "REQ-3003",
                AtsPlatform::Greenhouse,
                ApplicationStatus::Submitted,
            ),
            (
                "zocdoc-gh-4",
                "zocdoc",
                "Zocdoc",
                "Senior Platform Engineer",
                "GH-4004",
                AtsPlatform::Greenhouse,
                ApplicationStatus::Submitted,
            ),
        ];
        for (id, slug, name, role, req_id, ats, status) in seed_opps {
            let opp = Opportunity {
                id: OpportunityId::parse(id).expect("id"),
                company_slug: CompanySlug::parse(slug).expect("slug"),
                company_name: name.to_owned(),
                role: role.to_owned(),
                req_id: req_id.to_owned(),
                ats,
                track: RoleTrack::RustAndSystems,
                kind: OpportunityKind::FullTime {
                    level: Some("Senior".to_owned()),
                    compensation_range: None,
                },
                location: "US Remote".to_owned(),
                remote_eligible: true,
                resume: "resume-rust-systems-agents.pdf".to_owned(),
                url: format!("https://example.org/jobs/{id}"),
                wave: "Wave 1".to_owned(),
                status,
                applied_date: Some("2026-12-13".to_owned()),
                submitted_via: SubmittedVia::User1Click,
                notes: "Seeded".to_owned(),
            };
            store.upsert_opportunity(&opp).expect("seed opp");
        }
    }

    let gh_noreply = format!("{}@{}", "no-reply", "us.greenhouse-mail.io");
    let ashby_noreply = format!("{}@{}", "no-reply", "mail.ashbyhq.com");
    let human_recruiter = format!("{}@{}", "recruiter", "example.com");
    let li_hit_reply = format!("{}@{}", "hit-reply", "linkedin.com");

    let fixture = serde_json::json!({
        "messages": [
            {
                "message_id": "m-gh-receipt-1",
                "from_address": gh_noreply,
                "reply_to": null,
                "subject": "Thank you for applying to Anduril",
                "snippet": "We received your application for Senior Rust Engineer.",
                "body_text": "Thank you for applying to Anduril (Req ID: GH-1001).",
                "received_at": "2026-12-15T10:00:00Z",
                "received_at_epoch": 1_797_357_600,
                "headers": {}
            },
            {
                "message_id": "m-ashby-receipt-2",
                "from_address": ashby_noreply,
                "reply_to": null,
                "subject": "Thank you for your application",
                "snippet": "Thank you for your application to Snorkel AI.",
                "body_text": "Thank you for your application for Staff Systems Engineer at Snorkel AI (Job ID: ASH-2002).",
                "received_at": "2026-12-15T10:05:00Z",
                "received_at_epoch": 1_797_357_900,
                "headers": {}
            },
            {
                "message_id": "m-gh-code-3",
                "from_address": gh_noreply,
                "reply_to": null,
                "subject": "Security code for your application",
                "snippet": "Enter security code A7K9P2M4 on the application form.",
                "body_text": "Copy and paste this security code: A7K9P2M4.",
                "received_at": "2026-12-15T10:06:00Z",
                "received_at_epoch": 1_797_357_960,
                "headers": {}
            },
            {
                "message_id": "m-human-invite-4",
                "from_address": format!("Recruiter <{human_recruiter}>"),
                "reply_to": null,
                "subject": "Interview invitation at Acme Systems",
                "snippet": "Let us book your technical screen.",
                "body_text": "We would love to invite you to interview for Staff Rust Engineer (Req ID: REQ-3003).",
                "received_at": "2026-12-15T10:10:00Z",
                "received_at_epoch": 1_797_358_200,
                "headers": {}
            },
            {
                "message_id": "m-li-inmail-5",
                "from_address": format!("Alex <{li_hit_reply}>"),
                "reply_to": li_hit_reply,
                "subject": "Message replied: Senior Platform Engineer at Zocdoc",
                "snippet": "Great connecting on LinkedIn!",
                "body_text": "View thread at https://www.linkedin.com/messaging/thread/2-zoc999/",
                "received_at": "2026-12-15T10:15:00Z",
                "received_at_epoch": 1_797_358_500,
                "headers": {}
            }
        ]
    });
    fs::write(
        &fixture_path,
        serde_json::to_string_pretty(&fixture).expect("json"),
    )
    .expect("write fixture");

    // 1. Dry-run matches live counters: 5 reconciled, 1 interview, ONLY 2 threads!
    let dry_out = hunt_bin()
        .args([
            "sync-gmail",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--input-json",
            fixture_path.to_str().expect("utf8 fixture"),
            "--dry-run",
        ])
        .output()
        .expect("run sync-gmail dry-run");
    assert!(dry_out.status.success());
    let dry_stdout = String::from_utf8_lossy(&dry_out.stdout);
    assert!(
        dry_stdout
            .contains("SYNC DRY-RUN: scanned=5 reconciled=5 duplicates=0 interviews=1 threads=2"),
        "dry_stdout: {dry_stdout}"
    );

    // 2. Live sync reconciles statuses + security code while creating ONLY 2 conversational threads
    let live_out = hunt_bin()
        .args([
            "sync-gmail",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--input-json",
            fixture_path.to_str().expect("utf8 fixture"),
        ])
        .output()
        .expect("run sync-gmail live");
    assert!(
        live_out.status.success(),
        "sync-gmail failed: {}",
        String::from_utf8_lossy(&live_out.stderr)
    );
    let live_stdout = String::from_utf8_lossy(&live_out.stdout);
    assert!(
        live_stdout.contains("SYNC OK: scanned=5 reconciled=5 duplicates=0 interviews=1 threads=2"),
        "live_stdout: {live_stdout}"
    );

    let store = SqliteStore::open(&db_path).expect("reopen db");
    assert_eq!(
        store
            .get_opportunity(&OpportunityId::parse("anduril-gh-1").expect("id"))
            .expect("anduril")
            .status,
        ApplicationStatus::Submitted
    );
    assert_eq!(
        store
            .get_opportunity(&OpportunityId::parse("snorkel-ai-ash-2").expect("id"))
            .expect("snorkel")
            .status,
        ApplicationStatus::Submitted
    );
    assert_eq!(
        store
            .get_opportunity(&OpportunityId::parse("acme-systems-gh-3").expect("id"))
            .expect("acme")
            .status,
        ApplicationStatus::Interview
    );

    let threads = store.list_recruiter_threads().expect("threads");
    assert_eq!(threads.len(), 2, "threads={threads:?}");
    let thread_companies: Vec<&str> = threads.iter().map(|t| t.company_slug.as_str()).collect();
    assert!(thread_companies.contains(&"acme-systems"));
    assert!(thread_companies.contains(&"zocdoc"));
    assert!(!thread_companies.contains(&"anduril"));
    assert!(!thread_companies.contains(&"snorkel-ai"));
    assert!(!thread_companies.contains(&"mail"));
    assert!(!thread_companies.contains(&"us"));
}

fn post_json_http(
    addr: SocketAddr,
    path: &str,
    payload: &serde_json::Value,
) -> (u16, serde_json::Value) {
    let body = serde_json::to_string(payload).expect("serialize request json");
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let (status, resp_body) = tcp_http_request(addr, &req);
    let parsed: serde_json::Value = serde_json::from_str(&resp_body).expect("valid JSON response");
    (status, parsed)
}

#[test]
fn hunt_demo_discover_queue_and_draft_reply_apis_enforce_policy_and_human_approval_invariants() {
    let tmp = TempDirGuard::new("hunt-cli-discover-draft-api");
    let ui_dir = tmp.path.join("ui");
    let db_path = tmp.path.join("demo.db");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    let handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(db_path.clone()),
        export_only: None,
    })
    .expect("start demo server");
    let addr = handle.addr();

    // 1a. POST /api/discover rejects invalid ATS and blank board with 400 Bad Request
    let (s_bad_ats, _) = post_json_http(
        addr,
        "/api/discover",
        &serde_json::json!({ "ats": "unknown-ats", "board": "helios-silicon" }),
    );
    assert_eq!(s_bad_ats, 400);

    let (s_blank_board, _) = post_json_http(
        addr,
        "/api/discover",
        &serde_json::json!({ "ats": "greenhouse", "board": "   " }),
    );
    assert_eq!(s_blank_board, 400);

    // 1b. POST /api/discover in demo mode returns deterministic zero-PII showcase covering
    // RecruiterLock, RollingCap, Already Tracked, and 3 clean Allowed W-2 + ContractB2B roles.
    let (s_disc, disc) = post_json_http(
        addr,
        "/api/discover",
        &serde_json::json!({
            "ats": "greenhouse",
            "board": "helios-silicon",
            "limit": 20
        }),
    );
    assert_eq!(s_disc, 200);
    assert_eq!(disc["mode"], serde_json::json!("demo"));
    assert_eq!(disc["ats"], serde_json::json!("greenhouse"));
    assert_eq!(disc["board"], serde_json::json!("helios-silicon"));
    let results = disc["results"].as_array().expect("results array");
    assert_eq!(results.len(), 6);

    let by_req = |req_id: &str| {
        results
            .iter()
            .find(|r| r["req_id"] == serde_json::json!(req_id))
            .expect("expected req_id in demo discovery catalog")
    };
    assert_eq!(
        by_req("AQ-999")["policy"]["allowed"],
        serde_json::json!(false)
    );
    assert_eq!(
        by_req("AQ-999")["policy"]["decision"],
        serde_json::json!("blocked_recruiter_lock")
    );
    assert_eq!(
        by_req("NC-1004")["policy"]["allowed"],
        serde_json::json!(false)
    );
    assert_eq!(
        by_req("NC-1004")["policy"]["decision"],
        serde_json::json!("blocked_rolling_cap")
    );
    assert_eq!(
        by_req("JR88201")["policy"]["allowed"],
        serde_json::json!(false)
    );
    assert_eq!(
        by_req("JR88201")["policy"]["decision"],
        serde_json::json!("already_tracked")
    );
    assert_eq!(
        by_req("JR88242")["policy"]["allowed"],
        serde_json::json!(true)
    );
    assert_eq!(
        by_req("JR88242")["engagement_kind"],
        serde_json::json!("w2_full_time")
    );
    assert_eq!(
        by_req("VG-4088")["policy"]["allowed"],
        serde_json::json!(true)
    );
    assert_eq!(
        by_req("B2B-P101")["policy"]["allowed"],
        serde_json::json!(true)
    );
    assert_eq!(
        by_req("B2B-P101")["engagement_kind"],
        serde_json::json!("contract_b2b")
    );

    // 2a. POST /api/opportunities/queue rejects missing required fields with 400
    let (s_q_bad, _) = post_json_http(
        addr,
        "/api/opportunities/queue",
        &serde_json::json!({ "company": "Helios Silicon", "role": "", "req_id": "JR88242", "url": "https://example.org/1" }),
    );
    assert_eq!(s_q_bad, 400);

    // 2b. POST /api/opportunities/queue fails closed with 409 Conflict on RecruiterLock, RollingCap, and Duplicate
    let (s_q_lock, q_lock) = post_json_http(
        addr,
        "/api/opportunities/queue",
        &serde_json::json!({
            "company": "Apex Quant Labs",
            "company_slug": "apex-quant-labs",
            "role": "Principal Ultra-Low-Latency Rust Engine SWE",
            "req_id": "AQ-999",
            "ats": "greenhouse",
            "location": "New York, NY",
            "url": "https://example.org/jobs/aq-999",
            "engagement_kind": "w2_full_time"
        }),
    );
    assert_eq!(s_q_lock, 409);
    assert_eq!(
        q_lock["decision"],
        serde_json::json!("blocked_recruiter_lock")
    );

    let (s_q_cap, q_cap) = post_json_http(
        addr,
        "/api/opportunities/queue",
        &serde_json::json!({
            "company": "Nimbus Cloud",
            "company_slug": "nimbus-cloud",
            "role": "Principal Multi-Cluster Scheduler Engineer",
            "req_id": "NC-1004",
            "ats": "greenhouse",
            "location": "Seattle, WA",
            "url": "https://example.org/jobs/nc-1004",
            "engagement_kind": "w2_full_time"
        }),
    );
    assert_eq!(s_q_cap, 409);
    assert_eq!(q_cap["decision"], serde_json::json!("blocked_rolling_cap"));

    let (s_q_dup, q_dup) = post_json_http(
        addr,
        "/api/opportunities/queue",
        &serde_json::json!({
            "company": "Helios Silicon",
            "company_slug": "helios-silicon",
            "role": "Senior GPU Compiler & Kernel Engineer",
            "req_id": "JR88201",
            "ats": "workday",
            "location": "Santa Clara, CA",
            "url": "https://example.org/jobs/jr88201",
            "engagement_kind": "w2_full_time"
        }),
    );
    assert_eq!(s_q_dup, 409);
    assert_eq!(q_dup["decision"], serde_json::json!("already_tracked"));

    // 2c. POST /api/opportunities/queue persists clean Allowed B2B role with 201 Created,
    // and immediately blocks a second queue attempt as 409 already_tracked!
    let (s_q_ok, q_ok) = post_json_http(
        addr,
        "/api/opportunities/queue",
        &serde_json::json!({
            "company": "Prism Labs",
            "company_slug": "prism-labs",
            "role": "Fractional Rust & TLA+ Systems Architect (B2B)",
            "req_id": "B2B-P101",
            "ats": "greenhouse",
            "location": "US Remote",
            "url": "https://example.org/contracts/prism-labs-b2b-01",
            "track": "B2B Consulting",
            "engagement_kind": "contract_b2b"
        }),
    );
    assert_eq!(s_q_ok, 201);
    assert_eq!(q_ok["queued"], serde_json::json!(true));
    assert_eq!(q_ok["status"], serde_json::json!("queued"));
    assert_eq!(q_ok["req_id"], serde_json::json!("B2B-P101"));

    let (s_q_dup2, q_dup2) = post_json_http(
        addr,
        "/api/opportunities/queue",
        &serde_json::json!({
            "company": "Prism Labs",
            "company_slug": "prism-labs",
            "role": "Fractional Rust & TLA+ Systems Architect (B2B)",
            "req_id": "B2B-P101",
            "ats": "greenhouse",
            "location": "US Remote",
            "url": "https://example.org/contracts/prism-labs-b2b-01",
            "engagement_kind": "contract_b2b"
        }),
    );
    assert_eq!(s_q_dup2, 409);
    assert_eq!(q_dup2["decision"], serde_json::json!("already_tracked"));

    // Re-running POST /api/discover immediately reflects B2B-P101 as `already_tracked`!
    let (s_disc2, disc2) = post_json_http(
        addr,
        "/api/discover",
        &serde_json::json!({ "ats": "greenhouse", "board": "helios-silicon", "query": "Prism" }),
    );
    assert_eq!(s_disc2, 200);
    assert_eq!(disc2["results"].as_array().expect("arr").len(), 1);
    assert_eq!(
        disc2["results"][0]["policy"]["decision"],
        serde_json::json!("already_tracked")
    );

    // 3a. POST /api/threads/<id>/draft-reply rejects blank body (400) and unknown thread (404)
    let (s_d_blank, _) = post_json_http(
        addr,
        "/api/threads/thread-apex-quant-labs-inmail/draft-reply",
        &serde_json::json!({ "body": "   " }),
    );
    assert_eq!(s_d_blank, 400);

    let (s_d_404, _) = post_json_http(
        addr,
        "/api/threads/thread-does-not-exist/draft-reply",
        &serde_json::json!({ "body": "Checking in on timeline." }),
    );
    assert_eq!(s_d_404, 404);

    // 3b. POST /api/threads/<id>/draft-reply saves strictly as Draft (never approved/sent!)
    let (s_d_ok, d_ok) = post_json_http(
        addr,
        "/api/threads/thread-apex-quant-labs-inmail/draft-reply",
        &serde_json::json!({
            "body": "Happy to meet Thursday afternoon to discuss Rust allocator verification.",
            "subject": "Re: Low-Latency Rust Core Systems at Apex Quant Labs",
            "approval_state": "sent"
        }),
    );
    assert_eq!(s_d_ok, 201);
    assert_eq!(
        d_ok["thread_id"],
        serde_json::json!("thread-apex-quant-labs-inmail")
    );
    assert_eq!(d_ok["approval_state"], serde_json::json!("draft"));
    assert_eq!(
        d_ok["requires_explicit_human_approval"],
        serde_json::json!(true)
    );
    assert_eq!(d_ok["auto_send_blocked"], serde_json::json!(true));
    let created_msg_id = d_ok["message_id"].as_str().expect("message_id").to_owned();

    // Confirm SQLite persisted the outbound message strictly in ReplyApprovalState::Draft
    let store = SqliteStore::open(&db_path).expect("reopen demo db");
    let thread = store
        .get_recruiter_thread("thread-apex-quant-labs-inmail")
        .expect("load thread");
    let saved_msg = thread
        .messages
        .iter()
        .find(|m| m.id == created_msg_id)
        .expect("saved draft message present");
    assert_eq!(saved_msg.direction, MessageDirection::Outbound);
    assert_eq!(saved_msg.approval_state, ReplyApprovalState::Draft);
    assert!(saved_msg.body.contains("Thursday afternoon"));

    handle.shutdown();
}

#[test]
fn hunt_resumes_gate_and_prep_generate_apis_enforce_one_page_and_traversal_safety() {
    let tmp = TempDirGuard::new("hunt-cli-resumes-prep-api");
    let ui_dir = tmp.path.join("ui");
    let demo_db = tmp.path.join("demo.db");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    let handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir.clone()),
        db_path: Some(demo_db.clone()),
        export_only: None,
    })
    .expect("start demo server");
    let addr = handle.addr();

    // 1. GET /api/resumes in demo mode -> 4 deterministic zero-PII resumes (3 pass + 1 2-page fail)
    let (s_list, b_list) =
        tcp_http_request(addr, "GET /api/resumes HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_list, 200);
    let list_json: serde_json::Value = serde_json::from_str(&b_list).expect("resumes json");
    assert_eq!(list_json["mode"], serde_json::json!("demo"));
    let resumes = list_json["resumes"].as_array().expect("resumes array");
    assert_eq!(resumes.len(), 4);
    let pass_count = resumes
        .iter()
        .filter(|r| r["status"] == serde_json::json!("pass"))
        .count();
    let fail_count = resumes
        .iter()
        .filter(|r| r["status"] == serde_json::json!("fail"))
        .count();
    assert_eq!(pass_count, 3);
    assert_eq!(fail_count, 1);
    let overflow = resumes
        .iter()
        .find(|r| r["filename"] == serde_json::json!("resume-demo-overflow-2page.pdf"))
        .expect("overflow fixture");
    assert_eq!(overflow["page_count"], serde_json::json!(2));
    assert_eq!(overflow["grounded_claims_only"], serde_json::json!(true));
    assert!(overflow["defects"][0]
        .as_str()
        .expect("defect")
        .contains("exceeds 1-page hard gate"));

    // 2a. POST /api/resumes/verify -> PASS for clean 1-page demo resume
    let (s_v_pass, v_pass) = post_json_http(
        addr,
        "/api/resumes/verify",
        &serde_json::json!({ "filename": "resume-demo-gpu-silicon.pdf" }),
    );
    assert_eq!(s_v_pass, 200);
    assert_eq!(v_pass["status"], serde_json::json!("pass"));
    assert_eq!(v_pass["page_count"], serde_json::json!(1));
    assert!(v_pass["defects"].as_array().expect("arr").is_empty());
    assert!(!v_pass["sha256"].as_str().expect("sha").is_empty());

    // 2b. POST /api/resumes/verify -> FAIL for 2-page overflow sample AND simulated_pages > 1
    let (s_v_fail, v_fail) = post_json_http(
        addr,
        "/api/resumes/verify",
        &serde_json::json!({ "filename": "resume-demo-overflow-2page.pdf" }),
    );
    assert_eq!(s_v_fail, 200);
    assert_eq!(v_fail["status"], serde_json::json!("fail"));
    assert_eq!(v_fail["page_count"], serde_json::json!(2));
    assert!(v_fail["defects"][0]
        .as_str()
        .expect("defect")
        .contains("exceeds 1-page hard gate"));

    let (s_v_sim, v_sim) = post_json_http(
        addr,
        "/api/resumes/verify",
        &serde_json::json!({
            "filename": "resume-demo-gpu-silicon.pdf",
            "simulated_pages": 3
        }),
    );
    assert_eq!(s_v_sim, 200);
    assert_eq!(v_sim["status"], serde_json::json!("fail"));
    assert_eq!(v_sim["page_count"], serde_json::json!(3));
    assert!(v_sim["defects"][0]
        .as_str()
        .expect("defect")
        .contains("exceeds 1-page hard gate"));

    // 2c. POST /api/resumes/verify rejects path traversal & non-PDF filenames with 400
    for bad_name in [
        "../Cargo.toml",
        "../../etc/passwd.pdf",
        "subdir/resume.pdf",
        "subdir\\resume.pdf",
        "resume.txt",
        ".hidden.pdf",
        "   ",
    ] {
        let (s_bad, _) = post_json_http(
            addr,
            "/api/resumes/verify",
            &serde_json::json!({ "filename": bad_name }),
        );
        assert_eq!(
            s_bad, 400,
            "filename {bad_name:?} must fail closed with 400"
        );
    }

    let (s_v_404, _) = post_json_http(
        addr,
        "/api/resumes/verify",
        &serde_json::json!({ "filename": "nonexistent-demo.pdf" }),
    );
    assert_eq!(s_v_404, 404);

    // 3a. POST /api/prep/generate -> 400 on blank id, 404 on unknown opportunity
    let (s_p_400, _) = post_json_http(
        addr,
        "/api/prep/generate",
        &serde_json::json!({ "opportunity_id": "  " }),
    );
    assert_eq!(s_p_400, 400);

    let (s_p_404, _) = post_json_http(
        addr,
        "/api/prep/generate",
        &serde_json::json!({ "opportunity_id": "unknown-company-role-404" }),
    );
    assert_eq!(s_p_404, 404);

    // 3b. POST /api/prep/generate builds & persists a fresh fact-grounded InterviewPack + Markdown
    let (s_p_ok, p_ok) = post_json_http(
        addr,
        "/api/prep/generate",
        &serde_json::json!({ "opportunity_id": "solstice-ml-agents-01" }),
    );
    assert_eq!(s_p_ok, 200);
    assert_eq!(
        p_ok["opportunity_id"],
        serde_json::json!("solstice-ml-agents-01")
    );
    assert_eq!(p_ok["company"], serde_json::json!("Solstice ML"));
    assert_eq!(
        p_ok["role"],
        serde_json::json!("Senior AI Agent Infrastructure Engineer")
    );
    assert_eq!(
        p_ok["resume"],
        serde_json::json!("resume-demo-ai-agents.pdf")
    );
    assert_eq!(p_ok["track"], serde_json::json!("AI Agents & ML"));
    assert!(!p_ok["generated_at"].as_str().expect("ts").is_empty());
    let md = p_ok["markdown"].as_str().expect("markdown");
    assert!(md.starts_with("# Interview Prep Pack: Solstice ML"));
    assert!(md.contains("resume-demo-ai-agents.pdf"));
    assert!(md.contains("Coda Clinical Systems"));

    // Confirm generated pack was persisted and is now served by GET /api/prep/<id>
    let (s_get_prep, b_get_prep) = tcp_http_request(
        addr,
        "GET /api/prep/solstice-ml-agents-01 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_get_prep, 200);
    assert!(b_get_prep.contains("Solstice ML"));

    handle.shutdown();

    // 4. Live mode (demo_info: None) scans unique tracked resumes & generates grounded packs
    let live_db = tmp.path.join("live.db");
    {
        let mut store = SqliteStore::open(&live_db).expect("open live db");
        let opp = Opportunity {
            id: OpportunityId::parse("acme-live-rust-01").expect("id"),
            company_slug: CompanySlug::parse("acme-live").expect("slug"),
            company_name: "Acme Live".to_owned(),
            role: "Staff Rust Compiler Engineer".to_owned(),
            req_id: "AC-101".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: Some("Staff".to_owned()),
                compensation_range: None,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-live-rust-systems.pdf".to_owned(),
            url: "https://example.org/jobs/ac-101".to_owned(),
            wave: "Wave 1".to_owned(),
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-14".to_owned()),
            submitted_via: SubmittedVia::User1Click,
            notes: "LLVM lowering focus".to_owned(),
        };
        store.upsert_opportunity(&opp).expect("seed live opp");
    }

    let live_handle = start_local_server(LocalServerConfig::new(live_db, Some(ui_dir), 0))
        .expect("start live server");
    let live_addr = live_handle.addr();

    let (s_live_res, b_live_res) = tcp_http_request(
        live_addr,
        "GET /api/resumes HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_live_res, 200);
    let live_res_json: serde_json::Value =
        serde_json::from_str(&b_live_res).expect("live resumes json");
    assert_eq!(live_res_json["mode"], serde_json::json!("live"));
    assert!(live_res_json["resumes"]
        .as_array()
        .expect("arr")
        .iter()
        .any(|r| r["filename"] == serde_json::json!("resume-live-rust-systems.pdf")));

    let (s_live_trav, _) = post_json_http(
        live_addr,
        "/api/resumes/verify",
        &serde_json::json!({ "filename": "../Cargo.toml" }),
    );
    assert_eq!(s_live_trav, 400);

    let (s_live_prep, live_prep) = post_json_http(
        live_addr,
        "/api/prep/generate",
        &serde_json::json!({ "opportunity_id": "acme-live-rust-01" }),
    );
    assert_eq!(s_live_prep, 200);
    assert_eq!(live_prep["company"], serde_json::json!("Acme Live"));
    assert!(live_prep["markdown"]
        .as_str()
        .expect("md")
        .contains("LLVM lowering focus"));

    live_handle.shutdown();
}

fn http_json_with_method(
    addr: SocketAddr,
    method: &str,
    path: &str,
    payload: &serde_json::Value,
) -> (u16, serde_json::Value) {
    let body = serde_json::to_string(payload).expect("serialize request json");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    let (status, resp_body) = tcp_http_request(addr, &req);
    let parsed: serde_json::Value = serde_json::from_str(&resp_body).expect("valid JSON response");
    (status, parsed)
}

#[test]
fn hunt_patch_application_status_enforces_zero_pii_and_preserves_applied_date() {
    let tmp = TempDirGuard::new("hunt-cli-patch-app");
    let ui_dir = tmp.path.join("ui");
    let db_path = tmp.path.join("hunt.db");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    {
        let mut store = SqliteStore::open(&db_path).expect("open db");
        let queued = Opportunity {
            id: OpportunityId::parse("anduril-queued-1").expect("id"),
            company_slug: CompanySlug::parse("anduril").expect("slug"),
            company_name: "Anduril".to_owned(),
            role: "Senior Rust Systems Engineer".to_owned(),
            req_id: "GH-5001".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: Some("Senior".to_owned()),
                compensation_range: None,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-rust-systems-agents.pdf".to_owned(),
            url: "https://example.org/jobs/5001".to_owned(),
            wave: "Wave 1".to_owned(),
            status: ApplicationStatus::Queued,
            applied_date: None,
            submitted_via: SubmittedVia::Pending,
            notes: "Initial queue".to_owned(),
        };
        store.upsert_opportunity(&queued).expect("seed queued");
    }

    let handle = start_local_server(LocalServerConfig::new(db_path.clone(), Some(ui_dir), 0))
        .expect("start loopback server");
    let addr = handle.addr();

    // 1. 404 on unknown ID
    let (s_404, _) = http_json_with_method(
        addr,
        "PATCH",
        "/api/applications/does-not-exist-404",
        &serde_json::json!({ "status": "submitted" }),
    );
    assert_eq!(s_404, 404);

    // 2. 400 on invalid status
    let (s_bad_status, _) = http_json_with_method(
        addr,
        "PATCH",
        "/api/applications/anduril-queued-1",
        &serde_json::json!({ "status": "not_a_real_status" }),
    );
    assert_eq!(s_bad_status, 400);

    // 3. 400 on PII in notes (email and phone rejected before DB mutation!)
    let pii_email_note = format!("Reach out to {}@example.test", "candidate");
    let (s_pii_email, pii_email_body) = http_json_with_method(
        addr,
        "PATCH",
        "/api/applications/anduril-queued-1",
        &serde_json::json!({ "status": "submitted", "notes": pii_email_note }),
    );
    assert_eq!(s_pii_email, 400);
    assert!(pii_email_body["error"]
        .as_str()
        .expect("err")
        .contains("zero-PII"));

    let (s_pii_phone, _) = http_json_with_method(
        addr,
        "PATCH",
        "/api/applications/anduril-queued-1",
        &serde_json::json!({ "status": "submitted", "notes": "Call 555-234-5678 asap" }),
    );
    assert_eq!(s_pii_phone, 400);

    // Confirm status was NOT mutated when PII rejected
    {
        let store = SqliteStore::open(&db_path).expect("reopen db");
        let opp = store
            .get_opportunity(&OpportunityId::parse("anduril-queued-1").expect("id"))
            .expect("opp");
        assert_eq!(opp.status, ApplicationStatus::Queued);
        assert_eq!(opp.applied_date, None);
    }

    // 4. PATCH queued -> submitted auto-populates applied_date when blank
    let (s_sub, sub_body) = http_json_with_method(
        addr,
        "PATCH",
        "/api/applications/anduril-queued-1",
        &serde_json::json!({
            "status": "submitted",
            "notes": "Submitted cleanly on Greenhouse"
        }),
    );
    assert_eq!(s_sub, 200);
    assert_eq!(sub_body["updated"], serde_json::json!(true));
    assert_eq!(
        sub_body["application"]["status"],
        serde_json::json!("submitted")
    );
    assert_eq!(
        sub_body["application"]["notes"],
        serde_json::json!("Submitted cleanly on Greenhouse")
    );
    let populated_date = sub_body["application"]["appliedDate"]
        .as_str()
        .expect("appliedDate auto-populated")
        .to_owned();
    assert_eq!(populated_date.len(), 10);

    // 5. PATCH submitted -> declined preserves existing applied_date and updates notes
    let (s_dec, dec_body) = http_json_with_method(
        addr,
        "PATCH",
        "/api/applications/anduril-queued-1",
        &serde_json::json!({
            "status": "declined",
            "notes": "Position filled internally"
        }),
    );
    assert_eq!(s_dec, 200);
    assert_eq!(dec_body["updated"], serde_json::json!(true));
    assert_eq!(
        dec_body["application"]["status"],
        serde_json::json!("declined")
    );
    assert_eq!(
        dec_body["application"]["appliedDate"],
        serde_json::json!(populated_date)
    );
    assert_eq!(
        dec_body["application"]["notes"],
        serde_json::json!("Position filled internally")
    );

    // 6. POST /api/applications/<id>/status alias works identically & preserves applied_date
    let (s_alias, alias_body) = http_json_with_method(
        addr,
        "POST",
        "/api/applications/anduril-queued-1/status",
        &serde_json::json!({
            "status": "interview",
            "notes": "Recruiter reopened for adjacent systems team"
        }),
    );
    assert_eq!(s_alias, 200);
    assert_eq!(
        alias_body["application"]["status"],
        serde_json::json!("interview")
    );
    assert_eq!(
        alias_body["application"]["appliedDate"],
        serde_json::json!(populated_date)
    );

    handle.shutdown();
}

#[test]
fn hunt_practice_lab_seeds_builtins_accepts_custom_problems_and_runs_local_solutions() {
    let tmp = TempDirGuard::new("hunt-cli-practice-lab");
    let ui_dir = tmp.path.join("ui");
    let db_path = tmp.path.join("practice.db");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    let handle = start_local_server(LocalServerConfig::new(db_path, Some(ui_dir), 0))
        .expect("start loopback server");
    let addr = handle.addr();

    // 1. GET /api/practice/problems auto-seeds all 8 builtin problems cleanly
    let (s_list, b_list) = tcp_http_request(
        addr,
        "GET /api/practice/problems HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_list, 200);
    let list_json: serde_json::Value = serde_json::from_str(&b_list).expect("practice list json");
    let problems = list_json["problems"].as_array().expect("problems array");
    assert_eq!(problems.len(), 8);
    let ids: Vec<&str> = problems.iter().filter_map(|p| p["id"].as_str()).collect();
    for expected_id in [
        "lru-cache-o1",
        "merge-k-sorted-streams",
        "meeting-rooms-min-clusters",
        "parallel-prefix-scan",
        "weighted-grid-dijkstra",
        "token-bucket-rate-limiter",
        "topological-build-order",
        "two-sum-indices",
    ] {
        assert!(
            ids.contains(&expected_id),
            "missing builtin problem '{expected_id}' in {ids:?}"
        );
    }

    // 2a. POST /api/practice/problems rejects empty test cases and PII with 400 Bad Request
    let (s_empty_tc, _) = post_json_http(
        addr,
        "/api/practice/problems",
        &serde_json::json!({
            "title": "Empty Cases Problem",
            "difficulty": "easy",
            "category": "arrays",
            "prompt_md": "Sum two numbers.",
            "test_cases": []
        }),
    );
    assert_eq!(s_empty_tc, 400);

    let (s_pii_prob, _) = post_json_http(
        addr,
        "/api/practice/problems",
        &serde_json::json!({
            "title": "PII Rejected Problem",
            "difficulty": "easy",
            "category": "arrays",
            "prompt_md": format!("Email {}@example.test your solution", "candidate"),
            "test_cases": [{ "label": "Case 1", "input": "1 2\n", "expected_output": "3" }]
        }),
    );
    assert_eq!(s_pii_prob, 400);

    // 2b. POST /api/practice/problems creates a user-supplied custom problem (201 Created)
    let (s_create, created) = post_json_http(
        addr,
        "/api/practice/problems",
        &serde_json::json!({
            "title": "Custom Sum Pair",
            "difficulty": "easy",
            "category": "math",
            "prompt_md": "Read two integers A and B from stdin and print A + B.",
            "constraints": "-10^9 <= A, B <= 10^9",
            "hints": ["Read both integers and print their sum."],
            "test_cases": [
                { "label": "Positive", "input": "3 4\n", "expected_output": "7" },
                { "label": "Negative", "input": "-5 12\n", "expected_output": "7" }
            ]
        }),
    );
    assert_eq!(s_create, 201);
    assert_eq!(created["created"], serde_json::json!(true));
    assert_eq!(
        created["problem"]["source_tag"],
        serde_json::json!("user_custom")
    );
    let custom_id = created["problem"]["id"]
        .as_str()
        .expect("custom id")
        .to_owned();
    assert_eq!(custom_id, "custom-sum-pair");

    // 3a. POST /api/practice/problems/<id>/run validates 404 unknown problem & 400 invalid input
    let (s_run_404, _) = post_json_http(
        addr,
        "/api/practice/problems/no-such-problem/run",
        &serde_json::json!({ "language": "python", "code": "print(1)" }),
    );
    assert_eq!(s_run_404, 404);

    let (s_run_bad_lang, _) = post_json_http(
        addr,
        "/api/practice/problems/two-sum-indices/run",
        &serde_json::json!({ "language": "cobol", "code": "DISPLAY 1." }),
    );
    assert_eq!(s_run_bad_lang, 400);

    // 3b. Run a real passing Python solution on `two-sum-indices` -> all_passed: true
    let passing_python = r#"
import sys
tokens = list(map(int, sys.stdin.read().split()))
n, target = tokens[0], tokens[1]
nums = tokens[2:2 + n]
seen = {}
ans = (-1, -1)
for i, v in enumerate(nums):
    need = target - v
    if need in seen:
        ans = (seen[need], i)
        break
    seen[v] = i
print(ans[0], ans[1])
"#;
    let (s_pass, pass_res) = post_json_http(
        addr,
        "/api/practice/problems/two-sum-indices/run",
        &serde_json::json!({
            "language": "python",
            "code": passing_python,
            "notes": "O(n) hash map solution"
        }),
    );
    assert_eq!(s_pass, 200);
    assert_eq!(pass_res["compile_error"], serde_json::Value::Null);
    assert_eq!(pass_res["all_passed"], serde_json::json!(true));
    assert_eq!(pass_res["passed"], serde_json::json!(4));
    assert_eq!(pass_res["total"], serde_json::json!(4));

    // 3c. Run a buggy Python solution -> all_passed: false with exact expected vs actual diff
    let (s_fail, fail_res) = post_json_http(
        addr,
        "/api/practice/problems/two-sum-indices/run",
        &serde_json::json!({
            "language": "python",
            "code": "print('0 1')",
            "notes": "Hardcoded buggy attempt"
        }),
    );
    assert_eq!(s_fail, 200);
    assert_eq!(fail_res["all_passed"], serde_json::json!(false));
    assert_eq!(fail_res["passed"], serde_json::json!(1));
    assert_eq!(fail_res["total"], serde_json::json!(4));
    let case_results = fail_res["results"].as_array().expect("results");
    assert_eq!(case_results[1]["passed"], serde_json::json!(false));
    assert_eq!(case_results[1]["expected_output"], serde_json::json!("0 2"));
    assert_eq!(case_results[1]["actual_output"], serde_json::json!("0 1"));

    // 3d. Run passing Python solution on the newly created user_custom problem
    let (s_custom_run, custom_run) = post_json_http(
        addr,
        &format!("/api/practice/problems/{custom_id}/run"),
        &serde_json::json!({
            "language": "python",
            "code": "import sys\na, b = map(int, sys.stdin.read().split())\nprint(a + b)\n"
        }),
    );
    assert_eq!(s_custom_run, 200);
    assert_eq!(custom_run["all_passed"], serde_json::json!(true));
    assert_eq!(custom_run["passed"], serde_json::json!(2));

    // 4. GET /api/practice/problems/<id>/attempts returns both persisted attempts newest-first
    let (s_att, b_att) = tcp_http_request(
        addr,
        "GET /api/practice/problems/two-sum-indices/attempts HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_att, 200);
    let att_json: serde_json::Value = serde_json::from_str(&b_att).expect("attempts json");
    assert_eq!(att_json["problem_id"], serde_json::json!("two-sum-indices"));
    let attempts = att_json["attempts"].as_array().expect("attempts array");
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["passed_tests"], serde_json::json!(1));
    assert_eq!(attempts[1]["passed_tests"], serde_json::json!(4));

    // Verify GET /api/practice/problems reflects solved=true, best_passed=4, attempt_count=2
    let (s_list2, b_list2) = tcp_http_request(
        addr,
        "GET /api/practice/problems HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_list2, 200);
    let list2: serde_json::Value = serde_json::from_str(&b_list2).expect("list2");
    assert_eq!(list2["problems"].as_array().expect("arr").len(), 9);
    let two_sum = list2["problems"]
        .as_array()
        .expect("arr")
        .iter()
        .find(|p| p["id"] == serde_json::json!("two-sum-indices"))
        .expect("two-sum");
    assert_eq!(two_sum["solved"], serde_json::json!(true));
    assert_eq!(two_sum["best_passed"], serde_json::json!(4));
    assert_eq!(two_sum["attempt_count"], serde_json::json!(2));

    handle.shutdown();
}

#[test]
fn hunt_practice_solve_screenshot_supports_demo_walkthrough_and_validates_inputs() {
    let tmp = TempDirGuard::new("hunt-cli-practice-screenshot");
    let ui_dir = tmp.path.join("ui");
    let demo_db = tmp.path.join("demo.db");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    let handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(demo_db),
        export_only: None,
    })
    .expect("start demo server");
    let addr = handle.addr();

    // 1. 400 Bad Request on empty payload (neither image_base64 nor problem_text)
    let (s_empty, _) = post_json_http(
        addr,
        "/api/practice/solve-screenshot",
        &serde_json::json!({ "language": "python" }),
    );
    assert_eq!(s_empty, 400);

    // 2. 400 Bad Request on unsupported MIME type or missing MIME type with image
    let (s_bad_mime, _) = post_json_http(
        addr,
        "/api/practice/solve-screenshot",
        &serde_json::json!({
            "image_base64": "aGVsbG8=",
            "mime_type": "image/gif",
            "language": "python"
        }),
    );
    assert_eq!(s_bad_mime, 400);

    let (s_no_mime, _) = post_json_http(
        addr,
        "/api/practice/solve-screenshot",
        &serde_json::json!({
            "image_base64": "aGVsbG8=",
            "language": "python"
        }),
    );
    assert_eq!(s_no_mime, 400);

    // 3. 200 OK in demo mode returning structured walkthrough + reasoning + code + test cases
    let (s_demo, demo_res) = post_json_http(
        addr,
        "/api/practice/solve-screenshot",
        &serde_json::json!({
            "image_base64": "iVBORw0KGgo=",
            "mime_type": "image/png",
            "language": "python"
        }),
    );
    assert_eq!(s_demo, 200);
    assert_eq!(demo_res["mode"], serde_json::json!("demo_fallback"));
    assert!(!demo_res["title"].as_str().expect("title").is_empty());
    assert!(demo_res["reasoning_steps"].as_array().expect("steps").len() >= 3);
    assert_eq!(demo_res["time_complexity"], serde_json::json!("O(n)"));
    assert_eq!(demo_res["space_complexity"], serde_json::json!("O(k)"));
    assert!(!demo_res["solution_code"].as_str().expect("code").is_empty());
    assert!(
        demo_res["suggested_test_cases"]
            .as_array()
            .expect("cases")
            .len()
            >= 2
    );

    // Also verify Rust language selection returns Rust solution code
    let (s_rust, rust_res) = post_json_http(
        addr,
        "/api/practice/solve-screenshot",
        &serde_json::json!({
            "problem_text": "Find sliding window maximum for window size K.",
            "language": "rust"
        }),
    );
    assert_eq!(s_rust, 200);
    assert!(rust_res["solution_code"]
        .as_str()
        .expect("rust code")
        .contains("VecDeque"));

    handle.shutdown();
}

#[test]
fn hunt_swarm_hub_status_chat_persistence_and_pr_gated_self_improve_enforce_safety() {
    let tmp = TempDirGuard::new("hunt-cli-swarm-hub");
    let ui_dir = tmp.path.join("ui");
    let demo_db = tmp.path.join("demo.db");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    let handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(demo_db),
        export_only: None,
    })
    .expect("start demo server");
    let addr = handle.addr();

    // 1. GET /api/swarm/status returns live DB summary, demo conversations, persisted messages &
    // proposals, and NEVER exposes any secret/CSRF/API key fields or values.
    let (s_status, b_status) = tcp_http_request(
        addr,
        "GET /api/swarm/status HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_status, 200);
    assert!(!b_status.contains("csrf_token"));
    assert!(!b_status.contains("api_key"));
    let status: serde_json::Value = serde_json::from_str(&b_status).expect("swarm status json");
    assert_eq!(status["mode"], serde_json::json!("demo"));
    assert_eq!(status["db_summary"]["total_records"], serde_json::json!(18));
    assert_eq!(status["db_summary"]["interviews"], serde_json::json!(2));
    assert_eq!(
        status["db_summary"]["practice_problems_count"],
        serde_json::json!(8)
    );
    assert_eq!(status["conversations"].as_array().expect("convs").len(), 2);
    let initial_msg_count = status["messages"].as_array().expect("msgs").len();
    assert!(initial_msg_count >= 1);

    // 2a. POST /api/swarm/chat rejects blank message and invalid action with 400
    let (s_blank, _) = post_json_http(
        addr,
        "/api/swarm/chat",
        &serde_json::json!({ "message": "   ", "action": "chat" }),
    );
    assert_eq!(s_blank, 400);

    let (s_bad_act, _) = post_json_http(
        addr,
        "/api/swarm/chat",
        &serde_json::json!({ "message": "Hello", "action": "drop_table" }),
    );
    assert_eq!(s_bad_act, 400);

    // 2b. POST /api/swarm/chat persists user + assistant messages across calls
    let (s_chat, chat_res) = post_json_http(
        addr,
        "/api/swarm/chat",
        &serde_json::json!({
            "message": "Summarize my active interviews and top priorities",
            "action": "chat"
        }),
    );
    assert_eq!(s_chat, 201);
    assert_eq!(chat_res["user_message"]["role"], serde_json::json!("user"));
    assert_eq!(
        chat_res["assistant_message"]["role"],
        serde_json::json!("assistant")
    );
    assert!(chat_res["assistant_message"]["content"]
        .as_str()
        .expect("reply")
        .contains("Helios Silicon"));

    let (s_spawn, spawn_res) = post_json_http(
        addr,
        "/api/swarm/chat",
        &serde_json::json!({
            "message": "Scout 10 remote Rust roles",
            "action": "spawn_antigravity"
        }),
    );
    assert_eq!(s_spawn, 201);
    assert!(spawn_res["spawned_conversation_id"]
        .as_str()
        .expect("conv id")
        .starts_with("conv-demo-spawn-"));

    // 3a. POST /api/swarm/self-improve rejects blank fields & PII with 400
    let (s_imp_blank, _) = post_json_http(
        addr,
        "/api/swarm/self-improve",
        &serde_json::json!({
            "title": "",
            "rationale": "Missing title",
            "target_area": "ui",
            "dispatch_to_antigravity": false
        }),
    );
    assert_eq!(s_imp_blank, 400);

    let (s_imp_pii, _) = post_json_http(
        addr,
        "/api/swarm/self-improve",
        &serde_json::json!({
            "title": "Add digest filter",
            "rationale": format!("Filter mail sent to {}@example.test", "candidate"),
            "target_area": "comms",
            "dispatch_to_antigravity": false
        }),
    );
    assert_eq!(s_imp_pii, 400);

    // 3b. POST /api/swarm/self-improve persists strictly with status="queued_for_pr"
    let (s_imp_ok, imp_res) = post_json_http(
        addr,
        "/api/swarm/self-improve",
        &serde_json::json!({
            "title": "Add keyboard shortcut palette for Practice Lab",
            "rationale": "Allows running tests with Ctrl+Enter without leaving the code editor.",
            "target_area": "practice",
            "dispatch_to_antigravity": true
        }),
    );
    assert_eq!(s_imp_ok, 201);
    assert_eq!(
        imp_res["proposal"]["status"],
        serde_json::json!("queued_for_pr")
    );
    assert_eq!(
        imp_res["proposal"]["target_area"],
        serde_json::json!("practice")
    );
    assert!(imp_res["dispatched_conversation_id"]
        .as_str()
        .expect("dispatched id")
        .starts_with("conv-demo-improve-"));

    // 4. Reload GET /api/swarm/status confirms chat continuity & proposal persistence
    let (s_status2, b_status2) = tcp_http_request(
        addr,
        "GET /api/swarm/status HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_status2, 200);
    let status2: serde_json::Value = serde_json::from_str(&b_status2).expect("status2");
    assert_eq!(
        status2["messages"].as_array().expect("msgs").len(),
        initial_msg_count + 4
    );
    assert!(
        status2["proposals"]
            .as_array()
            .expect("proposals")
            .iter()
            .any(|p| p["title"]
                == serde_json::json!("Add keyboard shortcut palette for Practice Lab"))
    );

    handle.shutdown();
}

#[test]
fn hunt_candidate_answer_vault_crud_invariants_demo_seed_and_publish_pages_privacy() {
    let tmp = TempDirGuard::new("hunt-cli-answer-vault");
    let ui_dir = tmp.path.join("ui");
    let live_db = tmp.path.join("live.db");
    let pages_out = tmp.path.join("pages-out");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");
    fs::write(ui_dir.join("styles.css"), "body{}").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('ok');").expect("js");

    let handle = start_local_server(LocalServerConfig::new(
        live_db.clone(),
        Some(ui_dir.clone()),
        0,
    ))
    .expect("start live server");
    let addr = handle.addr();

    // 1. GET /api/answers auto-seeds 15 zero-PII recurring ATS templates (all needs_input)
    let (s_get, b_get) =
        tcp_http_request(addr, "GET /api/answers HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_get, 200);
    let get_json: serde_json::Value = serde_json::from_str(&b_get).expect("answers json");
    assert_eq!(get_json["answers"].as_array().expect("arr").len(), 15);
    assert_eq!(get_json["summary"]["total"], serde_json::json!(15));
    assert_eq!(get_json["summary"]["needs_input"], serde_json::json!(15));
    assert_eq!(get_json["summary"]["verified"], serde_json::json!(0));
    assert!(get_json["storage_notice"]
        .as_str()
        .expect("notice")
        .contains("never exported to public GitHub Pages"));

    // 2. POST /api/answers enforces 400 on blank verified answer_text & invalid category/status
    let (s_bad_ver, _) = post_json_http(
        addr,
        "/api/answers",
        &serde_json::json!({
            "question_pattern": "What is your clearance status?",
            "category": "compliance",
            "status": "verified",
            "answer_text": "   "
        }),
    );
    assert_eq!(s_bad_ver, 400);

    let (s_bad_cat, _) = post_json_http(
        addr,
        "/api/answers",
        &serde_json::json!({
            "question_pattern": "Bad category test",
            "category": "not_a_category",
            "status": "needs_input"
        }),
    );
    assert_eq!(s_bad_cat, 400);

    // 3. POST /api/answers creates a verified custom answer (201 Created)
    let secret_sentinel = "LOCAL_ONLY_CANDIDATE_VAULT_SECRET_991122";
    let (s_post, post_json) = post_json_http(
        addr,
        "/api/answers",
        &serde_json::json!({
            "question_pattern": "Do you have CUDA and WebGPU shader optimization experience?",
            "category": "engineering",
            "status": "verified",
            "answer_text": format!("Yes — production CUDA and WebGPU compute ({secret_sentinel})"),
            "notes": "Verified custom entry"
        }),
    );
    assert_eq!(s_post, 201);
    let created_id = post_json["answer"]["id"].as_str().expect("id").to_owned();
    assert_eq!(post_json["answer"]["status"], serde_json::json!("verified"));

    // 4. PATCH /api/answers/<id> rejects empty verified answer (400), 404 on unknown, and updates cleanly
    let (s_patch_400, _) = http_json_with_method(
        addr,
        "PATCH",
        "/api/answers/preferred_programming_language",
        &serde_json::json!({
            "status": "verified",
            "answer_text": ""
        }),
    );
    assert_eq!(s_patch_400, 400);

    let (s_patch_404, _) = http_json_with_method(
        addr,
        "PATCH",
        "/api/answers/does_not_exist_404",
        &serde_json::json!({ "status": "skip_always" }),
    );
    assert_eq!(s_patch_404, 404);

    let (s_patch_ok, patch_json) = http_json_with_method(
        addr,
        "PATCH",
        "/api/answers/preferred_programming_language",
        &serde_json::json!({
            "status": "verified",
            "answer_text": "Rust, C++20, and Python",
            "notes": "Confirmed by candidate"
        }),
    );
    assert_eq!(s_patch_ok, 200);
    assert_eq!(
        patch_json["answer"]["status"],
        serde_json::json!("verified")
    );

    // 5. GET /api/answers?category=engineering&status=verified filters accurately
    let (s_filt, b_filt) = tcp_http_request(
        addr,
        "GET /api/answers?category=engineering&status=verified HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_filt, 200);
    let filt_json: serde_json::Value = serde_json::from_str(&b_filt).expect("filtered json");
    assert_eq!(filt_json["answers"].as_array().expect("arr").len(), 2);
    assert_eq!(filt_json["summary"]["verified"], serde_json::json!(2));

    // 6. CRITICAL PRIVACY INVARIANT: `hunt publish-pages` NEVER exports any candidate_answers row!
    let publish = hunt_bin()
        .args([
            "publish-pages",
            "--db",
            live_db.to_str().expect("utf8 db"),
            "--out",
            pages_out.to_str().expect("utf8 out"),
            "--ui-dir",
            ui_dir.to_str().expect("utf8 ui"),
        ])
        .output()
        .expect("run hunt publish-pages");
    assert!(
        publish.status.success(),
        "publish-pages failed: {}",
        String::from_utf8_lossy(&publish.stderr)
    );
    for rel in [
        "applications.json",
        "stats.json",
        "data/applications.json",
        "data/stats.json",
        "index.html",
    ] {
        let content = fs::read_to_string(pages_out.join(rel)).expect("read published file");
        assert!(
            !content.contains(secret_sentinel),
            "published file {rel} leaked candidate_answers sentinel!"
        );
        assert!(
            !content.contains("preferred_programming_language"),
            "published file {rel} leaked candidate_answers template id!"
        );
    }

    // 7. DELETE /api/answers/<id> deletes cleanly and returns 404 on repeat
    let (s_del, b_del) = tcp_http_request(
        addr,
        &format!("DELETE /api/answers/{created_id} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(s_del, 200);
    let del_json: serde_json::Value = serde_json::from_str(&b_del).expect("del json");
    assert_eq!(del_json["deleted"], serde_json::json!(true));
    assert_eq!(del_json["id"], serde_json::json!(created_id));

    let (s_del_404, _) = tcp_http_request(
        addr,
        &format!("DELETE /api/answers/{created_id} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(s_del_404, 404);

    handle.shutdown();

    // 8. Verify --demo mode seeds 6 synthetic zero-PII answers (4 verified + 2 needs_input)
    let demo_handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(tmp.path.join("demo.db")),
        export_only: None,
    })
    .expect("start demo server");
    let (s_demo, b_demo) = tcp_http_request(
        demo_handle.addr(),
        "GET /api/answers HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_demo, 200);
    let demo_json: serde_json::Value = serde_json::from_str(&b_demo).expect("demo answers json");
    assert_eq!(demo_json["summary"]["total"], serde_json::json!(6));
    assert_eq!(demo_json["summary"]["verified"], serde_json::json!(4));
    assert_eq!(demo_json["summary"]["needs_input"], serde_json::json!(2));
    demo_handle.shutdown();
}

#[test]
fn hunt_assessments_and_b2b_crm_crud_draft_pitch_demo_seed_and_publish_pages_privacy() {
    let tmp = TempDirGuard::new("hunt-cli-deadlines-b2b-crm");
    let ui_dir = tmp.path.join("ui");
    let live_db = tmp.path.join("live.db");
    let pages_out = tmp.path.join("pages-out");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");
    fs::write(ui_dir.join("styles.css"), "body{}").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('ok');").expect("js");

    let handle = start_local_server(LocalServerConfig::new(
        live_db.clone(),
        Some(ui_dir.clone()),
        0,
    ))
    .expect("start live server");
    let addr = handle.addr();

    // 1. Assessments validation (400 on missing required fields, bad kind/status, unsafe URL)
    let (s_a_bad_url, _) = post_json_http(
        addr,
        "/api/assessments",
        &serde_json::json!({
            "company": "Helios Silicon",
            "title": "Coding OA",
            "kind": "coding_oa",
            "due_at": "2026-12-16T20:00:00Z",
            "status": "upcoming",
            "url": "javascript:alert(1)"
        }),
    );
    assert_eq!(s_a_bad_url, 400);

    let (s_a_bad_kind, _) = post_json_http(
        addr,
        "/api/assessments",
        &serde_json::json!({
            "company": "Helios Silicon",
            "title": "Coding OA",
            "kind": "invalid_kind",
            "due_at": "2026-12-16T20:00:00Z"
        }),
    );
    assert_eq!(s_a_bad_kind, 400);

    let (s_a_blank_co, _) = post_json_http(
        addr,
        "/api/assessments",
        &serde_json::json!({
            "company": "   ",
            "title": "Coding OA",
            "due_at": "2026-12-16T20:00:00Z"
        }),
    );
    assert_eq!(s_a_blank_co, 400);

    // 2. Assessments CRUD & active-soonest-first ordering
    let assess_prep_sentinel = "LOCAL_ONLY_ASSESSMENT_PREP_NOTES_4411";
    let (s_a1, a1_json) = post_json_http(
        addr,
        "/api/assessments",
        &serde_json::json!({
            "company": "Veritas Genomics",
            "title": "Technical Loop",
            "kind": "technical_loop",
            "due_at": "2026-12-18T18:00:00Z",
            "duration_minutes": 120,
            "status": "upcoming",
            "prep_notes": format!("Private clinical architecture walkthrough ({assess_prep_sentinel})"),
            "url": "https://example.org/veritas-loop"
        }),
    );
    assert_eq!(s_a1, 201);
    let a1_id = a1_json["assessment"]["id"]
        .as_str()
        .expect("a1 id")
        .to_owned();

    let (s_a2, a2_json) = post_json_http(
        addr,
        "/api/assessments",
        &serde_json::json!({
            "company": "Helios Silicon",
            "title": "GPU Coding OA",
            "kind": "coding_oa",
            "due_at": "2026-12-16T18:00:00Z",
            "duration_minutes": 90,
            "status": "upcoming",
            "prep_notes": "Review warp scheduling",
            "url": "https://example.org/helios-oa"
        }),
    );
    assert_eq!(s_a2, 201);
    let a2_id = a2_json["assessment"]["id"]
        .as_str()
        .expect("a2 id")
        .to_owned();

    let (s_a_list, b_a_list) = tcp_http_request(
        addr,
        "GET /api/assessments HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_a_list, 200);
    let a_list: serde_json::Value = serde_json::from_str(&b_a_list).expect("assessments list");
    assert_eq!(a_list["summary"]["total"], serde_json::json!(2));
    assert_eq!(a_list["summary"]["upcoming"], serde_json::json!(2));
    assert_eq!(a_list["assessments"][0]["id"], serde_json::json!(a2_id));
    assert_eq!(a_list["assessments"][1]["id"], serde_json::json!(a1_id));

    // PATCH assessment: 404 on unknown, 400 on bad URL, 200 on mark completed (moves after active!)
    let (s_a_404, _) = http_json_with_method(
        addr,
        "PATCH",
        "/api/assessments/missing_404",
        &serde_json::json!({ "status": "completed" }),
    );
    assert_eq!(s_a_404, 404);

    let (s_a_patch_bad, _) = http_json_with_method(
        addr,
        "PATCH",
        &format!("/api/assessments/{a2_id}"),
        &serde_json::json!({ "url": "ftp://example.org/bad" }),
    );
    assert_eq!(s_a_patch_bad, 400);

    let (s_a_patch_ok, a_patched) = http_json_with_method(
        addr,
        "PATCH",
        &format!("/api/assessments/{a2_id}"),
        &serde_json::json!({ "status": "completed" }),
    );
    assert_eq!(s_a_patch_ok, 200);
    assert_eq!(
        a_patched["assessment"]["status"],
        serde_json::json!("completed")
    );

    // 3. B2B Leads CRUD, validation, filtering, and human-gated pitch drafter
    let (s_b_bad_org, _) = post_json_http(
        addr,
        "/api/b2b-leads",
        &serde_json::json!({
            "organization": "   ",
            "vertical": "legal_ai",
            "stage": "prospect"
        }),
    );
    assert_eq!(s_b_bad_org, 400);

    let (s_b_bad_vert, _) = post_json_http(
        addr,
        "/api/b2b-leads",
        &serde_json::json!({
            "organization": "LexForge AI",
            "vertical": "not_a_vertical",
            "stage": "prospect"
        }),
    );
    assert_eq!(s_b_bad_vert, 400);

    let b2b_contact_sentinel = "LOCAL_ONLY_B2B_CONTACT_NAME_5522";
    let b2b_channel_sentinel = "LOCAL_ONLY_B2B_CHANNEL_6633";
    let (s_b1, b1_json) = post_json_http(
        addr,
        "/api/b2b-leads",
        &serde_json::json!({
            "organization": "LexForge AI",
            "vertical": "legal_ai",
            "location": "New York, NY",
            "contact_name": b2b_contact_sentinel,
            "contact_channel": b2b_channel_sentinel,
            "rate_or_retainer": "$18k/mo retainer",
            "stage": "prospect",
            "pitch_angle": "Deterministic Rust citation verification"
        }),
    );
    assert_eq!(s_b1, 201);
    let b1_id = b1_json["lead"]["id"].as_str().expect("b1 id").to_owned();

    // PATCH lead: 404 on unknown, 400 on invalid stage, 200 on stage transition
    let (s_b_404, _) = http_json_with_method(
        addr,
        "PATCH",
        "/api/b2b-leads/missing_lead_404",
        &serde_json::json!({ "stage": "discovery" }),
    );
    assert_eq!(s_b_404, 404);

    let (s_b_bad_stage, _) = http_json_with_method(
        addr,
        "PATCH",
        &format!("/api/b2b-leads/{b1_id}"),
        &serde_json::json!({ "stage": "invalid_stage" }),
    );
    assert_eq!(s_b_bad_stage, 400);

    let (s_b_patch_ok, b_patched) = http_json_with_method(
        addr,
        "PATCH",
        &format!("/api/b2b-leads/{b1_id}"),
        &serde_json::json!({ "stage": "discovery" }),
    );
    assert_eq!(s_b_patch_ok, 200);
    assert_eq!(b_patched["lead"]["stage"], serde_json::json!("discovery"));

    // POST /api/b2b-leads/<id>/draft-pitch: 404 on missing, 200 with requires_human_send: true + persisted last_draft
    let (s_draft_404, _) = post_json_http(
        addr,
        "/api/b2b-leads/missing_lead_404/draft-pitch",
        &serde_json::json!({}),
    );
    assert_eq!(s_draft_404, 404);

    let (s_draft_ok, draft_json) = post_json_http(
        addr,
        &format!("/api/b2b-leads/{b1_id}/draft-pitch"),
        &serde_json::json!({ "focus": "LOCAL_ONLY_B2B_DRAFT_SENTINEL_7744" }),
    );
    assert_eq!(s_draft_ok, 200);
    assert_eq!(draft_json["requires_human_send"], serde_json::json!(true));
    assert!(draft_json["subject"]
        .as_str()
        .expect("subject")
        .contains("LexForge AI"));
    let draft_body = draft_json["body"].as_str().expect("body");
    assert!(draft_body.contains("Dabney.moe"));
    assert!(draft_body.contains("LOCAL_ONLY_B2B_DRAFT_SENTINEL_7744"));
    assert!(draft_json["lead"]["last_draft"]
        .as_str()
        .expect("persisted last_draft")
        .contains("LOCAL_ONLY_B2B_DRAFT_SENTINEL_7744"));

    // GET /api/b2b-leads filtering + storage_notice + 400 on bad filter
    let (s_b_filt, b_b_filt) = tcp_http_request(
        addr,
        "GET /api/b2b-leads?vertical=legal_ai&stage=discovery HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_b_filt, 200);
    let b_filt_json: serde_json::Value = serde_json::from_str(&b_b_filt).expect("b2b list json");
    assert_eq!(b_filt_json["leads"].as_array().expect("leads").len(), 1);
    assert_eq!(b_filt_json["summary"]["total"], serde_json::json!(1));
    assert_eq!(b_filt_json["summary"]["discovery"], serde_json::json!(1));
    assert_eq!(
        b_filt_json["storage_notice"],
        serde_json::json!("Local-only SQLite — never exported to public GitHub Pages")
    );

    let (s_b_bad_q, _) = tcp_http_request(
        addr,
        "GET /api/b2b-leads?vertical=bad_vert HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_b_bad_q, 400);

    // 4. CRITICAL PRIVACY INVARIANT: `hunt publish-pages` exports ZERO text from assessments or b2b_leads!
    let publish = hunt_bin()
        .args([
            "publish-pages",
            "--db",
            live_db.to_str().expect("utf8 db"),
            "--out",
            pages_out.to_str().expect("utf8 out"),
            "--ui-dir",
            ui_dir.to_str().expect("utf8 ui"),
        ])
        .output()
        .expect("run hunt publish-pages");
    assert!(
        publish.status.success(),
        "publish-pages failed: {}",
        String::from_utf8_lossy(&publish.stderr)
    );
    for rel in [
        "applications.json",
        "stats.json",
        "data/applications.json",
        "data/stats.json",
        "index.html",
    ] {
        let content = fs::read_to_string(pages_out.join(rel)).expect("read published file");
        for forbidden in [
            assess_prep_sentinel,
            b2b_contact_sentinel,
            b2b_channel_sentinel,
            "LOCAL_ONLY_B2B_DRAFT_SENTINEL_7744",
            "LexForge AI",
        ] {
            assert!(
                !content.contains(forbidden),
                "published file {rel} leaked private sentinel '{forbidden}'!"
            );
        }
    }

    // 5. DELETE endpoints for both assessments and b2b_leads (200 then 404)
    let (s_del_a, b_del_a) = tcp_http_request(
        addr,
        &format!("DELETE /api/assessments/{a2_id} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(s_del_a, 200);
    let del_a_json: serde_json::Value = serde_json::from_str(&b_del_a).expect("del a json");
    assert_eq!(del_a_json["deleted"], serde_json::json!(true));
    assert_eq!(del_a_json["id"], serde_json::json!(a2_id));

    let (s_del_a_404, _) = tcp_http_request(
        addr,
        &format!("DELETE /api/assessments/{a2_id} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(s_del_a_404, 404);

    let (s_del_b, b_del_b) = tcp_http_request(
        addr,
        &format!("DELETE /api/b2b-leads/{b1_id} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(s_del_b, 200);
    let del_b_json: serde_json::Value = serde_json::from_str(&b_del_b).expect("del b json");
    assert_eq!(del_b_json["deleted"], serde_json::json!(true));
    assert_eq!(del_b_json["id"], serde_json::json!(b1_id));

    let (s_del_b_404, _) = tcp_http_request(
        addr,
        &format!("DELETE /api/b2b-leads/{b1_id} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    );
    assert_eq!(s_del_b_404, 404);

    handle.shutdown();

    // 6. Verify --demo mode seeds 4 synthetic assessments + 4 synthetic B2B leads (zero PII)
    let demo_handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(tmp.path.join("demo.db")),
        export_only: None,
    })
    .expect("start demo server");
    let demo_addr = demo_handle.addr();

    let (s_da, b_da) = tcp_http_request(
        demo_addr,
        "GET /api/assessments HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_da, 200);
    let da_json: serde_json::Value = serde_json::from_str(&b_da).expect("demo assessments json");
    assert_eq!(da_json["assessments"].as_array().expect("arr").len(), 4);
    assert_eq!(da_json["summary"]["total"], serde_json::json!(4));
    assert_eq!(da_json["summary"]["upcoming"], serde_json::json!(2));
    assert_eq!(da_json["summary"]["in_progress"], serde_json::json!(1));
    assert_eq!(da_json["summary"]["completed"], serde_json::json!(1));

    let (s_db, b_db) = tcp_http_request(
        demo_addr,
        "GET /api/b2b-leads HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_db, 200);
    let db_json: serde_json::Value = serde_json::from_str(&b_db).expect("demo b2b json");
    assert_eq!(db_json["leads"].as_array().expect("arr").len(), 4);
    assert_eq!(db_json["summary"]["total"], serde_json::json!(4));
    assert_eq!(db_json["summary"]["active_pipeline"], serde_json::json!(3));
    assert_eq!(db_json["summary"]["active_retainer"], serde_json::json!(1));
    assert_eq!(
        db_json["storage_notice"],
        serde_json::json!("Local-only SQLite — never exported to public GitHub Pages")
    );

    demo_handle.shutdown();
}

#[test]
fn hunt_ux_qa_zero_404_prep_list_demo_info_swarm_submitted_parity_and_b2b_draft_cleanliness() {
    let tmp = TempDirGuard::new("hunt-cli-ux-qa-p21");
    let ui_dir = tmp.path.join("ui");
    let live_db = tmp.path.join("live.db");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    // Seed mixed opportunity statuses so rolling-cap count != campaign_submitted count!
    // (1 submitted + 1 interview + 1 campaign declined = 3 campaign_submitted,
    //  while 1 already_applied_prior + 1 queued MUST NOT inflate submitted_total!)
    {
        let mut store = SqliteStore::open(&live_db).expect("open db");
        let rows = [
            (
                "acme-submitted-1",
                "acme",
                "Acme Systems",
                "Staff Rust Engineer",
                "REQ-1",
                ApplicationStatus::Submitted,
                Some("2026-12-14"),
            ),
            (
                "veritas-interview-2",
                "veritas",
                "Veritas Genomics",
                "Clinical AI Engineer",
                "REQ-2",
                ApplicationStatus::Interview,
                Some("2026-12-14"),
            ),
            (
                "meridian-declined-3",
                "meridian",
                "Meridian DB",
                "Query Engine Engineer",
                "REQ-3",
                ApplicationStatus::Declined,
                Some("2026-12-13"),
            ),
            (
                "nvidia-prior-4",
                "nvidia",
                "NVIDIA",
                "Prior Active GPU Role",
                "JR-4",
                ApplicationStatus::PriorActive,
                Some("2026-09-11"),
            ),
            (
                "civic-queued-5",
                "civic",
                "Civic Mesh",
                "Platform Engineer",
                "REQ-5",
                ApplicationStatus::Queued,
                None,
            ),
        ];
        for (id, slug, company, role, req_id, status, applied_date) in rows {
            let opp = Opportunity {
                id: OpportunityId::parse(id).expect("id"),
                company_slug: CompanySlug::parse(slug).expect("slug"),
                company_name: company.to_owned(),
                role: role.to_owned(),
                req_id: req_id.to_owned(),
                ats: AtsPlatform::Greenhouse,
                track: RoleTrack::RustAndSystems,
                kind: OpportunityKind::FullTime {
                    level: Some("Senior".to_owned()),
                    compensation_range: None,
                },
                location: "US Remote".to_owned(),
                remote_eligible: true,
                resume: String::new(),
                url: format!("https://example.org/jobs/{id}"),
                wave: "Wave 1".to_owned(),
                status,
                applied_date: applied_date.map(str::to_owned),
                submitted_via: SubmittedVia::User1Click,
                notes: "UX QA fixture".to_owned(),
            };
            store.upsert_opportunity(&opp).expect("seed opp");
        }
    }

    let handle = start_local_server(LocalServerConfig::new(
        live_db.clone(),
        Some(ui_dir.clone()),
        0,
    ))
    .expect("start live server");
    let addr = handle.addr();

    // 1. GET /api/demo/info in live mode returns 200 OK { demo: false, demo_mode: false } (ZERO 404!)
    let (s_demo_info, b_demo_info) = tcp_http_request(
        addr,
        "GET /api/demo/info HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_demo_info, 200);
    let demo_info: serde_json::Value = serde_json::from_str(&b_demo_info).expect("demo info");
    assert_eq!(demo_info["demo_mode"], serde_json::json!(false));
    assert_eq!(demo_info["demo"], serde_json::json!(false));

    // 2. GET /api/prep returns 200 OK { prep_packs: [] } initially, then includes non-interview packs!
    let (s_prep0, b_prep0) =
        tcp_http_request(addr, "GET /api/prep HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_prep0, 200);
    let prep0: serde_json::Value = serde_json::from_str(&b_prep0).expect("prep0");
    assert_eq!(prep0["prep_packs"].as_array().expect("arr").len(), 0);

    // Generate prep packs for a `submitted` role AND a `queued` role (both non-interview!)
    for opp_id in ["acme-submitted-1", "civic-queued-5"] {
        let (s_gen, _) = post_json_http(
            addr,
            "/api/prep/generate",
            &serde_json::json!({ "opportunity_id": opp_id }),
        );
        assert_eq!(s_gen, 200);
    }

    let (s_prep1, b_prep1) =
        tcp_http_request(addr, "GET /api/prep HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_prep1, 200);
    let prep1: serde_json::Value = serde_json::from_str(&b_prep1).expect("prep1");
    let packs = prep1["prep_packs"].as_array().expect("prep_packs");
    assert_eq!(packs.len(), 2);
    let pack_ids: Vec<&str> = packs
        .iter()
        .filter_map(|p| p["opportunity_id"].as_str())
        .collect();
    assert!(pack_ids.contains(&"acme-submitted-1"));
    assert!(pack_ids.contains(&"civic-queued-5"));

    // 3. Single-owner submitted count parity between GET /api/stats and GET /api/swarm/status
    let (s_stats, b_stats) =
        tcp_http_request(addr, "GET /api/stats HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_stats, 200);
    let stats: serde_json::Value = serde_json::from_str(&b_stats).expect("stats");
    let expected_campaign_submitted = stats["totals"]["submittedCampaign"]
        .as_u64()
        .expect("submittedCampaign");
    assert_eq!(expected_campaign_submitted, 3);

    let (s_swarm, b_swarm) = tcp_http_request(
        addr,
        "GET /api/swarm/status HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_swarm, 200);
    let swarm: serde_json::Value = serde_json::from_str(&b_swarm).expect("swarm");
    assert_eq!(
        swarm["db_summary"]["submitted_total"],
        serde_json::json!(expected_campaign_submitted)
    );

    // 4. B2B draft-pitch trims trailing period (no "..") & persists editable Subject+Body in last_draft
    let (s_lead, lead_json) = post_json_http(
        addr,
        "/api/b2b-leads",
        &serde_json::json!({
            "organization": "Desert Vista Law",
            "vertical": "boutique_law",
            "location": "Phoenix, AZ",
            "contact_name": "Managing Partner",
            "stage": "prospect",
            "pitch_angle": "Local-first e-discovery indexing over confidential legal corpuses."
        }),
    );
    assert_eq!(s_lead, 201);
    let lead_id = lead_json["lead"]["id"]
        .as_str()
        .expect("lead id")
        .to_owned();

    let (s_draft, draft_json) = post_json_http(
        addr,
        &format!("/api/b2b-leads/{lead_id}/draft-pitch"),
        &serde_json::json!({}),
    );
    assert_eq!(s_draft, 200);
    assert_eq!(draft_json["requires_human_send"], serde_json::json!(true));
    let body_text = draft_json["body"].as_str().expect("body");
    assert!(
        !body_text.contains(".."),
        "draft body must never contain double periods: {body_text}"
    );
    assert!(body_text.contains("confidential legal corpuses."));
    let persisted = draft_json["lead"]["last_draft"]
        .as_str()
        .expect("last_draft");
    assert!(persisted.starts_with("Subject: "));
    assert!(persisted.contains(body_text));

    // Confirm PATCH updates last_draft cleanly (preserving edited Subject+Body across reloads)
    let edited_draft = "Subject: Custom Subject\n\nEdited human-reviewed body.";
    let (s_patch, patch_json) = http_json_with_method(
        addr,
        "PATCH",
        &format!("/api/b2b-leads/{lead_id}"),
        &serde_json::json!({ "last_draft": edited_draft }),
    );
    assert_eq!(s_patch, 200);
    assert_eq!(
        patch_json["lead"]["last_draft"],
        serde_json::json!(edited_draft)
    );

    handle.shutdown();

    // 5. Verify --demo mode returns demo_mode: true and demo: true on GET /api/demo/info
    let demo_handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(tmp.path.join("demo.db")),
        export_only: None,
    })
    .expect("start demo server");
    let (s_di, b_di) = tcp_http_request(
        demo_handle.addr(),
        "GET /api/demo/info HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_di, 200);
    let di: serde_json::Value = serde_json::from_str(&b_di).expect("demo info");
    assert_eq!(di["demo_mode"], serde_json::json!(true));
    assert_eq!(di["demo"], serde_json::json!(true));
    demo_handle.shutdown();
}

#[test]
fn hunt_cli_migrate_up_and_status_reports_seaorm_migrations() {
    let tmp = TempDirGuard::new("hunt-cli-migrate");
    let db_path = tmp.path.join("migrated.db");

    let up = hunt_bin()
        .args(["migrate", "--db", db_path.to_str().expect("utf8 db"), "up"])
        .output()
        .expect("run hunt migrate up");
    assert!(
        up.status.success(),
        "hunt migrate up failed: {}",
        String::from_utf8_lossy(&up.stderr)
    );
    let up_stdout = String::from_utf8_lossy(&up.stdout);
    assert!(
        up_stdout.contains("MIGRATE UP OK:"),
        "up_stdout: {up_stdout}"
    );
    assert!(
        up_stdout.contains("schema_version=2 applied=7/7"),
        "up_stdout: {up_stdout}"
    );
    assert!(
        up_stdout.contains("m20261215_000001_initial_schema: Applied"),
        "up_stdout: {up_stdout}"
    );
    assert!(
        up_stdout.contains("m20261215_000002_apply_orchestration: Applied"),
        "up_stdout: {up_stdout}"
    );
    assert!(
        up_stdout.contains("m20261215_000003_company_watchlist: Applied"),
        "up_stdout: {up_stdout}"
    );
    assert!(
        up_stdout.contains("m20261215_000004_prep_citations_and_guide: Applied"),
        "up_stdout: {up_stdout}"
    );
    assert!(
        up_stdout.contains("m20261215_000005_fundraising_workspace: Applied"),
        "up_stdout: {up_stdout}"
    );
    assert!(
        up_stdout.contains("m20261215_000006_work_style_assessment: Applied"),
        "up_stdout: {up_stdout}"
    );
    assert!(
        up_stdout.contains("m20261215_000007_credential_audit: Applied"),
        "up_stdout: {up_stdout}"
    );

    let status = hunt_bin()
        .args([
            "migrate",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "status",
        ])
        .output()
        .expect("run hunt migrate status");
    assert!(
        status.status.success(),
        "hunt migrate status failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status_stdout = String::from_utf8_lossy(&status.stdout);
    assert!(
        status_stdout.contains("MIGRATE STATUS:"),
        "status_stdout: {status_stdout}"
    );
    assert!(
        status_stdout.contains("m20261215_000001_initial_schema: Applied"),
        "status_stdout: {status_stdout}"
    );
    assert!(
        status_stdout.contains("m20261215_000002_apply_orchestration: Applied"),
        "status_stdout: {status_stdout}"
    );
    assert!(
        status_stdout.contains("m20261215_000003_company_watchlist: Applied"),
        "status_stdout: {status_stdout}"
    );
    assert!(
        status_stdout.contains("m20261215_000004_prep_citations_and_guide: Applied"),
        "status_stdout: {status_stdout}"
    );
    assert!(
        status_stdout.contains("m20261215_000005_fundraising_workspace: Applied"),
        "status_stdout: {status_stdout}"
    );
    assert!(
        status_stdout.contains("m20261215_000006_work_style_assessment: Applied"),
        "status_stdout: {status_stdout}"
    );
    assert!(
        status_stdout.contains("m20261215_000007_credential_audit: Applied"),
        "status_stdout: {status_stdout}"
    );
}

#[test]
fn hunt_apply_orchestration_preflight_dry_run_code_cancel_profile_demo_and_privacy() {
    let tmp = TempDirGuard::new("hunt-cli-apply-orchestration");
    let ui_dir = tmp.path.join("ui");
    let live_db = tmp.path.join("live.db");
    let pages_out = tmp.path.join("pages-out");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");
    fs::write(ui_dir.join("styles.css"), "body{}").expect("css");
    fs::write(ui_dir.join("app.js"), "console.log('ok');").expect("js");

    // Seed 1 RecruiterLock-blocked opportunity + 1 clean queued Greenhouse opportunity
    {
        let mut store = SqliteStore::open(&live_db).expect("open db");
        let locked_slug = CompanySlug::parse("locked-quant").expect("slug");
        store
            .upsert_company_policy(&CompanyPolicy::new(
                locked_slug.clone(),
                None,
                RecruiterLock::Locked {
                    channel: RecruiterChannel::AgencyOutreach,
                    reason: "Active agency representation".to_owned(),
                },
            ))
            .expect("seed recruiter lock");

        let locked_opp = Opportunity {
            id: OpportunityId::parse("locked-quant-gh-1").expect("id"),
            company_slug: locked_slug,
            company_name: "Locked Quant".to_owned(),
            role: "Rust Core Engineer".to_owned(),
            req_id: "LQ-1".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: Some("Senior".to_owned()),
                compensation_range: None,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: String::new(),
            url: "https://boards.greenhouse.io/lockedquant/jobs/1".to_owned(),
            wave: "Apply Test".to_owned(),
            status: ApplicationStatus::Queued,
            applied_date: None,
            submitted_via: SubmittedVia::Pending,
            notes: "Should be blocked by RecruiterLock".to_owned(),
        };
        store.upsert_opportunity(&locked_opp).expect("seed locked");

        let clean_opp = Opportunity {
            id: OpportunityId::parse("clean-systems-gh-2").expect("id"),
            company_slug: CompanySlug::parse("clean-systems").expect("slug"),
            company_name: "Clean Systems".to_owned(),
            role: "Senior Rust Systems Engineer".to_owned(),
            req_id: "CS-2".to_owned(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: Some("Senior".to_owned()),
                compensation_range: None,
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: String::new(),
            url: "https://boards.greenhouse.io/cleansystems/jobs/2".to_owned(),
            wave: "Apply Test".to_owned(),
            status: ApplicationStatus::Queued,
            applied_date: None,
            submitted_via: SubmittedVia::Pending,
            notes: "Clean queued role".to_owned(),
        };
        store.upsert_opportunity(&clean_opp).expect("seed clean");
    }

    let handle = start_local_server(LocalServerConfig::new(
        live_db.clone(),
        Some(ui_dir.clone()),
        0,
    ))
    .expect("start live server");
    let addr = handle.addr();

    // 1. GET / PUT /api/apply/profile (local-only profile.local.json alongside DB)
    let (s_p0, b_p0) = tcp_http_request(
        addr,
        "GET /api/apply/profile HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_p0, 200);
    let p0: serde_json::Value = serde_json::from_str(&b_p0).expect("profile0");
    assert_eq!(p0["configured"], serde_json::json!(false));

    let (s_p_bad, _) = http_json_with_method(
        addr,
        "PUT",
        "/api/apply/profile",
        &serde_json::json!(["not-an-object"]),
    );
    assert_eq!(s_p_bad, 400);

    let profile_sentinel = "LOCAL_ONLY_APPLY_PROFILE_SENTINEL_7391";
    let (s_p_ok, p_saved) = http_json_with_method(
        addr,
        "PUT",
        "/api/apply/profile",
        &serde_json::json!({
            "first_name": "Alex",
            "last_name": profile_sentinel,
            "email": "candidate@example.test",
            "location": "US Remote",
            "work_authorized": true,
            "requires_sponsorship": false
        }),
    );
    assert_eq!(s_p_ok, 200);
    assert_eq!(p_saved["configured"], serde_json::json!(true));
    assert_eq!(
        p_saved["profile"]["last_name"],
        serde_json::json!(profile_sentinel)
    );
    assert!(tmp.path.join("profile.local.json").is_file());

    // 2. POST /api/apply/runs validation (400 on empty ids or bad mode)
    let (s_bad_empty, _) = post_json_http(
        addr,
        "/api/apply/runs",
        &serde_json::json!({ "opportunity_ids": [], "mode": "dry_run" }),
    );
    assert_eq!(s_bad_empty, 400);

    let (s_bad_mode, _) = post_json_http(
        addr,
        "/api/apply/runs",
        &serde_json::json!({ "opportunity_ids": ["clean-systems-gh-2"], "mode": "yolo" }),
    );
    assert_eq!(s_bad_mode, 400);

    // 3a. GET /api/apply/queue triages every pre-submission role through the Rust gate
    let (s_queue, b_queue) = tcp_http_request(
        addr,
        "GET /api/apply/queue HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_queue, 200, "queue body: {b_queue}");
    let queue: serde_json::Value = serde_json::from_str(&b_queue).expect("queue json");
    let queue_roles = queue["roles"].as_array().expect("roles");
    let queued_locked = queue_roles
        .iter()
        .find(|r| r["opportunity_id"] == serde_json::json!("locked-quant-gh-1"))
        .expect("locked role in queue");
    assert_eq!(queued_locked["eligible"], serde_json::json!(false));
    assert_eq!(queued_locked["req_id"], serde_json::json!("LQ-1"));
    assert!(queued_locked["reason"]
        .as_str()
        .expect("reason")
        .contains("recruiter lock"));
    assert!(queued_locked["next_action"]
        .as_str()
        .is_some_and(|a| !a.is_empty()));
    let queued_clean = queue_roles
        .iter()
        .find(|r| r["opportunity_id"] == serde_json::json!("clean-systems-gh-2"))
        .expect("clean role in queue");
    assert_eq!(queued_clean["eligible"], serde_json::json!(true));

    // 3b. A review that includes a blocked role yields no approval token
    let (s_review_mixed, review_mixed) = post_json_http(
        addr,
        "/api/apply/review",
        &serde_json::json!({
            "opportunity_ids": ["locked-quant-gh-1", "clean-systems-gh-2"],
            "mode": "dry_run"
        }),
    );
    assert_eq!(s_review_mixed, 200, "review: {review_mixed}");
    assert_eq!(review_mixed["blocked_count"], serde_json::json!(1));
    assert!(review_mixed["review_token"].is_null());

    // 3c. Creating a run without a reviewed token, with blocked roles, or with a
    //     different mode than reviewed fails closed before anything is stored
    let (s_no_token, _) = post_json_http(
        addr,
        "/api/apply/runs",
        &serde_json::json!({ "opportunity_ids": ["clean-systems-gh-2"], "mode": "dry_run" }),
    );
    assert_eq!(s_no_token, 400);

    let (s_review, review) = post_json_http(
        addr,
        "/api/apply/review",
        &serde_json::json!({ "opportunity_ids": ["clean-systems-gh-2"], "mode": "dry_run" }),
    );
    assert_eq!(s_review, 200, "review: {review}");
    assert_eq!(review["items"][0]["req_id"], serde_json::json!("CS-2"));
    let review_token = review["review_token"]
        .as_str()
        .expect("clean batch gets a review token")
        .to_owned();

    let (s_blocked_create, blocked_create) = post_json_http(
        addr,
        "/api/apply/runs",
        &serde_json::json!({
            "opportunity_ids": ["locked-quant-gh-1", "clean-systems-gh-2"],
            "mode": "dry_run",
            "review_token": review_token
        }),
    );
    assert_eq!(s_blocked_create, 409, "{blocked_create}");
    assert_eq!(
        blocked_create["blocked"][0]["opportunity_id"],
        serde_json::json!("locked-quant-gh-1")
    );

    let (s_mode_swap, _) = post_json_http(
        addr,
        "/api/apply/runs",
        &serde_json::json!({
            "opportunity_ids": ["clean-systems-gh-2"],
            "mode": "submit_verified",
            "review_token": review_token
        }),
    );
    assert_eq!(s_mode_swap, 409);

    let (s_runs_empty, b_runs_empty) = tcp_http_request(
        addr,
        "GET /api/apply/runs HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_runs_empty, 200);
    let runs_empty: serde_json::Value = serde_json::from_str(&b_runs_empty).expect("runs");
    assert!(runs_empty["runs"].as_array().expect("runs").is_empty());

    // 3d. The exact reviewed batch creates a pending run
    let (s_create, created) = post_json_http(
        addr,
        "/api/apply/runs",
        &serde_json::json!({
            "opportunity_ids": ["clean-systems-gh-2"],
            "mode": "dry_run",
            "review_token": review_token
        }),
    );
    assert_eq!(s_create, 201, "{created}");
    let run_id = created["run"]["id"].as_str().expect("run id").to_owned();
    let items = created["run"]["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    let clean_item = &items[0];
    assert_eq!(clean_item["status"], serde_json::json!("pending"));
    let clean_item_id = clean_item["id"].as_str().expect("clean item id").to_owned();

    // 3e. A pending run holds its role: reviewing it again elsewhere is blocked
    let (_, held_review) = post_json_http(
        addr,
        "/api/apply/review",
        &serde_json::json!({ "opportunity_ids": ["clean-systems-gh-2"], "mode": "dry_run" }),
    );
    assert_eq!(held_review["blocked_count"], serde_json::json!(1));
    assert!(held_review["items"][0]["reason"]
        .as_str()
        .expect("reason")
        .contains(&run_id));

    // 4. POST /api/apply/runs/<id>/start executes real python3 apply_runner.py in dry_run mode
    let (s_start, started) = post_json_http(
        addr,
        &format!("/api/apply/runs/{run_id}/start"),
        &serde_json::json!({}),
    );
    assert_eq!(s_start, 200, "start response: {started}");
    assert_eq!(started["launched"], serde_json::json!(true));
    assert_eq!(started["run"]["id"], serde_json::json!(run_id));

    // 5. POST /api/apply/runs/<id>/provide-code validates code (400/404) & persists valid code
    let (s_code_bad, _) = post_json_http(
        addr,
        &format!("/api/apply/runs/{run_id}/provide-code"),
        &serde_json::json!({ "item_id": clean_item_id, "code": "!!" }),
    );
    assert_eq!(s_code_bad, 400);

    let (s_code_404, _) = post_json_http(
        addr,
        "/api/apply/runs/missing-run-404/provide-code",
        &serde_json::json!({ "item_id": clean_item_id, "code": "A7K9P2M4" }),
    );
    assert_eq!(s_code_404, 404);

    let code_sentinel = "Z9X8C7V6";
    let (s_code_ok, code_resp) = post_json_http(
        addr,
        &format!("/api/apply/runs/{run_id}/provide-code"),
        &serde_json::json!({ "item_id": clean_item_id, "code": code_sentinel }),
    );
    assert_eq!(s_code_ok, 200, "provide-code response: {code_resp}");

    // 6. GET /api/apply/runs returns runs, capabilities, and local-only storage_notice
    let (s_list, b_list) = tcp_http_request(
        addr,
        "GET /api/apply/runs HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_list, 200);
    let list_json: serde_json::Value = serde_json::from_str(&b_list).expect("runs list");
    assert_eq!(list_json["runs"].as_array().expect("runs").len(), 1);
    assert_eq!(
        list_json["capabilities"]["profile_configured"],
        serde_json::json!(true)
    );
    assert_eq!(
        list_json["storage_notice"],
        serde_json::json!(
            "Local-only SQLite + ~/.hunt-os/profile.local.json — never exported to public GitHub Pages"
        )
    );
    assert_eq!(
        list_json["capabilities"]["supported_ats"],
        serde_json::json!(["greenhouse", "ashby", "lever", "workday", "icims"])
    );

    // 6b. GET /api/apply/vault-status returns strictly non-secret Bitwarden CLI status
    let (s_vs, b_vs) = tcp_http_request(
        addr,
        "GET /api/apply/vault-status HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_vs, 200, "vault-status body: {b_vs}");
    let vs_json: serde_json::Value = serde_json::from_str(&b_vs).expect("vault status json");
    assert!(vs_json["installed"].is_boolean());
    let vs_status = vs_json["status"].as_str().expect("status string");
    assert!(
        matches!(
            vs_status,
            "unlocked" | "locked" | "unauthenticated" | "unavailable"
        ),
        "unexpected vault status: {vs_status}"
    );
    assert!(vs_json["hint"].as_str().is_some_and(|h| !h.is_empty()));
    assert_eq!(
        vs_json["supported_ats"],
        serde_json::json!(["greenhouse", "ashby", "lever", "workday", "icims"])
    );
    for forbidden_key in [
        "password",
        "userEmail",
        "userId",
        "bw_session",
        "BW_SESSION",
    ] {
        assert!(
            vs_json.get(forbidden_key).is_none(),
            "vault-status must never expose '{forbidden_key}'"
        );
    }

    // 7. CRITICAL PRIVACY INVARIANT: `hunt publish-pages` exports ZERO text from apply_runs,
    //    apply_run_items, provided_code, or profile.local.json!
    let publish = hunt_bin()
        .args([
            "publish-pages",
            "--db",
            live_db.to_str().expect("utf8 db"),
            "--out",
            pages_out.to_str().expect("utf8 out"),
            "--ui-dir",
            ui_dir.to_str().expect("utf8 ui"),
        ])
        .output()
        .expect("run hunt publish-pages");
    assert!(
        publish.status.success(),
        "publish-pages failed: {}",
        String::from_utf8_lossy(&publish.stderr)
    );
    for rel in [
        "applications.json",
        "stats.json",
        "data/applications.json",
        "data/stats.json",
        "index.html",
    ] {
        let content = fs::read_to_string(pages_out.join(rel)).expect("read published file");
        for forbidden in [
            profile_sentinel,
            code_sentinel,
            run_id.as_str(),
            "apply_runs",
            "apply_run_items",
            "profile.local.json",
        ] {
            assert!(
                !content.contains(forbidden),
                "published file {rel} leaked private apply sentinel '{forbidden}'!"
            );
        }
    }

    // 8. POST /api/apply/runs/<id>/cancel cancels cleanly (200) and 404 on unknown
    let (s_cancel_404, _) = post_json_http(
        addr,
        "/api/apply/runs/missing-run-404/cancel",
        &serde_json::json!({}),
    );
    assert_eq!(s_cancel_404, 404);

    let (s_cancel_ok, cancel_json) = post_json_http(
        addr,
        &format!("/api/apply/runs/{run_id}/cancel"),
        &serde_json::json!({}),
    );
    assert_eq!(s_cancel_ok, 200);
    assert_eq!(cancel_json["run"]["status"], serde_json::json!("cancelled"));

    let (s_restart, _) = post_json_http(
        addr,
        &format!("/api/apply/runs/{run_id}/start"),
        &serde_json::json!({}),
    );
    assert_eq!(s_restart, 409, "a cancelled run never restarts");

    // 8b. Start rechecks policy immediately before dispatch: a lock added after
    //     approval blocks the item and nothing is launched
    let (_, recheck_review) = post_json_http(
        addr,
        "/api/apply/review",
        &serde_json::json!({ "opportunity_ids": ["clean-systems-gh-2"], "mode": "dry_run" }),
    );
    let recheck_token = recheck_review["review_token"]
        .as_str()
        .expect("cancelled run releases its hold")
        .to_owned();
    let (s_recheck_create, recheck_created) = post_json_http(
        addr,
        "/api/apply/runs",
        &serde_json::json!({
            "opportunity_ids": ["clean-systems-gh-2"],
            "mode": "dry_run",
            "review_token": recheck_token
        }),
    );
    assert_eq!(s_recheck_create, 201, "{recheck_created}");
    let recheck_run_id = recheck_created["run"]["id"]
        .as_str()
        .expect("run id")
        .to_owned();
    {
        let mut store = SqliteStore::open(&live_db).expect("open db");
        store
            .upsert_company_policy(&CompanyPolicy::new(
                CompanySlug::parse("clean-systems").expect("slug"),
                None,
                RecruiterLock::Locked {
                    channel: RecruiterChannel::AgencyOutreach,
                    reason: "Agency engaged after review".to_owned(),
                },
            ))
            .expect("lock after approval");
    }
    let (s_recheck_start, recheck_started) = post_json_http(
        addr,
        &format!("/api/apply/runs/{recheck_run_id}/start"),
        &serde_json::json!({}),
    );
    assert_eq!(s_recheck_start, 409, "{recheck_started}");
    let rechecked_item = &recheck_started["run"]["items"][0];
    assert_eq!(
        rechecked_item["status"],
        serde_json::json!("preflight_blocked")
    );
    assert!(rechecked_item["last_message"]
        .as_str()
        .expect("msg")
        .contains("recruiter lock"));

    handle.shutdown();

    // 9. Verify --demo mode seeds 1 synthetic demo apply run with 4 actionable states + provide-code resume
    let demo_handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(tmp.path.join("demo.db")),
        export_only: None,
    })
    .expect("start demo server");
    let demo_addr = demo_handle.addr();

    let (s_dr, b_dr) = tcp_http_request(
        demo_addr,
        "GET /api/apply/runs HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_dr, 200);
    let dr_json: serde_json::Value = serde_json::from_str(&b_dr).expect("demo runs");
    let demo_runs = dr_json["runs"].as_array().expect("demo runs arr");
    assert_eq!(demo_runs.len(), 1);
    assert_eq!(demo_runs[0]["id"], serde_json::json!("demo-apply-run-01"));
    assert_eq!(demo_runs[0]["items"].as_array().expect("items").len(), 4);

    let (s_demo_code, demo_code_json) = post_json_http(
        demo_addr,
        "/api/apply/runs/demo-apply-run-01/provide-code",
        &serde_json::json!({ "item_id": "demo-apply-item-3", "code": "DEMO1234" }),
    );
    assert_eq!(s_demo_code, 200);
    let resumed_item = demo_code_json["run"]["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|i| i["id"] == serde_json::json!("demo-apply-item-3"))
        .expect("item 3");
    assert_eq!(resumed_item["status"], serde_json::json!("confirmed"));

    let (s_demo_vs, b_demo_vs) = tcp_http_request(
        demo_addr,
        "GET /api/apply/vault-status HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_demo_vs, 200);
    let demo_vs_json: serde_json::Value =
        serde_json::from_str(&b_demo_vs).expect("demo vault status json");
    assert_eq!(demo_vs_json["installed"], serde_json::json!(true));
    assert_eq!(demo_vs_json["status"], serde_json::json!("locked"));
    assert_eq!(
        demo_vs_json["server_url"],
        serde_json::json!("https://vault.bitwarden.com")
    );
    assert_eq!(
        demo_vs_json["supported_ats"],
        serde_json::json!(["greenhouse", "ashby", "lever", "workday", "icims"])
    );
    demo_handle.shutdown();
}

#[test]
fn hunt_hybrid_search_api_ranks_cross_entity_typo_prefix_and_kind_filters() {
    let tmp = TempDirGuard::new("hunt-cli-hybrid-search");
    let ui_dir = tmp.path.join("ui");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    let demo_handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(tmp.path.join("demo.db")),
        export_only: None,
    })
    .expect("start demo server");
    let addr = demo_handle.addr();

    // 1. Cross-entity hybrid query ("GPU" hits opportunity + assessment + b2b_lead)
    let (s_all, b_all) = tcp_http_request(
        addr,
        "GET /api/search?q=GPU&kind=all&limit=20 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_all, 200);
    let all_json: serde_json::Value = serde_json::from_str(&b_all).expect("search json");
    assert_eq!(
        all_json["engine"],
        serde_json::json!("hunt-search (BM25 + 256d HashedNgram Vector + RRF-60)")
    );
    let hits = all_json["hits"].as_array().expect("hits array");
    assert!(hits.len() >= 3, "expected cross-entity GPU hits: {hits:?}");
    let kinds: Vec<&str> = hits.iter().filter_map(|h| h["kind"].as_str()).collect();
    assert!(kinds.contains(&"opportunity"), "kinds={kinds:?}");
    assert!(kinds.contains(&"assessment"), "kinds={kinds:?}");
    assert!(kinds.contains(&"b2b_lead"), "kinds={kinds:?}");

    // 2. Typo-tolerant search ("kubernets" -> Kubernetes opportunity & answer!)
    let (s_typo, b_typo) = tcp_http_request(
        addr,
        "GET /api/search?q=kubernets&kind=all&limit=10 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_typo, 200);
    let typo_json: serde_json::Value = serde_json::from_str(&b_typo).expect("typo json");
    let typo_hits = typo_json["hits"].as_array().expect("typo hits");
    assert!(!typo_hits.is_empty(), "expected typo-tolerant hit");
    let typo_kinds: Vec<&str> = typo_hits
        .iter()
        .filter_map(|h| h["kind"].as_str())
        .collect();
    assert!(typo_kinds.contains(&"opportunity") || typo_kinds.contains(&"answer"));

    // 3. Kind-scoped filtering for answer, b2b_lead, practice, and assessment
    for (kind, q, expected_tab) in [
        ("answer", "HIPAA", "answers"),
        ("b2b_lead", "LexForge", "contracts"),
        ("practice", "two%20sum", "practice"),
        ("assessment", "Helios", "overview"),
    ] {
        let (st, body) = tcp_http_request(
            addr,
            &format!(
                "GET /api/search?q={q}&kind={kind}&limit=10 HTTP/1.1\r\nHost: localhost\r\n\r\n"
            ),
        );
        assert_eq!(st, 200, "kind={kind} q={q} body={body}");
        let parsed: serde_json::Value = serde_json::from_str(&body).expect("filtered json");
        let arr = parsed["hits"].as_array().expect("hits");
        assert!(!arr.is_empty(), "expected hit for kind={kind} q={q}");
        assert!(arr.iter().all(|h| h["kind"] == serde_json::json!(kind)));
        assert!(arr
            .iter()
            .all(|h| h["tab"] == serde_json::json!(expected_tab)));
    }

    // 4. Invalid kind and out-of-range limit fail closed with 400 Bad Request
    let (s_bad_kind, _) = tcp_http_request(
        addr,
        "GET /api/search?q=rust&kind=bogus HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_bad_kind, 400);

    let (s_bad_lim, _) = tcp_http_request(
        addr,
        "GET /api/search?q=rust&limit=999 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_bad_lim, 400);

    demo_handle.shutdown();
}

#[test]
fn hunt_ux_qa_multi_form_factor_manifest_and_live_updated_timestamp() {
    let tmp = TempDirGuard::new("hunt-cli-ux-qa-mff");
    let ui_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/ui/static");

    let demo_handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(tmp.path.join("demo.db")),
        export_only: None,
    })
    .expect("start demo server");
    let addr = demo_handle.addr();

    // 1. PWA manifest is served with 200 and valid local icon paths.
    let (s_manifest, b_manifest) = tcp_http_request(
        addr,
        "GET /manifest.webmanifest HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_manifest, 200, "manifest.webmanifest must return 200");
    let manifest: serde_json::Value = serde_json::from_str(&b_manifest).expect("manifest json");
    assert_eq!(manifest["short_name"], serde_json::json!("HuntOS"));
    assert_eq!(manifest["display"], serde_json::json!("standalone"));
    assert!(!manifest["icons"].as_array().expect("icons").is_empty());

    // 2. /api/stats and /api/applications report a live non-stale updatedAt timestamp.
    let (s_stats, b_stats) =
        tcp_http_request(addr, "GET /api/stats HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(s_stats, 200);
    let stats_json: serde_json::Value = serde_json::from_str(&b_stats).expect("stats json");
    let stats_ts = stats_json["updatedAt"].as_str().expect("stats updatedAt");
    assert_ne!(
        stats_ts, "2026-12-14T23:59:00Z",
        "live /api/stats must not serve stale hardcoded DEFAULT_UPDATED_AT"
    );

    let (s_apps, b_apps) = tcp_http_request(
        addr,
        "GET /api/applications HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_apps, 200);
    let apps_json: serde_json::Value = serde_json::from_str(&b_apps).expect("apps json");
    let apps_ts = apps_json["updatedAt"].as_str().expect("apps updatedAt");
    assert_ne!(
        apps_ts, "2026-12-14T23:59:00Z",
        "live /api/applications must not serve stale hardcoded DEFAULT_UPDATED_AT"
    );

    demo_handle.shutdown();
}

#[test]
fn hunt_watchlist_api_search_and_cli_e2e() {
    let tmp = TempDirGuard::new("hunt-cli-watchlist");
    let ui_dir = tmp.path.join("ui");
    let demo_db = tmp.path.join("demo-watchlist.db");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    let demo_handle = start_demo_server(&DemoOptions {
        port: 0,
        ui_dir: Some(ui_dir),
        db_path: Some(demo_db.clone()),
        export_only: None,
    })
    .expect("start demo server");
    let addr = demo_handle.addr();

    // 1. GET /api/watchlist returns seeded demo companies & new postings
    let (s_list, b_list) = tcp_http_request(
        addr,
        "GET /api/watchlist HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_list, 200, "body={b_list}");
    let list_json: serde_json::Value = serde_json::from_str(&b_list).expect("watchlist json");
    assert_eq!(list_json["mode"], serde_json::json!("demo_fixture"));
    let companies = list_json["companies"].as_array().expect("companies");
    let postings = list_json["postings"].as_array().expect("postings");
    assert!(companies.len() >= 4, "companies={companies:?}");
    assert!(postings.len() >= 4, "postings={postings:?}");
    assert!(
        list_json["summary"]["total_new"].as_u64().unwrap_or(0) >= 4,
        "summary={}",
        list_json["summary"]
    );

    // 2. Hybrid ⌘K search indexes both watched_company and new discovered_posting
    for (kind, q) in [
        ("watched_company", "Helios"),
        ("discovered_posting", "HS-GPU-901"),
        ("watchlist", "Compiler"),
    ] {
        let (st, body) = tcp_http_request(
            addr,
            &format!(
                "GET /api/search?q={q}&kind={kind}&limit=10 HTTP/1.1\r\nHost: localhost\r\n\r\n"
            ),
        );
        assert_eq!(st, 200, "kind={kind} q={q} body={body}");
        let parsed: serde_json::Value = serde_json::from_str(&body).expect("search json");
        let hits = parsed["hits"].as_array().expect("hits");
        assert!(
            !hits.is_empty(),
            "expected watchlist hit for kind={kind} q={q}"
        );
        assert!(hits
            .iter()
            .all(|h| h["tab"] == serde_json::json!("watchlist")));
    }

    // 3. POST /api/watchlist creates a new watched company (201)
    let (s_create, create_json) = post_json_http(
        addr,
        "/api/watchlist",
        &serde_json::json!({
            "name": "Quanta Compute Labs",
            "ats": "greenhouse",
            "board_token": "quanta-compute",
            "careers_url": "https://job-boards.greenhouse.io/quanta-compute",
            "priority": "high",
            "keyword_filter": "rust,gpu",
            "notes": "Monitor GPU kernel openings"
        }),
    );
    assert_eq!(s_create, 201, "create_json={create_json}");
    let created_id = create_json["company"]["id"]
        .as_str()
        .expect("created id")
        .to_owned();
    assert_eq!(
        create_json["company"]["slug"],
        serde_json::json!("quanta-compute-labs")
    );

    // 4. PATCH /api/watchlist/:id updates priority, watch_enabled, and keywords
    let (s_patch, patch_json) = http_json_with_method(
        addr,
        "PATCH",
        &format!("/api/watchlist/{created_id}"),
        &serde_json::json!({
            "priority": "low",
            "watch_enabled": false,
            "keyword_filter": "rust,cuda,ebpf"
        }),
    );
    assert_eq!(s_patch, 200, "patch_json={patch_json}");
    assert_eq!(patch_json["company"]["priority"], serde_json::json!("low"));
    assert_eq!(
        patch_json["company"]["watch_enabled"],
        serde_json::json!(false)
    );

    // 5. POST /api/watchlist/:id/scan and POST /api/watchlist/scan work deterministically in demo mode
    let (s_scan_one, scan_one_json) = post_json_http(
        addr,
        &format!("/api/watchlist/{created_id}/scan"),
        &serde_json::json!({}),
    );
    assert_eq!(s_scan_one, 200, "scan_one={scan_one_json}");
    assert_eq!(scan_one_json["status"], serde_json::json!("scanned"));
    assert_eq!(scan_one_json["report"]["new_count"], serde_json::json!(1));

    let (s_scan_all, scan_all_json) = post_json_http(
        addr,
        "/api/watchlist/scan",
        &serde_json::json!({ "limit": 10 }),
    );
    assert_eq!(s_scan_all, 200, "scan_all={scan_all_json}");
    assert!(scan_all_json["scanned"].as_u64().unwrap_or(0) >= 4);

    // 6. 1-click promote posting to Ledger (queued) and dismiss another posting
    let first_new_id = postings[0]["id"].as_str().expect("posting 0 id");
    let second_new_id = postings[1]["id"].as_str().expect("posting 1 id");

    let (s_queue, queue_json) = post_json_http(
        addr,
        &format!("/api/watchlist/postings/{first_new_id}/queue"),
        &serde_json::json!({}),
    );
    assert_eq!(s_queue, 200, "queue_json={queue_json}");
    assert_eq!(queue_json["posting"]["status"], serde_json::json!("queued"));
    assert_eq!(
        queue_json["opportunity"]["status"],
        serde_json::json!("queued")
    );

    let (s_dismiss, dismiss_json) = post_json_http(
        addr,
        &format!("/api/watchlist/postings/{second_new_id}/dismiss"),
        &serde_json::json!({}),
    );
    assert_eq!(s_dismiss, 200, "dismiss_json={dismiss_json}");
    assert_eq!(
        dismiss_json["posting"]["status"],
        serde_json::json!("dismissed")
    );

    // 7. POST /api/watchlist/sync-from-apps returns summary + companies
    let (s_sync, sync_json) = post_json_http(
        addr,
        "/api/watchlist/sync-from-apps",
        &serde_json::json!({}),
    );
    assert_eq!(s_sync, 200, "sync_json={sync_json}");
    assert!(sync_json["companies"].as_array().expect("companies").len() >= 4);

    // 8. DELETE /api/watchlist/:id succeeds (200) and repeats with 404
    let (s_del, del_json) = http_json_with_method(
        addr,
        "DELETE",
        &format!("/api/watchlist/{created_id}"),
        &serde_json::json!({}),
    );
    assert_eq!(s_del, 200, "del_json={del_json}");
    assert_eq!(del_json["deleted"], serde_json::json!(true));

    let (s_del_404, _) = http_json_with_method(
        addr,
        "DELETE",
        &format!("/api/watchlist/{created_id}"),
        &serde_json::json!({}),
    );
    assert_eq!(s_del_404, 404);

    demo_handle.shutdown();

    // 9. CLI `hunt watchlist sync --db <path>` works end-to-end
    let cli_out = hunt_bin()
        .args([
            "watchlist",
            "sync",
            "--db",
            demo_db.to_str().expect("utf8 db"),
        ])
        .output()
        .expect("run hunt watchlist sync");
    assert!(
        cli_out.status.success(),
        "hunt watchlist sync failed: {}",
        String::from_utf8_lossy(&cli_out.stderr)
    );
    let cli_stdout = String::from_utf8_lossy(&cli_out.stdout);
    assert!(
        cli_stdout.contains("WATCHLIST SYNC OK:"),
        "cli_stdout={cli_stdout}"
    );
}

#[test]
fn hunt_prep_studio_citations_and_career_guide_tool_calling_roundtrip() {
    let tmp = TempDirGuard::new("hunt-cli-prep-studio-guide");
    let ui_dir = tmp.path.join("ui");
    fs::create_dir_all(&ui_dir).expect("create ui dir");
    fs::write(ui_dir.join("index.html"), "<!doctype html><h1>HuntOS</h1>").expect("index");

    let handle = start_local_server(LocalServerConfig::new(
        tmp.path.join("live.db"),
        Some(ui_dir),
        0,
    ))
    .expect("start local server");
    let addr = handle.addr();

    // 1. GET /api/prep/modules auto-seeds 6 starter study modules + 14 verified citations
    let (s_mods, b_mods) = tcp_http_request(
        addr,
        "GET /api/prep/modules HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_mods, 200, "prep modules body: {b_mods}");
    let mods_json: serde_json::Value = serde_json::from_str(&b_mods).expect("modules json");
    assert_eq!(mods_json["modules"].as_array().expect("modules").len(), 6);
    assert_eq!(
        mods_json["citations"].as_array().expect("citations").len(),
        14
    );
    assert!(mods_json["citations_by_key"]["ats-keywords"]["url"]
        .as_str()
        .is_some_and(|u| u.starts_with("https://")));

    // 2. GET /api/prep/citations?q=hipaa filters glossary cleanly
    let (s_cites, b_cites) = tcp_http_request(
        addr,
        "GET /api/prep/citations?q=hipaa HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_cites, 200);
    let cites_json: serde_json::Value = serde_json::from_str(&b_cites).expect("citations json");
    assert_eq!(cites_json["total"], serde_json::json!(1));
    assert_eq!(
        cites_json["citations"][0]["cite_key"],
        serde_json::json!("hhs-hipaa")
    );

    // 3. POST /api/prep/modules/:id/progress persists SeaORM mastery %
    let (s_prog, prog_json) = post_json_http(
        addr,
        "/api/prep/modules/mod-ats-plain-english/progress",
        &serde_json::json!({ "question_id": "q-ats-1", "understood": true }),
    );
    assert_eq!(s_prog, 200, "progress json: {prog_json}");
    assert_eq!(prog_json["module"]["mastery_pct"], serde_json::json!(33));

    // 4. POST /api/prep/modules creates custom module (and enforces zero-PII)
    let (s_create, created_json) = post_json_http(
        addr,
        "/api/prep/modules",
        &serde_json::json!({
            "title": "Clinic Intake Specialist Guide",
            "track": "healthcare_ops",
            "difficulty": "beginner",
            "plain_english_summary": "Warm intro for patient check-in roles.",
            "body_markdown": "Follow HIPAA minimum-necessary rules [cite:hhs-hipaa].",
            "quiz": [
                {
                    "id": "q-1",
                    "question": "What protects patient privacy at check-in?",
                    "hint": "Think minimum necessary.",
                    "answer": "Share only authorized minimum necessary info [cite:hhs-hipaa].",
                    "citation_keys": ["hhs-hipaa"]
                }
            ]
        }),
    );
    assert_eq!(s_create, 201, "create module json: {created_json}");
    assert_eq!(
        created_json["module"]["track"],
        serde_json::json!("healthcare_ops")
    );

    // 5. GET /api/guide/tools lists all 6 typed Career Guide tools + quick starts
    let (s_tools, b_tools) = tcp_http_request(
        addr,
        "GET /api/guide/tools HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_tools, 200);
    let tools_json: serde_json::Value = serde_json::from_str(&b_tools).expect("tools json");
    assert_eq!(tools_json["tools"].as_array().expect("tools").len(), 6);
    assert!(
        tools_json["quick_starts"]
            .as_array()
            .expect("quick_starts")
            .len()
            >= 5
    );

    // 6. POST /api/guide/chat runs create_study_guide tool, persists into SeaORM, and returns navigate_app UI action + citations
    let (s_guide, guide_json) = post_json_http(
        addr,
        "/api/guide/chat",
        &serde_json::json!({
            "message": "Build a beginner study guide for a Warehouse Operations Coordinator role."
        }),
    );
    assert_eq!(s_guide, 200, "guide chat json: {guide_json}");
    assert_eq!(
        guide_json["tool_calls"][0]["tool"],
        serde_json::json!("create_study_guide")
    );
    assert_eq!(
        guide_json["ui_actions"][0]["tab"],
        serde_json::json!("prep")
    );
    assert_eq!(
        guide_json["created_module"]["track"],
        serde_json::json!("trades_operations")
    );
    assert!(!guide_json["citations_used"]
        .as_array()
        .expect("citations_used")
        .is_empty());

    // 7. GET /api/search indexes newly persisted study module & citations
    let (s_srch, b_srch) = tcp_http_request(
        addr,
        "GET /api/search?q=Warehouse&kind=prep_module&limit=10 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(s_srch, 200);
    let srch_json: serde_json::Value = serde_json::from_str(&b_srch).expect("search json");
    assert!(!srch_json["hits"].as_array().expect("hits").is_empty());

    handle.shutdown();
}

fn fundraising_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, serde_json::Value) {
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let (status, response) = tcp_http_request(addr, &request);
    (status, serde_json::from_str(&response).expect("json"))
}

#[test]
fn fundraising_workspace_is_private_deduplicated_suppressible_and_never_sends() {
    let tmp = TempDirGuard::new("hunt-cli-fundraising");
    let db_path = tmp.path.join("hunt.db");
    let out_dir = tmp.path.join("pages");
    let server = start_local_server(LocalServerConfig::new(db_path.clone(), None, 0))
        .expect("start loopback server");
    let addr = server.addr();
    let sentinel = "SYNTHETIC_FIRM_THESIS_7731";
    let import = serde_json::json!({
        "schema_version": 1,
        "firms": [{
            "name": "Example Seed Partners",
            "website": "https://www.example.com",
            "thesis": sentinel,
            "verified_on": "2026-12-15",
            "sources": [{"label": "Team", "url": "https://example.com/team"}],
            "contacts": [
                {"name": "Pat Example", "title": "Partner", "channel": "email",
                 "route": "pat@example.com", "source_url": "https://example.com/team",
                 "verified_on": "2026-12-15"},
                {"name": "Pat Example", "title": "Partner", "channel": "linkedin",
                 "route": "https://www.linkedin.com/in/pat-example", "source_url": "https://example.com/team",
                 "verified_on": "2026-12-15"}
            ],
            "preferred_channel": "email",
            "drafts": [
                {"channel": "email", "subject": "Dabney.moe intro", "body": "Hello from Dabney.moe."},
                {"channel": "linkedin", "body": "Hi Pat, Dabney.moe here."}
            ],
            "stage": "draft_ready",
            "follow_up_on": "2026-12-01"
        }]
    })
    .to_string();

    let (status, body) = fundraising_request(addr, "POST", "/api/fundraising/import", &import);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["report"]["inserted"], 1);
    let (status, body) = fundraising_request(addr, "POST", "/api/fundraising/import", &import);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["report"]["inserted"], 0);
    assert_eq!(body["report"]["updated"], 0);
    assert_eq!(body["report"]["unchanged"], 1);

    let (status, body) = fundraising_request(addr, "GET", "/api/fundraising", "");
    assert_eq!(status, 200);
    assert_eq!(body["firms"].as_array().expect("firms").len(), 1);
    assert_eq!(body["firms"][0]["id"], "example.com");
    assert_eq!(
        body["firms"][0]["drafts"].as_array().expect("drafts").len(),
        2
    );
    assert_eq!(body["summary"]["draft_ready"], 1);
    assert_eq!(body["summary"]["follow_ups_due"], 1);

    let (status, body) = fundraising_request(
        addr,
        "POST",
        "/api/fundraising/firms/example.com/drafts",
        r#"{"channel":"linkedin","body":"Edited LinkedIn intro."}"#,
    );
    assert_eq!(status, 200, "{body}");
    let (status, _) = fundraising_request(
        addr,
        "PATCH",
        "/api/fundraising/firms/example.com",
        r#"{"preferred_channel":"firm_form"}"#,
    );
    assert_eq!(status, 400, "preferred channel needs a sourced route");
    let (status, _) = fundraising_request(
        addr,
        "PATCH",
        "/api/fundraising/firms/example.com",
        r#"{"do_not_contact":"Asked not to be contacted"}"#,
    );
    assert_eq!(status, 400, "do-not-contact must leave outreach stages");
    let (status, body) = fundraising_request(
        addr,
        "PATCH",
        "/api/fundraising/firms/example.com",
        r#"{"stage":"passed","do_not_contact":"Asked not to be contacted","follow_up_on":null}"#,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["firm"]["suppression"]["state"], "do_not_contact");
    let (status, _) = fundraising_request(
        addr,
        "POST",
        "/api/fundraising/firms/example.com/drafts",
        r#"{"channel":"email","body":"Should be rejected."}"#,
    );
    assert_eq!(status, 400, "suppressed firms accept no drafts");
    let (status, _) = fundraising_request(addr, "PATCH", "/api/fundraising/firms/missing", "{}");
    assert_eq!(status, 404);

    for path in [
        "/api/fundraising/firms/example.com/send",
        "/api/fundraising/firms/example.com/connect",
        "/api/fundraising/firms/example.com/schedule",
    ] {
        let (status, _) = fundraising_request(addr, "POST", path, "{}");
        assert_eq!(status, 404, "{path} must not exist");
    }
    let cross_origin = format!(
        "GET /api/fundraising HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://external.invalid\r\n\r\n"
    );
    assert_eq!(tcp_http_request(addr, &cross_origin).0, 400);
    let text_write = format!(
        "POST /api/fundraising/import HTTP/1.1\r\nHost: {addr}\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n{{}}"
    );
    assert_eq!(tcp_http_request(addr, &text_write).0, 400);
    server.shutdown();

    let publish = hunt_bin()
        .arg("publish-pages")
        .arg("--db")
        .arg(&db_path)
        .arg("--out")
        .arg(&out_dir)
        .output()
        .expect("run publish-pages");
    assert!(
        publish.status.success(),
        "{}",
        String::from_utf8_lossy(&publish.stderr)
    );
    for entry in fs::read_dir(&out_dir).expect("pages out") {
        let path = entry.expect("entry").path();
        if path.is_file() {
            let text = String::from_utf8_lossy(&fs::read(&path).expect("read")).into_owned();
            for leaked in [
                sentinel,
                "Example Seed Partners",
                "pat@example.com",
                "Dabney.moe intro",
            ] {
                assert!(!text.contains(leaked), "{} leaked {leaked}", path.display());
            }
        }
    }
}

#[test]
fn hunt_cli_receipt_report_reads_saved_gmail_json_without_writing() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../hunt-comms/tests/fixtures");
    let ledger = fixtures.join("receipt-ledger.json");
    let gmail = fixtures.join("receipt-gmail-mcp.json");
    let before = (
        fs::read(&ledger).expect("ledger"),
        fs::read(&gmail).expect("gmail"),
    );

    let out = hunt_bin()
        .args(["receipt-report", "--ledger"])
        .arg(&ledger)
        .arg("--input-json")
        .arg(&gmail)
        .args([
            "--account",
            "candidate@example.test",
            "--day",
            "2026-12-15",
            "--json",
        ])
        .output()
        .expect("run hunt receipt-report");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("report json");
    assert_eq!(report["campaign_day"], "2026-12-15");
    assert_eq!(report["counts"]["records"], 2);
    assert_eq!(report["counts"]["matched"], 1);
    assert_eq!(
        report["missing_receipt"][0]["opportunity_id"],
        "globex-2002"
    );
    assert_eq!(
        report["orphan_receipts"][0]["message_id"],
        "gmail:candidate@example.test:msg-umbrella"
    );
    assert_eq!(
        before,
        (
            fs::read(&ledger).expect("ledger"),
            fs::read(&gmail).expect("gmail")
        )
    );

    let text = hunt_bin()
        .args(["receipt-report", "--ledger"])
        .arg(&ledger)
        .arg("--input-json")
        .arg(&gmail)
        .args(["--account", "candidate@example.test", "--day", "2026-12-15"])
        .output()
        .expect("run text report");
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(
        stdout.contains("missing_receipt=1 orphan_receipts=1"),
        "{stdout}"
    );

    let not_gmail = hunt_bin()
        .args(["receipt-report", "--ledger"])
        .arg(&ledger)
        .arg("--input-json")
        .arg(fixtures.join("receipt-ledger.json"))
        .args(["--account", "candidate@example.test"])
        .output()
        .expect("run bad input");
    assert!(
        !not_gmail.status.success(),
        "a tracker ledger is not Gmail JSON"
    );
}

#[test]
fn hunt_fundraising_import_is_idempotent_and_stays_out_of_public_pages() {
    let tmp = TempDirGuard::new("hunt-cli-fundraising");
    let db_path = tmp.path.join("hunt.db");
    let input = tmp.path.join("firms.json");
    let out_dir = tmp.path.join("pages");
    let firms = serde_json::json!({
        "schema_version": 1,
        "firms": [{
            "name": "Example Seed Partners", "website": "https://example.com/",
            "contacts": [{"name": "Avery Example", "channel": "email",
                "route": "avery@example.com", "source_url": "https://example.com/team",
                "verified_on": "2026-12-15"}],
            "preferred_channel": "email",
            "drafts": [{"channel": "email", "subject": "Synthetic intro", "body": "Hello Avery"}],
            "stage": "draft_ready"
        }]
    });
    fs::write(&input, firms.to_string()).expect("write firms");

    let run = || {
        let out = hunt_bin()
            .args(["fundraising", "import"])
            .arg(&input)
            .arg("--db")
            .arg(&db_path)
            .output()
            .expect("run hunt fundraising import");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let first = run();
    assert!(
        first.contains("inserted=1") && first.contains("sent=0"),
        "{first}"
    );
    let second = run();
    assert!(
        second.contains("inserted=0 updated=0 unchanged=1"),
        "{second}"
    );

    let publish = hunt_bin()
        .arg("publish-pages")
        .arg("--db")
        .arg(&db_path)
        .arg("--out")
        .arg(&out_dir)
        .output()
        .expect("run publish-pages");
    assert!(
        publish.status.success(),
        "{}",
        String::from_utf8_lossy(&publish.stderr)
    );
    for entry in fs::read_dir(&out_dir).expect("read pages dir").flatten() {
        if entry.path().is_file() {
            let text = fs::read_to_string(entry.path()).unwrap_or_default();
            for needle in ["Example Seed", "avery@example.com", "Synthetic intro"] {
                assert!(!text.contains(needle), "{:?} leaked {needle}", entry.path());
            }
        }
    }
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
fn hunt_board_status_refuses_a_newer_schema_with_a_rebuild_hint() {
    let tmp = TempDirGuard::new("hunt-board-newer-schema");
    let db = tmp.path.join("board.db");
    let created = hunt_bin()
        .args(["board", "status", "--board-db"])
        .arg(&db)
        .output()
        .expect("create board");
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    record_future_board_migration(&db);

    let refused = hunt_bin()
        .args(["board", "status", "--board-db"])
        .arg(&db)
        .output()
        .expect("open newer board");
    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains(
            "database schema is newer than this binary (unknown migrations: m29991231_000001_future_feature); rebuild from current main"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("migration file is missing"), "{stderr}");
}

#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use hunt_domain::{
    ApplicationStatus, AtsPlatform, CommunicationChannel, CompanyPolicy, CompanySlug,
    EngagementModel, InterviewPack, MessageDirection, Opportunity, OpportunityId, OpportunityKind,
    RecruiterChannel, RecruiterLock, RecruiterMessage, RecruiterThread, ReplyApprovalState,
    RoleTrack, RollingCap, SowStage, SubmittedVia,
};
use hunt_store::{
    decrypt_vault_json, EncryptedVaultEnvelope, SqliteStore, VaultSnapshotPayload, VAULT_CIPHER_ID,
    VAULT_ENVELOPE_VERSION, VAULT_KDF_ID, VAULT_PBKDF2_ITERATIONS,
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

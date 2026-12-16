#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use hunt_ats::sha256_hex;
use hunt_comms::generate_interview_pack;
use hunt_domain::{
    ApplicationStatus, AtsPlatform, CommunicationChannel, CompanyPolicy, CompanySlug, EmployerFact,
    EngagementModel, FactGraph, MessageDirection, Opportunity, OpportunityId, OpportunityKind,
    ProjectFact, RecruiterChannel, RecruiterLock, RecruiterMessage, RecruiterThread,
    ReplyApprovalState, RoleTrack, RollingCap, SowStage, SubmittedVia,
};
use hunt_store::{
    AnswerCategory, AnswerStatus, ApplyItemStatus, ApplyMode, ApplyRunItem, Assessment,
    AssessmentKind, AssessmentStatus, B2bLead, B2bStage, B2bVertical, CandidateAnswer,
    ImprovementTargetArea, NewPracticeProblem, NewWatchedCompany, PracticeDifficulty,
    PracticeTestCase, SelfImprovementProposal, SqliteStore, SwarmMessage, SwarmMessageRole,
    UpsertDiscoveredPosting, WatchAts, WatchPriority, WatchedCompany,
};

use crate::server::{
    serve_blocking, start_local_server, DemoServerInfo, LocalServerConfig, LocalServerHandle,
    DEFAULT_SERVE_PORT,
};
use crate::CliError;

/// Explicitly synthetic non-secret passphrase used only for the interactive demo vault.
pub const DEMO_VAULT_PASSPHRASE: &str = "huntos-demo-2026";
pub const DEMO_CAMPAIGN_NAME: &str = "HuntOS Interactive Product Demo";
pub const DEMO_UPDATED_AT: &str = "2026-12-15T12:00:00Z";
pub const DEMO_DAILY_GOAL: u16 = 10;
pub const DEMO_RECRUITER_LOCK_COMPANY: &str = "apex-quant-labs";
pub const DEMO_CAP_COMPANY: &str = "nimbus-cloud";
pub const DEMO_INTERVIEW_OPP_ID: &str = "helios-silicon-gpu-01";

/// Options parsed for `hunt demo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoOptions {
    pub port: u16,
    pub ui_dir: Option<PathBuf>,
    pub db_path: Option<PathBuf>,
    pub export_only: Option<PathBuf>,
}

impl Default for DemoOptions {
    fn default() -> Self {
        Self {
            port: DEFAULT_SERVE_PORT,
            ui_dir: None,
            db_path: None,
            export_only: None,
        }
    }
}

/// Counts of seeded demo entities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemoSeedSummary {
    pub opportunities: usize,
    pub contracts: usize,
    pub policies: usize,
    pub threads: usize,
    pub interview_packs: usize,
}

/// Summary returned by `export_demo_bundle`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoExportSummary {
    pub out_dir: PathBuf,
    pub seed: DemoSeedSummary,
    pub ui_assets_copied: usize,
    pub vault_path: PathBuf,
}

/// Seeds a fresh SQLite store with 18 zero-PII synthetic opportunities (13 W-2 + 5 B2B contracts),
/// 2 live policy guardrails (`RecruiterLock` + 30-day `RollingCap`), 3 unified Email/LinkedIn
/// recruiter threads, and 2 SHA-256-bound `InterviewPack`s.
pub fn seed_demo_store(store: &mut SqliteStore) -> Result<DemoSeedSummary, CliError> {
    let opps = demo_opportunities()?;
    let mut contracts = 0_usize;
    for opp in &opps {
        if opp.kind.is_contract_b2b() {
            contracts += 1;
        }
        store.upsert_opportunity(opp)?;
    }

    // Policy 1: Active RecruiterLock on apex-quant-labs
    let apex_slug = CompanySlug::parse(DEMO_RECRUITER_LOCK_COMPANY)?;
    let apex_policy = CompanyPolicy::new(
        apex_slug,
        None,
        RecruiterLock::Locked {
            channel: RecruiterChannel::AgencyOutreach,
            reason:
                "Warm LinkedIn InMail recruiter representation active; block direct portal apply"
                    .to_owned(),
        },
    );
    store.upsert_company_policy(&apex_policy)?;

    // Policy 2: Strict RollingCap (3 applications per 30 days) on nimbus-cloud (already 3/3 submitted)
    let nimbus_slug = CompanySlug::parse(DEMO_CAP_COMPANY)?;
    let nimbus_policy = CompanyPolicy::new(
        nimbus_slug,
        Some(RollingCap::new(3, 30)?),
        RecruiterLock::Unlocked,
    );
    store.upsert_company_policy(&nimbus_policy)?;

    // 3 unified Email + LinkedIn recruiter threads
    let threads = demo_threads()?;
    for thread in &threads {
        store.upsert_recruiter_thread(thread)?;
    }

    // 2 SHA-256-bound InterviewPacks for the 2 interviewing roles
    let fact_graph = demo_fact_graph();
    let gpu_sha = sha256_hex(b"demo-resume-gpu-silicon-v1");
    let health_sha = sha256_hex(b"demo-resume-health-ai-v1");

    let helios_opp = store.get_opportunity(&OpportunityId::parse("helios-silicon-gpu-01")?)?;
    let helios_pack = generate_interview_pack(
        &helios_opp,
        Some(&gpu_sha),
        "Build deterministic CUDA/LLVM lowering passes, warp-level kernel schedulers, and hardware-verified runtime allocators.",
        &fact_graph,
    );
    store.upsert_interview_pack(&helios_pack)?;

    let veritas_opp = store.get_opportunity(&OpportunityId::parse("veritas-genomics-ai-01")?)?;
    let veritas_pack = generate_interview_pack(
        &veritas_opp,
        Some(&health_sha),
        "Architect zero-PHI clinical retrieval pipelines, formal state-machine verification, and audited tool-calling agent harnesses.",
        &fact_graph,
    );
    store.upsert_interview_pack(&veritas_pack)?;

    let _ = seed_default_practice_problems_if_empty(store)?;
    seed_demo_swarm_hub_if_empty(store)?;
    seed_demo_candidate_answers_if_empty(store)?;
    seed_demo_assessments_if_empty(store)?;
    seed_demo_b2b_leads_if_empty(store)?;
    seed_demo_apply_run_if_empty(store)?;
    seed_demo_watchlist_if_empty(store)?;

    Ok(DemoSeedSummary {
        opportunities: opps.len(),
        contracts,
        policies: 2,
        threads: threads.len(),
        interview_packs: 2,
    })
}

/// Exports a complete self-contained static demo site into `out_dir` (zero-PII JSON, UI assets,
/// and WebCrypto AES-256-GCM `data/encrypted-vault.json` encrypted with `DEMO_VAULT_PASSPHRASE`).
pub fn export_demo_bundle(
    out_dir: &Path,
    ui_dir: Option<&Path>,
) -> Result<DemoExportSummary, CliError> {
    let mut store = SqliteStore::open_in_memory()?;
    let seed = seed_demo_store(&mut store)?;

    let data_dir = out_dir.join("data");
    let _ = store.export_public_snapshot(
        &data_dir,
        DEMO_DAILY_GOAL,
        DEMO_CAMPAIGN_NAME,
        DEMO_UPDATED_AT,
    )?;

    let vault_path = data_dir.join("encrypted-vault.json");
    let _ = store.export_encrypted_vault(
        &vault_path,
        DEMO_VAULT_PASSPHRASE,
        DEMO_DAILY_GOAL,
        DEMO_CAMPAIGN_NAME,
        DEMO_UPDATED_AT,
    )?;

    let ui_assets_copied = crate::copy_ui_bundle(out_dir, ui_dir)?;

    Ok(DemoExportSummary {
        out_dir: out_dir.to_path_buf(),
        seed,
        ui_assets_copied,
        vault_path,
    })
}

/// Prepares a seeded demo SQLite DB + pre-encrypted WebCrypto vault and starts a background
/// loopback `127.0.0.1:<port>` demo server (ideal for port-0 integration tests).
pub fn start_demo_server(opts: &DemoOptions) -> Result<LocalServerHandle, CliError> {
    let config = prepare_live_demo_config(opts)?;
    start_local_server(config)
}

/// Executes `hunt demo` in either `--export-only` mode or live interactive loopback server mode.
pub fn run_demo(opts: &DemoOptions) -> Result<String, CliError> {
    if let Some(ref out_dir) = opts.export_only {
        let exported = export_demo_bundle(out_dir, opts.ui_dir.as_deref())?;
        return Ok(format!(
            "DEMO EXPORT OK: out={} records={} contracts={} threads={} packs={} vault_passphrase={}",
            exported.out_dir.display(),
            exported.seed.opportunities,
            exported.seed.contracts,
            exported.seed.threads,
            exported.seed.interview_packs,
            DEMO_VAULT_PASSPHRASE
        ));
    }

    let config = prepare_live_demo_config(opts)?;
    println!(
        "HUNT DEMO: seeded 18 zero-PII records (13 W-2 + 5 B2B), 2 live policy guards, 3 threads, 2 interview packs"
    );
    println!("HUNT DEMO: demo vault passphrase = {DEMO_VAULT_PASSPHRASE}");
    println!(
        "HUNT DEMO: test RecruiterLock -> /api/policy-check?company={DEMO_RECRUITER_LOCK_COMPANY}&opportunity=apex-quant-labs-direct-01"
    );
    println!(
        "HUNT DEMO: test RollingCap   -> /api/policy-check?company={DEMO_CAP_COMPANY}&opportunity=nimbus-cloud-4th-role"
    );
    serve_blocking(config)?;
    Ok("HUNT DEMO: stopped".to_owned())
}

fn prepare_live_demo_config(opts: &DemoOptions) -> Result<LocalServerConfig, CliError> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let base_dir = std::env::temp_dir().join(format!("hunt-demo-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&base_dir).map_err(|source| CliError::ReadFile {
        path: base_dir.clone(),
        source,
    })?;

    let db_path = match opts.db_path.as_ref() {
        Some(path) => path.clone(),
        None => base_dir.join("hunt-demo.db"),
    };

    let mut store = SqliteStore::open(&db_path)?;
    let _ = seed_demo_store(&mut store)?;

    let vault_path = base_dir.join("encrypted-vault.json");
    let _ = store.export_encrypted_vault(
        &vault_path,
        DEMO_VAULT_PASSPHRASE,
        DEMO_DAILY_GOAL,
        DEMO_CAMPAIGN_NAME,
        DEMO_UPDATED_AT,
    )?;

    let mut config = LocalServerConfig::new(db_path, opts.ui_dir.clone(), opts.port);
    config.daily_goal = DEMO_DAILY_GOAL;
    config.campaign_name = DEMO_CAMPAIGN_NAME.to_owned();
    config.updated_at = DEMO_UPDATED_AT.to_owned();
    config.demo_vault_path = Some(vault_path);
    config.demo_info = Some(DemoServerInfo {
        demo: true,
        vault_passphrase: DEMO_VAULT_PASSPHRASE.to_owned(),
        recruiter_lock_company: DEMO_RECRUITER_LOCK_COMPANY.to_owned(),
        cap_company: DEMO_CAP_COMPANY.to_owned(),
        interview_opportunity_id: DEMO_INTERVIEW_OPP_ID.to_owned(),
    });
    Ok(config)
}

pub(crate) fn demo_fact_graph() -> FactGraph {
    FactGraph {
        skills: vec![
            "Rust".to_owned(),
            "CUDA".to_owned(),
            "C++".to_owned(),
            "LLVM".to_owned(),
            "TLA+".to_owned(),
            "Kani".to_owned(),
            "Kubernetes".to_owned(),
            "OpenTelemetry".to_owned(),
        ],
        employers: vec![
            EmployerFact {
                organization: "Coda Clinical Systems".to_owned(),
                title: "Founding Senior Software Engineer".to_owned(),
                date_range: "2026-01..2026-11".to_owned(),
                verified_claims: vec![
                    "Built Rust multi-tenant clinical platform with TLA+ verified workflows"
                        .to_owned(),
                    "Automated Firecracker-sandboxed CI and OpenTelemetry observability".to_owned(),
                ],
            },
            EmployerFact {
                organization: "Helios Optics Lab".to_owned(),
                title: "GPU & FPGA Systems Engineer".to_owned(),
                date_range: "2023-06..2025-12".to_owned(),
                verified_claims: vec![
                    "Accelerated real-time imaging pipelines across CUDA and FPGA targets"
                        .to_owned(),
                ],
            },
        ],
        projects: vec![
            ProjectFact {
                name: "ZeroCopyAlloc".to_owned(),
                repo_url: Some("https://example.org/repos/zerocopy-alloc".to_owned()),
                verified_claims: vec![
                    "Deterministic Rust slab allocator verified with Kani model checking"
                        .to_owned(),
                ],
            },
            ProjectFact {
                name: "DeterministicLD".to_owned(),
                repo_url: Some("https://example.org/repos/deterministic-ld".to_owned()),
                verified_claims: vec![
                    "Parallel ELF linker passing Linux kernel and glibc test suites".to_owned(),
                ],
            },
        ],
        verified_claims: vec![],
    }
}

struct W2Seed<'a> {
    id: &'a str,
    company_slug: &'a str,
    company_name: &'a str,
    role: &'a str,
    req_id: &'a str,
    ats: AtsPlatform,
    track: RoleTrack,
    comp: &'a str,
    location: &'a str,
    remote: bool,
    resume: &'a str,
    status: ApplicationStatus,
    applied_date: Option<&'a str>,
    via: SubmittedVia,
    notes: &'a str,
}

fn make_w2(seed: W2Seed<'_>) -> Result<Opportunity, CliError> {
    Ok(Opportunity {
        id: OpportunityId::parse(seed.id)?,
        company_slug: CompanySlug::parse(seed.company_slug)?,
        company_name: seed.company_name.to_owned(),
        role: seed.role.to_owned(),
        req_id: seed.req_id.to_owned(),
        ats: seed.ats,
        track: seed.track,
        kind: OpportunityKind::FullTime {
            level: Some("Senior".to_owned()),
            compensation_range: Some(seed.comp.to_owned()),
        },
        location: seed.location.to_owned(),
        remote_eligible: seed.remote,
        resume: seed.resume.to_owned(),
        url: format!("https://example.org/jobs/{}", seed.id),
        wave: "Demo Wave".to_owned(),
        status: seed.status,
        applied_date: seed.applied_date.map(str::to_owned),
        submitted_via: seed.via,
        notes: seed.notes.to_owned(),
    })
}

struct B2bSeed<'a> {
    id: &'a str,
    company_slug: &'a str,
    company_name: &'a str,
    role: &'a str,
    req_id: &'a str,
    ats: AtsPlatform,
    entity: &'a str,
    rate: &'a str,
    model: EngagementModel,
    sow: SowStage,
    status: ApplicationStatus,
    applied_date: Option<&'a str>,
    via: SubmittedVia,
    notes: &'a str,
}

fn make_b2b(seed: B2bSeed<'_>) -> Result<Opportunity, CliError> {
    Ok(Opportunity {
        id: OpportunityId::parse(seed.id)?,
        company_slug: CompanySlug::parse(seed.company_slug)?,
        company_name: seed.company_name.to_owned(),
        role: seed.role.to_owned(),
        req_id: seed.req_id.to_owned(),
        ats: seed.ats,
        track: RoleTrack::B2bConsulting,
        kind: OpportunityKind::ContractB2B {
            billing_entity: seed.entity.to_owned(),
            rate_range: Some(seed.rate.to_owned()),
            engagement_model: seed.model,
            sow_stage: seed.sow,
        },
        location: "US Remote".to_owned(),
        remote_eligible: true,
        resume: "resume-b2b-systems-studio.pdf".to_owned(),
        url: format!("https://example.org/contracts/{}", seed.id),
        wave: "B2B Studio Pipeline".to_owned(),
        status: seed.status,
        applied_date: seed.applied_date.map(str::to_owned),
        submitted_via: seed.via,
        notes: seed.notes.to_owned(),
    })
}

fn demo_opportunities() -> Result<Vec<Opportunity>, CliError> {
    let mut opps = Vec::with_capacity(18);

    // 13 W-2 Full-Time synthetic roles across all 6 ATS platforms and 4 days (2026-12-12..2026-12-15)
    for seed in [
        W2Seed {
            id: "helios-silicon-gpu-01",
            company_slug: "helios-silicon",
            company_name: "Helios Silicon",
            role: "Senior GPU Compiler & Kernel Engineer",
            req_id: "JR88201",
            ats: AtsPlatform::Workday,
            track: RoleTrack::GpuAndSilicon,
            comp: "$195k-$295k",
            location: "Santa Clara, CA",
            remote: true,
            resume: "resume-demo-gpu-silicon.pdf",
            status: ApplicationStatus::Interview,
            applied_date: Some("2026-12-12"),
            via: SubmittedVia::User1Click,
            notes: "Technical screen scheduled; InterviewPack bound to SHA-256",
        },
        W2Seed {
            id: "veritas-genomics-ai-01",
            company_slug: "veritas-genomics",
            company_name: "Veritas Genomics",
            role: "Staff Clinical AI Platform Engineer",
            req_id: "VG-4012",
            ats: AtsPlatform::Ashby,
            track: RoleTrack::HealthcareAndGenomics,
            comp: "$185k-$265k",
            location: "San Francisco, CA (Remote)",
            remote: true,
            resume: "resume-demo-health-ai.pdf",
            status: ApplicationStatus::Interview,
            applied_date: Some("2026-12-13"),
            via: SubmittedVia::User1Click,
            notes: "Recruiter screen booked via Ashby scheduler",
        },
        W2Seed {
            id: "nimbus-cloud-infra-01",
            company_slug: "nimbus-cloud",
            company_name: "Nimbus Cloud",
            role: "Senior Kubernetes Control Plane Engineer",
            req_id: "NC-1001",
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::CloudAndObservability,
            comp: "$180k-$250k",
            location: "Seattle, WA",
            remote: true,
            resume: "resume-demo-cloud-obs.pdf",
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-12"),
            via: SubmittedVia::User1Click,
            notes: "RollingCap slot 1/3 in 30-day window",
        },
        W2Seed {
            id: "nimbus-cloud-k8s-02",
            company_slug: "nimbus-cloud",
            company_name: "Nimbus Cloud",
            role: "Senior Distributed Observability Engineer",
            req_id: "NC-1002",
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::CloudAndObservability,
            comp: "$185k-$255k",
            location: "Seattle, WA",
            remote: true,
            resume: "resume-demo-cloud-obs.pdf",
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-13"),
            via: SubmittedVia::User1Click,
            notes: "RollingCap slot 2/3 in 30-day window",
        },
        W2Seed {
            id: "nimbus-cloud-otel-03",
            company_slug: "nimbus-cloud",
            company_name: "Nimbus Cloud",
            role: "Staff Sandboxed CI Runtime Engineer",
            req_id: "NC-1003",
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::CloudAndObservability,
            comp: "$190k-$260k",
            location: "US Remote",
            remote: true,
            resume: "resume-demo-cloud-obs.pdf",
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-14"),
            via: SubmittedVia::User1Click,
            notes: "RollingCap slot 3/3 in 30-day window (4th role blocked by policy)",
        },
        W2Seed {
            id: "apex-quant-labs-core-01",
            company_slug: "apex-quant-labs",
            company_name: "Apex Quant Labs",
            role: "Low-Latency Rust Core Systems Engineer",
            req_id: "AQ-901",
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::FinanceAndFintech,
            comp: "$220k-$340k",
            location: "New York, NY",
            remote: false,
            resume: "resume-demo-rust-systems.pdf",
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-13"),
            via: SubmittedVia::UserSubmitted,
            notes: "Active RecruiterLock via warm LinkedIn InMail",
        },
        W2Seed {
            id: "vanguard-compute-kern-01",
            company_slug: "vanguard-compute",
            company_name: "Vanguard Compute",
            role: "Systems Engineer, Rust MicroVM Hypervisor",
            req_id: "VC-77410",
            ats: AtsPlatform::Amazon,
            track: RoleTrack::RustAndSystems,
            comp: "$190k-$285k",
            location: "Seattle, WA",
            remote: false,
            resume: "resume-demo-rust-systems.pdf",
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-14"),
            via: SubmittedVia::UserSubmitted,
            notes: "Verified receipt reconciled from inbox",
        },
        W2Seed {
            id: "cinder-storage-eng-01",
            company_slug: "cinder-storage",
            company_name: "Cinder Storage",
            role: "Senior Storage Engine Engineer (Rust)",
            req_id: "CS-551",
            ats: AtsPlatform::Lever,
            track: RoleTrack::RustAndSystems,
            comp: "$175k-$245k",
            location: "US Remote",
            remote: true,
            resume: "resume-demo-rust-systems.pdf",
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-14"),
            via: SubmittedVia::User1Click,
            notes: "1-page PDF gate verified before submission",
        },
        W2Seed {
            id: "aegis-systems-sec-01",
            company_slug: "aegis-systems",
            company_name: "Aegis Systems",
            role: "Senior Formal Verification Engineer (Kani/TLA+)",
            req_id: "AE-318",
            ats: AtsPlatform::Ashby,
            track: RoleTrack::RustAndSystems,
            comp: "$195k-$270k",
            location: "US Remote",
            remote: true,
            resume: "resume-demo-rust-systems.pdf",
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-15"),
            via: SubmittedVia::User1Click,
            notes: "Submitted in Wave 4",
        },
        W2Seed {
            id: "solstice-ml-agents-01",
            company_slug: "solstice-ml",
            company_name: "Solstice ML",
            role: "Senior AI Agent Infrastructure Engineer",
            req_id: "SM-604",
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::AiAgentsAndMl,
            comp: "$200k-$290k",
            location: "San Francisco, CA",
            remote: true,
            resume: "resume-demo-ai-agents.pdf",
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-15"),
            via: SubmittedVia::User1Click,
            notes: "MCP tool harness and sandboxed execution match",
        },
        W2Seed {
            id: "aurora-photonics-fpga-01",
            company_slug: "aurora-photonics",
            company_name: "Aurora Photonics",
            role: "Senior FPGA & CUDA Acceleration Engineer",
            req_id: "JR44019",
            ats: AtsPlatform::Workday,
            track: RoleTrack::GpuAndSilicon,
            comp: "$170k-$235k",
            location: "Phoenix, AZ",
            remote: false,
            resume: "resume-demo-gpu-silicon.pdf",
            status: ApplicationStatus::ReadyToSubmit,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Draft paused at Stop-Before-Submit review screen",
        },
        W2Seed {
            id: "civic-mesh-web-01",
            company_slug: "civic-mesh",
            company_name: "Civic Mesh",
            role: "Senior Full-Stack & Data Systems Engineer",
            req_id: "CM-209",
            ats: AtsPlatform::Custom,
            track: RoleTrack::UnionAndWeb,
            comp: "$155k-$205k",
            location: "US Remote",
            remote: true,
            resume: "resume-demo-cloud-obs.pdf",
            status: ApplicationStatus::Queued,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Queued for tailored 1-page resume compilation",
        },
        W2Seed {
            id: "meridian-db-rust-01",
            company_slug: "meridian-db",
            company_name: "Meridian DB",
            role: "Query Execution Engine Engineer",
            req_id: "MD-882",
            ats: AtsPlatform::Lever,
            track: RoleTrack::RustAndSystems,
            comp: "$185k-$250k",
            location: "New York, NY",
            remote: true,
            resume: "resume-demo-rust-systems.pdf",
            status: ApplicationStatus::Declined,
            applied_date: Some("2026-12-12"),
            via: SubmittedVia::User1Click,
            notes: "Reconciled rejection while preserving original 2026-12-12 applied_date",
        },
    ] {
        opps.push(make_w2(seed)?);
    }

    // 5 B2B Contracting engagements (Hourly, Retainer, FixedScope, Fractional)
    for seed in [
        B2bSeed {
            id: "kestrel-ai-b2b-01",
            company_slug: "kestrel-ai",
            company_name: "Kestrel AI",
            role: "Fractional AI Agent & MCP Architect",
            req_id: "B2B-K01",
            ats: AtsPlatform::Ashby,
            entity: "Studio B2B LLC",
            rate: "$200-$220/hr",
            model: EngagementModel::Fractional,
            sow: SowStage::DiscoveryCall,
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-14"),
            via: SubmittedVia::UserSubmitted,
            notes: "LinkedIn Chat scoping thread active (15 hrs/wk fractional)",
        },
        B2bSeed {
            id: "cobalt-runtime-b2b-02",
            company_slug: "cobalt-runtime",
            company_name: "Cobalt Runtime",
            role: "Rust Memory Safety & Kani Verification Retainer",
            req_id: "B2B-C02",
            ats: AtsPlatform::Custom,
            entity: "Studio B2B LLC",
            rate: "$18k/mo retainer",
            model: EngagementModel::Retainer,
            sow: SowStage::Active,
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-12"),
            via: SubmittedVia::UserSubmitted,
            notes: "Active monthly engineering retainer SOW",
        },
        B2bSeed {
            id: "stratos-fpga-b2b-03",
            company_slug: "stratos-fpga",
            company_name: "Stratos FPGA",
            role: "CUDA-to-FPGA Pipeline Optimization Consultant",
            req_id: "B2B-S03",
            ats: AtsPlatform::Custom,
            entity: "Independent B2B",
            rate: "$165-$195/hr",
            model: EngagementModel::Hourly,
            sow: SowStage::ProposalSent,
            status: ApplicationStatus::Submitted,
            applied_date: Some("2026-12-13"),
            via: SubmittedVia::UserSubmitted,
            notes: "SOW proposal sent for 8-week acceleration sprint",
        },
        B2bSeed {
            id: "lumen-health-b2b-04",
            company_slug: "lumen-health",
            company_name: "Lumen Health",
            role: "Zero-PHI Clinical Audit & Architecture Review",
            req_id: "B2B-L04",
            ats: AtsPlatform::Greenhouse,
            entity: "Studio B2B LLC",
            rate: "$150-$180/hr",
            model: EngagementModel::FixedScope,
            sow: SowStage::Lead,
            status: ApplicationStatus::Queued,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Fixed-scope HIPAA boundary audit lead",
        },
        B2bSeed {
            id: "forge-infra-b2b-05",
            company_slug: "forge-infra",
            company_name: "Forge Infra",
            role: "Sandboxed CI & OpenTelemetry Migration Advisor",
            req_id: "B2B-F05",
            ats: AtsPlatform::Lever,
            entity: "Independent B2B",
            rate: "$140-$175/hr",
            model: EngagementModel::Hourly,
            sow: SowStage::DiscoveryCall,
            status: ApplicationStatus::ReadyToSubmit,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Discovery brief prepared for intro call",
        },
    ] {
        opps.push(make_b2b(seed)?);
    }

    Ok(opps)
}

fn demo_threads() -> Result<Vec<RecruiterThread>, CliError> {
    let apex_slug = CompanySlug::parse("apex-quant-labs")?;
    let apex_opp = OpportunityId::parse("apex-quant-labs-core-01")?;
    let apex_thread = RecruiterThread {
        thread_id: "thread-apex-quant-labs-inmail".to_owned(),
        company_slug: apex_slug.clone(),
        opportunity_id: Some(apex_opp.clone()),
        channel: CommunicationChannel::LinkedInInMail,
        counterpart_label: "Principal Recruiter (Apex Quant Labs)".to_owned(),
        messages: vec![
            RecruiterMessage {
                id: "apex-in-1".to_owned(),
                company_slug: apex_slug.clone(),
                opportunity_id: Some(apex_opp.clone()),
                sender_label: "Principal Recruiter".to_owned(),
                channel: CommunicationChannel::LinkedInInMail,
                direction: MessageDirection::Inbound,
                subject: Some("InMail: Low-Latency Rust Core Systems at Apex Quant Labs".to_owned()),
                body: "Hi Candidate, saw your allocator and formal verification work. Please avoid applying directly on the portal while we coordinate your intro directly.".to_owned(),
                timestamp: "2026-12-14T16:10:00Z".to_owned(),
                approval_state: ReplyApprovalState::Sent {
                    sent_at: "2026-12-14T16:10:00Z".to_owned(),
                    external_message_id: Some("li-inmail-demo-01".to_owned()),
                },
            },
            RecruiterMessage {
                id: "apex-draft-2".to_owned(),
                company_slug: apex_slug,
                opportunity_id: Some(apex_opp),
                sender_label: "Candidate".to_owned(),
                channel: CommunicationChannel::LinkedInInMail,
                direction: MessageDirection::Outbound,
                subject: Some("Re: Low-Latency Rust Core Systems at Apex Quant Labs".to_owned()),
                body: "Thanks for reaching out — happy to connect this week to discuss ZeroCopyAlloc, Kani verification, and low-latency Rust systems.".to_owned(),
                timestamp: "2026-12-15T09:00:00Z".to_owned(),
                approval_state: ReplyApprovalState::Draft,
            },
        ],
    };

    let helios_slug = CompanySlug::parse("helios-silicon")?;
    let helios_opp = OpportunityId::parse("helios-silicon-gpu-01")?;
    let helios_thread = RecruiterThread {
        thread_id: "thread-helios-silicon-email".to_owned(),
        company_slug: helios_slug.clone(),
        opportunity_id: Some(helios_opp.clone()),
        channel: CommunicationChannel::Email,
        counterpart_label: "Helios Silicon Recruiting".to_owned(),
        messages: vec![RecruiterMessage {
            id: "helios-in-1".to_owned(),
            company_slug: helios_slug,
            opportunity_id: Some(helios_opp),
            sender_label: "Helios Silicon Recruiting".to_owned(),
            channel: CommunicationChannel::Email,
            direction: MessageDirection::Inbound,
            subject: Some("Technical Screen Confirmation — Senior GPU Compiler Engineer".to_owned()),
            body: "Your 45-minute technical screen with the GPU compiler team is confirmed. InterviewPack has been automatically generated and bound to your submitted PDF SHA-256.".to_owned(),
            timestamp: "2026-12-14T18:30:00Z".to_owned(),
            approval_state: ReplyApprovalState::Sent {
                sent_at: "2026-12-14T18:30:00Z".to_owned(),
                external_message_id: Some("email-demo-helios-01".to_owned()),
            },
        }],
    };

    let kestrel_slug = CompanySlug::parse("kestrel-ai")?;
    let kestrel_opp = OpportunityId::parse("kestrel-ai-b2b-01")?;
    let kestrel_thread = RecruiterThread {
        thread_id: "thread-kestrel-ai-chat".to_owned(),
        company_slug: kestrel_slug.clone(),
        opportunity_id: Some(kestrel_opp.clone()),
        channel: CommunicationChannel::LinkedInChat,
        counterpart_label: "VP Engineering (Kestrel AI)".to_owned(),
        messages: vec![
            RecruiterMessage {
                id: "kestrel-in-1".to_owned(),
                company_slug: kestrel_slug.clone(),
                opportunity_id: Some(kestrel_opp.clone()),
                sender_label: "VP Engineering".to_owned(),
                channel: CommunicationChannel::LinkedInChat,
                direction: MessageDirection::Inbound,
                subject: Some("Fractional MCP & Agent Harness SOW".to_owned()),
                body: "Could Studio B2B LLC take on a 15 hr/wk fractional architecture engagement starting next month?".to_owned(),
                timestamp: "2026-12-15T08:15:00Z".to_owned(),
                approval_state: ReplyApprovalState::Sent {
                    sent_at: "2026-12-15T08:15:00Z".to_owned(),
                    external_message_id: Some("li-chat-demo-01".to_owned()),
                },
            },
            RecruiterMessage {
                id: "kestrel-draft-2".to_owned(),
                company_slug: kestrel_slug,
                opportunity_id: Some(kestrel_opp),
                sender_label: "Candidate".to_owned(),
                channel: CommunicationChannel::LinkedInChat,
                direction: MessageDirection::Outbound,
                subject: None,
                body: "Yes — Studio B2B LLC has capacity for 15 hrs/wk fractional architecture and MCP safety-gate design. Happy to share a crisp SOW draft.".to_owned(),
                timestamp: "2026-12-15T09:15:00Z".to_owned(),
                approval_state: ReplyApprovalState::Draft,
            },
        ],
    };

    Ok(vec![apex_thread, helios_thread, kestrel_thread])
}

/// Deterministic zero-PII discovery catalog returned by `POST /api/discover` in `--demo` mode.
///
/// Includes:
/// - 1 role blocked by `RecruiterLock` (`apex-quant-labs`)
/// - 1 role blocked by 30-day `RollingCap` (`nimbus-cloud`)
/// - 1 already-tracked duplicate role (`helios-silicon` / `JR88201`)
/// - 3 clean `Allowed` roles spanning W-2 Full-Time and `ContractB2B` engagements
pub(crate) fn demo_discovery_catalog(
    ats: AtsPlatform,
    query: Option<&str>,
    locations: &[String],
    limit: usize,
) -> Result<Vec<Opportunity>, CliError> {
    let mut catalog = vec![
        make_w2(W2Seed {
            id: "helios-silicon-mlir-02",
            company_slug: "helios-silicon",
            company_name: "Helios Silicon",
            role: "Staff MLIR & GPU Runtime Engineer",
            req_id: "JR88242",
            ats,
            track: RoleTrack::GpuAndSilicon,
            comp: "$205k-$310k",
            location: "Santa Clara, CA (Remote)",
            remote: true,
            resume: "resume-demo-gpu-silicon.pdf",
            status: ApplicationStatus::Queued,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Clean demo discovery candidate",
        })?,
        make_w2(W2Seed {
            id: "veritas-genomics-rust-02",
            company_slug: "veritas-genomics",
            company_name: "Veritas Genomics",
            role: "Principal Clinical Rust Systems Engineer",
            req_id: "VG-4088",
            ats,
            track: RoleTrack::HealthcareAndGenomics,
            comp: "$195k-$275k",
            location: "San Francisco, CA (Remote)",
            remote: true,
            resume: "resume-demo-health-ai.pdf",
            status: ApplicationStatus::Queued,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Clean demo discovery candidate",
        })?,
        make_b2b(B2bSeed {
            id: "prism-labs-b2b-01",
            company_slug: "prism-labs",
            company_name: "Prism Labs",
            role: "Fractional Rust & TLA+ Systems Architect (B2B)",
            req_id: "B2B-P101",
            ats,
            entity: "Studio B2B LLC",
            rate: "$210-$240/hr",
            model: EngagementModel::Fractional,
            sow: SowStage::Lead,
            status: ApplicationStatus::Queued,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Clean B2B contract discovery candidate",
        })?,
        make_w2(W2Seed {
            id: "apex-quant-labs-direct-99",
            company_slug: "apex-quant-labs",
            company_name: "Apex Quant Labs",
            role: "Principal Ultra-Low-Latency Rust Engine SWE",
            req_id: "AQ-999",
            ats,
            track: RoleTrack::FinanceAndFintech,
            comp: "$240k-$360k",
            location: "New York, NY",
            remote: false,
            resume: "resume-demo-rust-systems.pdf",
            status: ApplicationStatus::Queued,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Should be blocked by active RecruiterLock",
        })?,
        make_w2(W2Seed {
            id: "nimbus-cloud-4th-role",
            company_slug: "nimbus-cloud",
            company_name: "Nimbus Cloud",
            role: "Principal Multi-Cluster Scheduler Engineer",
            req_id: "NC-1004",
            ats,
            track: RoleTrack::CloudAndObservability,
            comp: "$195k-$270k",
            location: "Seattle, WA (Remote)",
            remote: true,
            resume: "resume-demo-cloud-obs.pdf",
            status: ApplicationStatus::Queued,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Should be blocked by 3/3 30-day RollingCap",
        })?,
        make_w2(W2Seed {
            id: "helios-silicon-gpu-01",
            company_slug: "helios-silicon",
            company_name: "Helios Silicon",
            role: "Senior GPU Compiler & Kernel Engineer",
            req_id: "JR88201",
            ats,
            track: RoleTrack::GpuAndSilicon,
            comp: "$195k-$295k",
            location: "Santa Clara, CA",
            remote: true,
            resume: "resume-demo-gpu-silicon.pdf",
            status: ApplicationStatus::Queued,
            applied_date: None,
            via: SubmittedVia::Pending,
            notes: "Already tracked duplicate role",
        })?,
    ];

    if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
        let q_lower = q.to_ascii_lowercase();
        catalog.retain(|opp| {
            opp.role.to_ascii_lowercase().contains(&q_lower)
                || opp.company_name.to_ascii_lowercase().contains(&q_lower)
                || opp.location.to_ascii_lowercase().contains(&q_lower)
                || opp.req_id.to_ascii_lowercase().contains(&q_lower)
                || (q_lower.contains("b2b") && opp.kind.is_contract_b2b())
        });
    }

    let loc_filters: Vec<String> = locations
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if !loc_filters.is_empty() {
        catalog.retain(|opp| {
            let loc = opp.location.to_ascii_lowercase();
            loc_filters.iter().any(|f| loc.contains(f))
        });
    }

    catalog.truncate(limit);
    Ok(catalog)
}

/// Zero-PII resume artifact entry used by `GET /api/resumes` and `POST /api/resumes/verify`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DemoResumeGateEntry {
    pub id: &'static str,
    pub filename: &'static str,
    pub track: &'static str,
    pub page_count: u32,
    pub page_size: &'static str,
    pub sha256: String,
    pub status: &'static str,
    pub defects: Vec<String>,
}

/// Deterministic 4-resume zero-PII catalog for `--demo` mode:
/// - 3 clean 1-page `PASS` resumes (GPU/Silicon, Rust/Systems, Healthcare/Genomics)
/// - 1 synthetic 2-page overflow `FAIL` sample demonstrating the 1-page hard gate catching defects
pub(crate) fn demo_resume_catalog() -> Vec<DemoResumeGateEntry> {
    vec![
        DemoResumeGateEntry {
            id: "resume-demo-gpu-silicon",
            filename: "resume-demo-gpu-silicon.pdf",
            track: "GPU & Silicon",
            page_count: 1,
            page_size: "612x792 pts (US Letter)",
            sha256: sha256_hex(b"demo-resume-gpu-silicon-v1"),
            status: "pass",
            defects: Vec::new(),
        },
        DemoResumeGateEntry {
            id: "resume-demo-rust-systems",
            filename: "resume-demo-rust-systems.pdf",
            track: "Rust & Systems",
            page_count: 1,
            page_size: "612x792 pts (US Letter)",
            sha256: sha256_hex(b"demo-resume-rust-systems-v1"),
            status: "pass",
            defects: Vec::new(),
        },
        DemoResumeGateEntry {
            id: "resume-demo-health-ai",
            filename: "resume-demo-health-ai.pdf",
            track: "Healthcare & Genomics",
            page_count: 1,
            page_size: "612x792 pts (US Letter)",
            sha256: sha256_hex(b"demo-resume-health-ai-v1"),
            status: "pass",
            defects: Vec::new(),
        },
        DemoResumeGateEntry {
            id: "resume-demo-overflow-2page",
            filename: "resume-demo-overflow-2page.pdf",
            track: "AI Agents & ML",
            page_count: 2,
            page_size: "612x792 pts (US Letter)",
            sha256: sha256_hex(b"demo-resume-overflow-2page-v1"),
            status: "fail",
            defects: vec![
                "resume must be strictly 1 page, found 2 (exceeds 1-page hard gate)".to_owned(),
            ],
        },
    ]
}

/// Seeds the 8 realistic offline LeetCode/HackerRank + GPU/Systems practice problems when
/// `practice_problems` is empty (idempotent: does nothing if any problems already exist).
pub fn seed_default_practice_problems_if_empty(store: &mut SqliteStore) -> Result<usize, CliError> {
    if store.count_practice_problems()? > 0 {
        return Ok(0);
    }
    let builtins = builtin_practice_problems();
    let count = builtins.len();
    for problem in builtins {
        let _ = store.create_practice_problem(&problem)?;
    }
    Ok(count)
}

fn builtin_practice_problems() -> Vec<NewPracticeProblem> {
    vec![
        NewPracticeProblem {
            id: Some("lru-cache-o1".to_owned()),
            title: "LRU Cache (O(1) Get/Put)".to_owned(),
            difficulty: PracticeDifficulty::Medium,
            category: "systems".to_owned(),
            prompt_md: "Design and simulate an LRU (Least Recently Used) cache supporting O(1) average `GET` and `PUT` operations.\n\n**Input format (stdin):**\n- Line 1: integer `capacity` (`>= 1`)\n- Line 2: integer `Q` (number of operations)\n- Next `Q` lines: either `PUT key value` or `GET key`\n\n**Output format (stdout):**\n- For each `GET key`, print the cached integer value on its own line, or `-1` if absent. Both `GET` (on hit) and `PUT` mark the key as most recently used; inserting a new key when full evicts the least recently used key.".to_owned(),
            constraints: "1 <= capacity <= 10^4, 1 <= Q <= 10^5, keys and values are 32-bit signed integers.".to_owned(),
            hints: vec![
                "Pair a hash map (key -> node) with a doubly linked list (or OrderedDict in Python) to maintain recency in O(1).".to_owned(),
                "Remember that updating an existing key via PUT refreshes its recency without increasing cache size.".to_owned(),
            ],
            starter_code_python: "from collections import OrderedDict\nimport sys\n\ndef solve():\n    lines = [line.strip() for line in sys.stdin if line.strip()]\n    if not lines:\n        return\n    cap = int(lines[0])\n    q = int(lines[1])\n    # TODO: implement O(1) LRU cache and print each GET result\n\nif __name__ == '__main__':\n    solve()\n".to_owned(),
            starter_code_rust: "use std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    let _lines: Vec<&str> = input.lines().filter(|l| !l.trim().is_empty()).collect();\n    // TODO: implement O(1) LRU cache and print each GET result\n}\n".to_owned(),
            starter_code_cpp: "#include <iostream>\n#include <list>\n#include <string>\n#include <unordered_map>\n\nint main() {\n    std::ios::sync_with_stdio(false);\n    std::cin.tie(nullptr);\n    int cap = 0, q = 0;\n    if (!(std::cin >> cap >> q)) return 0;\n    // TODO: implement O(1) LRU cache and print each GET result\n    return 0;\n}\n".to_owned(),
            test_cases: vec![
                PracticeTestCase {
                    label: "Basic eviction & hit".to_owned(),
                    input: "2\n9\nPUT 1 10\nPUT 2 20\nGET 1\nPUT 3 30\nGET 2\nPUT 4 40\nGET 1\nGET 3\nGET 4\n".to_owned(),
                    expected_output: "10\n-1\n-1\n30\n40".to_owned(),
                },
                PracticeTestCase {
                    label: "Overwrite refreshes recency".to_owned(),
                    input: "2\n7\nPUT 1 5\nPUT 2 6\nPUT 1 50\nPUT 3 7\nGET 1\nGET 2\nGET 3\n".to_owned(),
                    expected_output: "50\n-1\n7".to_owned(),
                },
                PracticeTestCase {
                    label: "Capacity one".to_owned(),
                    input: "1\n5\nPUT 9 99\nGET 9\nPUT 8 88\nGET 9\nGET 8\n".to_owned(),
                    expected_output: "99\n-1\n88".to_owned(),
                },
            ],
            source_tag: "builtin".to_owned(),
        },
        NewPracticeProblem {
            id: Some("merge-k-sorted-streams".to_owned()),
            title: "Merge K Sorted Integer Streams".to_owned(),
            difficulty: PracticeDifficulty::Hard,
            category: "heaps".to_owned(),
            prompt_md: "Given `K` individually sorted streams of integers, merge them into a single sorted output stream in `O(N log K)` time.\n\n**Input format (stdin):**\n- Line 1: integer `K` (number of streams)\n- Next `K` lines: space-separated sorted integers (a blank line denotes an empty stream)\n\n**Output format (stdout):**\n- All integers merged in non-decreasing order separated by single spaces on one line, or `EMPTY` if all streams are empty.".to_owned(),
            constraints: "0 <= K <= 10^4, total elements N <= 2 * 10^5, values fit in signed 64-bit integers.".to_owned(),
            hints: vec![
                "Maintain a min-heap holding `(value, stream_idx, elem_idx)` of size at most K.".to_owned(),
                "When popping the smallest element, push the next element from that same stream if one exists.".to_owned(),
            ],
            starter_code_python: "import heapq\nimport sys\n\ndef solve():\n    raw = sys.stdin.read().splitlines()\n    if not raw:\n        return\n    k = int(raw[0].strip())\n    streams = [[int(x) for x in raw[i + 1].split()] if i + 1 < len(raw) else [] for i in range(k)]\n    # TODO: merge streams in O(N log K) and print space-separated or EMPTY\n\nif __name__ == '__main__':\n    solve()\n".to_owned(),
            starter_code_rust: "use std::collections::BinaryHeap;\nuse std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    let _heap: BinaryHeap<std::cmp::Reverse<i64>> = BinaryHeap::new();\n    // TODO: merge K sorted streams in O(N log K)\n}\n".to_owned(),
            starter_code_cpp: "#include <iostream>\n#include <queue>\n#include <sstream>\n#include <string>\n#include <vector>\n\nint main() {\n    int k = 0;\n    if (!(std::cin >> k)) return 0;\n    std::string line;\n    std::getline(std::cin, line);\n    // TODO: read K sorted lines and merge using a min-heap\n    return 0;\n}\n".to_owned(),
            test_cases: vec![
                PracticeTestCase {
                    label: "Three sorted streams".to_owned(),
                    input: "3\n1 4 5\n1 3 4\n2 6\n".to_owned(),
                    expected_output: "1 1 2 3 4 4 5 6".to_owned(),
                },
                PracticeTestCase {
                    label: "Negatives & empty stream".to_owned(),
                    input: "3\n-5 0 10\n\n-3 0 2\n".to_owned(),
                    expected_output: "-5 -3 0 0 2 10".to_owned(),
                },
                PracticeTestCase {
                    label: "All empty".to_owned(),
                    input: "2\n\n\n".to_owned(),
                    expected_output: "EMPTY".to_owned(),
                },
            ],
            source_tag: "builtin".to_owned(),
        },
        NewPracticeProblem {
            id: Some("meeting-rooms-min-clusters".to_owned()),
            title: "Minimum Compute Clusters (Interval Scheduling)".to_owned(),
            difficulty: PracticeDifficulty::Medium,
            category: "intervals".to_owned(),
            prompt_md: "Given `N` GPU training jobs with half-open execution intervals `[start, end)`, compute the minimum number of concurrent compute clusters needed so no overlapping jobs share a cluster.\n\n**Input format (stdin):**\n- Line 1: integer `N`\n- Next `N` lines: two integers `start end` (`start < end`)\n\n**Output format (stdout):**\n- Single integer: minimum number of concurrent clusters required (`0` if `N == 0`).".to_owned(),
            constraints: "0 <= N <= 10^5, 0 <= start < end <= 10^9.".to_owned(),
            hints: vec![
                "Sort intervals by start time and track active end times in a min-heap (or sweep sorted start/end events).".to_owned(),
                "Because intervals are half-open [start, end), a job starting at t can reuse a cluster freed at t.".to_owned(),
            ],
            starter_code_python: "import heapq\nimport sys\n\ndef solve():\n    tokens = sys.stdin.read().split()\n    if not tokens:\n        return\n    n = int(tokens[0])\n    intervals = [(int(tokens[1 + 2 * i]), int(tokens[2 + 2 * i])) for i in range(n)]\n    # TODO: compute minimum concurrent clusters and print integer\n\nif __name__ == '__main__':\n    solve()\n".to_owned(),
            starter_code_rust: "use std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    let _nums: Vec<i64> = input.split_whitespace().map(|s| s.parse().unwrap()).collect();\n    // TODO: compute minimum concurrent clusters\n}\n".to_owned(),
            starter_code_cpp: "#include <algorithm>\n#include <iostream>\n#include <queue>\n#include <vector>\n\nint main() {\n    int n = 0;\n    if (!(std::cin >> n)) return 0;\n    // TODO: read N intervals and compute minimum concurrent clusters\n    return 0;\n}\n".to_owned(),
            test_cases: vec![
                PracticeTestCase {
                    label: "Standard overlap".to_owned(),
                    input: "3\n0 30\n5 10\n15 20\n".to_owned(),
                    expected_output: "2".to_owned(),
                },
                PracticeTestCase {
                    label: "Touching half-open endpoints".to_owned(),
                    input: "3\n0 5\n5 10\n10 15\n".to_owned(),
                    expected_output: "1".to_owned(),
                },
                PracticeTestCase {
                    label: "Nested peak concurrency".to_owned(),
                    input: "4\n1 10\n2 9\n3 8\n4 7\n".to_owned(),
                    expected_output: "4".to_owned(),
                },
            ],
            source_tag: "builtin".to_owned(),
        },
        NewPracticeProblem {
            id: Some("parallel-prefix-scan".to_owned()),
            title: "Exclusive Prefix Sum (GPU Scan Primitives)".to_owned(),
            difficulty: PracticeDifficulty::Easy,
            category: "gpu_systems".to_owned(),
            prompt_md: "Exclusive prefix scan (Blelloch scan) is a foundational GPU primitive for stream compaction and radix sort. Given an array `A` of `N` integers, output its exclusive prefix sum array `S` where `S[0] = 0` and `S[i] = A[0] + A[1] + ... + A[i - 1]`.\n\n**Input format (stdin):**\n- Line 1: integer `N` (`>= 1`)\n- Line 2: `N` space-separated signed integers\n\n**Output format (stdout):**\n- `N` space-separated 64-bit integers representing the exclusive prefix sum.".to_owned(),
            constraints: "1 <= N <= 2 * 10^5, -10^9 <= A[i] <= 10^9.".to_owned(),
            hints: vec![
                "Keep a running 64-bit accumulator initialized to 0; emit it before adding each element.".to_owned(),
                "Think about how Blelloch up-sweep (reduce) + down-sweep executes the exact same result in O(log N) parallel GPU depth.".to_owned(),
            ],
            starter_code_python: "import sys\n\ndef solve():\n    tokens = sys.stdin.read().split()\n    if not tokens:\n        return\n    n = int(tokens[0])\n    arr = [int(x) for x in tokens[1:1 + n]]\n    # TODO: compute exclusive prefix sum and print space-separated\n\nif __name__ == '__main__':\n    solve()\n".to_owned(),
            starter_code_rust: "use std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    let mut it = input.split_whitespace().map(|s| s.parse::<i64>().unwrap());\n    let _n = it.next().unwrap_or(0);\n    // TODO: compute exclusive prefix sum and print space-separated\n}\n".to_owned(),
            starter_code_cpp: "#include <iostream>\n#include <vector>\n\nint main() {\n    int n = 0;\n    if (!(std::cin >> n)) return 0;\n    std::vector<long long> a(n);\n    for (int i = 0; i < n; ++i) std::cin >> a[i];\n    // TODO: print exclusive prefix sum\n    return 0;\n}\n".to_owned(),
            test_cases: vec![
                PracticeTestCase {
                    label: "Classic Blelloch vector".to_owned(),
                    input: "8\n3 1 7 0 4 1 6 3\n".to_owned(),
                    expected_output: "0 3 4 11 11 15 16 22".to_owned(),
                },
                PracticeTestCase {
                    label: "Negative values".to_owned(),
                    input: "4\n-2 5 -3 4\n".to_owned(),
                    expected_output: "0 -2 3 0".to_owned(),
                },
                PracticeTestCase {
                    label: "Single element".to_owned(),
                    input: "1\n42\n".to_owned(),
                    expected_output: "0".to_owned(),
                },
            ],
            source_tag: "builtin".to_owned(),
        },
        NewPracticeProblem {
            id: Some("weighted-grid-dijkstra".to_owned()),
            title: "Shortest Path in Weighted Latency Grid".to_owned(),
            difficulty: PracticeDifficulty::Medium,
            category: "graphs".to_owned(),
            prompt_md: "You are routing packets across an `R x C` grid of network switches where entering cell `(r, c)` incurs non-negative latency `grid[r][c]`. You may move 4-directionally (up, down, left, right). Compute the minimum total latency from `(0, 0)` to `(R - 1, C - 1)`, inclusive of both endpoints.\n\n**Input format (stdin):**\n- Line 1: `R C`\n- Next `R` lines: `C` non-negative integers\n\n**Output format (stdout):**\n- Single integer: minimum total latency.".to_owned(),
            constraints: "1 <= R, C <= 300, 0 <= grid[r][c] <= 10^6.".to_owned(),
            hints: vec![
                "Because movement is 4-directional (not only right/down), use Dijkstra's algorithm with a min-heap rather than simple DP.".to_owned(),
                "Skip stale heap entries where popped distance > dist[r][c].".to_owned(),
            ],
            starter_code_python: "import heapq\nimport sys\n\ndef solve():\n    tokens = list(map(int, sys.stdin.read().split()))\n    if not tokens:\n        return\n    r, c = tokens[0], tokens[1]\n    grid = [tokens[2 + i * c:2 + (i + 1) * c] for i in range(r)]\n    # TODO: run Dijkstra from (0, 0) to (r - 1, c - 1)\n\nif __name__ == '__main__':\n    solve()\n".to_owned(),
            starter_code_rust: "use std::collections::BinaryHeap;\nuse std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    let _heap: BinaryHeap<std::cmp::Reverse<(u64, usize, usize)>> = BinaryHeap::new();\n    // TODO: implement 4-directional Dijkstra on R x C latency grid\n}\n".to_owned(),
            starter_code_cpp: "#include <iostream>\n#include <queue>\n#include <tuple>\n#include <vector>\n\nint main() {\n    int r = 0, c = 0;\n    if (!(std::cin >> r >> c)) return 0;\n    // TODO: read R x C grid and run Dijkstra\n    return 0;\n}\n".to_owned(),
            test_cases: vec![
                PracticeTestCase {
                    label: "3x3 standard grid".to_owned(),
                    input: "3 3\n1 3 1\n1 5 1\n4 2 1\n".to_owned(),
                    expected_output: "7".to_owned(),
                },
                PracticeTestCase {
                    label: "Detour moving upward".to_owned(),
                    input: "3 4\n1 99 1 1\n1 99 1 99\n1 1 1 1\n".to_owned(),
                    expected_output: "6".to_owned(),
                },
                PracticeTestCase {
                    label: "Single row corridor".to_owned(),
                    input: "1 4\n2 0 5 3\n".to_owned(),
                    expected_output: "10".to_owned(),
                },
            ],
            source_tag: "builtin".to_owned(),
        },
        NewPracticeProblem {
            id: Some("token-bucket-rate-limiter".to_owned()),
            title: "Token Bucket Rate Limiter Simulation".to_owned(),
            difficulty: PracticeDifficulty::Medium,
            category: "systems".to_owned(),
            prompt_md: "Simulate a deterministic token-bucket rate limiter.\n\nThe bucket starts **full** (`tokens = capacity`) at timestamp `t = 0`. When a request arrives at integer timestamp `t` (`t >= prev_t`) with cost `cost`:\n1. Refill tokens: `tokens = min(capacity, tokens + (t - prev_t) * refill_per_sec)`, update `prev_t = t`.\n2. If `tokens >= cost`, subtract `cost` and print `ALLOW`; otherwise leave `tokens` unchanged and print `DENY`.\n\n**Input format (stdin):**\n- Line 1: `capacity refill_per_sec`\n- Line 2: `Q`\n- Next `Q` lines: `timestamp cost`\n\n**Output format (stdout):**\n- `Q` lines of `ALLOW` or `DENY`.".to_owned(),
            constraints: "1 <= capacity <= 10^9, 0 <= refill_per_sec <= 10^6, 1 <= Q <= 10^5, timestamps non-decreasing.".to_owned(),
            hints: vec![
                "Use 64-bit integer arithmetic and clamp the refilled balance to capacity on every event.".to_owned(),
                "A denied request does not consume partial tokens, but still advances prev_t after refilling.".to_owned(),
            ],
            starter_code_python: "import sys\n\ndef solve():\n    tokens = list(map(int, sys.stdin.read().split()))\n    if not tokens:\n        return\n    cap, rate, q = tokens[0], tokens[1], tokens[2]\n    # TODO: simulate token bucket and print ALLOW/DENY per request\n\nif __name__ == '__main__':\n    solve()\n".to_owned(),
            starter_code_rust: "use std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    // TODO: simulate token bucket and print ALLOW/DENY\n}\n".to_owned(),
            starter_code_cpp: "#include <algorithm>\n#include <iostream>\n\nint main() {\n    long long cap = 0, rate = 0;\n    int q = 0;\n    if (!(std::cin >> cap >> rate >> q)) return 0;\n    // TODO: simulate token bucket\n    return 0;\n}\n".to_owned(),
            test_cases: vec![
                PracticeTestCase {
                    label: "Burst then refill".to_owned(),
                    input: "5 2\n5\n0 3\n0 3\n1 3\n2 4\n5 5\n".to_owned(),
                    expected_output: "ALLOW\nDENY\nALLOW\nDENY\nALLOW".to_owned(),
                },
                PracticeTestCase {
                    label: "Cost exceeds capacity".to_owned(),
                    input: "4 1\n3\n0 5\n0 4\n4 4\n".to_owned(),
                    expected_output: "DENY\nALLOW\nALLOW".to_owned(),
                },
                PracticeTestCase {
                    label: "Zero refill rate".to_owned(),
                    input: "3 0\n4\n0 1\n10 2\n20 1\n30 0\n".to_owned(),
                    expected_output: "ALLOW\nALLOW\nDENY\nALLOW".to_owned(),
                },
            ],
            source_tag: "builtin".to_owned(),
        },
        NewPracticeProblem {
            id: Some("topological-build-order".to_owned()),
            title: "Dependency Graph Topological Build Order".to_owned(),
            difficulty: PracticeDifficulty::Medium,
            category: "graphs".to_owned(),
            prompt_md: "Given `N` build targets labeled `0..N-1` and `M` directed prerequisite edges `u v` (target `u` must finish before `v` can start), compute the **lexicographically smallest** valid topological build order, or output `CYCLE` if a dependency cycle makes a valid build impossible.\n\n**Input format (stdin):**\n- Line 1: `N M`\n- Next `M` lines: `u v`\n\n**Output format (stdout):**\n- Space-separated node indices forming the lexicographically smallest topological order, or `CYCLE`.".to_owned(),
            constraints: "1 <= N <= 10^5, 0 <= M <= 2 * 10^5.".to_owned(),
            hints: vec![
                "Use Kahn's algorithm with a min-heap of zero-indegree nodes so ties always pick the smallest index.".to_owned(),
                "If fewer than N nodes are emitted before the heap empties, a cycle exists.".to_owned(),
            ],
            starter_code_python: "import heapq\nimport sys\n\ndef solve():\n    tokens = list(map(int, sys.stdin.read().split()))\n    if not tokens:\n        return\n    n, m = tokens[0], tokens[1]\n    # TODO: run Kahn's algorithm with a min-heap\n\nif __name__ == '__main__':\n    solve()\n".to_owned(),
            starter_code_rust: "use std::collections::BinaryHeap;\nuse std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    let _heap: BinaryHeap<std::cmp::Reverse<usize>> = BinaryHeap::new();\n    // TODO: implement Kahn's topological sort with min-heap\n}\n".to_owned(),
            starter_code_cpp: "#include <functional>\n#include <iostream>\n#include <queue>\n#include <vector>\n\nint main() {\n    int n = 0, m = 0;\n    if (!(std::cin >> n >> m)) return 0;\n    // TODO: implement Kahn's topological sort with min-heap\n    return 0;\n}\n".to_owned(),
            test_cases: vec![
                PracticeTestCase {
                    label: "DAG with deterministic tie-breaking".to_owned(),
                    input: "4 3\n2 0\n1 0\n0 3\n".to_owned(),
                    expected_output: "1 2 0 3".to_owned(),
                },
                PracticeTestCase {
                    label: "Cycle detection".to_owned(),
                    input: "3 3\n0 1\n1 2\n2 0\n".to_owned(),
                    expected_output: "CYCLE".to_owned(),
                },
                PracticeTestCase {
                    label: "Disconnected components".to_owned(),
                    input: "4 1\n3 1\n".to_owned(),
                    expected_output: "0 2 3 1".to_owned(),
                },
            ],
            source_tag: "builtin".to_owned(),
        },
        NewPracticeProblem {
            id: Some("two-sum-indices".to_owned()),
            title: "Two Sum Target Indices".to_owned(),
            difficulty: PracticeDifficulty::Easy,
            category: "arrays".to_owned(),
            prompt_md: "Given an integer array `nums` of length `N` and an integer `target`, find two distinct 0-based indices `i < j` such that `nums[i] + nums[j] == target`.\n\n**Input format (stdin):**\n- Line 1: `N target`\n- Line 2: `N` space-separated integers\n\n**Output format (stdout):**\n- Two space-separated 0-based indices `i j` (`i < j`), or `-1 -1` if no such pair exists.".to_owned(),
            constraints: "2 <= N <= 10^5, -10^9 <= nums[i], target <= 10^9.".to_owned(),
            hints: vec![
                "Scan left-to-right storing `value -> index` in a hash map; check whether `target - x` was already seen before inserting `x`.".to_owned(),
            ],
            starter_code_python: "import sys\n\ndef solve():\n    tokens = list(map(int, sys.stdin.read().split()))\n    if not tokens:\n        return\n    n, target = tokens[0], tokens[1]\n    nums = tokens[2:2 + n]\n    # TODO: print `i j` or `-1 -1`\n\nif __name__ == '__main__':\n    solve()\n".to_owned(),
            starter_code_rust: "use std::collections::HashMap;\nuse std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    let _seen: HashMap<i64, usize> = HashMap::new();\n    // TODO: print `i j` or `-1 -1`\n}\n".to_owned(),
            starter_code_cpp: "#include <iostream>\n#include <unordered_map>\n#include <vector>\n\nint main() {\n    int n = 0;\n    long long target = 0;\n    if (!(std::cin >> n >> target)) return 0;\n    // TODO: print `i j` or `-1 -1`\n    return 0;\n}\n".to_owned(),
            test_cases: vec![
                PracticeTestCase {
                    label: "Basic pair".to_owned(),
                    input: "4 9\n2 7 11 15\n".to_owned(),
                    expected_output: "0 1".to_owned(),
                },
                PracticeTestCase {
                    label: "Negative numbers".to_owned(),
                    input: "4 -8\n-3 4 -5 9\n".to_owned(),
                    expected_output: "0 2".to_owned(),
                },
                PracticeTestCase {
                    label: "Duplicate element".to_owned(),
                    input: "3 6\n3 2 3\n".to_owned(),
                    expected_output: "0 2".to_owned(),
                },
                PracticeTestCase {
                    label: "No valid pair".to_owned(),
                    input: "3 100\n1 2 3\n".to_owned(),
                    expected_output: "-1 -1".to_owned(),
                },
            ],
            source_tag: "builtin".to_owned(),
        },
    ]
}

/// Deterministic zero-PII Antigravity conversations returned by `GET /api/swarm/status` in demo mode.
pub(crate) fn demo_swarm_conversations() -> Vec<serde_json::Value> {
    vec![
        serde_json::json!({
            "id": "conv-demo-huntos-scout",
            "title": "HuntOS Multi-ATS Scout & Policy Guard",
            "run_state": "RUNNING",
            "runState": "RUN_STATE_RUNNING",
            "tags": ["huntos", "swarm", "ats"],
            "updated_at": DEMO_UPDATED_AT
        }),
        serde_json::json!({
            "id": "conv-demo-huntos-prep",
            "title": "Helios Silicon GPU Interview Prep Pack",
            "run_state": "IDLE",
            "runState": "RUN_STATE_IDLE",
            "tags": ["huntos", "prep"],
            "updated_at": DEMO_UPDATED_AT
        }),
    ]
}

fn seed_demo_swarm_hub_if_empty(store: &mut SqliteStore) -> Result<(), CliError> {
    if store.list_swarm_messages(1)?.is_empty() {
        store.append_swarm_message(&SwarmMessage {
            id: "swarm-demo-welcome-1".to_owned(),
            role: SwarmMessageRole::Assistant,
            content: "HuntOS Swarm Co-Pilot ready in Demo Mode: 18 synthetic opportunities (2 active interviews, 13 W-2 + 5 B2B), 2 live policy guardrails (RecruiterLock + 30-day RollingCap), and 8 offline coding drills loaded.".to_owned(),
            mode: "demo_fallback".to_owned(),
            conversation_id: Some("conv-demo-huntos-scout".to_owned()),
            created_at: DEMO_UPDATED_AT.to_owned(),
        })?;
    }
    if store.list_self_improvement_proposals()?.is_empty() {
        let _ = store.create_self_improvement_proposal(&SelfImprovementProposal {
            id: "proposal-demo-1".to_owned(),
            title: "Add Lever ATS board liveness probe cache".to_owned(),
            rationale: "Cache HTTP 200 board responses for 10 minutes during multi-track discovery sprints to stay well below rate limits.".to_owned(),
            target_area: ImprovementTargetArea::Ats,
            status: "queued_for_pr".to_owned(),
            conversation_id: Some("conv-demo-huntos-scout".to_owned()),
            created_at: DEMO_UPDATED_AT.to_owned(),
        })?;
    }
    Ok(())
}

/// Seeds 6 clearly synthetic zero-PII demo answers (4 `verified` + 2 `needs_input`) so `--demo`
/// mode showcases both verified reusable answers and human-required pauses.
fn seed_demo_candidate_answers_if_empty(store: &mut SqliteStore) -> Result<(), CliError> {
    let (existing, _) = store.list_candidate_answers(None, None)?;
    if !existing.is_empty() {
        return Ok(());
    }
    let demo_rows = [
        CandidateAnswer {
            id: "preferred_programming_language".to_owned(),
            category: AnswerCategory::Engineering,
            question_pattern: "What is your primary/preferred programming language for technical interviews and production systems?".to_owned(),
            answer_text: "Rust and C++20 for systems/GPU workloads; Python for ML tooling, data pipelines, and rapid verification scripts.".to_owned(),
            status: AnswerStatus::Verified,
            notes: "Synthetic demo answer — verified for swarm auto-fill".to_owned(),
            hit_count: 16,
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        CandidateAnswer {
            id: "kubernetes_iac_cloud_years".to_owned(),
            category: AnswerCategory::Engineering,
            question_pattern: "How many years of production experience do you have with Kubernetes, Terraform/OpenTofu, and cloud infrastructure?".to_owned(),
            answer_text: "5+ years building production Kubernetes clusters, OpenTofu/Terraform IaC modules, Firecracker sandboxes, and OpenTelemetry pipelines.".to_owned(),
            status: AnswerStatus::Verified,
            notes: "Synthetic demo answer — matches Cloud & Observability track".to_owned(),
            hit_count: 13,
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        CandidateAnswer {
            id: "hipaa_healthcare_regulated_systems".to_owned(),
            category: AnswerCategory::Compliance,
            question_pattern: "Describe your experience building HIPAA / zero-PHI or otherwise regulated clinical/data systems.".to_owned(),
            answer_text: "Architected multi-tenant zero-PHI clinical workflows with formal TLA+ state-machine verification and fail-closed export gates.".to_owned(),
            status: AnswerStatus::Verified,
            notes: "Synthetic demo answer — Healthcare & Genomics track".to_owned(),
            hit_count: 10,
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        CandidateAnswer {
            id: "notice_period_and_earliest_start".to_owned(),
            category: AnswerCategory::Relocation,
            question_pattern: "What is your notice period and earliest available start date?".to_owned(),
            answer_text: "Available to start within 2 weeks of signed offer (or immediate start for fractional B2B consulting engagements).".to_owned(),
            status: AnswerStatus::Verified,
            notes: "Synthetic demo answer — standard start window".to_owned(),
            hit_count: 14,
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        CandidateAnswer {
            id: "compensation_strategy".to_owned(),
            category: AnswerCategory::Compensation,
            question_pattern: "What are your base salary / total compensation expectations or B2B hourly consulting rate range?".to_owned(),
            answer_text: String::new(),
            status: AnswerStatus::NeedsInput,
            notes: "Swarm pauses instead of guessing compensation fields until verified".to_owned(),
            hit_count: 15,
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        CandidateAnswer {
            id: "relocation_target_cities".to_owned(),
            category: AnswerCategory::Relocation,
            question_pattern: "Which cities/regions are you open to relocating or commuting to, and do you require relocation assistance?".to_owned(),
            answer_text: String::new(),
            status: AnswerStatus::NeedsInput,
            notes: "Add your preferred hubs & remote/hybrid constraints before enabling autofill".to_owned(),
            hit_count: 12,
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
    ];
    for row in &demo_rows {
        let _ = store.upsert_candidate_answer(row)?;
    }
    Ok(())
}

/// Seeds 4 clearly synthetic zero-PII assessments for `--demo` mode (urgent, upcoming, in-progress, completed).
fn seed_demo_assessments_if_empty(store: &mut SqliteStore) -> Result<(), CliError> {
    let (existing, _) = store.list_assessments()?;
    if !existing.is_empty() {
        return Ok(());
    }
    let demo_rows = [
        Assessment {
            id: "helios-silicon-coding-oa".to_owned(),
            company: "Helios Silicon".to_owned(),
            title: "GPU Kernel & Allocator Coding OA".to_owned(),
            kind: AssessmentKind::CodingOa,
            due_at: "2026-12-16T23:59:00Z".to_owned(),
            duration_minutes: 90,
            status: AssessmentStatus::Upcoming,
            prep_notes: "Review warp scheduling, ZeroCopyAlloc slab invariants, and Rust/C++20 lock-free queues.".to_owned(),
            url: "https://example.org/assessments/helios-silicon-oa".to_owned(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        Assessment {
            id: "veritas-genomics-ai-interview".to_owned(),
            company: "Veritas Genomics".to_owned(),
            title: "Clinical AI Architecture & Voice Agent Screen".to_owned(),
            kind: AssessmentKind::AiInterview,
            due_at: "2026-12-17T18:00:00Z".to_owned(),
            duration_minutes: 30,
            status: AssessmentStatus::Upcoming,
            prep_notes: "Prepare zero-PHI clinical retrieval boundaries and TLA+ workflow verification examples.".to_owned(),
            url: "https://example.org/assessments/veritas-genomics-ai".to_owned(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        Assessment {
            id: "kestrel-ai-b2b-discovery".to_owned(),
            company: "Kestrel AI".to_owned(),
            title: "Fractional MCP Harness Scoping Call".to_owned(),
            kind: AssessmentKind::B2bDiscovery,
            due_at: "2026-12-19T16:30:00Z".to_owned(),
            duration_minutes: 45,
            status: AssessmentStatus::InProgress,
            prep_notes: "Walk through 15 hrs/wk fractional SOW milestones and deterministic tool-policy gates.".to_owned(),
            url: "https://example.org/assessments/kestrel-discovery".to_owned(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        Assessment {
            id: "cinder-storage-recruiter-screen".to_owned(),
            company: "Cinder Storage".to_owned(),
            title: "Initial Recruiter Alignment Screen".to_owned(),
            kind: AssessmentKind::RecruiterScreen,
            due_at: "2026-12-14T15:00:00Z".to_owned(),
            duration_minutes: 25,
            status: AssessmentStatus::Completed,
            prep_notes: "Completed — confirmed Rust storage engine track and US Remote alignment.".to_owned(),
            url: String::new(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
    ];
    for row in &demo_rows {
        let _ = store.upsert_assessment(row)?;
    }
    Ok(())
}

/// Seeds 4 clearly synthetic zero-PII B2B contracting leads across distinct verticals and stages.
fn seed_demo_b2b_leads_if_empty(store: &mut SqliteStore) -> Result<(), CliError> {
    let (existing, _) = store.list_b2b_leads(None, None)?;
    if !existing.is_empty() {
        return Ok(());
    }
    let demo_rows = [
        B2bLead {
            id: "lexforge-ai-legal".to_owned(),
            organization: "LexForge AI".to_owned(),
            vertical: B2bVertical::LegalAi,
            location: "New York, NY (Remote)".to_owned(),
            contact_name: "Head of Engineering (Demo)".to_owned(),
            contact_channel: "LinkedIn DM".to_owned(),
            rate_or_retainer: "$18k/mo retainer".to_owned(),
            stage: B2bStage::Discovery,
            pitch_angle: "Deterministic Rust citation verification and fail-closed legal RAG evaluation harnesses.".to_owned(),
            last_draft: String::new(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        B2bLead {
            id: "cedar-ridge-law".to_owned(),
            organization: "Cedar Ridge Boutique Law".to_owned(),
            vertical: B2bVertical::BoutiqueLaw,
            location: "Seattle, WA".to_owned(),
            contact_name: "Managing Partner (Demo)".to_owned(),
            contact_channel: "Warm Referral".to_owned(),
            rate_or_retainer: "$225/hr fixed-scope".to_owned(),
            stage: B2bStage::Prospect,
            pitch_angle: "Local-first e-discovery indexing and confidential client intake automation with zero third-party data leakage.".to_owned(),
            last_draft: String::new(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        B2bLead {
            id: "tensorpeak-gpu-cloud".to_owned(),
            organization: "TensorPeak GPU Cloud".to_owned(),
            vertical: B2bVertical::GpuCompute,
            location: "Santa Clara, CA".to_owned(),
            contact_name: "VP Infrastructure (Demo)".to_owned(),
            contact_channel: "Partner Portal (example.org)".to_owned(),
            rate_or_retainer: "$20k/mo retainer".to_owned(),
            stage: B2bStage::Pitched,
            pitch_angle: "CUDA/Vulkan kernel profiling, Rust scheduler hardening, and OpenTelemetry cluster observability.".to_owned(),
            last_draft: String::new(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        B2bLead {
            id: "medguard-clinical-systems".to_owned(),
            organization: "MedGuard Clinical Systems".to_owned(),
            vertical: B2bVertical::HealthcareCompliance,
            location: "US Remote".to_owned(),
            contact_name: "Chief Compliance Officer (Demo)".to_owned(),
            contact_channel: "Executive Intro".to_owned(),
            rate_or_retainer: "$16k/mo retainer".to_owned(),
            stage: B2bStage::ActiveRetainer,
            pitch_angle: "Zero-PHI export gates, TLA+ clinical state-machine proofs, and reproducible HIPAA audit evidence.".to_owned(),
            last_draft: String::new(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
    ];
    for row in &demo_rows {
        let _ = store.upsert_b2b_lead(row)?;
    }
    Ok(())
}

/// Seeds 1 clearly synthetic zero-PII browser apply orchestration run showcasing all 4 actionable
/// states (`confirmed`, `needs_input`, `code_required`, `bot_check`) in `--demo` mode.
fn seed_demo_apply_run_if_empty(store: &mut SqliteStore) -> Result<(), CliError> {
    if !store.list_apply_runs()?.is_empty() {
        return Ok(());
    }
    let run_id = "demo-apply-run-01";
    let items = vec![
        ApplyRunItem {
            id: "demo-apply-item-1".to_owned(),
            run_id: run_id.to_owned(),
            opportunity_id: "solstice-ml-agents-01".to_owned(),
            company: "Solstice ML".to_owned(),
            role: "Senior AI Agent Infrastructure Engineer".to_owned(),
            ats: "greenhouse".to_owned(),
            apply_url: "https://example.org/jobs/solstice-ml-agents-01".to_owned(),
            resume_path: "resume-demo-ai-agents.pdf".to_owned(),
            status: ApplyItemStatus::Confirmed,
            missing_questions: Vec::new(),
            provided_code: None,
            confirmation_url: Some(
                "https://example.org/jobs/solstice-ml-agents-01/confirmation".to_owned(),
            ),
            last_message:
                "Application confirmed via Greenhouse in demo showcase (1-page PDF verified)."
                    .to_owned(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        ApplyRunItem {
            id: "demo-apply-item-2".to_owned(),
            run_id: run_id.to_owned(),
            opportunity_id: "civic-mesh-web-01".to_owned(),
            company: "Civic Mesh".to_owned(),
            role: "Senior Full-Stack & Data Systems Engineer".to_owned(),
            ats: "greenhouse".to_owned(),
            apply_url: "https://example.org/jobs/civic-mesh-web-01".to_owned(),
            resume_path: "resume-demo-cloud-obs.pdf".to_owned(),
            status: ApplyItemStatus::NeedsInput,
            missing_questions: vec![
                "What is your base salary / total compensation expectation for this role?"
                    .to_owned(),
            ],
            provided_code: None,
            confirmation_url: None,
            last_message: "Paused on unverified custom question — add to Answer Vault & retry."
                .to_owned(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        ApplyRunItem {
            id: "demo-apply-item-3".to_owned(),
            run_id: run_id.to_owned(),
            opportunity_id: "cinder-storage-eng-01".to_owned(),
            company: "Cinder Storage".to_owned(),
            role: "Senior Storage Engine Engineer (Rust)".to_owned(),
            ats: "lever".to_owned(),
            apply_url: "https://example.org/jobs/cinder-storage-eng-01".to_owned(),
            resume_path: "resume-demo-rust-systems.pdf".to_owned(),
            status: ApplyItemStatus::CodeRequired,
            missing_questions: Vec::new(),
            provided_code: None,
            confirmation_url: None,
            last_message:
                "Awaiting 8-character email security verification code — submit code to resume."
                    .to_owned(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
        ApplyRunItem {
            id: "demo-apply-item-4".to_owned(),
            run_id: run_id.to_owned(),
            opportunity_id: "aurora-photonics-fpga-01".to_owned(),
            company: "Aurora Photonics".to_owned(),
            role: "Senior FPGA & CUDA Acceleration Engineer".to_owned(),
            ats: "workday".to_owned(),
            apply_url: "https://example.org/jobs/aurora-photonics-fpga-01".to_owned(),
            resume_path: "resume-demo-gpu-silicon.pdf".to_owned(),
            status: ApplyItemStatus::BotCheck,
            missing_questions: Vec::new(),
            provided_code: None,
            confirmation_url: None,
            last_message: "Human verification required — never bypassed".to_owned(),
            updated_at: DEMO_UPDATED_AT.to_owned(),
        },
    ];
    let _ = store.create_apply_run(run_id, ApplyMode::SubmitVerified, &items)?;
    Ok(())
}

/// Seeds synthetic zero-PII watched companies and newly discovered postings in `--demo` mode.
fn seed_demo_watchlist_if_empty(store: &mut SqliteStore) -> Result<(), CliError> {
    if !store.list_watched_companies()?.is_empty() {
        return Ok(());
    }

    let _ = store.sync_watchlist_from_applications()?;

    let seed_companies = [
        (
            "helios-silicon",
            "Helios Silicon",
            WatchAts::Greenhouse,
            "helios-silicon",
            "https://job-boards.greenhouse.io/helios-silicon",
            WatchPriority::High,
            "gpu,cuda,rust,compiler",
            "Primary silicon target — active interview track.",
        ),
        (
            "nimbus-cloud",
            "Nimbus Cloud",
            WatchAts::Ashby,
            "nimbus-cloud",
            "https://jobs.ashbyhq.com/nimbus-cloud",
            WatchPriority::High,
            "rust,systems,distributed,ebpf",
            "Core cloud systems watchlist (30-day rolling cap policy).",
        ),
        (
            "apex-quant-labs",
            "Apex Quant Labs",
            WatchAts::Lever,
            "apex-quant-labs",
            "https://jobs.lever.co/apex-quant-labs",
            WatchPriority::Normal,
            "rust,cpp,low-latency,formal",
            "Monitor direct openings while coordinating through recruiter lock.",
        ),
        (
            "aurora-photonics",
            "Aurora Photonics",
            WatchAts::Workday,
            "aurora.wd1.myworkdayjobs.com/External",
            "https://aurora.wd1.myworkdayjobs.com/en-US/External",
            WatchPriority::Normal,
            "fpga,cuda,systems",
            "Hardware acceleration watchlist on Workday CXS.",
        ),
    ];

    for (slug, name, ats, token, careers_url, priority, keywords, notes) in seed_companies {
        let company = store.upsert_watched_company(&NewWatchedCompany {
            slug: Some(slug.to_owned()),
            name: name.to_owned(),
            ats: Some(ats),
            board_token: token.to_owned(),
            careers_url: careers_url.to_owned(),
            priority,
            watch_enabled: true,
            keyword_filter: keywords.to_owned(),
            notes: notes.to_owned(),
        })?;
        let demo_postings = demo_watchlist_scan_postings(&company);
        if !demo_postings.is_empty() {
            let _ =
                store.ingest_discovered_postings(&company.id, &demo_postings, DEMO_UPDATED_AT)?;
        }
    }

    Ok(())
}

/// Deterministic zero-PII fixture postings returned by Watchlist scan in `--demo` mode (no network).
pub(crate) fn demo_watchlist_scan_postings(
    company: &WatchedCompany,
) -> Vec<UpsertDiscoveredPosting> {
    match company.slug.as_str() {
        "helios-silicon" => vec![
            UpsertDiscoveredPosting {
                req_id: "HS-GPU-901".to_owned(),
                title: "Senior GPU Compiler & CUDA Kernel Engineer".to_owned(),
                location: "San Francisco, CA / Hybrid".to_owned(),
                remote_eligible: false,
                url: "https://example.org/jobs/helios-silicon/HS-GPU-901".to_owned(),
                ats: company.ats,
            },
            UpsertDiscoveredPosting {
                req_id: "HS-RUST-902".to_owned(),
                title: "Staff Rust Firmware Runtime Engineer".to_owned(),
                location: "Remote (US)".to_owned(),
                remote_eligible: true,
                url: "https://example.org/jobs/helios-silicon/HS-RUST-902".to_owned(),
                ats: company.ats,
            },
        ],
        "nimbus-cloud" => vec![UpsertDiscoveredPosting {
            req_id: "NC-RUST-404".to_owned(),
            title: "Senior Distributed Systems Engineer (Rust / eBPF)".to_owned(),
            location: "Seattle, WA / Remote (US)".to_owned(),
            remote_eligible: true,
            url: "https://example.org/jobs/nimbus-cloud/NC-RUST-404".to_owned(),
            ats: company.ats,
        }],
        "apex-quant-labs" => vec![UpsertDiscoveredPosting {
            req_id: "AQ-KANI-202".to_owned(),
            title: "Rust Formal Verification & Execution Systems Engineer".to_owned(),
            location: "New York, NY".to_owned(),
            remote_eligible: false,
            url: "https://example.org/jobs/apex-quant-labs/AQ-KANI-202".to_owned(),
            ats: company.ats,
        }],
        "aurora-photonics" => vec![UpsertDiscoveredPosting {
            req_id: "AP-FPGA-310".to_owned(),
            title: "Senior Systems & FPGA Control Plane Engineer".to_owned(),
            location: "Austin, TX / Hybrid".to_owned(),
            remote_eligible: false,
            url: "https://example.org/jobs/aurora-photonics/AP-FPGA-310".to_owned(),
            ats: company.ats,
        }],
        _ => vec![UpsertDiscoveredPosting {
            req_id: format!(
                "DEMO-{}-01",
                company
                    .slug
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .take(6)
                    .collect::<String>()
                    .to_ascii_uppercase()
            ),
            title: format!(
                "Senior Systems & Infrastructure Engineer — {}",
                company.name
            ),
            location: "Remote (US)".to_owned(),
            remote_eligible: true,
            url: format!("https://example.org/jobs/{}/demo-01", company.slug),
            ats: company.ats,
        }],
    }
}

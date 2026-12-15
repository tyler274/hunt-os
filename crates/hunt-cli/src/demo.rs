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
use hunt_store::SqliteStore;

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

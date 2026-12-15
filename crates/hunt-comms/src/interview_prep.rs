#![forbid(unsafe_code)]

use std::fmt::Write as _;

use hunt_domain::{FactGraph, InterviewPack, Opportunity, RoleTrack};

/// Builds a resume-bound `InterviewPack` linking the exact submitted resume filename + SHA-256 digest,
/// archived JD summary, grounded talking points from `FactGraph`, and role-track technical drills.
pub fn generate_interview_pack(
    opportunity: &Opportunity,
    resume_sha256: Option<&str>,
    jd_summary: &str,
    fact_graph: &FactGraph,
) -> InterviewPack {
    let resume_base = if opportunity.resume.trim().is_empty() {
        "base-resume.pdf"
    } else {
        opportunity.resume.trim()
    };
    let resume_artifact = match resume_sha256.map(str::trim).filter(|s| !s.is_empty()) {
        Some(digest) => format!("{resume_base} (sha256:{digest})"),
        None => resume_base.to_owned(),
    };

    let jd_clean = if jd_summary.trim().is_empty() {
        format!(
            "{} ({}) — {}",
            opportunity.role,
            opportunity.track.as_str(),
            opportunity.location
        )
    } else {
        jd_summary.trim().to_owned()
    };

    let company_brief = format!(
        "{} — {} | Track: {} | ATS: {} | Req: {} | Location: {}",
        opportunity.company_name,
        opportunity.role,
        opportunity.track.as_str(),
        opportunity.ats.as_str(),
        if opportunity.req_id.is_empty() {
            "N/A"
        } else {
            &opportunity.req_id
        },
        opportunity.location
    );

    let mut prep_topics = Vec::new();

    for emp in fact_graph.employers.iter().take(3) {
        prep_topics.push(format!(
            "Grounded Experience ({} — {}, {}): {}",
            emp.organization,
            emp.title,
            emp.date_range,
            emp.verified_claims.join("; ")
        ));
    }

    for proj in fact_graph.projects.iter().take(3) {
        prep_topics.push(format!(
            "Grounded Project ({}): {}",
            proj.name,
            proj.verified_claims.join("; ")
        ));
    }

    for drill in track_specific_drills(opportunity.track) {
        prep_topics.push((*drill).to_owned());
    }

    InterviewPack {
        opportunity_id: opportunity.id.clone(),
        company_slug: opportunity.company_slug.clone(),
        resume_artifact,
        jd_summary: jd_clean,
        company_brief,
        prep_topics,
    }
}

/// Renders a persisted `InterviewPack` into a readable Markdown study brief for CLI or UI display.
pub fn render_interview_pack_markdown(
    pack: &InterviewPack,
    opportunity: Option<&Opportunity>,
) -> String {
    let mut md = String::new();
    let heading = match opportunity {
        Some(opp) => format!("# Interview Prep Pack: {} — {}", opp.company_name, opp.role),
        None => format!("# Interview Prep Pack: {}", pack.opportunity_id),
    };
    let _ = writeln!(md, "{heading}\n");
    let _ = writeln!(md, "- **Opportunity ID:** `{}`", pack.opportunity_id);
    let _ = writeln!(md, "- **Company Slug:** `{}`", pack.company_slug);
    let _ = writeln!(
        md,
        "- **Submitted Resume Artifact:** `{}`",
        pack.resume_artifact
    );
    if let Some(opp) = opportunity {
        let _ = writeln!(md, "- **Track:** {}", opp.track.as_str());
        let _ = writeln!(md, "- **Status:** `{}`", opp.status.as_tracker_str());
        if let Some(date) = opp.applied_date.as_deref() {
            let _ = writeln!(md, "- **Applied Date:** `{date}`");
        }
        let _ = writeln!(md, "- **Posting URL:** {}", opp.url);
    }
    let _ = writeln!(md, "\n## Company & Role Brief\n\n{}\n", pack.company_brief);
    let _ = writeln!(md, "## Archived JD Summary\n\n{}\n", pack.jd_summary);
    let _ = writeln!(md, "## Grounded Talking Points & Prep Drills\n");
    for topic in &pack.prep_topics {
        let _ = writeln!(md, "- {topic}");
    }
    md.trim_end().to_owned()
}

fn track_specific_drills(track: RoleTrack) -> &'static [&'static str] {
    match track {
        RoleTrack::GpuAndSilicon => &[
            "Technical Drill: CUDA warp occupancy, shared-memory bank conflicts, and roof-line profiling",
            "System Design: Low-level compiler IR lowering, memory allocator layout, and deterministic benchmarks",
            "Behavioral: Debugging subtle hardware/driver race conditions under strict latency budgets",
        ],
        RoleTrack::RustAndSystems => &[
            "Technical Drill: Ownership/lifetimes, lock-free concurrency, ELF linking, and unsafe trust boundaries",
            "System Design: Formal verification (TLA+/Kani) and crash-recovery invariants for stateful services",
            "Behavioral: Trading off simplicity vs. performance in production Rust systems",
        ],
        RoleTrack::AiAgentsAndMl => &[
            "Technical Drill: Tool-calling harness reliability, structured outputs, eval harnesses, and sandbox isolation",
            "System Design: Multi-agent orchestration, human-in-the-loop safety pauses, and latency/token budgets",
            "Behavioral: Measuring and iterating on agent failure modes with deterministic regression suites",
        ],
        RoleTrack::CloudAndObservability => &[
            "Technical Drill: OpenTelemetry tracing, Kubernetes scheduling, IaC state safety, and incident triage",
            "System Design: Multi-tenant isolation, zero-downtime migrations, and reproducible Nix/container CI",
            "Behavioral: Hardening production reliability and SLOs under rapid MVP timelines",
        ],
        RoleTrack::HealthcareAndGenomics => &[
            "Technical Drill: Zero-PHI data boundaries, audit logging, and deterministic clinical state machines",
            "System Design: HIPAA / 42 CFR Part 2 access controls and human-verified clinical AI workflows",
            "Behavioral: Balancing rapid clinical product iteration with patient-safety verification",
        ],
        RoleTrack::FinanceAndFintech => &[
            "Technical Drill: Cache-conscious data structures, tail-latency elimination, and deterministic replay",
            "System Design: High-throughput matching/ledger pipelines with strict correctness invariants",
            "Behavioral: Post-mortem rigor and quantitative risk verification before release",
        ],
        RoleTrack::UnionAndWeb => &[
            "Technical Drill: Accessible web architecture, SQL schema design, and reliable CRUD data pipelines",
            "System Design: Maintainable full-stack services with strong type safety across API boundaries",
            "Behavioral: Partnering closely with non-technical stakeholders to ship clear, durable tools",
        ],
        RoleTrack::B2bConsulting => &[
            "Discovery Drill: Scoping fixed-fee / retainer SOW milestones, acceptance criteria, and risk boundaries",
            "Architecture Review: Rapidly auditing client codebases and delivering high-leverage technical wins",
            "Commercial Framing: Articulating ROI, IP boundaries, and clean handoff documentation",
        ],
    }
}

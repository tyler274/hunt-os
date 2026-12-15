#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use hunt_domain::{
    ApplicationStatus, Opportunity, OpportunityId, OpportunityKind, RoleTrack, SubmittedVia,
};

use crate::connectors::{
    fetch_raw_postings, AtsError, AtsProvider, DiscoveryTarget, HttpTransport, RawPosting,
};

/// Filtering and liveness options applied during multi-ATS job discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryFilter {
    pub query: Option<String>,
    pub locations: Vec<String>,
    pub remote_only: bool,
    pub excluded_req_ids: BTreeSet<String>,
    pub limit: Option<usize>,
    pub verify_liveness: bool,
    pub wave: String,
    pub default_track: Option<RoleTrack>,
}

impl Default for DiscoveryFilter {
    fn default() -> Self {
        Self {
            query: None,
            locations: Vec::new(),
            remote_only: false,
            excluded_req_ids: BTreeSet::new(),
            limit: None,
            verify_liveness: false,
            wave: "ATS Discovery".to_owned(),
            default_track: None,
        }
    }
}

/// Summary and typed `Opportunity` results produced by a discovery run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryReport {
    pub provider: AtsProvider,
    pub endpoint_url: String,
    pub fetched_raw: usize,
    pub excluded_by_req_id: usize,
    pub excluded_by_filter: usize,
    pub excluded_by_liveness: usize,
    pub opportunities: Vec<Opportunity>,
}

/// Discovers public openings for `target`, applies Candidate Home deduplication, keyword/location
/// filtering, optional HTTP-200 liveness verification, and maps matches into canonical `Opportunity` records.
pub fn discover_opportunities(
    transport: &dyn HttpTransport,
    target: &DiscoveryTarget,
    filter: &DiscoveryFilter,
) -> Result<DiscoveryReport, AtsError> {
    let (endpoint_url, raw_postings) = fetch_raw_postings(transport, target)?;
    let fetched_raw = raw_postings.len();

    let excluded_norm: BTreeSet<String> = filter
        .excluded_req_ids
        .iter()
        .map(|id| id.trim().to_ascii_lowercase())
        .filter(|id| !id.is_empty())
        .collect();

    let query_tokens: Vec<String> = filter
        .query
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .filter(|t| !t.is_empty())
        .collect();

    let location_needles: Vec<String> = filter
        .locations
        .iter()
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty())
        .collect();

    let mut excluded_by_req_id = 0_usize;
    let mut excluded_by_filter = 0_usize;
    let mut excluded_by_liveness = 0_usize;
    let mut opportunities = Vec::new();
    let mut seen_ids = BTreeSet::new();

    for posting in raw_postings {
        if let Some(limit) = filter.limit {
            if opportunities.len() >= limit {
                break;
            }
        }

        if is_excluded_req(&posting, &excluded_norm) {
            excluded_by_req_id += 1;
            continue;
        }

        if !matches_filter(
            &posting,
            &query_tokens,
            &location_needles,
            filter.remote_only,
        ) {
            excluded_by_filter += 1;
            continue;
        }

        if filter.verify_liveness {
            let status = transport.head_status(&posting.url)?;
            if !(200..300).contains(&status) {
                excluded_by_liveness += 1;
                continue;
            }
        }

        let track = filter
            .default_track
            .unwrap_or_else(|| infer_role_track(&posting));
        let opp = posting_to_opportunity(&posting, track, &filter.wave)?;
        if seen_ids.insert(opp.id.clone()) {
            opportunities.push(opp);
        }
    }

    Ok(DiscoveryReport {
        provider: target.provider(),
        endpoint_url,
        fetched_raw,
        excluded_by_req_id,
        excluded_by_filter,
        excluded_by_liveness,
        opportunities,
    })
}

fn is_excluded_req(posting: &RawPosting, excluded_norm: &BTreeSet<String>) -> bool {
    let req_lower = posting.req_id.trim().to_ascii_lowercase();
    let src_lower = posting.source_id.trim().to_ascii_lowercase();
    (!req_lower.is_empty() && excluded_norm.contains(&req_lower))
        || (!src_lower.is_empty() && excluded_norm.contains(&src_lower))
}

fn matches_filter(
    posting: &RawPosting,
    query_tokens: &[String],
    location_needles: &[String],
    remote_only: bool,
) -> bool {
    if remote_only && !posting.remote_eligible {
        return false;
    }

    if !location_needles.is_empty() {
        let loc_lower = posting.location.to_ascii_lowercase();
        if !location_needles
            .iter()
            .any(|needle| loc_lower.contains(needle.as_str()))
        {
            return false;
        }
    }

    if !query_tokens.is_empty() {
        let haystack = format!(
            "{} {} {} {} {}",
            posting.title,
            posting.department,
            posting.location,
            posting.req_id,
            posting.description_text
        )
        .to_ascii_lowercase();
        if !query_tokens
            .iter()
            .all(|tok| haystack.contains(tok.as_str()))
        {
            return false;
        }
    }

    true
}

fn posting_to_opportunity(
    posting: &RawPosting,
    track: RoleTrack,
    wave: &str,
) -> Result<Opportunity, AtsError> {
    let req_slug = sanitize_id_suffix(&posting.req_id);
    let raw_id = if req_slug.is_empty() {
        format!(
            "{}-{}",
            posting.company_slug,
            sanitize_id_suffix(&posting.title)
        )
    } else {
        format!("{}-{req_slug}", posting.company_slug)
    };
    let id = OpportunityId::parse(raw_id)?;

    let notes = if posting.department.is_empty() {
        format!("Discovered via {} public API", posting.provider.as_str())
    } else {
        format!(
            "Discovered via {} public API (dept: {})",
            posting.provider.as_str(),
            posting.department
        )
    };

    Ok(Opportunity {
        id,
        company_slug: posting.company_slug.clone(),
        company_name: posting.company_name.clone(),
        role: posting.title.clone(),
        req_id: posting.req_id.clone(),
        ats: posting.provider.to_domain_platform(),
        track,
        kind: OpportunityKind::FullTime {
            level: None,
            compensation_range: posting.compensation.clone(),
        },
        location: posting.location.clone(),
        remote_eligible: posting.remote_eligible,
        resume: String::new(),
        url: posting.url.clone(),
        wave: wave.to_owned(),
        status: ApplicationStatus::Queued,
        applied_date: None,
        submitted_via: SubmittedVia::Pending,
        notes,
    })
}

fn sanitize_id_suffix(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_owned()
}

fn infer_role_track(posting: &RawPosting) -> RoleTrack {
    let text = format!("{} {}", posting.title, posting.department).to_ascii_lowercase();
    if text.contains("gpu")
        || text.contains("cuda")
        || text.contains("silicon")
        || text.contains("fpga")
        || text.contains("compiler")
        || text.contains("asic")
        || text.contains("kernel")
    {
        RoleTrack::GpuAndSilicon
    } else if text.contains("health")
        || text.contains("clinical")
        || text.contains("bio")
        || text.contains("genom")
        || text.contains("medical")
    {
        RoleTrack::HealthcareAndGenomics
    } else if text.contains("quant")
        || text.contains("trading")
        || text.contains("fintech")
        || text.contains("finance")
    {
        RoleTrack::FinanceAndFintech
    } else if text.contains("agent")
        || text.contains("ml")
        || text.contains("machine learning")
        || text.contains("ai ")
        || text.starts_with("ai ")
        || text.contains("llm")
    {
        RoleTrack::AiAgentsAndMl
    } else if text.contains("cloud")
        || text.contains("sre")
        || text.contains("observability")
        || text.contains("devops")
        || text.contains("kubernetes")
        || text.contains("platform")
    {
        RoleTrack::CloudAndObservability
    } else if text.contains("contract") || text.contains("consultant") {
        RoleTrack::B2bConsulting
    } else {
        RoleTrack::RustAndSystems
    }
}

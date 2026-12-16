#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use hunt_domain::{
    slugify_company, ApplicationStatus, AtsPlatform, Opportunity, OpportunityId, OpportunityKind,
    RoleTrack, SubmittedVia,
};
use sea_orm::sea_query::OnConflict;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set};
use serde::{Deserialize, Serialize};

use crate::entities::{discovered_posting, watched_company};
use crate::pii::validate_public_text;
use crate::sqlite::{now_iso_utc, SqliteStore};
use crate::StoreError;

/// ATS family tracked for a watched company or discovered posting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchAts {
    Greenhouse,
    Ashby,
    Lever,
    Workday,
    Icims,
    Oracle,
    Custom,
    Unknown,
}

impl WatchAts {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Greenhouse => "greenhouse",
            Self::Ashby => "ashby",
            Self::Lever => "lever",
            Self::Workday => "workday",
            Self::Icims => "icims",
            Self::Oracle => "oracle",
            Self::Custom => "custom",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "greenhouse" => Ok(Self::Greenhouse),
            "ashby" | "ashbyhq" => Ok(Self::Ashby),
            "lever" => Ok(Self::Lever),
            "workday" | "workday_cxs" => Ok(Self::Workday),
            "icims" => Ok(Self::Icims),
            "oracle" | "oraclecloud" | "taleo" => Ok(Self::Oracle),
            "custom" | "gem" | "smartrecruiters" | "usajobs" | "amazon" | "google" | "oxide"
            | "bamboohr" => Ok(Self::Custom),
            "" | "unknown" => Ok(Self::Unknown),
            other => Err(StoreError::InvalidWatchedCompany(format!(
                "invalid watch ATS '{other}'; expected greenhouse, ashby, lever, workday, icims, oracle, custom, or unknown"
            ))),
        }
    }

    pub fn from_domain_platform(ats: AtsPlatform) -> Self {
        match ats {
            AtsPlatform::Greenhouse => Self::Greenhouse,
            AtsPlatform::Ashby => Self::Ashby,
            AtsPlatform::Lever => Self::Lever,
            AtsPlatform::Workday => Self::Workday,
            AtsPlatform::Icims => Self::Icims,
            AtsPlatform::OracleCloud => Self::Oracle,
            AtsPlatform::Custom
            | AtsPlatform::Gem
            | AtsPlatform::SmartRecruiters
            | AtsPlatform::Usajobs
            | AtsPlatform::Amazon
            | AtsPlatform::Google
            | AtsPlatform::Oxide
            | AtsPlatform::BambooHr
            | AtsPlatform::Rippling => Self::Custom,
        }
    }

    pub fn to_domain_platform(self) -> AtsPlatform {
        match self {
            Self::Greenhouse => AtsPlatform::Greenhouse,
            Self::Ashby => AtsPlatform::Ashby,
            Self::Lever => AtsPlatform::Lever,
            Self::Workday => AtsPlatform::Workday,
            Self::Icims => AtsPlatform::Icims,
            Self::Oracle => AtsPlatform::OracleCloud,
            Self::Custom | Self::Unknown => AtsPlatform::Custom,
        }
    }

    pub fn supports_live_scan(self) -> bool {
        matches!(
            self,
            Self::Greenhouse | Self::Ashby | Self::Lever | Self::Workday
        )
    }

    fn specificity_rank(self) -> u8 {
        match self {
            Self::Greenhouse | Self::Ashby | Self::Lever | Self::Workday => 3,
            Self::Icims | Self::Oracle => 2,
            Self::Custom => 1,
            Self::Unknown => 0,
        }
    }
}

/// Priority tier for monitoring a watched company.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchPriority {
    High,
    Normal,
    Low,
}

impl WatchPriority {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Normal => "normal",
            Self::Low => "low",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "high" => Ok(Self::High),
            "" | "normal" | "medium" => Ok(Self::Normal),
            "low" => Ok(Self::Low),
            other => Err(StoreError::InvalidWatchedCompany(format!(
                "invalid watch priority '{other}'; expected high, normal, or low"
            ))),
        }
    }

    fn sort_rank(self) -> u8 {
        match self {
            Self::High => 0,
            Self::Normal => 1,
            Self::Low => 2,
        }
    }
}

/// Triage lifecycle status of a discovered posting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostingStatus {
    New,
    Queued,
    Applied,
    Dismissed,
}

impl PostingStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Queued => "queued",
            Self::Applied => "applied",
            Self::Dismissed => "dismissed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "new" => Ok(Self::New),
            "queued" => Ok(Self::Queued),
            "applied" => Ok(Self::Applied),
            "dismissed" => Ok(Self::Dismissed),
            other => Err(StoreError::InvalidDiscoveredPosting(format!(
                "invalid posting status '{other}'; expected new, queued, applied, or dismissed"
            ))),
        }
    }
}

/// Watched employer record tracked in `watched_company`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedCompany {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub ats: WatchAts,
    pub board_token: String,
    pub careers_url: String,
    pub priority: WatchPriority,
    pub watch_enabled: bool,
    pub keyword_filter: String,
    pub notes: String,
    pub applied_count: usize,
    pub open_count: usize,
    pub new_count: usize,
    pub last_scanned_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Creation / upsert payload for `SqliteStore::upsert_watched_company`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewWatchedCompany {
    pub name: String,
    pub slug: Option<String>,
    pub ats: Option<WatchAts>,
    pub board_token: String,
    pub careers_url: String,
    pub priority: WatchPriority,
    pub watch_enabled: bool,
    pub keyword_filter: String,
    pub notes: String,
}

/// Partial update payload for `SqliteStore::update_watched_company`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedCompanyPatch {
    pub name: Option<String>,
    pub ats: Option<WatchAts>,
    pub board_token: Option<String>,
    pub careers_url: Option<String>,
    pub priority: Option<WatchPriority>,
    pub watch_enabled: Option<bool>,
    pub keyword_filter: Option<String>,
    pub notes: Option<String>,
}

/// Discovered posting record tracked in `discovered_posting`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPosting {
    pub id: String,
    pub company_id: String,
    pub company_name: String,
    pub company_slug: String,
    pub req_id: String,
    pub title: String,
    pub location: String,
    pub remote_eligible: bool,
    pub url: String,
    pub ats: WatchAts,
    pub status: PostingStatus,
    pub first_seen_at: String,
    pub last_seen_at: String,
}

/// Fetched posting input passed into `SqliteStore::ingest_discovered_postings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpsertDiscoveredPosting {
    pub req_id: String,
    pub title: String,
    pub location: String,
    pub remote_eligible: bool,
    pub url: String,
    pub ats: WatchAts,
}

/// Aggregate watchlist counters returned by `GET /api/watchlist`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchlistSummary {
    pub total_companies: usize,
    pub enabled_companies: usize,
    pub high_priority: usize,
    pub total_applied: usize,
    pub total_open: usize,
    pub total_new: usize,
    pub companies_with_new: usize,
}

/// Result of syncing `watched_company` & `discovered_posting` from tracked `opportunities`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchlistSyncReport {
    pub companies_synced: usize,
    pub companies_created: usize,
    pub companies_updated: usize,
    pub postings_marked_applied: usize,
}

/// Result of diff-ingesting a scanned batch of postings for one watched company.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchlistIngestReport {
    pub company_id: String,
    pub company_name: String,
    pub fetched_count: usize,
    pub new_count: usize,
    pub already_applied_count: usize,
    pub existing_count: usize,
    pub open_count: usize,
    pub total_new_for_company: usize,
}

/// Infers `(WatchAts, board_token, normalized_careers_url)` from a posting or careers URL.
/// Single owning rule shared by `sync_watchlist_from_applications`, `upsert_watched_company`, and CLI/UI.
pub fn infer_ats_and_board_token(
    raw_url: &str,
    ats_hint: Option<WatchAts>,
) -> (WatchAts, String, String) {
    let trimmed = raw_url.trim();
    if let Some((host, path, query)) = parse_http_url_parts(trimmed) {
        let host_lower = host.to_ascii_lowercase();
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();

        // Greenhouse: job-boards.greenhouse.io/<slug>/..., boards.greenhouse.io/<slug>/...,
        // boards-api.greenhouse.io/v1/boards/<slug>/..., or embed/job_app?for=<slug>
        if host_lower.ends_with("greenhouse.io") {
            if let Some(token) = query_param(&query, "for").filter(|s| !s.is_empty()) {
                return (
                    WatchAts::Greenhouse,
                    token.clone(),
                    format!("https://job-boards.greenhouse.io/{token}"),
                );
            }
            if host_lower == "boards-api.greenhouse.io"
                && segments.len() >= 3
                && segments[0] == "v1"
                && segments[1] == "boards"
            {
                let token = segments[2].to_owned();
                return (
                    WatchAts::Greenhouse,
                    token.clone(),
                    format!("https://job-boards.greenhouse.io/{token}"),
                );
            }
            if let Some(first) = segments.first() {
                if !matches!(*first, "embed" | "v1") {
                    let token = (*first).to_owned();
                    return (
                        WatchAts::Greenhouse,
                        token.clone(),
                        format!("https://job-boards.greenhouse.io/{token}"),
                    );
                }
            }
            return (WatchAts::Greenhouse, String::new(), trimmed.to_owned());
        }

        // Ashby: jobs.ashbyhq.com/<slug>/... or api.ashbyhq.com/posting-api/job-board/<slug>
        if host_lower.ends_with("ashbyhq.com") {
            if host_lower == "api.ashbyhq.com"
                && segments.len() >= 3
                && segments[0] == "posting-api"
                && segments[1] == "job-board"
            {
                let token = segments[2].to_owned();
                return (
                    WatchAts::Ashby,
                    token.clone(),
                    format!("https://jobs.ashbyhq.com/{token}"),
                );
            }
            if let Some(first) = segments.first() {
                let token = (*first).to_owned();
                return (
                    WatchAts::Ashby,
                    token.clone(),
                    format!("https://jobs.ashbyhq.com/{token}"),
                );
            }
            return (WatchAts::Ashby, String::new(), trimmed.to_owned());
        }

        // Lever: jobs.lever.co/<slug>/... or api.lever.co/v0/postings/<slug>
        if host_lower.ends_with("lever.co") {
            if host_lower == "api.lever.co"
                && segments.len() >= 3
                && segments[0] == "v0"
                && segments[1] == "postings"
            {
                let token = segments[2].to_owned();
                return (
                    WatchAts::Lever,
                    token.clone(),
                    format!("https://jobs.lever.co/{token}"),
                );
            }
            if let Some(first) = segments.first() {
                let token = (*first).to_owned();
                return (
                    WatchAts::Lever,
                    token.clone(),
                    format!("https://jobs.lever.co/{token}"),
                );
            }
            return (WatchAts::Lever, String::new(), trimmed.to_owned());
        }

        // Workday: https://<tenant>.wd<N>.myworkdayjobs.com/[en-US/]<site>/...
        if host_lower.ends_with("myworkdayjobs.com") || host_lower.ends_with("myworkday.com") {
            let host_parts: Vec<&str> = host_lower.split('.').collect();
            let tenant = host_parts.first().copied().unwrap_or("");
            let site = if segments.len() >= 3 && segments[0] == "wday" && segments[1] == "cxs" {
                segments.get(3).copied().unwrap_or("")
            } else {
                segments
                    .iter()
                    .copied()
                    .find(|seg| !is_locale_segment(seg))
                    .unwrap_or("")
            };
            if !tenant.is_empty() && !site.is_empty() {
                let token = format!("{tenant}/{site}");
                let careers = format!("https://{host_lower}/{site}");
                return (WatchAts::Workday, token, careers);
            }
            return (
                WatchAts::Workday,
                tenant.to_owned(),
                format!("https://{host_lower}"),
            );
        }

        if host_lower.ends_with("icims.com") {
            return (
                WatchAts::Icims,
                host_lower.clone(),
                format!("https://{host_lower}"),
            );
        }

        if host_lower.ends_with("oraclecloud.com") || host_lower.ends_with("taleo.net") {
            return (
                WatchAts::Oracle,
                host_lower.clone(),
                format!("https://{host_lower}"),
            );
        }

        let ats = ats_hint.unwrap_or(WatchAts::Custom);
        return (ats, String::new(), trimmed.to_owned());
    }

    (
        ats_hint.unwrap_or(WatchAts::Unknown),
        String::new(),
        String::new(),
    )
}

fn parse_http_url_parts(raw: &str) -> Option<(String, String, String)> {
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))?;
    let (before_frag, _) = rest.split_once('#').unwrap_or((rest, ""));
    let (authority_and_path, query) = before_frag.split_once('?').unwrap_or((before_frag, ""));
    let (host_port, path) = match authority_and_path.find('/') {
        Some(idx) => (&authority_and_path[..idx], &authority_and_path[idx..]),
        None => (authority_and_path, ""),
    };
    let host = host_port.split(':').next().unwrap_or("").trim();
    if host.is_empty() {
        return None;
    }
    Some((host.to_owned(), path.to_owned(), query.to_owned()))
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k.eq_ignore_ascii_case(key) {
                return Some(v.trim().to_owned());
            }
        }
    }
    None
}

fn is_locale_segment(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    bytes.len() == 5
        && bytes[0].is_ascii_alphabetic()
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b'-'
        && bytes[3].is_ascii_alphabetic()
        && bytes[4].is_ascii_alphabetic()
}

fn validate_safe_optional_url(raw: &str) -> Result<String, StoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        Ok(trimmed.to_owned())
    } else {
        Err(StoreError::InvalidWatchedCompany(format!(
            "careers_url must start with http:// or https://, got '{trimmed}'"
        )))
    }
}

fn normalize_req_key(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

fn sanitize_id_part(raw: &str) -> String {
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
        if out.len() >= 48 {
            break;
        }
    }
    out.trim_matches('-').to_owned()
}

fn posting_row_id(company_slug: &str, req_id: &str) -> String {
    let req_part = sanitize_id_part(req_id);
    if req_part.is_empty() {
        format!("post-{company_slug}-unknown")
    } else {
        format!("post-{company_slug}-{req_part}")
    }
}

fn decode_watched_company(row: watched_company::Model) -> Result<WatchedCompany, StoreError> {
    Ok(WatchedCompany {
        id: row.id,
        name: row.name,
        slug: row.slug,
        ats: WatchAts::parse(&row.ats).unwrap_or(WatchAts::Unknown),
        board_token: row.board_token,
        careers_url: row.careers_url,
        priority: WatchPriority::parse(&row.priority).unwrap_or(WatchPriority::Normal),
        watch_enabled: row.watch_enabled != 0,
        keyword_filter: row.keyword_filter,
        notes: row.notes,
        applied_count: usize::try_from(row.applied_count.max(0)).unwrap_or(0),
        open_count: usize::try_from(row.open_count.max(0)).unwrap_or(0),
        new_count: usize::try_from(row.new_count.max(0)).unwrap_or(0),
        last_scanned_at: row.last_scanned_at,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn decode_discovered_posting(
    row: discovered_posting::Model,
    company_name: String,
    company_slug: String,
) -> DiscoveredPosting {
    DiscoveredPosting {
        id: row.id,
        company_id: row.company_id,
        company_name,
        company_slug,
        req_id: row.req_id,
        title: row.title,
        location: row.location,
        remote_eligible: row.remote_eligible != 0,
        url: row.url,
        ats: WatchAts::parse(&row.ats).unwrap_or(WatchAts::Unknown),
        status: PostingStatus::parse(&row.status).unwrap_or(PostingStatus::New),
        first_seen_at: row.first_seen_at,
        last_seen_at: row.last_seen_at,
    }
}

fn is_applied_opportunity_status(status: ApplicationStatus) -> bool {
    matches!(
        status,
        ApplicationStatus::Submitted
            | ApplicationStatus::Interview
            | ApplicationStatus::PriorActive
            | ApplicationStatus::Declined
    )
}

impl SqliteStore {
    /// Lists all watched companies ordered by `new_count DESC`, priority (`high > normal > low`),
    /// `applied_count DESC`, then alphabetical name.
    pub fn list_watched_companies(&self) -> Result<Vec<WatchedCompany>, StoreError> {
        let rows = self.run(
            watched_company::Entity::find()
                .order_by_asc(watched_company::Column::Name)
                .all(&self.db),
        )?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(decode_watched_company(row)?);
        }
        out.sort_by(|a, b| {
            b.new_count
                .cmp(&a.new_count)
                .then_with(|| a.priority.sort_rank().cmp(&b.priority.sort_rank()))
                .then_with(|| b.applied_count.cmp(&a.applied_count))
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
        });
        Ok(out)
    }

    /// Loads one watched company by `id`.
    pub fn get_watched_company(&self, id: &str) -> Result<WatchedCompany, StoreError> {
        let found = self.run(watched_company::Entity::find_by_id(id).one(&self.db))?;
        match found {
            Some(row) => decode_watched_company(row),
            None => Err(StoreError::WatchedCompanyNotFound(id.to_owned())),
        }
    }

    /// Creates or updates a watched company keyed cleanly by normalized `slug`.
    pub fn upsert_watched_company(
        &mut self,
        input: &NewWatchedCompany,
    ) -> Result<WatchedCompany, StoreError> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(StoreError::InvalidWatchedCompany(
                "company name cannot be empty".to_owned(),
            ));
        }
        validate_public_text("watched_company.name", name)?;
        validate_public_text("watched_company.notes", &input.notes)?;
        validate_public_text("watched_company.keyword_filter", &input.keyword_filter)?;
        let validated_url = validate_safe_optional_url(&input.careers_url)?;

        let slug = match input
            .slug
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => slugify_company(raw)?.as_str().to_owned(),
            None => slugify_company(name)?.as_str().to_owned(),
        };

        let (inferred_ats, inferred_token, inferred_url) =
            infer_ats_and_board_token(&validated_url, input.ats);
        let ats = match input.ats {
            Some(explicit) if explicit != WatchAts::Unknown => explicit,
            _ => inferred_ats,
        };
        let board_token = if input.board_token.trim().is_empty() {
            inferred_token
        } else {
            input.board_token.trim().to_owned()
        };
        let careers_url = if validated_url.is_empty() {
            inferred_url
        } else {
            validated_url
        };

        let now = now_iso_utc();
        let id = format!("watch-{slug}");
        let notes = input.notes.trim().to_owned();
        let keyword_filter = input.keyword_filter.trim().to_owned();
        let watch_enabled = i32::from(input.watch_enabled);

        let saved_id = self.run(async {
            let existing = watched_company::Entity::find()
                .filter(watched_company::Column::Slug.eq(&slug))
                .one(&self.db)
                .await?;
            if let Some(prev) = existing {
                let prev_id = prev.id.clone();
                let mut active: watched_company::ActiveModel = prev.into();
                active.name = Set(name.to_owned());
                active.ats = Set(ats.as_str().to_owned());
                active.board_token = Set(board_token);
                active.careers_url = Set(careers_url);
                active.priority = Set(input.priority.as_str().to_owned());
                active.watch_enabled = Set(watch_enabled);
                active.keyword_filter = Set(keyword_filter);
                active.notes = Set(notes);
                active.updated_at = Set(now);
                watched_company::Entity::update(active)
                    .exec(&self.db)
                    .await?;
                Ok::<_, StoreError>(prev_id)
            } else {
                let model = watched_company::ActiveModel {
                    id: Set(id.clone()),
                    name: Set(name.to_owned()),
                    slug: Set(slug),
                    ats: Set(ats.as_str().to_owned()),
                    board_token: Set(board_token),
                    careers_url: Set(careers_url),
                    priority: Set(input.priority.as_str().to_owned()),
                    watch_enabled: Set(watch_enabled),
                    keyword_filter: Set(keyword_filter),
                    notes: Set(notes),
                    applied_count: Set(0),
                    open_count: Set(0),
                    new_count: Set(0),
                    last_scanned_at: Set(None),
                    created_at: Set(now.clone()),
                    updated_at: Set(now),
                };
                watched_company::Entity::insert(model)
                    .exec(&self.db)
                    .await?;
                Ok(id)
            }
        })?;

        self.get_watched_company(&saved_id)
    }

    /// Partially updates a watched company (`watch_enabled`, `priority`, `keyword_filter`, `notes`, ATS config).
    pub fn update_watched_company(
        &mut self,
        id: &str,
        patch: &WatchedCompanyPatch,
    ) -> Result<WatchedCompany, StoreError> {
        let existing = self
            .run(watched_company::Entity::find_by_id(id).one(&self.db))?
            .ok_or_else(|| StoreError::WatchedCompanyNotFound(id.to_owned()))?;

        if let Some(name) = &patch.name {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(StoreError::InvalidWatchedCompany(
                    "company name cannot be empty".to_owned(),
                ));
            }
            validate_public_text("watched_company.name", trimmed)?;
        }
        if let Some(notes) = &patch.notes {
            validate_public_text("watched_company.notes", notes)?;
        }
        if let Some(kw) = &patch.keyword_filter {
            validate_public_text("watched_company.keyword_filter", kw)?;
        }
        let validated_url = match &patch.careers_url {
            Some(url) => Some(validate_safe_optional_url(url)?),
            None => None,
        };

        let mut active: watched_company::ActiveModel = existing.into();
        if let Some(name) = &patch.name {
            active.name = Set(name.trim().to_owned());
        }
        if let Some(ats) = patch.ats {
            active.ats = Set(ats.as_str().to_owned());
        }
        if let Some(token) = &patch.board_token {
            active.board_token = Set(token.trim().to_owned());
        }
        if let Some(url) = validated_url {
            if patch.ats.is_none() && patch.board_token.is_none() && !url.is_empty() {
                let (inferred_ats, inferred_token, _) = infer_ats_and_board_token(&url, None);
                if inferred_ats != WatchAts::Unknown {
                    active.ats = Set(inferred_ats.as_str().to_owned());
                }
                if !inferred_token.is_empty() {
                    active.board_token = Set(inferred_token);
                }
            }
            active.careers_url = Set(url);
        }
        if let Some(priority) = patch.priority {
            active.priority = Set(priority.as_str().to_owned());
        }
        if let Some(enabled) = patch.watch_enabled {
            active.watch_enabled = Set(i32::from(enabled));
        }
        if let Some(kw) = &patch.keyword_filter {
            active.keyword_filter = Set(kw.trim().to_owned());
        }
        if let Some(notes) = &patch.notes {
            active.notes = Set(notes.trim().to_owned());
        }
        active.updated_at = Set(now_iso_utc());

        self.run(watched_company::Entity::update(active).exec(&self.db))?;
        self.get_watched_company(id)
    }

    /// Deletes a watched company and cascades removal of its `discovered_posting` rows.
    pub fn delete_watched_company(&mut self, id: &str) -> Result<(), StoreError> {
        let deleted = self.run(watched_company::Entity::delete_by_id(id).exec(&self.db))?;
        if deleted.rows_affected == 0 {
            return Err(StoreError::WatchedCompanyNotFound(id.to_owned()));
        }
        Ok(())
    }

    /// Lists discovered postings optionally filtered by `company_id` and/or `status`,
    /// ordered `new` first then `last_seen_at DESC`.
    pub fn list_discovered_postings(
        &self,
        company_id: Option<&str>,
        status: Option<PostingStatus>,
    ) -> Result<Vec<DiscoveredPosting>, StoreError> {
        let companies = self.run(watched_company::Entity::find().all(&self.db))?;
        let company_map: BTreeMap<String, (String, String)> = companies
            .into_iter()
            .map(|c| (c.id, (c.name, c.slug)))
            .collect();

        let mut query = discovered_posting::Entity::find();
        if let Some(cid) = company_id {
            query = query.filter(discovered_posting::Column::CompanyId.eq(cid));
        }
        if let Some(st) = status {
            query = query.filter(discovered_posting::Column::Status.eq(st.as_str()));
        }

        let rows = self.run(
            query
                .order_by_desc(discovered_posting::Column::FirstSeenAt)
                .order_by_asc(discovered_posting::Column::Title)
                .all(&self.db),
        )?;

        let mut out: Vec<DiscoveredPosting> = rows
            .into_iter()
            .map(|row| {
                let (cname, cslug) = company_map
                    .get(&row.company_id)
                    .cloned()
                    .unwrap_or_else(|| (row.company_id.clone(), row.company_id.clone()));
                decode_discovered_posting(row, cname, cslug)
            })
            .collect();

        out.sort_by(|a, b| {
            let ra = match a.status {
                PostingStatus::New => 0_u8,
                PostingStatus::Queued => 1,
                PostingStatus::Applied => 2,
                PostingStatus::Dismissed => 3,
            };
            let rb = match b.status {
                PostingStatus::New => 0_u8,
                PostingStatus::Queued => 1,
                PostingStatus::Applied => 2,
                PostingStatus::Dismissed => 3,
            };
            ra.cmp(&rb)
                .then_with(|| b.first_seen_at.cmp(&a.first_seen_at))
                .then_with(|| a.company_name.cmp(&b.company_name))
                .then_with(|| a.title.cmp(&b.title))
        });
        Ok(out)
    }

    /// Loads one discovered posting by `id`.
    pub fn get_discovered_posting(&self, id: &str) -> Result<DiscoveredPosting, StoreError> {
        let row = self
            .run(discovered_posting::Entity::find_by_id(id).one(&self.db))?
            .ok_or_else(|| StoreError::DiscoveredPostingNotFound(id.to_owned()))?;
        let company =
            self.run(watched_company::Entity::find_by_id(&row.company_id).one(&self.db))?;
        let (cname, cslug) = company
            .map(|c| (c.name, c.slug))
            .unwrap_or_else(|| (row.company_id.clone(), row.company_id.clone()));
        Ok(decode_discovered_posting(row, cname, cslug))
    }

    /// Updates a discovered posting's status (`new|queued|applied|dismissed`) and recomputes
    /// parent `watched_company` counters.
    pub fn update_discovered_posting_status(
        &mut self,
        id: &str,
        status: PostingStatus,
    ) -> Result<DiscoveredPosting, StoreError> {
        let row = self
            .run(discovered_posting::Entity::find_by_id(id).one(&self.db))?
            .ok_or_else(|| StoreError::DiscoveredPostingNotFound(id.to_owned()))?;
        let company_id = row.company_id.clone();

        let mut active: discovered_posting::ActiveModel = row.into();
        active.status = Set(status.as_str().to_owned());
        active.last_seen_at = Set(now_iso_utc());
        self.run(discovered_posting::Entity::update(active).exec(&self.db))?;
        self.recompute_watched_company_counts(&company_id)?;
        self.get_discovered_posting(id)
    }

    /// 1-click promotes a discovered posting into `opportunities` with `status = queued`
    /// and marks the posting `status = queued`.
    pub fn promote_discovered_posting_to_opportunity(
        &mut self,
        posting_id: &str,
    ) -> Result<(DiscoveredPosting, Opportunity), StoreError> {
        let posting = self.get_discovered_posting(posting_id)?;
        let company = self.get_watched_company(&posting.company_id)?;
        let company_slug = slugify_company(&company.slug)?;

        let req_part = sanitize_id_part(&posting.req_id);
        let raw_opp_id = if req_part.is_empty() {
            format!(
                "{}-{}",
                company_slug.as_str(),
                sanitize_id_part(&posting.title)
            )
        } else {
            format!("{}-{req_part}", company_slug.as_str())
        };
        let opp_id = OpportunityId::parse(&raw_opp_id)?;

        let opportunity = Opportunity {
            id: opp_id.clone(),
            company_slug,
            company_name: company.name.clone(),
            role: posting.title.clone(),
            req_id: posting.req_id.clone(),
            ats: posting.ats.to_domain_platform(),
            track: infer_track_from_title(&posting.title),
            kind: OpportunityKind::FullTime {
                level: None,
                compensation_range: None,
            },
            location: if posting.location.trim().is_empty() {
                "United States".to_owned()
            } else {
                posting.location.clone()
            },
            remote_eligible: posting.remote_eligible,
            resume: String::new(),
            url: posting.url.clone(),
            wave: "watchlist".to_owned(),
            status: ApplicationStatus::Queued,
            applied_date: None,
            submitted_via: SubmittedVia::Pending,
            notes: format!("Promoted from Company Watchlist ({})", company.name),
        };

        self.upsert_opportunity(&opportunity)?;
        let updated_posting =
            self.update_discovered_posting_status(posting_id, PostingStatus::Queued)?;
        let saved_opp = self.get_opportunity(&opp_id)?;
        Ok((updated_posting, saved_opp))
    }

    /// Diffs a freshly scanned batch of postings for one watched company against BOTH existing
    /// `opportunities` (`req_id` / URL) and previously seen `discovered_posting` rows.
    pub fn ingest_discovered_postings(
        &mut self,
        company_id: &str,
        postings: &[UpsertDiscoveredPosting],
        scanned_at: &str,
    ) -> Result<WatchlistIngestReport, StoreError> {
        let company = self.get_watched_company(company_id)?;
        let opportunities = self.list_opportunities()?;

        let mut applied_reqs: BTreeSet<String> = BTreeSet::new();
        let mut queued_reqs: BTreeSet<String> = BTreeSet::new();
        let mut applied_urls: BTreeSet<String> = BTreeSet::new();
        for opp in &opportunities {
            let same_company = opp.company_slug.as_str() == company.slug;
            if !opp.req_id.trim().is_empty() && same_company {
                let key = normalize_req_key(&opp.req_id);
                if is_applied_opportunity_status(opp.status) {
                    applied_reqs.insert(key);
                } else {
                    queued_reqs.insert(key);
                }
            }
            let url_norm = opp.url.trim().to_ascii_lowercase();
            if !url_norm.is_empty() && same_company && is_applied_opportunity_status(opp.status) {
                applied_urls.insert(url_norm);
            }
        }

        let existing_rows = self.run(
            discovered_posting::Entity::find()
                .filter(discovered_posting::Column::CompanyId.eq(company_id))
                .all(&self.db),
        )?;
        let existing_by_req: BTreeMap<String, discovered_posting::Model> = existing_rows
            .into_iter()
            .map(|r| (normalize_req_key(&r.req_id), r))
            .collect();

        let ts = if scanned_at.trim().is_empty() {
            now_iso_utc()
        } else {
            scanned_at.trim().to_owned()
        };

        let mut seen_in_batch: BTreeSet<String> = BTreeSet::new();
        let mut new_count = 0_usize;
        let mut already_applied_count = 0_usize;
        let mut existing_count = 0_usize;

        for item in postings {
            let req_id = item.req_id.trim();
            let title = item.title.trim();
            if req_id.is_empty() || title.is_empty() {
                continue;
            }
            let req_key = normalize_req_key(req_id);
            if !seen_in_batch.insert(req_key.clone()) {
                continue;
            }
            let url_norm = item.url.trim().to_ascii_lowercase();
            let is_applied = applied_reqs.contains(&req_key)
                || (!url_norm.is_empty() && applied_urls.contains(&url_norm));
            let is_queued = !is_applied && queued_reqs.contains(&req_key);

            if let Some(prev) = existing_by_req.get(&req_key) {
                existing_count += 1;
                let prev_status = PostingStatus::parse(&prev.status).unwrap_or(PostingStatus::New);
                let next_status = if is_applied {
                    already_applied_count += 1;
                    PostingStatus::Applied
                } else if is_queued && prev_status == PostingStatus::New {
                    PostingStatus::Queued
                } else {
                    prev_status
                };
                let mut active: discovered_posting::ActiveModel = prev.clone().into();
                active.title = Set(title.to_owned());
                active.location = Set(item.location.trim().to_owned());
                active.remote_eligible = Set(i32::from(item.remote_eligible));
                active.url = Set(item.url.trim().to_owned());
                active.ats = Set(item.ats.as_str().to_owned());
                active.status = Set(next_status.as_str().to_owned());
                active.last_seen_at = Set(ts.clone());
                self.run(discovered_posting::Entity::update(active).exec(&self.db))?;
            } else {
                let status = if is_applied {
                    already_applied_count += 1;
                    PostingStatus::Applied
                } else if is_queued {
                    PostingStatus::Queued
                } else {
                    new_count += 1;
                    PostingStatus::New
                };
                let id = posting_row_id(&company.slug, req_id);
                let model = discovered_posting::ActiveModel {
                    id: Set(id),
                    company_id: Set(company_id.to_owned()),
                    req_id: Set(req_id.to_owned()),
                    title: Set(title.to_owned()),
                    location: Set(item.location.trim().to_owned()),
                    remote_eligible: Set(i32::from(item.remote_eligible)),
                    url: Set(item.url.trim().to_owned()),
                    ats: Set(item.ats.as_str().to_owned()),
                    status: Set(status.as_str().to_owned()),
                    first_seen_at: Set(ts.clone()),
                    last_seen_at: Set(ts.clone()),
                };
                let on_conflict = OnConflict::columns([
                    discovered_posting::Column::CompanyId,
                    discovered_posting::Column::ReqId,
                ])
                .update_columns([
                    discovered_posting::Column::Title,
                    discovered_posting::Column::Location,
                    discovered_posting::Column::RemoteEligible,
                    discovered_posting::Column::Url,
                    discovered_posting::Column::Ats,
                    discovered_posting::Column::Status,
                    discovered_posting::Column::LastSeenAt,
                ])
                .to_owned();
                self.run(
                    discovered_posting::Entity::insert(model)
                        .on_conflict(on_conflict)
                        .exec(&self.db),
                )?;
            }
        }

        let open_count = seen_in_batch.len();
        self.recompute_watched_company_after_scan(company_id, open_count, &ts)?;
        let refreshed = self.get_watched_company(company_id)?;

        Ok(WatchlistIngestReport {
            company_id: company.id,
            company_name: company.name,
            fetched_count: seen_in_batch.len(),
            new_count,
            already_applied_count,
            existing_count,
            open_count: refreshed.open_count,
            total_new_for_company: refreshed.new_count,
        })
    }

    /// Inspects all existing `opportunities`, infers `ats` + `board_token` + `careers_url` from each
    /// URL, upserts into `watched_company` with accurate `applied_count`, and marks any matching
    /// `discovered_posting` whose `req_id` is already in `opportunities` as `applied`.
    pub fn sync_watchlist_from_applications(&mut self) -> Result<WatchlistSyncReport, StoreError> {
        let opportunities = self.list_opportunities()?;
        let now = now_iso_utc();

        struct Agg {
            name: String,
            ats: WatchAts,
            board_token: String,
            careers_url: String,
            applied_count: usize,
            has_interview: bool,
            req_ids: BTreeSet<String>,
        }

        let mut grouped: BTreeMap<String, Agg> = BTreeMap::new();
        for opp in &opportunities {
            let slug = opp.company_slug.as_str().to_owned();
            let domain_ats = WatchAts::from_domain_platform(opp.ats);
            let (inferred_ats, inferred_token, inferred_url) =
                infer_ats_and_board_token(&opp.url, Some(domain_ats));
            let is_applied = is_applied_opportunity_status(opp.status);
            let is_interview = matches!(opp.status, ApplicationStatus::Interview);

            let entry = grouped.entry(slug).or_insert_with(|| Agg {
                name: opp.company_name.clone(),
                ats: inferred_ats,
                board_token: inferred_token.clone(),
                careers_url: inferred_url.clone(),
                applied_count: 0,
                has_interview: false,
                req_ids: BTreeSet::new(),
            });

            if is_applied {
                entry.applied_count += 1;
            }
            if is_interview {
                entry.has_interview = true;
            }
            if !opp.req_id.trim().is_empty() {
                entry.req_ids.insert(normalize_req_key(&opp.req_id));
            }

            let candidate_better = inferred_ats.specificity_rank() > entry.ats.specificity_rank()
                || (inferred_ats == entry.ats
                    && entry.board_token.is_empty()
                    && !inferred_token.is_empty())
                || (entry.careers_url.is_empty() && !inferred_url.is_empty());
            if candidate_better {
                entry.ats = inferred_ats;
                if !inferred_token.is_empty() {
                    entry.board_token = inferred_token;
                }
                if !inferred_url.is_empty() {
                    entry.careers_url = inferred_url;
                }
            }
        }

        let mut report = WatchlistSyncReport::default();

        for (slug, agg) in &grouped {
            let existing = self.run(
                watched_company::Entity::find()
                    .filter(watched_company::Column::Slug.eq(slug))
                    .one(&self.db),
            )?;

            let company_id = if let Some(prev) = existing {
                report.companies_updated += 1;
                let prev_id = prev.id.clone();
                let prev_ats = WatchAts::parse(&prev.ats).unwrap_or(WatchAts::Unknown);
                let next_ats = if agg.ats.specificity_rank() > prev_ats.specificity_rank() {
                    agg.ats
                } else {
                    prev_ats
                };
                let next_token = if prev.board_token.trim().is_empty() {
                    agg.board_token.clone()
                } else {
                    prev.board_token.clone()
                };
                let next_url = if prev.careers_url.trim().is_empty() {
                    agg.careers_url.clone()
                } else {
                    prev.careers_url.clone()
                };
                let mut active: watched_company::ActiveModel = prev.into();
                active.ats = Set(next_ats.as_str().to_owned());
                active.board_token = Set(next_token);
                active.careers_url = Set(next_url);
                active.applied_count = Set(i64::try_from(agg.applied_count).unwrap_or(i64::MAX));
                active.updated_at = Set(now.clone());
                self.run(watched_company::Entity::update(active).exec(&self.db))?;
                prev_id
            } else {
                report.companies_created += 1;
                let id = format!("watch-{slug}");
                let priority = if agg.has_interview {
                    WatchPriority::High
                } else {
                    WatchPriority::Normal
                };
                let model = watched_company::ActiveModel {
                    id: Set(id.clone()),
                    name: Set(agg.name.clone()),
                    slug: Set(slug.clone()),
                    ats: Set(agg.ats.as_str().to_owned()),
                    board_token: Set(agg.board_token.clone()),
                    careers_url: Set(agg.careers_url.clone()),
                    priority: Set(priority.as_str().to_owned()),
                    watch_enabled: Set(1),
                    keyword_filter: Set(String::new()),
                    notes: Set(String::new()),
                    applied_count: Set(i64::try_from(agg.applied_count).unwrap_or(i64::MAX)),
                    open_count: Set(0),
                    new_count: Set(0),
                    last_scanned_at: Set(None),
                    created_at: Set(now.clone()),
                    updated_at: Set(now.clone()),
                };
                self.run(watched_company::Entity::insert(model).exec(&self.db))?;
                id
            };

            report.companies_synced += 1;

            if !agg.req_ids.is_empty() {
                let postings = self.run(
                    discovered_posting::Entity::find()
                        .filter(discovered_posting::Column::CompanyId.eq(&company_id))
                        .all(&self.db),
                )?;
                let mut touched = false;
                for p in postings {
                    let req_key = normalize_req_key(&p.req_id);
                    if agg.req_ids.contains(&req_key) && p.status != PostingStatus::Applied.as_str()
                    {
                        let mut active: discovered_posting::ActiveModel = p.into();
                        active.status = Set(PostingStatus::Applied.as_str().to_owned());
                        active.last_seen_at = Set(now.clone());
                        self.run(discovered_posting::Entity::update(active).exec(&self.db))?;
                        report.postings_marked_applied += 1;
                        touched = true;
                    }
                }
                if touched {
                    self.recompute_watched_company_counts(&company_id)?;
                }
            }
        }

        Ok(report)
    }

    /// Computes aggregate counts across all watched companies.
    pub fn watchlist_summary(&self) -> Result<WatchlistSummary, StoreError> {
        let companies = self.list_watched_companies()?;
        let mut summary = WatchlistSummary {
            total_companies: companies.len(),
            ..WatchlistSummary::default()
        };
        for c in &companies {
            if c.watch_enabled {
                summary.enabled_companies += 1;
            }
            if c.priority == WatchPriority::High {
                summary.high_priority += 1;
            }
            summary.total_applied += c.applied_count;
            summary.total_open += c.open_count;
            summary.total_new += c.new_count;
            if c.new_count > 0 {
                summary.companies_with_new += 1;
            }
        }
        Ok(summary)
    }

    fn recompute_watched_company_counts(&self, company_id: &str) -> Result<(), StoreError> {
        let Some(company) =
            self.run(watched_company::Entity::find_by_id(company_id).one(&self.db))?
        else {
            return Ok(());
        };
        let postings = self.run(
            discovered_posting::Entity::find()
                .filter(discovered_posting::Column::CompanyId.eq(company_id))
                .all(&self.db),
        )?;
        let new_count = postings
            .iter()
            .filter(|p| p.status == PostingStatus::New.as_str())
            .count();
        let open_count = postings
            .iter()
            .filter(|p| p.status != PostingStatus::Dismissed.as_str())
            .count();

        let mut active: watched_company::ActiveModel = company.into();
        active.new_count = Set(i64::try_from(new_count).unwrap_or(i64::MAX));
        active.open_count = Set(i64::try_from(open_count).unwrap_or(i64::MAX));
        active.updated_at = Set(now_iso_utc());
        self.run(watched_company::Entity::update(active).exec(&self.db))?;
        Ok(())
    }

    fn recompute_watched_company_after_scan(
        &self,
        company_id: &str,
        scanned_open_count: usize,
        scanned_at: &str,
    ) -> Result<(), StoreError> {
        let Some(company) =
            self.run(watched_company::Entity::find_by_id(company_id).one(&self.db))?
        else {
            return Ok(());
        };
        let postings = self.run(
            discovered_posting::Entity::find()
                .filter(discovered_posting::Column::CompanyId.eq(company_id))
                .all(&self.db),
        )?;
        let new_count = postings
            .iter()
            .filter(|p| p.status == PostingStatus::New.as_str())
            .count();

        let mut active: watched_company::ActiveModel = company.into();
        active.new_count = Set(i64::try_from(new_count).unwrap_or(i64::MAX));
        active.open_count = Set(i64::try_from(scanned_open_count).unwrap_or(i64::MAX));
        active.last_scanned_at = Set(Some(scanned_at.to_owned()));
        active.updated_at = Set(scanned_at.to_owned());
        self.run(watched_company::Entity::update(active).exec(&self.db))?;
        Ok(())
    }
}

fn infer_track_from_title(title: &str) -> RoleTrack {
    let lower = title.to_ascii_lowercase();
    if lower.contains("cuda")
        || lower.contains("gpu")
        || lower.contains("kernel")
        || lower.contains("silicon")
        || lower.contains("graphics")
        || lower.contains("vulkan")
        || lower.contains("shader")
    {
        RoleTrack::GpuAndSilicon
    } else if lower.contains("agent")
        || lower.contains("llm")
        || lower.contains("machine learning")
        || lower.contains(" ml ")
        || lower.contains("ai ")
    {
        RoleTrack::AiAgentsAndMl
    } else if lower.contains("health")
        || lower.contains("clinical")
        || lower.contains("bio")
        || lower.contains("genom")
    {
        RoleTrack::HealthcareAndGenomics
    } else if lower.contains("observability")
        || lower.contains("kubernetes")
        || lower.contains("cloud")
        || lower.contains("sre")
        || lower.contains("devops")
    {
        RoleTrack::CloudAndObservability
    } else if lower.contains("quant")
        || lower.contains("trading")
        || lower.contains("fintech")
        || lower.contains("finance")
    {
        RoleTrack::FinanceAndFintech
    } else if lower.contains("frontend") || lower.contains("full-stack") || lower.contains("web") {
        RoleTrack::UnionAndWeb
    } else {
        RoleTrack::RustAndSystems
    }
}

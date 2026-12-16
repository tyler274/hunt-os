#![forbid(unsafe_code)]

use std::env;
use std::fmt;
use std::thread;
use std::time::Duration;

use hunt_domain::{slugify_company, AtsPlatform, CompanySlug, DomainError};
use serde_json::{json, Value};
use thiserror::Error;

const DEFAULT_USER_AGENT: &str = "hunt-os/0.1 (+public-read-only-job-discovery)";
const DEFAULT_TIMEOUT_SECS: u64 = 20;
const DEFAULT_MAX_RETRIES: u8 = 3;
const WORKDAY_MAX_PAGE_SIZE: u16 = 20;
const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

/// Typed ATS connector classification supported by HuntOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AtsProvider {
    WorkdayCxs,
    Greenhouse,
    Ashby,
    Lever,
    Gem,
    Icims,
    SmartRecruiters,
    Usajobs,
    AmazonJobs,
    GoogleCareers,
    Oxide,
    BambooHr,
    Custom,
}

impl AtsProvider {
    /// Returns `true` when the provider exposes an unauthenticated or public API-key read-only listings endpoint.
    pub fn supports_public_readonly_api(self) -> bool {
        matches!(
            self,
            Self::WorkdayCxs
                | Self::Greenhouse
                | Self::Ashby
                | Self::Lever
                | Self::SmartRecruiters
                | Self::Usajobs
        )
    }

    /// Returns `true` when submission commonly requires human verification (CAPTCHA, email code, or SSO).
    pub fn requires_human_submit_gate(self) -> bool {
        !matches!(self, Self::WorkdayCxs | Self::Gem)
    }

    /// Maps an ATS connector provider into the canonical `hunt-domain` platform enum.
    pub fn to_domain_platform(self) -> AtsPlatform {
        match self {
            Self::WorkdayCxs => AtsPlatform::Workday,
            Self::Greenhouse => AtsPlatform::Greenhouse,
            Self::Ashby => AtsPlatform::Ashby,
            Self::Lever => AtsPlatform::Lever,
            Self::Gem => AtsPlatform::Gem,
            Self::Icims => AtsPlatform::Icims,
            Self::SmartRecruiters => AtsPlatform::SmartRecruiters,
            Self::Usajobs => AtsPlatform::Usajobs,
            Self::AmazonJobs => AtsPlatform::Amazon,
            Self::GoogleCareers => AtsPlatform::Google,
            Self::Oxide => AtsPlatform::Oxide,
            Self::BambooHr => AtsPlatform::BambooHr,
            Self::Custom => AtsPlatform::Custom,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkdayCxs => "workday",
            Self::Greenhouse => "greenhouse",
            Self::Ashby => "ashby",
            Self::Lever => "lever",
            Self::Gem => "gem",
            Self::Icims => "icims",
            Self::SmartRecruiters => "smartrecruiters",
            Self::Usajobs => "usajobs",
            Self::AmazonJobs => "amazon",
            Self::GoogleCareers => "google",
            Self::Oxide => "oxide",
            Self::BambooHr => "bamboohr",
            Self::Custom => "custom",
        }
    }
}

/// Typed errors produced by ATS endpoint construction, transport, and response parsing.
#[derive(Debug, Error)]
pub enum AtsError {
    #[error("invalid ATS target parameter '{field}': {reason}")]
    InvalidTarget { field: &'static str, reason: String },
    #[error("only HTTPS endpoints are permitted, got {url:?}")]
    InsecureUrl { url: String },
    #[error("HTTP transport failed for {method} {url}: {message}")]
    Transport {
        method: &'static str,
        url: String,
        message: String,
    },
    #[error("HTTP {status} returned by {method} {url}")]
    HttpStatus {
        method: &'static str,
        url: String,
        status: u16,
    },
    #[error("malformed {provider} JSON payload: {reason}")]
    MalformedResponse {
        provider: &'static str,
        reason: String,
    },
    #[error("JSON parse failed for {method} {url}: {source}")]
    JsonParse {
        method: &'static str,
        url: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("domain validation error: {0}")]
    Domain(#[from] DomainError),
}

/// Read-only HTTP transport abstraction enabling deterministic offline fixture tests
/// alongside real TLS requests via `UreqTransport`.
pub trait HttpTransport {
    fn get_json(&self, url: &str, headers: &[(&str, &str)]) -> Result<Value, AtsError>;

    fn post_json(
        &self,
        url: &str,
        body: &Value,
        headers: &[(&str, &str)],
    ) -> Result<Value, AtsError>;

    fn head_status(&self, url: &str) -> Result<u16, AtsError>;
}

/// Real TLS HTTP transport backed by `ureq` (Rustls) with polite retry/backoff on 429/503.
#[derive(Debug, Clone)]
pub struct UreqTransport {
    timeout: Duration,
    max_retries: u8,
    user_agent: String,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqTransport {
    pub fn new() -> Self {
        Self {
            timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECS),
            max_retries: DEFAULT_MAX_RETRIES,
            user_agent: DEFAULT_USER_AGENT.to_owned(),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn build_agent(&self) -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(self.timeout))
            .http_status_as_error(false)
            .build()
            .into()
    }

    fn require_https(url: &str) -> Result<(), AtsError> {
        if !url.starts_with("https://") || url.len() <= "https://".len() {
            return Err(AtsError::InsecureUrl {
                url: url.to_owned(),
            });
        }
        Ok(())
    }

    fn backoff_duration(attempt: u8) -> Duration {
        let secs = 1_u64.checked_shl(u32::from(attempt)).unwrap_or(16).min(16);
        Duration::from_secs(secs)
    }

    fn throttle_delay<B>(response: &ureq::http::Response<B>, attempt: u8) -> Duration {
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok());
        retry_delay(retry_after, attempt)
    }

    fn has_header(headers: &[(&str, &str)], needle: &str) -> bool {
        headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(needle))
    }
}

impl HttpTransport for UreqTransport {
    fn get_json(&self, url: &str, headers: &[(&str, &str)]) -> Result<Value, AtsError> {
        Self::require_https(url)?;
        let agent = self.build_agent();

        for attempt in 0..=self.max_retries {
            let mut req = agent.get(url).header("Accept", "application/json");
            if !Self::has_header(headers, "User-Agent") {
                req = req.header("User-Agent", &self.user_agent);
            }
            for &(name, value) in headers {
                req = req.header(name, value);
            }

            let response = match req.call() {
                Ok(resp) => resp,
                Err(err) if attempt < self.max_retries => {
                    let _ = err;
                    thread::sleep(Self::backoff_duration(attempt));
                    continue;
                }
                Err(err) => {
                    return Err(AtsError::Transport {
                        method: "GET",
                        url: url.to_owned(),
                        message: err.to_string(),
                    });
                }
            };

            let status = response.status().as_u16();
            if matches!(status, 429 | 503) && attempt < self.max_retries {
                thread::sleep(Self::throttle_delay(&response, attempt));
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(AtsError::HttpStatus {
                    method: "GET",
                    url: url.to_owned(),
                    status,
                });
            }

            let body = response
                .into_body()
                .with_config()
                .limit(MAX_RESPONSE_BYTES)
                .read_to_string()
                .map_err(|err| AtsError::Transport {
                    method: "GET",
                    url: url.to_owned(),
                    message: err.to_string(),
                })?;

            return serde_json::from_str(&body).map_err(|source| AtsError::JsonParse {
                method: "GET",
                url: url.to_owned(),
                source,
            });
        }

        Err(AtsError::Transport {
            method: "GET",
            url: url.to_owned(),
            message: "exhausted retries".to_owned(),
        })
    }

    fn post_json(
        &self,
        url: &str,
        body: &Value,
        headers: &[(&str, &str)],
    ) -> Result<Value, AtsError> {
        Self::require_https(url)?;
        let agent = self.build_agent();
        let encoded = serde_json::to_string(body).map_err(|source| AtsError::JsonParse {
            method: "POST",
            url: url.to_owned(),
            source,
        })?;

        for attempt in 0..=self.max_retries {
            let mut req = agent
                .post(url)
                .header("Accept", "application/json")
                .header("Content-Type", "application/json");
            if !Self::has_header(headers, "User-Agent") {
                req = req.header("User-Agent", &self.user_agent);
            }
            for &(name, value) in headers {
                req = req.header(name, value);
            }

            let response = match req.send(encoded.as_str()) {
                Ok(resp) => resp,
                Err(err) if attempt < self.max_retries => {
                    let _ = err;
                    thread::sleep(Self::backoff_duration(attempt));
                    continue;
                }
                Err(err) => {
                    return Err(AtsError::Transport {
                        method: "POST",
                        url: url.to_owned(),
                        message: err.to_string(),
                    });
                }
            };

            let status = response.status().as_u16();
            if matches!(status, 429 | 503) && attempt < self.max_retries {
                thread::sleep(Self::throttle_delay(&response, attempt));
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(AtsError::HttpStatus {
                    method: "POST",
                    url: url.to_owned(),
                    status,
                });
            }

            let text = response
                .into_body()
                .with_config()
                .limit(MAX_RESPONSE_BYTES)
                .read_to_string()
                .map_err(|err| AtsError::Transport {
                    method: "POST",
                    url: url.to_owned(),
                    message: err.to_string(),
                })?;

            return serde_json::from_str(&text).map_err(|source| AtsError::JsonParse {
                method: "POST",
                url: url.to_owned(),
                source,
            });
        }

        Err(AtsError::Transport {
            method: "POST",
            url: url.to_owned(),
            message: "exhausted retries".to_owned(),
        })
    }

    fn head_status(&self, url: &str) -> Result<u16, AtsError> {
        Self::require_https(url)?;
        let agent = self.build_agent();
        let resp = agent
            .head(url)
            .header("User-Agent", &self.user_agent)
            .call()
            .map_err(|err| AtsError::Transport {
                method: "HEAD",
                url: url.to_owned(),
                message: err.to_string(),
            })?;
        let status = resp.status().as_u16();
        if status == 405 {
            let get_resp = agent
                .get(url)
                .header("User-Agent", &self.user_agent)
                .call()
                .map_err(|err| AtsError::Transport {
                    method: "GET",
                    url: url.to_owned(),
                    message: err.to_string(),
                })?;
            return Ok(get_resp.status().as_u16());
        }
        Ok(status)
    }
}

/// Longest server-requested pause honored before a retry.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// Delay before retrying a throttled request: the server's `Retry-After` seconds (capped at
/// `MAX_RETRY_AFTER`) when present, else exponential backoff of 1s, 2s, 4s… up to 16s.
pub fn retry_delay(retry_after: Option<&str>, attempt: u8) -> Duration {
    retry_after
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .map(|secs| Duration::from_secs(secs).min(MAX_RETRY_AFTER))
        .unwrap_or_else(|| UreqTransport::backoff_duration(attempt))
}

/// Optional USAJOBS credentials read from environment (`USAJOBS_API_KEY`, `USAJOBS_USER_AGENT`).
/// `Debug` redacts the API key so credentials can never leak into logs or error messages.
#[derive(Clone, PartialEq, Eq)]
pub struct UsajobsCredentials {
    pub api_key: String,
    pub user_agent: String,
}

impl fmt::Debug for UsajobsCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UsajobsCredentials")
            .field("api_key", &"<redacted>")
            .field("user_agent", &"<redacted>")
            .finish()
    }
}

impl UsajobsCredentials {
    /// Reads optional `USAJOBS_API_KEY` and `USAJOBS_USER_AGENT` from process environment.
    pub fn from_env() -> Option<Self> {
        let api_key = env::var("USAJOBS_API_KEY").ok()?;
        let user_agent = env::var("USAJOBS_USER_AGENT").ok()?;
        let api_key = api_key.trim().to_owned();
        let user_agent = user_agent.trim().to_owned();
        if api_key.is_empty() || user_agent.is_empty() {
            return None;
        }
        Some(Self {
            api_key,
            user_agent,
        })
    }
}

/// Typed discovery target identifying one of the 6 public ATS endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryTarget {
    Greenhouse {
        board: String,
    },
    Ashby {
        board: String,
    },
    Lever {
        board: String,
    },
    WorkdayCxs {
        tenant: String,
        wd: String,
        site: String,
        search_text: String,
        limit: u16,
        offset: u32,
    },
    SmartRecruiters {
        board: String,
        query: Option<String>,
        limit: u16,
        offset: u32,
    },
    Usajobs {
        query: String,
        location: Option<String>,
        results_per_page: u16,
    },
}

impl DiscoveryTarget {
    pub fn provider(&self) -> AtsProvider {
        match self {
            Self::Greenhouse { .. } => AtsProvider::Greenhouse,
            Self::Ashby { .. } => AtsProvider::Ashby,
            Self::Lever { .. } => AtsProvider::Lever,
            Self::WorkdayCxs { .. } => AtsProvider::WorkdayCxs,
            Self::SmartRecruiters { .. } => AtsProvider::SmartRecruiters,
            Self::Usajobs { .. } => AtsProvider::Usajobs,
        }
    }

    /// Builds the validated canonical HTTPS endpoint URL for this target.
    pub fn endpoint_url(&self) -> Result<String, AtsError> {
        match self {
            Self::Greenhouse { board } => {
                let board = validate_segment("board", board)?;
                Ok(format!(
                    "https://boards-api.greenhouse.io/v1/boards/{board}/jobs?content=true"
                ))
            }
            Self::Ashby { board } => {
                let board = validate_ashby_board(board)?;
                let encoded = percent_encode_path_segment(&board);
                Ok(format!(
                    "https://api.ashbyhq.com/posting-api/job-board/{encoded}"
                ))
            }
            Self::Lever { board } => {
                let board = validate_segment("board", board)?;
                Ok(format!(
                    "https://api.lever.co/v0/postings/{board}?mode=json"
                ))
            }
            Self::WorkdayCxs {
                tenant, wd, site, ..
            } => {
                let tenant = validate_segment("tenant", tenant)?;
                let wd = validate_workday_cluster(wd)?;
                let site = validate_segment("site", site)?;
                Ok(format!(
                    "https://{tenant}.{wd}.myworkdayjobs.com/wday/cxs/{tenant}/{site}/jobs"
                ))
            }
            Self::SmartRecruiters {
                board,
                query,
                limit,
                offset,
            } => {
                let board = validate_segment("board", board)?;
                let mut url = format!(
                    "https://api.smartrecruiters.com/v1/companies/{board}/postings?limit={}&offset={}",
                    (*limit).clamp(1, 100),
                    offset
                );
                if let Some(q) = query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    url.push_str("&q=");
                    url.push_str(&percent_encode_query(q));
                }
                Ok(url)
            }
            Self::Usajobs {
                query,
                location,
                results_per_page,
            } => {
                let q = query.trim();
                if q.is_empty() {
                    return Err(AtsError::InvalidTarget {
                        field: "query",
                        reason: "USAJOBS keyword query cannot be empty".to_owned(),
                    });
                }
                let mut url = format!(
                    "https://data.usajobs.gov/api/search?Keyword={}&ResultsPerPage={}",
                    percent_encode_query(q),
                    (*results_per_page).clamp(1, 100)
                );
                if let Some(loc) = location.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    url.push_str("&LocationName=");
                    url.push_str(&percent_encode_query(loc));
                }
                Ok(url)
            }
        }
    }

    /// Parses a Workday board descriptor of the form `tenant:wd5:SiteName` (used by CLI).
    pub fn parse_workday_board(
        board_spec: &str,
        search_text: String,
        limit: u16,
    ) -> Result<Self, AtsError> {
        let parts: Vec<&str> = board_spec.split(':').collect();
        if parts.len() != 3 {
            return Err(AtsError::InvalidTarget {
                field: "board",
                reason: "workday board must have format '<tenant>:<wdN>:<site>' (e.g. 'nvidia:wd5:NVIDIAExternalCareerSite')".to_owned(),
            });
        }
        let tenant = validate_segment("tenant", parts[0])?;
        let wd = validate_workday_cluster(parts[1])?;
        let site = validate_segment("site", parts[2])?;
        Ok(Self::WorkdayCxs {
            tenant,
            wd,
            site,
            search_text,
            limit: limit.clamp(1, WORKDAY_MAX_PAGE_SIZE),
            offset: 0,
        })
    }
}

/// Normalized raw job posting extracted from a public ATS API response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPosting {
    pub provider: AtsProvider,
    pub company_name: String,
    pub company_slug: CompanySlug,
    pub req_id: String,
    pub source_id: String,
    pub title: String,
    pub location: String,
    pub remote_eligible: bool,
    pub department: String,
    pub compensation: Option<String>,
    pub url: String,
    pub posted_at: String,
    pub description_text: String,
}

/// Executes the read-only fetch + typed parser for a `DiscoveryTarget`.
pub fn fetch_raw_postings(
    transport: &dyn HttpTransport,
    target: &DiscoveryTarget,
) -> Result<(String, Vec<RawPosting>), AtsError> {
    let url = target.endpoint_url()?;
    match target {
        DiscoveryTarget::Greenhouse { board } => {
            let payload = transport.get_json(&url, &[])?;
            let postings = parse_greenhouse_payload(board, &payload)?;
            Ok((url, postings))
        }
        DiscoveryTarget::Ashby { board } => {
            let payload = transport.get_json(&url, &[])?;
            let postings = parse_ashby_payload(board, &payload)?;
            Ok((url, postings))
        }
        DiscoveryTarget::Lever { board } => {
            let payload = transport.get_json(&url, &[])?;
            let postings = parse_lever_payload(board, &payload)?;
            Ok((url, postings))
        }
        DiscoveryTarget::WorkdayCxs {
            tenant,
            wd,
            site,
            search_text,
            limit,
            offset,
        } => {
            let body = json!({
                "appliedFacets": {},
                "limit": (*limit).clamp(1, WORKDAY_MAX_PAGE_SIZE),
                "offset": offset,
                "searchText": search_text,
            });
            let payload = transport.post_json(&url, &body, &[])?;
            let postings = parse_workday_payload(tenant, wd, site, &payload)?;
            Ok((url, postings))
        }
        DiscoveryTarget::SmartRecruiters { board, .. } => {
            let payload = transport.get_json(&url, &[])?;
            let postings = parse_smartrecruiters_payload(board, &payload)?;
            Ok((url, postings))
        }
        DiscoveryTarget::Usajobs { .. } => {
            let creds = UsajobsCredentials::from_env();
            let mut headers: Vec<(&str, &str)> = Vec::new();
            if let Some(ref c) = creds {
                headers.push(("Authorization-Key", c.api_key.as_str()));
                headers.push(("User-Agent", c.user_agent.as_str()));
            }
            let payload = transport.get_json(&url, &headers)?;
            let postings = parse_usajobs_payload(&payload)?;
            Ok((url, postings))
        }
    }
}

pub fn parse_greenhouse_payload(board: &str, payload: &Value) -> Result<Vec<RawPosting>, AtsError> {
    let jobs = payload
        .get("jobs")
        .and_then(Value::as_array)
        .ok_or_else(|| AtsError::MalformedResponse {
            provider: "greenhouse",
            reason: "missing 'jobs' array".to_owned(),
        })?;

    let company_slug = slugify_company(board)?;
    let company_name = title_case_board(board);
    let mut out = Vec::with_capacity(jobs.len());

    for item in jobs {
        let source_id = value_to_id_string(item.get("id"));
        let req_id = non_empty_str(item.get("requisition_id")).unwrap_or_else(|| source_id.clone());
        let title = non_empty_str(item.get("title")).unwrap_or_default();
        if req_id.is_empty() || title.is_empty() {
            continue;
        }
        let location = item
            .get("location")
            .and_then(|loc| loc.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let departments: Vec<&str> = item
            .get("departments")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|d| d.get("name").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let url = non_empty_str(item.get("absolute_url")).unwrap_or_else(|| {
            format!("https://job-boards.greenhouse.io/{board}/jobs/{source_id}")
        });
        let posted_at = non_empty_str(item.get("updated_at")).unwrap_or_default();
        let content_raw = non_empty_str(item.get("content")).unwrap_or_default();
        let description_text = strip_html_tags(&content_raw);
        let remote_eligible = infer_remote(&location, &title, &description_text);

        out.push(RawPosting {
            provider: AtsProvider::Greenhouse,
            company_name: company_name.clone(),
            company_slug: company_slug.clone(),
            req_id,
            source_id,
            title,
            location,
            remote_eligible,
            department: departments.join(", "),
            compensation: None,
            url,
            posted_at,
            description_text,
        });
    }

    Ok(out)
}

pub fn parse_ashby_payload(board: &str, payload: &Value) -> Result<Vec<RawPosting>, AtsError> {
    let jobs = payload
        .get("jobs")
        .and_then(Value::as_array)
        .ok_or_else(|| AtsError::MalformedResponse {
            provider: "ashby",
            reason: "missing 'jobs' array".to_owned(),
        })?;

    let company_slug = slugify_company(board)?;
    let company_name = title_case_board(board);
    let mut out = Vec::with_capacity(jobs.len());

    for item in jobs {
        let source_id = non_empty_str(item.get("id")).unwrap_or_default();
        let title = non_empty_str(item.get("title")).unwrap_or_default();
        if source_id.is_empty() || title.is_empty() {
            continue;
        }
        let mut locations: Vec<String> = Vec::new();
        if let Some(primary) = non_empty_str(item.get("location")) {
            locations.push(primary);
        }
        if let Some(secondary) = item.get("secondaryLocations").and_then(Value::as_array) {
            for loc in secondary {
                if let Some(name) = non_empty_str(loc.get("location")) {
                    if !locations.contains(&name) {
                        locations.push(name);
                    }
                }
            }
        }
        let location = locations.join("; ");
        let is_remote_flag = item
            .get("isRemote")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let url = non_empty_str(item.get("jobUrl"))
            .or_else(|| non_empty_str(item.get("applyUrl")))
            .unwrap_or_else(|| {
                format!(
                    "https://jobs.ashbyhq.com/{}/{source_id}",
                    percent_encode_path_segment(board)
                )
            });
        let department = non_empty_str(item.get("department"))
            .or_else(|| non_empty_str(item.get("team")))
            .unwrap_or_default();
        let posted_at = non_empty_str(item.get("publishedAt")).unwrap_or_default();
        let compensation = item
            .get("compensation")
            .and_then(|c| non_empty_str(c.get("compensationTierSummary")));
        let description_text = non_empty_str(item.get("descriptionPlain"))
            .or_else(|| {
                non_empty_str(item.get("descriptionHtml")).map(|html| strip_html_tags(&html))
            })
            .unwrap_or_default();
        let remote_eligible = is_remote_flag || infer_remote(&location, &title, &description_text);

        out.push(RawPosting {
            provider: AtsProvider::Ashby,
            company_name: company_name.clone(),
            company_slug: company_slug.clone(),
            req_id: source_id.clone(),
            source_id,
            title,
            location,
            remote_eligible,
            department,
            compensation,
            url,
            posted_at,
            description_text,
        });
    }

    Ok(out)
}

pub fn parse_lever_payload(board: &str, payload: &Value) -> Result<Vec<RawPosting>, AtsError> {
    let jobs = payload
        .as_array()
        .ok_or_else(|| AtsError::MalformedResponse {
            provider: "lever",
            reason: "expected top-level JSON array of postings".to_owned(),
        })?;

    let company_slug = slugify_company(board)?;
    let company_name = title_case_board(board);
    let mut out = Vec::with_capacity(jobs.len());

    for item in jobs {
        let source_id = non_empty_str(item.get("id")).unwrap_or_default();
        let title = non_empty_str(item.get("text")).unwrap_or_default();
        if source_id.is_empty() || title.is_empty() {
            continue;
        }
        let categories = item.get("categories");
        let location = categories
            .and_then(|c| non_empty_str(c.get("location")))
            .unwrap_or_default();
        let department = categories
            .and_then(|c| {
                non_empty_str(c.get("team")).or_else(|| non_empty_str(c.get("department")))
            })
            .unwrap_or_default();
        let workplace_type = non_empty_str(item.get("workplaceType")).unwrap_or_default();
        let url = non_empty_str(item.get("hostedUrl"))
            .or_else(|| non_empty_str(item.get("applyUrl")))
            .unwrap_or_else(|| format!("https://jobs.lever.co/{board}/{source_id}"));
        let posted_at = item
            .get("createdAt")
            .and_then(Value::as_i64)
            .map(|ms| ms.to_string())
            .unwrap_or_default();
        let compensation = item.get("salaryRange").and_then(|sr| {
            let min = sr.get("min").and_then(Value::as_u64)?;
            let max = sr.get("max").and_then(Value::as_u64)?;
            let cur = non_empty_str(sr.get("currency")).unwrap_or_else(|| "USD".to_owned());
            Some(format!("{cur} {min}-{max}"))
        });
        let description_text = non_empty_str(item.get("descriptionPlain"))
            .or_else(|| non_empty_str(item.get("description")).map(|h| strip_html_tags(&h)))
            .unwrap_or_default();
        let remote_eligible = workplace_type.eq_ignore_ascii_case("remote")
            || infer_remote(&location, &title, &description_text);

        out.push(RawPosting {
            provider: AtsProvider::Lever,
            company_name: company_name.clone(),
            company_slug: company_slug.clone(),
            req_id: source_id.clone(),
            source_id,
            title,
            location,
            remote_eligible,
            department,
            compensation,
            url,
            posted_at,
            description_text,
        });
    }

    Ok(out)
}

pub fn parse_workday_payload(
    tenant: &str,
    wd: &str,
    site: &str,
    payload: &Value,
) -> Result<Vec<RawPosting>, AtsError> {
    let jobs = payload
        .get("jobPostings")
        .and_then(Value::as_array)
        .ok_or_else(|| AtsError::MalformedResponse {
            provider: "workday",
            reason: "missing 'jobPostings' array".to_owned(),
        })?;

    let company_slug = slugify_company(tenant)?;
    let company_name = title_case_board(tenant);
    let mut out = Vec::with_capacity(jobs.len());

    for item in jobs {
        let title = non_empty_str(item.get("title")).unwrap_or_default();
        let external_path = non_empty_str(item.get("externalPath")).unwrap_or_default();
        let bullet_req = item
            .get("bulletFields")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let req_id = bullet_req.unwrap_or_else(|| {
            external_path
                .trim_end_matches('/')
                .rsplit('_')
                .next()
                .unwrap_or("")
                .to_owned()
        });
        if title.is_empty() || req_id.is_empty() {
            continue;
        }
        let location = non_empty_str(item.get("locationsText")).unwrap_or_default();
        let posted_at = non_empty_str(item.get("postedOn")).unwrap_or_default();
        let url = if external_path.is_empty() {
            format!("https://{tenant}.{wd}.myworkdayjobs.com/{site}")
        } else {
            format!("https://{tenant}.{wd}.myworkdayjobs.com/{site}{external_path}")
        };
        let remote_eligible = infer_remote(&location, &title, "");

        out.push(RawPosting {
            provider: AtsProvider::WorkdayCxs,
            company_name: company_name.clone(),
            company_slug: company_slug.clone(),
            req_id,
            source_id: external_path,
            title,
            location,
            remote_eligible,
            department: String::new(),
            compensation: None,
            url,
            posted_at,
            description_text: String::new(),
        });
    }

    Ok(out)
}

pub fn parse_smartrecruiters_payload(
    board: &str,
    payload: &Value,
) -> Result<Vec<RawPosting>, AtsError> {
    let jobs = payload
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| AtsError::MalformedResponse {
            provider: "smartrecruiters",
            reason: "missing 'content' array".to_owned(),
        })?;

    let company_slug = slugify_company(board)?;
    let company_name = title_case_board(board);
    let mut out = Vec::with_capacity(jobs.len());

    for item in jobs {
        let source_id = value_to_id_string(item.get("id"));
        let req_id = non_empty_str(item.get("refNumber")).unwrap_or_else(|| source_id.clone());
        let title = non_empty_str(item.get("name")).unwrap_or_default();
        if req_id.is_empty() || title.is_empty() {
            continue;
        }
        let loc_obj = item.get("location");
        let location = format_smartrecruiters_location(loc_obj);
        let remote_flag = loc_obj
            .and_then(|l| l.get("remote"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let department = item
            .get("department")
            .and_then(|d| non_empty_str(d.get("label")))
            .unwrap_or_default();
        let posted_at = non_empty_str(item.get("releasedDate")).unwrap_or_default();
        let url = format!("https://jobs.smartrecruiters.com/{board}/{source_id}");
        let remote_eligible = remote_flag || infer_remote(&location, &title, "");

        out.push(RawPosting {
            provider: AtsProvider::SmartRecruiters,
            company_name: company_name.clone(),
            company_slug: company_slug.clone(),
            req_id,
            source_id,
            title,
            location,
            remote_eligible,
            department,
            compensation: None,
            url,
            posted_at,
            description_text: String::new(),
        });
    }

    Ok(out)
}

pub fn parse_usajobs_payload(payload: &Value) -> Result<Vec<RawPosting>, AtsError> {
    let items = payload
        .get("SearchResult")
        .and_then(|sr| sr.get("SearchResultItems"))
        .and_then(Value::as_array)
        .ok_or_else(|| AtsError::MalformedResponse {
            provider: "usajobs",
            reason: "missing 'SearchResult.SearchResultItems' array".to_owned(),
        })?;

    let mut out = Vec::with_capacity(items.len());

    for item in items {
        let source_id = non_empty_str(item.get("MatchedObjectId")).unwrap_or_default();
        let Some(desc) = item.get("MatchedObjectDescriptor") else {
            continue;
        };
        let req_id = non_empty_str(desc.get("PositionID")).unwrap_or_else(|| source_id.clone());
        let title = non_empty_str(desc.get("PositionTitle")).unwrap_or_default();
        if req_id.is_empty() || title.is_empty() {
            continue;
        }
        let org = non_empty_str(desc.get("OrganizationName"))
            .or_else(|| non_empty_str(desc.get("DepartmentName")))
            .unwrap_or_else(|| "US Federal Government".to_owned());
        let company_slug = slugify_company(&org)?;
        let location = non_empty_str(desc.get("PositionLocationDisplay")).unwrap_or_default();
        let url = non_empty_str(desc.get("PositionURI"))
            .or_else(|| {
                desc.get("ApplyURI")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("https://www.usajobs.gov/job/{source_id}"));
        let department = non_empty_str(desc.get("DepartmentName")).unwrap_or_default();
        let posted_at = non_empty_str(desc.get("PublicationStartDate")).unwrap_or_default();
        let compensation = desc
            .get("PositionRemuneration")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|rem| {
                let min = non_empty_str(rem.get("MinimumRange"))?;
                let max = non_empty_str(rem.get("MaximumRange"))?;
                let interval =
                    non_empty_str(rem.get("RateIntervalCode")).unwrap_or_else(|| "PA".to_owned());
                Some(format!("${min}-${max} ({interval})"))
            });
        let details = desc.get("UserArea").and_then(|ua| ua.get("Details"));
        let description_text = details
            .and_then(|d| non_empty_str(d.get("JobSummary")))
            .unwrap_or_default();
        let telework = details
            .and_then(|d| d.get("TeleworkEligible"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let remote_eligible = telework || infer_remote(&location, &title, &description_text);

        out.push(RawPosting {
            provider: AtsProvider::Usajobs,
            company_name: org,
            company_slug,
            req_id,
            source_id,
            title,
            location,
            remote_eligible,
            department,
            compensation,
            url,
            posted_at,
            description_text,
        });
    }

    Ok(out)
}

fn format_smartrecruiters_location(loc: Option<&Value>) -> String {
    let Some(loc) = loc else {
        return String::new();
    };
    let mut parts = Vec::new();
    for key in ["city", "region", "country"] {
        if let Some(val) = non_empty_str(loc.get(key)) {
            parts.push(val);
        }
    }
    if loc.get("remote").and_then(Value::as_bool).unwrap_or(false) {
        parts.push("Remote".to_owned());
    }
    parts.join(", ")
}

fn validate_segment(field: &'static str, raw: &str) -> Result<String, AtsError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AtsError::InvalidTarget {
            field,
            reason: "cannot be empty".to_owned(),
        });
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(AtsError::InvalidTarget {
            field,
            reason: format!("contains disallowed characters in {trimmed:?}"),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_ashby_board(raw: &str) -> Result<String, AtsError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AtsError::InvalidTarget {
            field: "board",
            reason: "cannot be empty".to_owned(),
        });
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' '))
    {
        return Err(AtsError::InvalidTarget {
            field: "board",
            reason: format!("contains disallowed characters in {trimmed:?}"),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_workday_cluster(raw: &str) -> Result<String, AtsError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let rest = trimmed
        .strip_prefix("wd")
        .ok_or_else(|| AtsError::InvalidTarget {
            field: "wd",
            reason: format!("expected Workday cluster like 'wd1' or 'wd5', got {raw:?}"),
        })?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AtsError::InvalidTarget {
            field: "wd",
            reason: format!("expected Workday cluster like 'wd1' or 'wd5', got {raw:?}"),
        });
    }
    Ok(trimmed)
}

fn percent_encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push_str("%20");
        } else {
            out.push('%');
            out.push(hex_digit(byte >> 4));
            out.push(hex_digit(byte & 0x0f));
        }
    }
    out
}

fn percent_encode_path_segment(raw: &str) -> String {
    percent_encode_query(raw)
}

fn hex_digit(nibble: u8) -> char {
    match nibble {
        0..=9 => char::from(b'0' + nibble),
        10..=15 => char::from(b'A' + (nibble - 10)),
        _ => '0',
    }
}

fn non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn value_to_id_string(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn title_case_board(raw: &str) -> String {
    raw.split(['-', '_', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = first.to_ascii_uppercase().to_string();
                    word.push_str(chars.as_str());
                    word
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => {
                in_tag = true;
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn infer_remote(location: &str, title: &str, description: &str) -> bool {
    let loc_lower = location.to_ascii_lowercase();
    let title_lower = title.to_ascii_lowercase();
    if loc_lower.contains("remote") || title_lower.contains("remote") {
        return true;
    }
    let desc_prefix: String = description
        .chars()
        .take(500)
        .collect::<String>()
        .to_ascii_lowercase();
    desc_prefix.contains("remote-friendly") || desc_prefix.contains("fully remote")
}

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Component, Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agent_board::{board_db_path, BoardCommand, BoardStore};
use hunt_ats::{
    discover_opportunities, inspect_pdf_file, sha256_file, sha256_hex, verify_one_page_resume,
    AtsError, DiscoveryFilter, DiscoveryTarget, HttpTransport, ResumeArtifactReport,
    ResumeGateError, UreqTransport, WatchlistScanOutcome, WatchlistScanner, WatchlistTarget,
    MIN_RESUME_EXTRACTED_CHARS,
};
use hunt_comms::{generate_interview_pack, render_interview_pack_markdown, ReplyDispatcher};
use hunt_desktop::{browser_script_catalog, compile_user_script, require_http_url};
use hunt_domain::{
    slugify_company, ApplicationStatus, AtsPlatform, CalendarDate, CompanySlug, EngagementModel,
    FactGraph, FundraisingStage, MessageDirection, Opportunity, OpportunityId, OpportunityKind,
    OutreachChannel, PolicyViolation, RecruiterMessage, ReplyApprovalState, RoleTrack, SowStage,
    SubmittedVia,
};
use hunt_ledger::opportunity_search_document;
use hunt_search::{HybridIndex, SearchDocument, SearchQuery};
use hunt_store::{
    today_iso_utc, validate_no_pii, AnswerCategory, AnswerStatus, ApplyItemStatus, ApplyItemUpdate,
    ApplyMode, ApplyRunItem, ApplyRunStatus, ApplyRunWithItems, Assessment, AssessmentKind,
    AssessmentPatch, AssessmentStatus, B2bLead, B2bLeadPatch, B2bStage, B2bVertical,
    BrowserScriptFilter, CampaignClock, CandidateAnswer, CandidateAnswerPatch, DraftInput,
    FundraisingFirmPatch, FundraisingSummary, ImprovementTargetArea, NewBrowserScript,
    NewPracticeProblem, NewWatchedCompany, PostingStatus, PracticeAttempt, PracticeDifficulty,
    PracticeLanguage, PracticeTestCase, SelfImprovementProposal, SqliteStore, StoreError,
    SwarmMessage, SwarmMessageRole, TrackerApplicationRow, TrackerLedgerFile,
    UpsertDiscoveredPosting, WatchAts, WatchPriority, WatchedCompany, WatchedCompanyPatch,
};
use serde_json::{json, Value};

use crate::demo::{
    demo_discovery_catalog, demo_fact_graph, demo_resume_catalog, demo_swarm_conversations,
    demo_watchlist_scan_postings, seed_default_practice_problems_if_empty,
};
use crate::{CliError, DEFAULT_CAMPAIGN_NAME, DEFAULT_DAILY_GOAL, DEFAULT_UPDATED_AT};

static DRAFT_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static PRACTICE_RUN_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static SWARM_EVENT_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static APPLY_RUN_SEQUENCE: AtomicU64 = AtomicU64::new(1);
static APPLY_CAPABILITIES_CACHE: OnceLock<(bool, bool)> = OnceLock::new();
const APPLY_DRY_RUN_TIMEOUT: Duration = Duration::from_secs(30);
const BW_STATUS_TIMEOUT: Duration = Duration::from_secs(3);
const BW_UNLOCK_COMMAND_HINT: &str = "bw login && export BW_SESSION=\"$(bw unlock --raw)\"";
const SUPPORTED_APPLY_ATS: [&str; 5] = ["greenhouse", "ashby", "lever", "workday", "icims"];
const APPLY_STORAGE_NOTICE: &str =
    "Local-only SQLite + ~/.hunt-os/profile.local.json — never exported to public GitHub Pages";
const PRACTICE_CASE_TIMEOUT: Duration = Duration::from_secs(5);
const PRACTICE_COMPILE_TIMEOUT: Duration = Duration::from_secs(15);
const SWARM_LS_TIMEOUT: Duration = Duration::from_secs(3);
const SWARM_CHAT_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_PRACTICE_OUTPUT_BYTES: usize = 64 * 1024;

pub const DEFAULT_SERVE_PORT: u16 = 8787;
const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;
const MAX_SCREENSHOT_BODY_BYTES: usize = 10 * 1024 * 1024;
const CONNECTION_TIMEOUT_SECS: u64 = 5;
const WATCHLIST_SCAN_TIMEOUT: Duration = Duration::from_secs(12);
const WATCHLIST_SCAN_CONCURRENCY: usize = 4;
const WATCHLIST_DEFAULT_BATCH_LIMIT: usize = 15;
const WATCHLIST_MAX_BATCH_LIMIT: usize = 30;
const PRACTICE_SOLVER_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_IMAGE_BASE64_CHARS: usize = (8 * 1024 * 1024_usize).div_ceil(3) * 4 + 4096;

/// Metadata served at `GET /api/demo/info` when running in interactive `hunt demo` mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoServerInfo {
    pub demo: bool,
    pub vault_passphrase: String,
    pub recruiter_lock_company: String,
    pub cap_company: String,
    pub interview_opportunity_id: String,
}

/// Configuration for the local loopback `hunt serve` / `hunt demo` UI & JSON API server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalServerConfig {
    pub db_path: PathBuf,
    pub ui_dir: Option<PathBuf>,
    pub port: u16,
    pub daily_goal: u16,
    pub campaign_name: String,
    pub updated_at: String,
    pub demo_info: Option<DemoServerInfo>,
    pub demo_vault_path: Option<PathBuf>,
    /// Source of the campaign day for stats, policy caps and the apply gate.
    pub clock: CampaignClock,
}

impl LocalServerConfig {
    pub fn new(db_path: PathBuf, ui_dir: Option<PathBuf>, port: u16) -> Self {
        Self {
            db_path,
            ui_dir,
            port,
            daily_goal: DEFAULT_DAILY_GOAL,
            campaign_name: DEFAULT_CAMPAIGN_NAME.to_owned(),
            updated_at: DEFAULT_UPDATED_AT.to_owned(),
            demo_info: None,
            demo_vault_path: None,
            clock: CampaignClock::Live,
        }
    }
}

/// Handle to a running background loopback server started by `start_local_server`.
pub struct LocalServerHandle {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl fmt::Debug for LocalServerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalServerHandle")
            .field("addr", &self.addr)
            .field("running", &!self.shutdown.load(Ordering::SeqCst))
            .finish()
    }
}

impl LocalServerHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if !self.shutdown.swap(true, Ordering::SeqCst) {
            let _ = TcpStream::connect(self.addr);
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LocalServerHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// Starts the loopback `127.0.0.1:<port>` server in a background thread and returns its bound
/// address and clean shutdown handle (ideal for tests using `port: 0`).
pub fn start_local_server(config: LocalServerConfig) -> Result<LocalServerHandle, CliError> {
    // Validate SQLite DB opens cleanly and seed default zero-PII ATS answer templates if empty.
    let mut store = SqliteStore::open(&config.db_path)?;
    let _ = store.seed_default_candidate_answers_if_empty()?;

    let bind_addr = SocketAddr::from(([127, 0, 0, 1], config.port));
    let listener = TcpListener::bind(bind_addr).map_err(|err| {
        CliError::InvalidArgs(format!("failed to bind loopback {bind_addr}: {err}"))
    })?;
    let local_addr = listener
        .local_addr()
        .map_err(|err| CliError::InvalidArgs(format!("failed to inspect bound address: {err}")))?;

    let shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_flag = Arc::clone(&shutdown);
    let join = thread::spawn(move || {
        accept_loop(listener, &config, &shutdown_flag);
    });

    Ok(LocalServerHandle {
        addr: local_addr,
        shutdown,
        join: Some(join),
    })
}

/// Runs the loopback `127.0.0.1:<port>` server on the current thread (used by `hunt serve`).
pub fn serve_blocking(config: LocalServerConfig) -> Result<(), CliError> {
    // `SqliteStore::open` refuses a ledger migrated by a newer binary with
    // `StoreError::SchemaNewerThanBinary`, so a stale build exits here instead of serving 500s.
    let mut store = SqliteStore::open(&config.db_path)?;
    let _ = store.seed_default_candidate_answers_if_empty()?;
    let bind_addr = SocketAddr::from(([127, 0, 0, 1], config.port));
    let listener = TcpListener::bind(bind_addr).map_err(|err| {
        CliError::InvalidArgs(format!("failed to bind loopback {bind_addr}: {err}"))
    })?;
    let local_addr = listener
        .local_addr()
        .map_err(|err| CliError::InvalidArgs(format!("failed to inspect bound address: {err}")))?;

    println!(
        "HUNT SERVE: listening on http://{local_addr} (db={})",
        config.db_path.display()
    );
    let shutdown = AtomicBool::new(false);
    accept_loop(listener, &config, &shutdown);
    Ok(())
}

fn accept_loop(listener: TcpListener, config: &LocalServerConfig, shutdown: &AtomicBool) {
    for incoming in listener.incoming() {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = incoming else {
            continue;
        };
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        handle_connection(stream, config);
    }
}

struct HttpResponse {
    status_code: u16,
    reason: &'static str,
    content_type: &'static str,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(status_code: u16, reason: &'static str, payload: &Value) -> Self {
        let body = serde_json::to_vec(payload).unwrap_or_else(|_| b"{}".to_vec());
        Self {
            status_code,
            reason,
            content_type: "application/json; charset=utf-8",
            body,
        }
    }

    fn json_ok(payload: &Value) -> Self {
        Self::json(200, "OK", payload)
    }

    fn json_error(status_code: u16, reason: &'static str, message: impl Into<String>) -> Self {
        Self::json(status_code, reason, &json!({ "error": message.into() }))
    }

    fn static_bytes(content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status_code: 200,
            reason: "OK",
            content_type,
            body,
        }
    }

    fn empty(status_code: u16, reason: &'static str) -> Self {
        Self {
            status_code,
            reason,
            content_type: "text/plain; charset=utf-8",
            body: Vec::new(),
        }
    }
}

fn handle_connection(mut stream: TcpStream, config: &LocalServerConfig) {
    let timeout = Some(Duration::from_secs(CONNECTION_TIMEOUT_SECS));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let response = match read_http_request(&stream) {
        Ok(Some(req)) => route_request(&req, config),
        Ok(None) => return,
        Err(msg) => HttpResponse::json_error(400, "Bad Request", msg),
    };

    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCross-Origin-Resource-Policy: same-origin\r\nX-Frame-Options: SAMEORIGIN\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        response.status_code,
        response.reason,
        response.content_type,
        response.body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&response.body);
    let _ = stream.flush();
}

struct ParsedRequest {
    method: String,
    target: String,
    body: Vec<u8>,
}

fn read_http_request(stream: &TcpStream) -> Result<Option<ParsedRequest>, String> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    let n = reader
        .read_line(&mut request_line)
        .map_err(|err| format!("failed to read request line: {err}"))?;
    if n == 0 {
        return Ok(None);
    }

    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "missing HTTP method".to_owned())?
        .to_ascii_uppercase();
    let target = parts
        .next()
        .ok_or_else(|| "missing request target".to_owned())?
        .to_owned();

    let max_body_bytes = if method == "POST"
        && target.split_once('?').map_or(target.as_str(), |(p, _)| p)
            == "/api/practice/solve-screenshot"
    {
        MAX_SCREENSHOT_BODY_BYTES
    } else {
        MAX_REQUEST_BODY_BYTES
    };

    let mut content_length: usize = 0;
    let mut host = None;
    let mut origin = None;
    let mut json_body = false;
    loop {
        let mut header_line = String::new();
        let bytes = reader
            .read_line(&mut header_line)
            .map_err(|err| format!("failed to read header: {err}"))?;
        if bytes == 0 || header_line == "\r\n" || header_line == "\n" {
            break;
        }
        if let Some((name, value)) = header_line.split_once(':') {
            if name.eq_ignore_ascii_case("host") {
                host = Some(value.trim().to_owned());
            } else if name.eq_ignore_ascii_case("origin") {
                origin = Some(value.trim().to_owned());
            } else if name.eq_ignore_ascii_case("content-type") {
                json_body = value
                    .split(';')
                    .next()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"));
            } else if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = value
                    .trim()
                    .parse::<usize>()
                    .map_err(|err| format!("invalid Content-Length: {err}"))?;
                if content_length > max_body_bytes {
                    return Err("request body exceeds maximum allowed size".to_owned());
                }
            }
        }
    }

    let path = target.split('?').next().unwrap_or_default();
    let resume_studio = matches!(path, "/api/resumes/compile" | "/api/resumes/tailor")
        || path.starts_with("/api/resumes/pdf/");
    let fundraising = path == "/api/fundraising" || path.starts_with("/api/fundraising/");
    if resume_studio || fundraising {
        let port = stream.local_addr().map_err(|e| e.to_string())?.port();
        let host = host.unwrap_or_default();
        let writes = if fundraising {
            method != "GET"
        } else {
            method == "POST"
        };
        if (host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}"))
            || origin.is_some_and(|s| s != format!("http://{host}"))
            || (writes && !json_body)
        {
            return Err(if fundraising {
                "Fundraising requires same-origin loopback requests and JSON writes".into()
            } else {
                "Resume Studio requires same-origin loopback requests and JSON posts".into()
            });
        }
    }
    let mut body = vec![0_u8; content_length];
    if content_length > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|err| format!("failed to read request body: {err}"))?;
    }

    Ok(Some(ParsedRequest {
        method,
        target,
        body,
    }))
}

fn route_request(req: &ParsedRequest, config: &LocalServerConfig) -> HttpResponse {
    let (raw_path, query) = match req.target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (req.target.as_str(), None),
    };

    if req.method == "OPTIONS" && raw_path.starts_with("/api/") {
        return HttpResponse::empty(204, "No Content");
    }

    if raw_path == "/api/health" && req.method == "GET" {
        return api_health(config);
    }

    if raw_path == "/api/demo/info" && req.method == "GET" {
        return match config.demo_info.as_ref() {
            Some(info) => HttpResponse::json_ok(&json!({
                "demo": info.demo,
                "demo_mode": info.demo,
                "vaultPassphrase": info.vault_passphrase,
                "recruiterLockCompany": info.recruiter_lock_company,
                "capCompany": info.cap_company,
                "interviewOpportunityId": info.interview_opportunity_id
            })),
            None => HttpResponse::json_ok(&json!({
                "demo": false,
                "demo_mode": false
            })),
        };
    }

    if raw_path == "/data/encrypted-vault.json" && req.method == "GET" {
        if let Some(ref vault_path) = config.demo_vault_path {
            return match fs::read(vault_path) {
                Ok(bytes) => HttpResponse::static_bytes("application/json; charset=utf-8", bytes),
                Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
            };
        }
    }

    if raw_path == "/api/stats" && req.method == "GET" {
        return api_stats(config);
    }

    if raw_path == "/api/applications" && req.method == "GET" {
        return api_applications(config);
    }

    if let Some(rest) = raw_path.strip_prefix("/api/applications/") {
        if req.method == "PATCH" && !rest.is_empty() && !rest.contains('/') {
            let id_raw = percent_decode(rest);
            return api_update_application_status(config, &id_raw, &req.body);
        }
        if let Some(id_segment) = rest.strip_suffix("/status") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let id_raw = percent_decode(id_segment);
                return api_update_application_status(config, &id_raw, &req.body);
            }
        }
    }

    if raw_path == "/api/contracts" && req.method == "GET" {
        return api_contracts(config);
    }

    if raw_path == "/api/threads" && req.method == "GET" {
        return api_threads(config);
    }

    if raw_path == "/api/prep" && req.method == "GET" {
        return api_list_prep(config);
    }

    if raw_path == "/api/prep/modules" && req.method == "GET" {
        let params = parse_query_params(query.unwrap_or(""));
        let res = crate::prep_guide::handle_list_prep_modules(
            &config.db_path,
            params.get("track").map(String::as_str),
        );
        return HttpResponse::json(res.status, res.reason, &res.body);
    }

    if raw_path == "/api/prep/modules" && req.method == "POST" {
        let res = crate::prep_guide::handle_create_prep_module(&config.db_path, &req.body);
        return HttpResponse::json(res.status, res.reason, &res.body);
    }

    if let Some(rest) = raw_path.strip_prefix("/api/prep/modules/") {
        if let Some(id_segment) = rest.strip_suffix("/progress") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let module_id = percent_decode(id_segment);
                let res = crate::prep_guide::handle_record_prep_progress(
                    &config.db_path,
                    &module_id,
                    &req.body,
                );
                return HttpResponse::json(res.status, res.reason, &res.body);
            }
        }
    }

    if raw_path == "/api/work-style/sessions" && req.method == "GET" {
        let params = parse_query_params(query.unwrap_or(""));
        let res = crate::work_style::handle_list(
            &config.db_path,
            params.get("limit").map(String::as_str),
        );
        return HttpResponse::json(res.status, res.reason, &res.body);
    }

    if raw_path == "/api/work-style/sessions" && req.method == "POST" {
        let res = crate::work_style::handle_save(&config.db_path, &req.body);
        return HttpResponse::json(res.status, res.reason, &res.body);
    }

    if let Some(rest) = raw_path.strip_prefix("/api/work-style/sessions/") {
        if let Some(id_segment) = rest.strip_suffix("/report") {
            if req.method == "GET" && !id_segment.is_empty() && !id_segment.contains('/') {
                let params = parse_query_params(query.unwrap_or(""));
                let res = crate::work_style::handle_report(
                    &config.db_path,
                    &percent_decode(id_segment),
                    params.get("role").map(String::as_str),
                );
                return HttpResponse::json(res.status, res.reason, &res.body);
            }
        }
    }

    if raw_path == "/api/prep/citations" && req.method == "GET" {
        let params = parse_query_params(query.unwrap_or(""));
        let res = crate::prep_guide::handle_list_prep_citations(
            &config.db_path,
            params.get("q").map(String::as_str),
        );
        return HttpResponse::json(res.status, res.reason, &res.body);
    }

    if raw_path == "/api/guide/tools" && req.method == "GET" {
        let res = crate::prep_guide::handle_list_guide_tools();
        return HttpResponse::json(res.status, res.reason, &res.body);
    }

    if raw_path == "/api/guide/chat" && req.method == "POST" {
        let orch_dir = resolve_apply_orchestrator_dir();
        let res = crate::prep_guide::handle_guide_chat(
            &config.db_path,
            orch_dir.as_deref(),
            config.demo_info.is_some(),
            &req.body,
        );
        return HttpResponse::json(res.status, res.reason, &res.body);
    }

    if let Some(opp_segment) = raw_path.strip_prefix("/api/prep/") {
        if req.method == "GET" {
            let opp_raw = percent_decode(opp_segment);
            return api_prep(config, &opp_raw);
        }
    }

    if raw_path == "/api/policy-check" && req.method == "GET" {
        return api_policy_check(config, query.unwrap_or(""));
    }

    if raw_path == "/api/discover" && req.method == "POST" {
        return api_discover(config, &req.body);
    }

    if raw_path == "/api/opportunities/queue" && req.method == "POST" {
        return api_queue_opportunity(config, &req.body);
    }

    if raw_path == "/api/resumes" && req.method == "GET" {
        return api_list_resumes(config);
    }

    if config.demo_info.is_none() {
        if req.method == "POST"
            && matches!(raw_path, "/api/resumes/tailor" | "/api/resumes/compile")
        {
            return api_resume_studio(raw_path, &req.body);
        }
        if let Some(name) = raw_path
            .strip_prefix("/api/resumes/pdf/")
            .filter(|_| req.method == "GET")
        {
            return api_resume_pdf(&percent_decode(name));
        }
    }

    if raw_path == "/api/resumes/verify" && req.method == "POST" {
        return api_verify_resume(config, &req.body);
    }

    if raw_path == "/api/prep/generate" && req.method == "POST" {
        return api_generate_prep_pack(config, &req.body);
    }

    if raw_path == "/api/practice/problems" && req.method == "GET" {
        return api_list_practice_problems(config);
    }

    if raw_path == "/api/practice/problems" && req.method == "POST" {
        return api_create_practice_problem(config, &req.body);
    }

    if raw_path == "/api/practice/solve-screenshot" && req.method == "POST" {
        return api_solve_practice_screenshot(config, &req.body);
    }

    if raw_path == "/api/swarm/status" && req.method == "GET" {
        return api_swarm_status(config);
    }

    // Read-only view of the local agent board. The board file stays authoritative.
    if raw_path == "/api/swarm/overview" && req.method == "GET" {
        return api_swarm_overview();
    }

    if raw_path == "/api/swarm/chat" && req.method == "POST" {
        return api_swarm_chat(config, &req.body);
    }

    if raw_path == "/api/swarm/self-improve" && req.method == "POST" {
        return api_swarm_self_improve(config, &req.body);
    }

    if raw_path == "/api/answers" && req.method == "GET" {
        return api_list_answers(config, query.unwrap_or(""));
    }

    if raw_path == "/api/answers" && req.method == "POST" {
        return api_create_answer(config, &req.body);
    }

    if let Some(id_segment) = raw_path.strip_prefix("/api/answers/") {
        if !id_segment.is_empty() && !id_segment.contains('/') {
            let answer_id = percent_decode(id_segment);
            if req.method == "PATCH" {
                return api_update_answer(config, &answer_id, &req.body);
            }
            if req.method == "DELETE" {
                return api_delete_answer(config, &answer_id);
            }
        }
    }

    if raw_path == "/api/assessments" && req.method == "GET" {
        return api_list_assessments(config);
    }

    if raw_path == "/api/assessments" && req.method == "POST" {
        return api_create_assessment(config, &req.body);
    }

    if let Some(id_segment) = raw_path.strip_prefix("/api/assessments/") {
        if !id_segment.is_empty() && !id_segment.contains('/') {
            let assessment_id = percent_decode(id_segment);
            if req.method == "PATCH" {
                return api_update_assessment(config, &assessment_id, &req.body);
            }
            if req.method == "DELETE" {
                return api_delete_assessment(config, &assessment_id);
            }
        }
    }

    if raw_path == "/api/b2b-leads" && req.method == "GET" {
        return api_list_b2b_leads(config, query.unwrap_or(""));
    }

    if raw_path == "/api/b2b-leads" && req.method == "POST" {
        return api_create_b2b_lead(config, &req.body);
    }

    if let Some(rest) = raw_path.strip_prefix("/api/b2b-leads/") {
        if let Some(id_segment) = rest.strip_suffix("/draft-pitch") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let lead_id = percent_decode(id_segment);
                return api_draft_b2b_pitch(config, &lead_id, &req.body);
            }
        }
        if !rest.is_empty() && !rest.contains('/') {
            let lead_id = percent_decode(rest);
            if req.method == "PATCH" {
                return api_update_b2b_lead(config, &lead_id, &req.body);
            }
            if req.method == "DELETE" {
                return api_delete_b2b_lead(config, &lead_id);
            }
        }
    }

    if raw_path == "/api/fundraising" && req.method == "GET" {
        return api_list_fundraising(config);
    }

    if raw_path == "/api/fundraising/import" && req.method == "POST" {
        return api_import_fundraising(config, &req.body);
    }

    if let Some(rest) = raw_path.strip_prefix("/api/fundraising/firms/") {
        if let Some(id_segment) = rest.strip_suffix("/drafts") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                return api_save_fundraising_draft(config, &percent_decode(id_segment), &req.body);
            }
        }
        if req.method == "PATCH" && !rest.is_empty() && !rest.contains('/') {
            return api_update_fundraising_firm(config, &percent_decode(rest), &req.body);
        }
    }

    if raw_path == "/api/apply/runs" && req.method == "GET" {
        return api_list_apply_runs(config);
    }

    if raw_path == "/api/apply/runs" && req.method == "POST" {
        return api_create_apply_run(config, &req.body);
    }

    if raw_path == "/api/apply/queue" && req.method == "GET" {
        return api_apply_queue(config);
    }

    if raw_path == "/api/apply/review" && req.method == "POST" {
        return api_apply_review(config, &req.body);
    }

    if let Some(rest) = raw_path.strip_prefix("/api/apply/runs/") {
        if let Some(id_segment) = rest.strip_suffix("/start") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let run_id = percent_decode(id_segment);
                return api_start_apply_run(config, &run_id);
            }
        }
        if let Some(id_segment) = rest.strip_suffix("/provide-code") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let run_id = percent_decode(id_segment);
                return api_provide_apply_code(config, &run_id, &req.body);
            }
        }
        if let Some(id_segment) = rest.strip_suffix("/cancel") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let run_id = percent_decode(id_segment);
                return api_cancel_apply_run(config, &run_id);
            }
        }
    }

    if raw_path == "/api/apply/profile" && req.method == "GET" {
        return api_get_apply_profile(config);
    }

    if raw_path == "/api/apply/profile" && req.method == "PUT" {
        return api_put_apply_profile(config, &req.body);
    }

    if raw_path == "/api/apply/vault-status" && req.method == "GET" {
        return api_get_apply_vault_status(config);
    }

    if raw_path == "/api/watchlist" && req.method == "GET" {
        return api_get_watchlist(config, query.unwrap_or(""));
    }

    if raw_path == "/api/watchlist" && req.method == "POST" {
        return api_create_watched_company(config, &req.body);
    }

    if raw_path == "/api/watchlist/sync-from-apps" && req.method == "POST" {
        return api_sync_watchlist_from_apps(config);
    }

    if raw_path == "/api/watchlist/scan" && req.method == "POST" {
        return api_scan_watchlist_batch(config, &req.body);
    }

    if let Some(rest) = raw_path.strip_prefix("/api/watchlist/postings/") {
        if let Some(id_segment) = rest.strip_suffix("/queue") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let posting_id = percent_decode(id_segment);
                return api_queue_discovered_posting(config, &posting_id);
            }
        }
        if let Some(id_segment) = rest.strip_suffix("/dismiss") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let posting_id = percent_decode(id_segment);
                return api_dismiss_discovered_posting(config, &posting_id);
            }
        }
    }

    if let Some(rest) = raw_path.strip_prefix("/api/watchlist/") {
        if let Some(id_segment) = rest.strip_suffix("/scan") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let company_id = percent_decode(id_segment);
                return api_scan_watched_company(config, &company_id);
            }
        }
        if !rest.is_empty() && !rest.contains('/') {
            let company_id = percent_decode(rest);
            if req.method == "PATCH" {
                return api_update_watched_company(config, &company_id, &req.body);
            }
            if req.method == "DELETE" {
                return api_delete_watched_company(config, &company_id);
            }
        }
    }

    if raw_path == "/api/search" && req.method == "GET" {
        return api_hybrid_search(config, query.unwrap_or(""));
    }

    if let Some(rest) = raw_path.strip_prefix("/api/practice/problems/") {
        if let Some(id_segment) = rest.strip_suffix("/run") {
            if req.method == "POST" && !id_segment.is_empty() && !id_segment.contains('/') {
                let problem_id = percent_decode(id_segment);
                return api_run_practice_solution(config, &problem_id, &req.body);
            }
        }
        if let Some(id_segment) = rest.strip_suffix("/attempts") {
            if req.method == "GET" && !id_segment.is_empty() && !id_segment.contains('/') {
                let problem_id = percent_decode(id_segment);
                return api_list_practice_attempts(config, &problem_id);
            }
        }
    }

    if let Some(rest) = raw_path.strip_prefix("/api/threads/") {
        if let Some(tid_segment) = rest.strip_suffix("/approve") {
            if req.method == "POST" {
                let thread_id = percent_decode(tid_segment);
                return api_approve_thread_draft(config, &thread_id, &req.body);
            }
        }
        if let Some(tid_segment) = rest.strip_suffix("/draft-reply") {
            if req.method == "POST" {
                let thread_id = percent_decode(tid_segment);
                return api_draft_thread_reply(config, &thread_id, &req.body);
            }
        }
    }

    if raw_path == "/api/browser/scripts" && req.method == "GET" {
        return api_list_browser_scripts(config);
    }

    if raw_path == "/api/browser/scripts" && req.method == "POST" {
        return api_upsert_browser_script(config, &req.body);
    }

    if raw_path == "/api/browser/navigate" && req.method == "POST" {
        return api_browser_navigate(&req.body);
    }

    if let Some(id_segment) = raw_path.strip_prefix("/api/browser/scripts/") {
        if req.method == "DELETE" && !id_segment.is_empty() && !id_segment.contains('/') {
            return api_delete_browser_script(config, &percent_decode(id_segment));
        }
    }

    if raw_path.starts_with("/api/") {
        return HttpResponse::json_error(
            404,
            "Not Found",
            format!("unknown API route: {raw_path}"),
        );
    }

    if req.method == "GET" {
        return serve_static_asset(config, raw_path);
    }

    HttpResponse::json_error(405, "Method Not Allowed", "method not allowed")
}

/// Reports liveness together with ledger schema compatibility, so a server built before the
/// ledger's latest migration answers 503 instead of claiming health while data routes fail.
fn api_health(config: &LocalServerConfig) -> HttpResponse {
    match SqliteStore::check_schema_at(&config.db_path) {
        Ok(report) => HttpResponse::json_ok(&json!({
            "ok": true,
            "mode": "local_live",
            "schema": {
                "status": if report.is_current() { "current" } else { "pending_migrations" },
                "applied": report.applied.len(),
                "pending": report.pending,
            }
        })),
        Err(err) => {
            let schema = match &err {
                StoreError::SchemaNewerThanBinary { unknown } => json!({
                    "status": "newer_than_binary",
                    "unknown": unknown,
                }),
                _ => json!({ "status": "unavailable" }),
            };
            HttpResponse::json(
                503,
                "Service Unavailable",
                &json!({
                    "ok": false,
                    "mode": "local_live",
                    "schema": schema,
                    "error": err.to_string(),
                }),
            )
        }
    }
}

fn api_list_browser_scripts(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(store) => store,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let scripts = match store.list_browser_scripts(BrowserScriptFilter::All) {
        Ok(scripts) => scripts,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let (builtin, scripts) = browser_script_catalog(scripts);
    let builtin = match serde_json::to_value(builtin) {
        Ok(value) => value,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let scripts = match serde_json::to_value(scripts) {
        Ok(value) => value,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    HttpResponse::json_ok(&json!({
        "builtin": builtin,
        "scripts": scripts,
        "injection": "desktop-shell"
    }))
}

fn api_upsert_browser_script(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let input: NewBrowserScript = match serde_json::from_slice::<NewBrowserScript>(body) {
        Ok(input) => input.canonicalize_builtin(),
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };
    if let Err(err) = compile_user_script(input.language, &input.source) {
        return HttpResponse::json_error(400, "Bad Request", err.to_string());
    }
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(store) => store,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.upsert_browser_script(&input) {
        Ok(saved) => match serde_json::to_value(saved) {
            Ok(value) => HttpResponse::json_ok(&value),
            Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
        },
        Err(err) => browser_store_error(err),
    }
}

fn api_delete_browser_script(config: &LocalServerConfig, id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(store) => store,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.delete_browser_script(id) {
        Ok(()) => HttpResponse::json_ok(&json!({ "deleted": id })),
        Err(err) => browser_store_error(err),
    }
}

fn api_browser_navigate(body: &[u8]) -> HttpResponse {
    let payload: Value = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };
    let Some(url) = payload.get("url").and_then(Value::as_str) else {
        return HttpResponse::json_error(400, "Bad Request", "missing url");
    };
    if let Err(err) = require_http_url(url) {
        return HttpResponse::json_error(400, "Bad Request", err.to_string());
    }
    HttpResponse::json_error(
        409,
        "Conflict",
        "script injection runs in the HuntOS desktop shell (`hunt-desktop --ui`); this session has no embedded webview",
    )
}

fn browser_store_error(err: StoreError) -> HttpResponse {
    match err {
        StoreError::BrowserScriptNotFound(id) => {
            HttpResponse::json_error(404, "Not Found", format!("browser script not found: {id}"))
        }
        other => HttpResponse::json_error(400, "Bad Request", other.to_string()),
    }
}

fn format_system_time_iso_utc(ts: SystemTime) -> String {
    let secs = ts
        .duration_since(UNIX_EPOCH)
        .map_or(0_i64, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant civil-from-days algorithm (UTC, zero external deps).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        y += 1;
    }
    format!("{y:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn resolve_live_updated_at(
    config: &LocalServerConfig,
    latest_applied_date: Option<&str>,
) -> String {
    let configured = config.updated_at.trim();
    if !configured.is_empty() && configured != DEFAULT_UPDATED_AT {
        return configured.to_owned();
    }

    let mut latest_mtime = fs::metadata(&config.db_path)
        .and_then(|meta| meta.modified())
        .ok();
    let mut wal_os = config.db_path.as_os_str().to_os_string();
    wal_os.push("-wal");
    if let Ok(wal_mtime) = fs::metadata(PathBuf::from(wal_os)).and_then(|meta| meta.modified()) {
        latest_mtime = Some(match latest_mtime {
            Some(existing) if existing >= wal_mtime => existing,
            _ => wal_mtime,
        });
    }

    let live_iso = format_system_time_iso_utc(latest_mtime.unwrap_or_else(SystemTime::now));
    if let Some(applied_day) = latest_applied_date.map(str::trim).filter(|d| d.len() == 10) {
        if live_iso.get(..10).is_some_and(|day| applied_day > day) {
            return format!("{applied_day}T12:00:00Z");
        }
    }
    live_iso
}

fn api_stats(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let latest_applied = store.list_opportunities().ok().and_then(|opps| {
        opps.into_iter()
            .filter_map(|o| o.applied_date)
            .filter(|d| d.len() == 10)
            .max()
    });
    let updated_at = resolve_live_updated_at(config, latest_applied.as_deref());
    match store.compute_stats(
        config.daily_goal,
        &config.campaign_name,
        &updated_at,
        &config.clock.today(),
    ) {
        Ok(stats) => match serde_json::to_value(stats) {
            Ok(val) => HttpResponse::json_ok(&val),
            Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
        },
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_applications(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let apps = match store.list_opportunities() {
        Ok(a) => a,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let latest_applied = apps
        .iter()
        .filter_map(|o| o.applied_date.as_deref())
        .filter(|d| d.len() == 10)
        .max();
    let updated_at = resolve_live_updated_at(config, latest_applied);
    let ledger = TrackerLedgerFile {
        schema_version: 1,
        updated_at,
        daily_goal: config.daily_goal,
        campaign_name: config.campaign_name.clone(),
        applications: apps
            .iter()
            .map(TrackerApplicationRow::from_opportunity)
            .collect(),
    };
    match serde_json::to_value(ledger) {
        Ok(val) => HttpResponse::json_ok(&val),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_contracts(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let opps = match store.list_opportunities() {
        Ok(o) => o,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let contracts: Vec<_> = opps
        .into_iter()
        .filter(|o| o.kind.is_contract_b2b())
        .collect();
    match serde_json::to_value(contracts) {
        Ok(val) => HttpResponse::json_ok(&val),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_threads(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.list_recruiter_threads() {
        Ok(threads) => match serde_json::to_value(threads) {
            Ok(val) => HttpResponse::json_ok(&val),
            Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
        },
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_list_prep(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let packs = match store.list_prep_packs() {
        Ok(p) => p,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let items: Vec<Value> = packs
        .into_iter()
        .map(|pack| {
            let opp = store.get_opportunity(&pack.opportunity_id).ok();
            let markdown = render_interview_pack_markdown(&pack, opp.as_ref());
            let company = opp
                .as_ref()
                .map(|o| o.company_name.clone())
                .unwrap_or_else(|| pack.company_slug.as_str().to_owned());
            let role = opp.as_ref().map(|o| o.role.clone()).unwrap_or_default();
            let resume = opp
                .as_ref()
                .map(|o| o.resume.clone())
                .unwrap_or_else(|| pack.resume_artifact.clone());
            let track = opp
                .as_ref()
                .map(|o| o.track.as_str().to_owned())
                .unwrap_or_default();
            let status = opp
                .as_ref()
                .map(|o| o.status.as_tracker_str().to_owned())
                .unwrap_or_default();
            json!({
                "opportunity_id": pack.opportunity_id,
                "company": company,
                "role": role,
                "resume": resume,
                "track": track,
                "status": status,
                "pack": pack,
                "markdown": markdown
            })
        })
        .collect();
    HttpResponse::json_ok(&json!({ "prep_packs": items }))
}

fn api_prep(config: &LocalServerConfig, opp_raw: &str) -> HttpResponse {
    let opp_id = match OpportunityId::parse(opp_raw) {
        Ok(id) => id,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.get_interview_pack(&opp_id) {
        Ok(pack) => {
            let opp = store.get_opportunity(&opp_id).ok();
            let markdown = render_interview_pack_markdown(&pack, opp.as_ref());
            HttpResponse::json_ok(&json!({
                "pack": pack,
                "markdown": markdown
            }))
        }
        Err(StoreError::NotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("interview pack not found for opportunity '{opp_id}'"),
        ),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_policy_check(config: &LocalServerConfig, query: &str) -> HttpResponse {
    let params = parse_query_params(query);
    let Some(company_raw) = params.get("company") else {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            "missing required query param 'company'",
        );
    };
    let Some(opp_raw) = params.get("opportunity") else {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            "missing required query param 'opportunity'",
        );
    };

    let company = match CompanySlug::parse(company_raw) {
        Ok(c) => c,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };
    let opp_id = match OpportunityId::parse(opp_raw) {
        Ok(id) => id,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };

    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    match store.check_submission_policy(&company, &opp_id, &config.clock.today()) {
        Ok(()) => HttpResponse::json_ok(&json!({
            "allowed": true,
            "company": company,
            "opportunity": opp_id,
            "violation": Value::Null
        })),
        Err(StoreError::Policy(violation)) => HttpResponse::json_ok(&json!({
            "allowed": false,
            "company": company,
            "opportunity": opp_id,
            "violation": violation.to_string()
        })),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_approve_thread_draft(
    config: &LocalServerConfig,
    thread_id: &str,
    body: &[u8],
) -> HttpResponse {
    let parsed_body: Value = if body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(body) {
            Ok(val) => val,
            Err(err) => {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    format!("invalid JSON: {err}"),
                );
            }
        }
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let thread = match store.get_recruiter_thread(thread_id) {
        Ok(t) => t,
        Err(StoreError::ThreadNotFound(_)) => {
            return HttpResponse::json_error(
                404,
                "Not Found",
                format!("recruiter thread '{thread_id}' not found"),
            );
        }
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let message_id = match parsed_body
        .get("message_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => id.to_owned(),
        None => {
            let Some(draft) = thread
                .messages
                .iter()
                .rev()
                .find(|m| matches!(m.approval_state, ReplyApprovalState::Draft))
            else {
                return HttpResponse::json_error(
                    409,
                    "Conflict",
                    format!("no Draft message found in thread '{thread_id}'"),
                );
            };
            draft.id.clone()
        }
    };

    let fallback_approved_at = resolve_live_updated_at(config, None);
    let approved_at = parsed_body
        .get("approved_at")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&fallback_approved_at);

    match ReplyDispatcher::approve_reply(&mut store, thread_id, &message_id, approved_at) {
        Ok(msg) => HttpResponse::json_ok(&json!({
            "ok": true,
            "thread_id": thread_id,
            "message": msg
        })),
        Err(err) => HttpResponse::json_error(409, "Conflict", err.to_string()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum QueuePolicyDecision {
    Allowed { reason: String },
    AlreadyTracked { reason: String },
    BlockedRecruiterLock { reason: String },
    BlockedRollingCap { reason: String },
}

impl QueuePolicyDecision {
    fn allowed(&self) -> bool {
        matches!(self, Self::Allowed { .. })
    }

    fn decision_str(&self) -> &'static str {
        match self {
            Self::Allowed { .. } => "allowed",
            Self::AlreadyTracked { .. } => "already_tracked",
            Self::BlockedRecruiterLock { .. } => "blocked_recruiter_lock",
            Self::BlockedRollingCap { .. } => "blocked_rolling_cap",
        }
    }

    fn reason(&self) -> &str {
        match self {
            Self::Allowed { reason }
            | Self::AlreadyTracked { reason }
            | Self::BlockedRecruiterLock { reason }
            | Self::BlockedRollingCap { reason } => reason,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "allowed": self.allowed(),
            "decision": self.decision_str(),
            "reason": self.reason()
        })
    }
}

/// Single owning policy + duplicate check shared by `POST /api/discover` and
/// `POST /api/opportunities/queue` so discovery badges and queueing enforcement never drift.
fn evaluate_queue_policy(
    store: &SqliteStore,
    company_slug: &CompanySlug,
    opp_id: &OpportunityId,
    req_id: &str,
    today: &CalendarDate,
) -> Result<QueuePolicyDecision, StoreError> {
    let company_opps = store.list_opportunities_by_company(company_slug)?;
    let trimmed_req = req_id.trim();
    if let Some(existing) = company_opps.iter().find(|opp| {
        opp.id == *opp_id
            || (!trimmed_req.is_empty()
                && !opp.req_id.trim().is_empty()
                && opp.req_id.trim().eq_ignore_ascii_case(trimmed_req))
    }) {
        return Ok(QueuePolicyDecision::AlreadyTracked {
            reason: format!(
                "Already tracked as '{}' (req_id={}, status={})",
                existing.id,
                existing.req_id,
                existing.status.as_tracker_str()
            ),
        });
    }

    match store.check_submission_policy(company_slug, opp_id, today) {
        Ok(()) => Ok(QueuePolicyDecision::Allowed {
            reason: "Passed recruiter-lock, rolling-cap, and duplicate checks".to_owned(),
        }),
        Err(StoreError::Policy(violation)) => {
            let reason = violation.to_string();
            let decision = match violation {
                PolicyViolation::RecruiterLockActive { .. } => {
                    QueuePolicyDecision::BlockedRecruiterLock { reason }
                }
                PolicyViolation::RollingCapReached { .. } => {
                    QueuePolicyDecision::BlockedRollingCap { reason }
                }
                PolicyViolation::DuplicateOpportunity { .. } => {
                    QueuePolicyDecision::AlreadyTracked { reason }
                }
            };
            Ok(decision)
        }
        Err(err) => Err(err),
    }
}

fn api_discover(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let transport = UreqTransport::new();
    api_discover_with_transport(config, body, &transport)
}

fn api_discover_with_transport(
    config: &LocalServerConfig,
    body: &[u8],
    transport: &dyn HttpTransport,
) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let Some(ats_raw) = parsed.get("ats").and_then(Value::as_str) else {
        return HttpResponse::json_error(400, "Bad Request", "missing required field 'ats'");
    };
    let ats_key = ats_raw.trim().to_ascii_lowercase();
    let Some(ats_platform) = parse_discover_ats(&ats_key) else {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            format!(
                "unsupported ats '{ats_raw}'; expected greenhouse, ashby, lever, smartrecruiters, workday, or usajobs"
            ),
        );
    };

    let board = parsed
        .get("board")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if board.is_empty() {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            "missing required non-empty field 'board'",
        );
    }

    let query = parsed
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let locations: Vec<String> = match parsed.get("location") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };

    let verify_liveness = parsed
        .get("verify_liveness")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let limit = parsed
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(20_usize, |n| usize::try_from(n).unwrap_or(20))
        .clamp(1, 100);

    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let (mode, discovered) = if config.demo_info.is_some() {
        match demo_discovery_catalog(ats_platform, query.as_deref(), &locations, limit) {
            Ok(opps) => ("demo", opps),
            Err(err) => {
                return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
            }
        }
    } else {
        let api_limit = u16::try_from(limit).unwrap_or(20);
        let target = match ats_key.as_str() {
            "greenhouse" => DiscoveryTarget::Greenhouse {
                board: board.to_owned(),
            },
            "ashby" => DiscoveryTarget::Ashby {
                board: board.to_owned(),
            },
            "lever" => DiscoveryTarget::Lever {
                board: board.to_owned(),
            },
            "smartrecruiters" => DiscoveryTarget::SmartRecruiters {
                board: board.to_owned(),
                query: query.clone(),
                limit: api_limit,
                offset: 0,
            },
            "workday" => {
                match DiscoveryTarget::parse_workday_board(
                    board,
                    query.clone().unwrap_or_default(),
                    api_limit,
                ) {
                    Ok(t) => t,
                    Err(err) => {
                        return HttpResponse::json_error(400, "Bad Request", err.to_string());
                    }
                }
            }
            "usajobs" => DiscoveryTarget::Usajobs {
                query: query.clone().unwrap_or_else(|| board.to_owned()),
                location: locations.first().cloned(),
                results_per_page: api_limit,
            },
            _ => {
                return HttpResponse::json_error(400, "Bad Request", "unsupported ats");
            }
        };

        let filter = DiscoveryFilter {
            query: query.clone(),
            locations,
            verify_liveness,
            limit: Some(limit),
            ..DiscoveryFilter::default()
        };

        match discover_opportunities(transport, &target, &filter) {
            Ok(report) => ("live", report.opportunities),
            Err(err @ (AtsError::InvalidTarget { .. } | AtsError::InsecureUrl { .. })) => {
                return HttpResponse::json_error(400, "Bad Request", err.to_string());
            }
            Err(err) => {
                return HttpResponse::json_error(502, "Bad Gateway", err.to_string());
            }
        }
    };

    let today = config.clock.today();
    let mut results = Vec::with_capacity(discovered.len());
    for opp in discovered {
        let decision =
            match evaluate_queue_policy(&store, &opp.company_slug, &opp.id, &opp.req_id, &today) {
                Ok(d) => d,
                Err(err) => {
                    return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
                }
            };
        let engagement_kind = if opp.kind.is_contract_b2b() {
            "contract_b2b"
        } else {
            "w2_full_time"
        };
        results.push(json!({
            "id": opp.id,
            "company": opp.company_name,
            "company_slug": opp.company_slug,
            "role": opp.role,
            "req_id": opp.req_id,
            "ats": ats_platform_wire_str(opp.ats),
            "location": opp.location,
            "url": opp.url,
            "track": opp.track.as_str(),
            "engagement_kind": engagement_kind,
            "policy": decision.to_json()
        }));
    }

    HttpResponse::json_ok(&json!({
        "mode": mode,
        "ats": ats_key,
        "board": board,
        "results": results
    }))
}

fn api_queue_opportunity(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let company = match required_non_empty_str(&parsed, "company") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let role = match required_non_empty_str(&parsed, "role") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let req_id = match required_non_empty_str(&parsed, "req_id") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let url = match required_non_empty_str(&parsed, "url") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let company_slug = match parsed
        .get("company_slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match CompanySlug::parse(raw).or_else(|_| slugify_company(raw)) {
            Ok(slug) => slug,
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        None => match slugify_company(company) {
            Ok(slug) => slug,
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
    };

    let ats = match parsed
        .get("ats")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match parse_ats_platform_flexible(raw) {
            Some(p) => p,
            None => {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    format!("unsupported ats platform '{raw}'"),
                );
            }
        },
        None => AtsPlatform::Custom,
    };

    let engagement_kind = match parsed
        .get("engagement_kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None | Some("w2_full_time") => OpportunityKind::FullTime {
            level: None,
            compensation_range: None,
        },
        Some("contract_b2b") => OpportunityKind::ContractB2B {
            billing_entity: "Independent B2B".to_owned(),
            rate_range: None,
            engagement_model: EngagementModel::Hourly,
            sow_stage: SowStage::Lead,
        },
        Some(other) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                format!(
                    "unsupported engagement_kind '{other}'; expected w2_full_time or contract_b2b"
                ),
            );
        }
    };

    let track = match parsed
        .get("track")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match RoleTrack::parse(raw) {
            Ok(t) => t,
            Err(_) if engagement_kind.is_contract_b2b() => RoleTrack::B2bConsulting,
            Err(_) => RoleTrack::RustAndSystems,
        },
        None if engagement_kind.is_contract_b2b() => RoleTrack::B2bConsulting,
        None => RoleTrack::RustAndSystems,
    };

    let location = parsed
        .get("location")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("US Remote")
        .to_owned();

    let opp_id = match parsed
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match OpportunityId::parse(raw) {
            Ok(id) => id,
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        None => match build_opportunity_id(&company_slug, req_id) {
            Ok(id) => id,
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err),
        },
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let decision = match evaluate_queue_policy(
        &store,
        &company_slug,
        &opp_id,
        req_id,
        &config.clock.today(),
    ) {
        Ok(d) => d,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    if !decision.allowed() {
        return HttpResponse::json(
            409,
            "Conflict",
            &json!({
                "error": decision.reason(),
                "decision": decision.decision_str()
            }),
        );
    }

    let remote_eligible = location.to_ascii_lowercase().contains("remote");
    let opp = Opportunity {
        id: opp_id.clone(),
        company_slug,
        company_name: company.to_owned(),
        role: role.to_owned(),
        req_id: req_id.to_owned(),
        ats,
        track,
        kind: engagement_kind,
        location,
        remote_eligible,
        resume: String::new(),
        url: url.to_owned(),
        wave: "Discovered Queue".to_owned(),
        status: ApplicationStatus::Queued,
        applied_date: None,
        submitted_via: SubmittedVia::Pending,
        notes: "Queued via live discovery".to_owned(),
    };

    if let Err(err) = store.upsert_opportunity(&opp) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }

    HttpResponse::json(
        201,
        "Created",
        &json!({
            "queued": true,
            "id": opp.id,
            "company": opp.company_name,
            "role": opp.role,
            "req_id": opp.req_id,
            "status": opp.status.as_tracker_str()
        }),
    )
}

fn api_draft_thread_reply(
    config: &LocalServerConfig,
    thread_id: &str,
    body: &[u8],
) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let draft_body = match required_non_empty_str(&parsed, "body") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let thread = match store.get_recruiter_thread(thread_id) {
        Ok(t) => t,
        Err(StoreError::ThreadNotFound(_)) => {
            return HttpResponse::json_error(
                404,
                "Not Found",
                format!("recruiter thread '{thread_id}' not found"),
            );
        }
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let explicit_subject = parsed
        .get("subject")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let subject = explicit_subject.or_else(|| {
        thread
            .messages
            .iter()
            .rev()
            .find_map(|m| m.subject.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                if s.to_ascii_lowercase().starts_with("re:") {
                    s.to_owned()
                } else {
                    format!("Re: {s}")
                }
            })
    });

    let seq = DRAFT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let message_id = format!("draft-{}-{seq}-{nanos}", thread.messages.len() + 1);

    // Fail-closed invariant: ALWAYS persist strictly as `ReplyApprovalState::Draft` and NEVER
    // approve or dispatch automatically.
    let draft_msg = RecruiterMessage {
        id: message_id.clone(),
        company_slug: thread.company_slug,
        opportunity_id: thread.opportunity_id,
        sender_label: "Candidate".to_owned(),
        channel: thread.channel,
        direction: MessageDirection::Outbound,
        subject,
        body: draft_body.to_owned(),
        timestamp: resolve_live_updated_at(config, None),
        approval_state: ReplyApprovalState::Draft,
    };

    if let Err(err) = store.append_recruiter_message(thread_id, &draft_msg) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }

    HttpResponse::json(
        201,
        "Created",
        &json!({
            "thread_id": thread_id,
            "message_id": message_id,
            "approval_state": "draft",
            "requires_explicit_human_approval": true,
            "auto_send_blocked": true
        }),
    )
}

fn required_non_empty_str<'a>(obj: &'a Value, field: &str) -> Result<&'a str, String> {
    obj.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing required non-empty field '{field}'"))
}

fn parse_discover_ats(ats_lower: &str) -> Option<AtsPlatform> {
    match ats_lower {
        "greenhouse" => Some(AtsPlatform::Greenhouse),
        "ashby" => Some(AtsPlatform::Ashby),
        "lever" => Some(AtsPlatform::Lever),
        "smartrecruiters" => Some(AtsPlatform::SmartRecruiters),
        "workday" => Some(AtsPlatform::Workday),
        "usajobs" => Some(AtsPlatform::Usajobs),
        _ => None,
    }
}

fn parse_ats_platform_flexible(raw: &str) -> Option<AtsPlatform> {
    if let Ok(p) = AtsPlatform::parse(raw) {
        return Some(p);
    }
    match raw.trim().to_ascii_lowercase().as_str() {
        "workday" => Some(AtsPlatform::Workday),
        "ashby" => Some(AtsPlatform::Ashby),
        "greenhouse" => Some(AtsPlatform::Greenhouse),
        "lever" => Some(AtsPlatform::Lever),
        "gem" => Some(AtsPlatform::Gem),
        "icims" => Some(AtsPlatform::Icims),
        "oxide" => Some(AtsPlatform::Oxide),
        "amazon" => Some(AtsPlatform::Amazon),
        "google" => Some(AtsPlatform::Google),
        "bamboohr" => Some(AtsPlatform::BambooHr),
        "smartrecruiters" => Some(AtsPlatform::SmartRecruiters),
        "oracle cloud" | "oracle_cloud" | "oraclecloud" => Some(AtsPlatform::OracleCloud),
        "rippling" => Some(AtsPlatform::Rippling),
        "usajobs" => Some(AtsPlatform::Usajobs),
        "custom" => Some(AtsPlatform::Custom),
        _ => None,
    }
}

fn ats_platform_wire_str(ats: AtsPlatform) -> &'static str {
    match ats {
        AtsPlatform::Greenhouse => "greenhouse",
        AtsPlatform::Ashby => "ashby",
        AtsPlatform::Lever => "lever",
        AtsPlatform::SmartRecruiters => "smartrecruiters",
        AtsPlatform::Workday => "workday",
        AtsPlatform::Usajobs => "usajobs",
        AtsPlatform::Gem => "gem",
        AtsPlatform::Icims => "icims",
        AtsPlatform::Oxide => "oxide",
        AtsPlatform::Amazon => "amazon",
        AtsPlatform::Google => "google",
        AtsPlatform::BambooHr => "bamboohr",
        AtsPlatform::OracleCloud => "oracle_cloud",
        AtsPlatform::Rippling => "rippling",
        AtsPlatform::Custom => "custom",
    }
}

fn build_opportunity_id(company_slug: &CompanySlug, req_id: &str) -> Result<OpportunityId, String> {
    let mut suffix = String::new();
    let mut prev_dash = false;
    for ch in req_id.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            suffix.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !suffix.is_empty() {
            suffix.push('-');
            prev_dash = true;
        }
    }
    let clean_suffix = suffix.trim_matches('-');
    if clean_suffix.is_empty() {
        return Err("req_id must contain at least one ASCII alphanumeric character".to_owned());
    }
    let candidate = format!("{company_slug}-{clean_suffix}");
    OpportunityId::parse(candidate).map_err(|err| err.to_string())
}

fn is_safe_resume_filename(filename: &str) -> bool {
    let trimmed = filename.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.contains("..")
        || trimmed.contains(':')
    {
        return false;
    }
    if !trimmed.to_ascii_lowercase().ends_with(".pdf") {
        return false;
    }
    let mut comps = Path::new(trimmed).components();
    matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(_)), None)
    )
}

fn resolve_live_resume_dir() -> Option<PathBuf> {
    resolve_resume_dir(
        std::env::var_os("HUNT_RESUME_DIR")
            .as_deref()
            .map(Path::new),
        Path::new("../Resume/tailored"),
    )
}

fn resolve_resume_dir(configured: Option<&Path>, fallback: &Path) -> Option<PathBuf> {
    configured
        .unwrap_or(fallback)
        .canonicalize()
        .ok()
        .filter(|path| path.is_dir())
}

#[test]
fn invalid_configured_directory_never_uses_the_sibling_resume_folder() {
    let fallback = tempfile::tempdir().unwrap();
    let missing = fallback.path().join("missing");
    assert_eq!(resolve_resume_dir(Some(&missing), fallback.path()), None);
    assert_eq!(
        resolve_resume_dir(None, fallback.path()),
        Some(fallback.path().canonicalize().unwrap())
    );
}

fn collect_resume_defects(report: &ResumeArtifactReport) -> Vec<String> {
    let mut defects = Vec::new();
    if report.page_count != 1 {
        defects.push(format!(
            "{} (exceeds 1-page hard gate)",
            ResumeGateError::NotSinglePage {
                found: report.page_count,
            }
        ));
    }
    if !report.dimensions.is_us_letter() {
        defects.push(
            ResumeGateError::NonLetterDimensions {
                width: report.dimensions.width,
                height: report.dimensions.height,
            }
            .to_string(),
        );
    }
    if report.extracted_chars < MIN_RESUME_EXTRACTED_CHARS {
        defects.push(
            ResumeGateError::EmptyTextLayer {
                extracted_chars: report.extracted_chars,
            }
            .to_string(),
        );
    }
    if report.has_replacement_glyphs {
        defects.push(ResumeGateError::CorruptedGlyphs.to_string());
    }
    if report.has_line_end_hyphenation {
        defects.push(ResumeGateError::LineEndHyphenation.to_string());
    }
    defects
}

/// Why the Rust pre-flight gate refuses an opportunity for an apply batch.
#[derive(Debug, Clone)]
enum ApplyBlock {
    Policy(PolicyViolation),
    AlreadyTracked(ApplicationStatus),
    HeldByRun(String),
    UnsupportedAts(String),
    InvalidUrl,
    UnsafeResume(String),
    MissingResume(String),
    ResumeGate(String),
    ResumeUnreadable(String),
}

impl ApplyBlock {
    fn reason(&self) -> String {
        match self {
            Self::Policy(violation) => format!("Pre-flight policy block: {violation}"),
            Self::AlreadyTracked(status) => format!(
                "Pre-flight duplicate guard: opportunity is already tracked as '{}'",
                status.as_tracker_str()
            ),
            Self::HeldByRun(run_id) => {
                format!("Pre-flight duplicate guard: already in open apply run '{run_id}'")
            }
            Self::UnsupportedAts(ats) => {
                format!("Pre-flight ATS block: no apply adapter for '{ats}'")
            }
            Self::InvalidUrl => "Pre-flight URL block: apply URL must be http(s)".to_owned(),
            Self::UnsafeResume(name) => {
                format!("Pre-flight resume block: unsafe resume filename '{name}'")
            }
            Self::MissingResume(name) => {
                format!("Pre-flight resume missing under HUNT_RESUME_DIR: '{name}'")
            }
            Self::ResumeGate(defects) => {
                format!("Pre-flight 1-page resume gate failed: {defects}")
            }
            Self::ResumeUnreadable(err) => format!("Pre-flight resume inspection failed: {err}"),
        }
    }

    fn next_action(&self) -> &'static str {
        match self {
            Self::Policy(PolicyViolation::RecruiterLockActive { .. }) => {
                "Route through the recruiter holding the lock, or clear the lock in company policy."
            }
            Self::Policy(PolicyViolation::RollingCapReached { .. }) => {
                "Wait for the rolling window to free a slot, or pick another employer."
            }
            Self::Policy(PolicyViolation::DuplicateOpportunity { .. })
            | Self::AlreadyTracked(_) => {
                "Already applied. Reconcile the ledger instead of applying again."
            }
            Self::HeldByRun(_) => "Finish or cancel the open run that holds this role.",
            Self::UnsupportedAts(_) => "Apply manually in the employer portal.",
            Self::InvalidUrl => "Fix the posting URL in the ledger.",
            Self::UnsafeResume(_) | Self::MissingResume(_) => {
                "Attach a tailored one-page PDF from the resume directory."
            }
            Self::ResumeGate(_) | Self::ResumeUnreadable(_) => {
                "Rebuild the tailored resume until it passes the one-page gate."
            }
        }
    }
}

/// Resume evidence for an opportunity that passed the pre-flight gate.
#[derive(Debug, Clone)]
enum ResumeEvidence {
    /// The tailored PDF exists and passed the one-page ATS gate.
    Verified(PathBuf),
    /// No resume or resume directory was available to inspect.
    Unchecked,
}

/// The single Rust pre-flight gate for apply batches. Queue triage, run creation and
/// run start all delegate here so a role is judged the same way at every step.
#[derive(Debug)]
struct ApplyGate {
    today: CalendarDate,
    resume_dir: Option<PathBuf>,
    resume_dir_is_explicit: bool,
    holds: BTreeMap<String, String>,
    resume_checks: BTreeMap<String, Result<ResumeEvidence, ApplyBlock>>,
}

impl ApplyGate {
    fn open(store: &SqliteStore, today: CalendarDate) -> Result<Self, StoreError> {
        Ok(Self {
            today,
            resume_dir: resolve_live_resume_dir(),
            resume_dir_is_explicit: std::env::var("HUNT_RESUME_DIR")
                .ok()
                .is_some_and(|v| !v.trim().is_empty()),
            holds: store.apply_run_holds()?,
            resume_checks: BTreeMap::new(),
        })
    }

    /// Judges `opp` for dispatch. `reserved` counts earlier roles at the same employer in
    /// the batch; `own_run` lets a run recheck items it already holds.
    fn check(
        &mut self,
        store: &SqliteStore,
        opp: &Opportunity,
        reserved: usize,
        own_run: Option<&str>,
    ) -> Result<Result<ResumeEvidence, ApplyBlock>, StoreError> {
        match store.check_batch_submission_policy(&opp.company_slug, &opp.id, &self.today, reserved)
        {
            Ok(()) => {}
            Err(StoreError::Policy(violation)) => return Ok(Err(ApplyBlock::Policy(violation))),
            Err(err) => return Err(err),
        }
        if !opp.status.is_pre_submission() {
            return Ok(Err(ApplyBlock::AlreadyTracked(opp.status)));
        }
        if let Some(run_id) = self.holds.get(opp.id.as_str()) {
            if own_run != Some(run_id.as_str()) {
                return Ok(Err(ApplyBlock::HeldByRun(run_id.clone())));
            }
        }
        let ats = opp.ats.as_str().to_ascii_lowercase();
        if !SUPPORTED_APPLY_ATS.contains(&ats.as_str()) {
            return Ok(Err(ApplyBlock::UnsupportedAts(opp.ats.as_str().to_owned())));
        }
        let url = opp.url.trim().to_ascii_lowercase();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Ok(Err(ApplyBlock::InvalidUrl));
        }
        Ok(self.check_resume(opp.resume.trim()))
    }

    fn check_resume(&mut self, name: &str) -> Result<ResumeEvidence, ApplyBlock> {
        let Some(dir) = self.resume_dir.clone() else {
            return Ok(ResumeEvidence::Unchecked);
        };
        if name.is_empty() {
            return Ok(ResumeEvidence::Unchecked);
        }
        if let Some(cached) = self.resume_checks.get(name) {
            return cached.clone();
        }
        let verdict = self.inspect_resume(&dir, name);
        self.resume_checks.insert(name.to_owned(), verdict.clone());
        verdict
    }

    fn inspect_resume(&self, dir: &Path, name: &str) -> Result<ResumeEvidence, ApplyBlock> {
        if !is_safe_resume_filename(name) {
            return Err(ApplyBlock::UnsafeResume(name.to_owned()));
        }
        match fs::canonicalize(dir.join(name)) {
            Ok(canon) if canon.starts_with(dir) && canon.is_file() => {
                match inspect_pdf_file(&canon) {
                    Ok(inspection) => {
                        let defects = collect_resume_defects(&inspection.report);
                        if defects.is_empty() {
                            Ok(ResumeEvidence::Verified(canon))
                        } else {
                            Err(ApplyBlock::ResumeGate(defects.join("; ")))
                        }
                    }
                    Err(err) => Err(ApplyBlock::ResumeUnreadable(err.to_string())),
                }
            }
            _ if self.resume_dir_is_explicit => Err(ApplyBlock::MissingResume(name.to_owned())),
            _ => Ok(ResumeEvidence::Unchecked),
        }
    }
}

fn format_page_size(report: &ResumeArtifactReport) -> String {
    let label = if report.dimensions.is_us_letter() {
        "US Letter"
    } else {
        "Non-Letter"
    };
    format!(
        "{}x{} pts ({label})",
        report.dimensions.width, report.dimensions.height
    )
}

fn resume_id_from_filename(filename: &str) -> String {
    let stem = filename
        .strip_suffix(".pdf")
        .or_else(|| filename.strip_suffix(".PDF"))
        .unwrap_or(filename);
    let mut out = String::with_capacity(stem.len());
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "resume".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn evaluate_live_resume_file(filename: &str, canonical_pdf: &Path) -> Value {
    match inspect_pdf_file(canonical_pdf) {
        Ok(inspection) => {
            let gate_ok = verify_one_page_resume(&inspection.report).is_ok();
            let defects = collect_resume_defects(&inspection.report);
            json!({
                "filename": filename,
                "page_count": inspection.report.page_count,
                "page_size": format_page_size(&inspection.report),
                "sha256": inspection.sha256,
                "status": if gate_ok { "pass" } else { "fail" },
                "defects": defects,
                "grounded_claims_only": true
            })
        }
        Err(_) => {
            let digest = sha256_file(canonical_pdf).unwrap_or_default();
            json!({
                "filename": filename,
                "page_count": 0,
                "page_size": "unreadable PDF",
                "sha256": digest,
                "status": "fail",
                "defects": ["failed to inspect PDF structure (invalid PDF or pdfinfo/pdftotext unavailable)"],
                "grounded_claims_only": true
            })
        }
    }
}

fn api_list_resumes(config: &LocalServerConfig) -> HttpResponse {
    if config.demo_info.is_some() {
        let resumes: Vec<Value> = demo_resume_catalog()
            .into_iter()
            .map(|r| {
                json!({
                    "id": r.id,
                    "filename": r.filename,
                    "track": r.track,
                    "page_count": r.page_count,
                    "page_size": r.page_size,
                    "sha256": r.sha256,
                    "status": r.status,
                    "defects": r.defects,
                    "grounded_claims_only": true
                })
            })
            .collect();
        return HttpResponse::json_ok(&json!({
            "mode": "demo",
            "resumes": resumes
        }));
    }

    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let opps = match store.list_opportunities() {
        Ok(o) => o,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let mut tracked_by_file: BTreeMap<String, String> = BTreeMap::new();
    for opp in opps {
        let name = opp.resume.trim();
        if is_safe_resume_filename(name) {
            tracked_by_file
                .entry(name.to_owned())
                .or_insert_with(|| opp.track.as_str().to_owned());
        }
    }

    let resume_dir = resolve_live_resume_dir();
    if let Some(ref dir) = resume_dir {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_file() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if is_safe_resume_filename(&name) {
                            tracked_by_file
                                .entry(name)
                                .or_insert_with(|| "General".to_owned());
                        }
                    }
                }
            }
        }
    }

    let mut resumes = Vec::with_capacity(tracked_by_file.len());
    for (filename, track) in tracked_by_file {
        let id = resume_id_from_filename(&filename);
        if let Some(ref dir) = resume_dir {
            let candidate = dir.join(&filename);
            if let Ok(canonical_file) = fs::canonicalize(&candidate) {
                if canonical_file.starts_with(dir) && canonical_file.is_file() {
                    let mut verdict = evaluate_live_resume_file(&filename, &canonical_file);
                    if let Some(obj) = verdict.as_object_mut() {
                        obj.insert("id".to_owned(), json!(id));
                        obj.insert("track".to_owned(), json!(track));
                    }
                    resumes.push(verdict);
                    continue;
                }
            }
        }
        resumes.push(json!({
            "id": id,
            "filename": filename,
            "track": track,
            "page_count": 0,
            "page_size": "unverified (PDF not on disk)",
            "sha256": "",
            "status": "fail",
            "defects": ["PDF file not found in configured resume directory"],
            "grounded_claims_only": true
        }));
    }

    HttpResponse::json_ok(&json!({
        "mode": "live",
        "resumes": resumes
    }))
}

fn api_resume_pdf(name: &str) -> HttpResponse {
    if !is_safe_resume_filename(name) || name != name.trim() {
        return HttpResponse::json_error(400, "Bad Request", "Invalid PDF name");
    }
    let Some(dir) = resolve_live_resume_dir() else {
        return HttpResponse::json_error(404, "Not Found", "No resume directory");
    };
    let path = dir.join(name);
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return HttpResponse::json_error(404, "Not Found", "PDF not found");
    }
    match fs::read(path) {
        Ok(bytes) if bytes.starts_with(b"%PDF-") => {
            HttpResponse::static_bytes("application/pdf", bytes)
        }
        _ => HttpResponse::json_error(422, "Unprocessable Entity", "Unreadable PDF"),
    }
}

fn api_resume_studio(path: &str, body: &[u8]) -> HttpResponse {
    use crate::studio::{tailor, StudioError, TectonicResumeCompiler};
    use hunt_ats::ResumeVerificationError;
    let Ok(input) = serde_json::from_slice::<Value>(body) else {
        return HttpResponse::json_error(400, "Bad Request", "Expected JSON");
    };
    let Some(latex) = input["latex"].as_str().filter(|s| !s.trim().is_empty()) else {
        return HttpResponse::json_error(400, "Bad Request", "Provide LaTeX source");
    };
    if path == "/api/resumes/tailor" {
        return match tailor(latex, input["jd"].as_str().unwrap_or_default()) {
            Ok(result) => {
                HttpResponse::json_ok(&json!({ "latex": result.latex, "matches": result.matches }))
            }
            Err(err) => HttpResponse::json_error(400, "Bad Request", err.to_string()),
        };
    }
    let Some(dir) = resolve_live_resume_dir() else {
        return HttpResponse::json_error(
            503,
            "Service Unavailable",
            "Set HUNT_RESUME_DIR to a private directory",
        );
    };
    let filename = format!("studio-{}.pdf", sha256_hex(latex.as_bytes()));
    let output = dir.join(&filename);
    let result = if output.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        inspect_pdf_file(&output)
            .and_then(|inspection| {
                verify_one_page_resume(&inspection.report)?;
                Ok(inspection)
            })
            .map_err(StudioError::from)
    } else {
        TectonicResumeCompiler::compile(latex, &output)
    };
    match result {
        Ok(pdf) => HttpResponse::json_ok(
            &json!({ "filename": filename, "sha256": pdf.sha256, "page_count": pdf.report.page_count }),
        ),
        Err(StudioError::Verification(ResumeVerificationError::Gate(err))) => {
            HttpResponse::json_error(422, "Unprocessable Entity", err.to_string())
        }
        Err(StudioError::Verification(_) | StudioError::Io(_)) => HttpResponse::json_error(
            500,
            "Internal Server Error",
            "Cannot inspect or save the PDF",
        ),
        Err(err) => HttpResponse::json_error(422, "Unprocessable Entity", err.to_string()),
    }
}

fn api_verify_resume(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let filename = match required_non_empty_str(&parsed, "filename") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    if !is_safe_resume_filename(filename) {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            "invalid resume filename: must be a single-segment .pdf filename without path separators or traversal",
        );
    }

    let simulated_pages = parsed
        .get("simulated_pages")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());

    if config.demo_info.is_some() {
        let catalog = demo_resume_catalog();
        let matched = catalog.into_iter().find(|r| r.filename == filename);
        if let Some(pages) = simulated_pages {
            let sha = matched
                .as_ref()
                .map(|r| r.sha256.clone())
                .unwrap_or_else(|| sha256_hex(filename.as_bytes()));
            let (status, defects) = if pages == 1 {
                ("pass", Vec::new())
            } else {
                (
                    "fail",
                    vec![format!(
                        "resume must be strictly 1 page, found {pages} (exceeds 1-page hard gate)"
                    )],
                )
            };
            return HttpResponse::json_ok(&json!({
                "filename": filename,
                "page_count": pages,
                "page_size": "612x792 pts (US Letter)",
                "sha256": sha,
                "status": status,
                "defects": defects,
                "grounded_claims_only": true
            }));
        }

        let Some(entry) = matched else {
            return HttpResponse::json_error(
                404,
                "Not Found",
                format!("demo resume '{filename}' not found"),
            );
        };
        return HttpResponse::json_ok(&json!({
            "filename": entry.filename,
            "page_count": entry.page_count,
            "page_size": entry.page_size,
            "sha256": entry.sha256,
            "status": entry.status,
            "defects": entry.defects,
            "grounded_claims_only": true
        }));
    }

    let Some(resume_dir) = resolve_live_resume_dir() else {
        return HttpResponse::json_error(
            404,
            "Not Found",
            "no resume directory available (set HUNT_RESUME_DIR)",
        );
    };

    let candidate = resume_dir.join(filename);
    let Ok(canonical_file) = fs::canonicalize(&candidate) else {
        return HttpResponse::json_error(
            404,
            "Not Found",
            format!("resume '{filename}' not found"),
        );
    };
    if !canonical_file.starts_with(&resume_dir) || !canonical_file.is_file() {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            "resume path escapes allowed resume directory",
        );
    }

    let verdict = evaluate_live_resume_file(filename, &canonical_file);
    HttpResponse::json_ok(&verdict)
}

fn api_generate_prep_pack(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let opp_raw = match required_non_empty_str(&parsed, "opportunity_id") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let opp_id = match OpportunityId::parse(opp_raw) {
        Ok(id) => id,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let opp = match store.get_opportunity(&opp_id) {
        Ok(o) => o,
        Err(StoreError::NotFound(_)) => {
            return HttpResponse::json_error(
                404,
                "Not Found",
                format!("opportunity '{opp_id}' not found"),
            );
        }
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let (fact_graph, resume_sha256) = if config.demo_info.is_some() {
        let demo_sha = demo_resume_catalog()
            .into_iter()
            .find(|r| r.filename == opp.resume.trim())
            .map(|r| r.sha256)
            .or_else(|| {
                let r = opp.resume.trim();
                (!r.is_empty()).then(|| sha256_hex(r.as_bytes()))
            });
        (demo_fact_graph(), demo_sha)
    } else {
        let live_sha = if is_safe_resume_filename(opp.resume.trim()) {
            resolve_live_resume_dir().and_then(|dir| {
                let candidate = dir.join(opp.resume.trim());
                let canon = fs::canonicalize(&candidate).ok()?;
                if canon.starts_with(&dir) && canon.is_file() {
                    sha256_file(&canon).ok()
                } else {
                    None
                }
            })
        } else {
            None
        };
        (FactGraph::default(), live_sha)
    };

    let jd_summary = if opp.notes.trim().is_empty() {
        format!("{} ({}) — {}", opp.role, opp.track.as_str(), opp.location)
    } else {
        format!(
            "{} ({}) — {}. Notes: {}",
            opp.role,
            opp.track.as_str(),
            opp.location,
            opp.notes.trim()
        )
    };

    let pack = generate_interview_pack(&opp, resume_sha256.as_deref(), &jd_summary, &fact_graph);
    if let Err(err) = store.upsert_interview_pack(&pack) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }
    let markdown = render_interview_pack_markdown(&pack, Some(&opp));

    HttpResponse::json_ok(&json!({
        "opportunity_id": opp.id,
        "company": opp.company_name,
        "role": opp.role,
        "resume": opp.resume,
        "track": opp.track.as_str(),
        "generated_at": resolve_live_updated_at(config, None),
        "pack": pack,
        "markdown": markdown
    }))
}

fn parse_editable_status(raw: &str) -> Result<ApplicationStatus, String> {
    let trimmed = raw.trim();
    if let Ok(status) = ApplicationStatus::parse_tracker_str(trimmed) {
        return Ok(status);
    }
    match trimmed {
        "offer" => Ok(ApplicationStatus::Interview),
        "withdrawn" => Ok(ApplicationStatus::Declined),
        other => Err(format!(
            "invalid status '{other}'; expected one of queued, ready_to_submit, action_needed, submitted, interview, already_applied_prior, offer, declined, closed, withdrawn"
        )),
    }
}

fn api_update_application_status(
    config: &LocalServerConfig,
    id_raw: &str,
    body: &[u8],
) -> HttpResponse {
    let opp_id = match OpportunityId::parse(id_raw) {
        Ok(id) => id,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };

    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let status_raw = match required_non_empty_str(&parsed, "status") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let next_status = match parse_editable_status(status_raw) {
        Ok(st) => st,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let notes = match parsed.get("notes") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if let Err(violation) = validate_no_pii("notes", s) {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    format!("notes rejected by zero-PII guard: {violation}"),
                );
            }
            Some(s.as_str())
        }
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'notes' must be a string");
        }
    };

    let applied_date = match parsed.get("applied_date") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'applied_date' must be a YYYY-MM-DD string",
            );
        }
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    match store.update_application_status_and_notes(
        &opp_id,
        next_status,
        notes,
        applied_date,
        &config.clock.today(),
    ) {
        Ok(updated_opp) => HttpResponse::json_ok(&json!({
            "updated": true,
            "application": TrackerApplicationRow::from_opportunity(&updated_opp)
        })),
        Err(StoreError::NotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("application '{opp_id}' not found"),
        ),
        Err(StoreError::PiiDetected(violation)) => HttpResponse::json_error(
            400,
            "Bad Request",
            format!("notes rejected by zero-PII guard: {violation}"),
        ),
        Err(StoreError::Backend(msg)) => HttpResponse::json_error(400, "Bad Request", msg),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_list_practice_problems(config: &LocalServerConfig) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    if let Err(err) = seed_default_practice_problems_if_empty(&mut store) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }
    match store.list_practice_problems() {
        Ok(problems) => HttpResponse::json_ok(&json!({ "problems": problems })),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_create_practice_problem(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let title = match required_non_empty_str(&parsed, "title") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let difficulty_raw = match required_non_empty_str(&parsed, "difficulty") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let difficulty = match PracticeDifficulty::parse(difficulty_raw) {
        Ok(d) => d,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };
    let prompt_md = match required_non_empty_str(&parsed, "prompt_md") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let category = parsed
        .get("category")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("custom")
        .to_owned();
    let constraints = parsed
        .get("constraints")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();

    let hints: Vec<String> = match parsed.get("hints") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Value::String(s)) => s
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'hints' must be an array of strings",
            );
        }
    };

    let Some(raw_cases) = parsed.get("test_cases").and_then(Value::as_array) else {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            "missing required non-empty array field 'test_cases'",
        );
    };
    if raw_cases.is_empty() {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            "practice problem must include at least one test case",
        );
    }

    let mut test_cases = Vec::with_capacity(raw_cases.len());
    for (idx, item) in raw_cases.iter().enumerate() {
        let label = item
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Case {}", idx + 1));
        let input = item
            .get("input")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let Some(expected_output) = item
            .get("expected_output")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
        else {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                format!("test case '{label}' requires non-empty 'expected_output'"),
            );
        };
        test_cases.push(PracticeTestCase {
            label,
            input,
            expected_output,
        });
    }

    let starter_code_python = parsed
        .get("starter_code_python")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            "import sys\n\ndef solve():\n    data = sys.stdin.read()\n    # TODO: write solution and print output to stdout\n\nif __name__ == '__main__':\n    solve()\n"
                .to_owned()
        });
    let starter_code_rust = parsed
        .get("starter_code_rust")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            "use std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    // TODO: write solution and print output to stdout\n}\n"
                .to_owned()
        });
    let starter_code_cpp = parsed
        .get("starter_code_cpp")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            "#include <iostream>\n\nint main() {\n    std::ios::sync_with_stdio(false);\n    std::cin.tie(nullptr);\n    // TODO: write solution and print output to stdout\n    return 0;\n}\n"
                .to_owned()
        });

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    if let Err(err) = seed_default_practice_problems_if_empty(&mut store) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }

    let new_problem = NewPracticeProblem {
        id: None,
        title,
        difficulty,
        category,
        prompt_md,
        constraints,
        hints,
        starter_code_python,
        starter_code_rust,
        starter_code_cpp,
        test_cases,
        source_tag: "user_custom".to_owned(),
    };

    match store.create_practice_problem(&new_problem) {
        Ok(problem) => HttpResponse::json(
            201,
            "Created",
            &json!({
                "created": true,
                "problem": problem
            }),
        ),
        Err(StoreError::PiiDetected(violation)) => HttpResponse::json_error(
            400,
            "Bad Request",
            format!("practice problem rejected by zero-PII guard: {violation}"),
        ),
        Err(StoreError::Backend(msg)) => HttpResponse::json_error(400, "Bad Request", msg),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_list_practice_attempts(config: &LocalServerConfig, problem_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    if let Err(err) = seed_default_practice_problems_if_empty(&mut store) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }
    match store.list_practice_attempts(problem_id) {
        Ok(attempts) => HttpResponse::json_ok(&json!({
            "problem_id": problem_id,
            "attempts": attempts
        })),
        Err(StoreError::PracticeProblemNotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("practice problem '{problem_id}' not found"),
        ),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_run_practice_solution(
    config: &LocalServerConfig,
    problem_id: &str,
    body: &[u8],
) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let lang_raw = match required_non_empty_str(&parsed, "language") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let language = match PracticeLanguage::parse(lang_raw) {
        Ok(l) => l,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };

    let code = match required_non_empty_str(&parsed, "code") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let notes = match parsed.get("notes") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => {
            if let Err(violation) = validate_no_pii("notes", s) {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    format!("notes rejected by zero-PII guard: {violation}"),
                );
            }
            s.trim().to_owned()
        }
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'notes' must be a string");
        }
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    if let Err(err) = seed_default_practice_problems_if_empty(&mut store) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }

    let problem = match store.get_practice_problem(problem_id) {
        Ok(p) => p,
        Err(StoreError::PracticeProblemNotFound(_)) => {
            return HttpResponse::json_error(
                404,
                "Not Found",
                format!("practice problem '{problem_id}' not found"),
            );
        }
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let run_report = execute_practice_test_suite(language, code, &problem.test_cases);

    let seq = PRACTICE_RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let attempt_id = format!("attempt-{seq}-{nanos}");
    let created_at = format!("{}T00:00:00Z", today_iso_utc());

    let attempt = PracticeAttempt {
        id: attempt_id.clone(),
        problem_id: problem.id.clone(),
        language,
        passed_tests: run_report.passed,
        total_tests: run_report.total,
        runtime_ms: run_report.runtime_ms,
        notes,
        created_at,
    };
    if let Err(err) = store.record_practice_attempt(&attempt) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }

    HttpResponse::json_ok(&json!({
        "attempt_id": attempt_id,
        "problem_id": problem.id,
        "language": language.as_str(),
        "passed": run_report.passed,
        "total": run_report.total,
        "all_passed": run_report.all_passed,
        "compile_error": run_report.compile_error,
        "runtime_ms": run_report.runtime_ms,
        "results": run_report.results
    }))
}

fn api_solve_practice_screenshot(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let lang_raw = parsed
        .get("language")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("python");
    let language = match PracticeLanguage::parse(lang_raw) {
        Ok(l) => l,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };

    let raw_image = parsed
        .get("image_base64")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut mime_type = parsed
        .get("mime_type")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let problem_text = parsed
        .get("problem_text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let image_base64 = raw_image.map(|raw| {
        if let Some(rest) = raw.strip_prefix("data:") {
            if let Some((hdr, data)) = rest.split_once(";base64,") {
                if mime_type.is_none() {
                    mime_type = Some(hdr.trim().to_ascii_lowercase());
                }
                return data.trim();
            }
        }
        raw
    });

    if image_base64.is_none() && problem_text.is_none() {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            "provide at least one of 'image_base64' or non-empty 'problem_text'",
        );
    }

    if let Some(ref mime) = mime_type {
        if !matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/webp") {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                format!(
                    "unsupported mime_type '{mime}'; expected image/png, image/jpeg, or image/webp"
                ),
            );
        }
    }

    if let Some(img) = image_base64 {
        if mime_type.is_none() {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'mime_type' (image/png, image/jpeg, or image/webp) is required when 'image_base64' is provided",
            );
        }
        if img.len() > MAX_IMAGE_BASE64_CHARS {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "image payload exceeds maximum allowed size (8 MiB decoded)",
            );
        }
    }

    if config.demo_info.is_some() {
        return HttpResponse::json_ok(&demo_screenshot_walkthrough(language));
    }

    let api_key_present = std::env::var("GEMINI_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    let orchestrator_dir = resolve_orchestrator_dir();

    if !api_key_present {
        return HttpResponse::json_ok(&unconfigured_screenshot_response(
            "Set GEMINI_API_KEY in your local environment to enable live multimodal screenshot analysis (or launch hunt demo to preview the walkthrough).",
        ));
    }
    let Some(orch_dir) = orchestrator_dir else {
        return HttpResponse::json_ok(&unconfigured_screenshot_response(
            "Local orchestrator/ module not found alongside hunt-cli (launch from the HuntOS repo root or use hunt demo to preview the walkthrough).",
        ));
    };

    let solver_req = json!({
        "image_base64": image_base64,
        "mime_type": mime_type,
        "problem_text": problem_text,
        "language": language.as_str(),
        "demo_mode": false
    });
    let req_bytes = serde_json::to_string(&solver_req).unwrap_or_else(|_| "{}".to_owned());

    match run_practice_solver_subprocess(&orch_dir, &req_bytes) {
        Ok(val) => HttpResponse::json_ok(&val),
        Err(SolverInvokeError::ToolUnavailable(note)) => {
            HttpResponse::json_ok(&unconfigured_screenshot_response(&note))
        }
        Err(SolverInvokeError::Failed(msg)) => HttpResponse::json_error(502, "Bad Gateway", msg),
    }
}

enum SolverInvokeError {
    ToolUnavailable(String),
    Failed(String),
}

fn resolve_orchestrator_dir() -> Option<PathBuf> {
    for candidate in [Path::new("orchestrator"), Path::new("../../orchestrator")] {
        if candidate
            .join("hunt_orchestrator/practice_solver.py")
            .is_file()
        {
            if let Ok(canon) = fs::canonicalize(candidate) {
                return Some(canon);
            }
        }
    }
    None
}

fn run_practice_solver_subprocess(
    orchestrator_dir: &Path,
    stdin_json: &str,
) -> Result<Value, SolverInvokeError> {
    let start = Instant::now();
    let mut child = ProcessCommand::new("python3")
        .args(["-m", "hunt_orchestrator.practice_solver"])
        .env("PYTHONPATH", orchestrator_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                SolverInvokeError::ToolUnavailable(
                    "python3 not found on PATH; install python3 and set GEMINI_API_KEY for live multimodal screenshot analysis."
                        .to_owned(),
                )
            } else {
                SolverInvokeError::Failed(format!("failed to launch practice_solver: {err}"))
            }
        })?;

    if let Some(mut stdin_pipe) = child.stdin.take() {
        let _ = stdin_pipe.write_all(stdin_json.as_bytes());
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread =
        thread::spawn(move || stdout_pipe.map(read_capped_stream).unwrap_or_default());
    let stderr_thread =
        thread::spawn(move || stderr_pipe.map(read_capped_stream).unwrap_or_default());

    let deadline = start + PRACTICE_SOLVER_TIMEOUT;
    let mut timed_out = false;
    let mut exit_success = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_success = status.success();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    if timed_out {
        return Err(SolverInvokeError::Failed(
            "multimodal screenshot solver timed out after 30s".to_owned(),
        ));
    }
    if !exit_success {
        return Err(SolverInvokeError::Failed(format!(
            "practice_solver failed: {}",
            stderr.trim()
        )));
    }
    serde_json::from_str::<Value>(stdout.trim()).map_err(|err| {
        SolverInvokeError::Failed(format!("invalid JSON from practice_solver: {err}"))
    })
}

fn unconfigured_screenshot_response(note: &str) -> Value {
    json!({
        "mode": "unconfigured",
        "title": "Multimodal Screenshot Solver Not Configured",
        "difficulty": "medium",
        "category": "custom",
        "problem_summary": "Live screenshot analysis requires a local GEMINI_API_KEY and python3.",
        "reasoning_steps": [],
        "time_complexity": "N/A",
        "space_complexity": "N/A",
        "edge_cases": [],
        "solution_code": "",
        "suggested_test_cases": [],
        "note": note
    })
}

fn demo_screenshot_walkthrough(language: PracticeLanguage) -> Value {
    let solution_code = match language {
        PracticeLanguage::Python => {
            "from collections import deque\nimport sys\n\ndef solve():\n    tokens = list(map(int, sys.stdin.read().split()))\n    if not tokens:\n        return\n    n, k = tokens[0], tokens[1]\n    nums = tokens[2:2 + n]\n    dq = deque()\n    out = []\n    for i, val in enumerate(nums):\n        while dq and dq[0] <= i - k:\n            dq.popleft()\n        while dq and nums[dq[-1]] <= val:\n            dq.pop()\n        dq.append(i)\n        if i + 1 >= k:\n            out.append(str(nums[dq[0]]))\n    print(' '.join(out))\n\nif __name__ == '__main__':\n    solve()\n"
        }
        PracticeLanguage::Rust => {
            "use std::collections::VecDeque;\nuse std::io::{self, Read};\n\nfn main() {\n    let mut input = String::new();\n    io::stdin().read_to_string(&mut input).unwrap();\n    let nums: Vec<i64> = input.split_whitespace().map(|s| s.parse().unwrap()).collect();\n    if nums.len() < 2 { return; }\n    let n = nums[0] as usize;\n    let k = nums[1] as usize;\n    let arr = &nums[2..2 + n];\n    let mut dq: VecDeque<usize> = VecDeque::new();\n    let mut out = Vec::new();\n    for i in 0..n {\n        while dq.front().is_some_and(|&idx| idx + k <= i) {\n            dq.pop_front();\n        }\n        while dq.back().is_some_and(|&idx| arr[idx] <= arr[i]) {\n            dq.pop_back();\n        }\n        dq.push_back(i);\n        if i + 1 >= k {\n            out.push(arr[*dq.front().unwrap()].to_string());\n        }\n    }\n    println!(\"{}\", out.join(\" \"));\n}\n"
        }
        PracticeLanguage::Cpp => {
            "#include <deque>\n#include <iostream>\n#include <vector>\n\nint main() {\n    std::ios::sync_with_stdio(false);\n    std::cin.tie(nullptr);\n    int n = 0, k = 0;\n    if (!(std::cin >> n >> k)) return 0;\n    std::vector<long long> a(n);\n    for (int i = 0; i < n; ++i) std::cin >> a[i];\n    std::deque<int> dq;\n    bool first = true;\n    for (int i = 0; i < n; ++i) {\n        while (!dq.empty() && dq.front() <= i - k) dq.pop_front();\n        while (!dq.empty() && a[dq.back()] <= a[i]) dq.pop_back();\n        dq.push_back(i);\n        if (i + 1 >= k) {\n            if (!first) std::cout << ' ';\n            std::cout << a[dq.front()];\n            first = false;\n        }\n    }\n    std::cout << '\\n';\n    return 0;\n}\n"
        }
    };

    json!({
        "mode": "demo_fallback",
        "title": "Sliding Window Maximum (Monotonic Deque)",
        "difficulty": "hard",
        "category": "arrays",
        "problem_summary": "Given N integers and window size K (1 <= K <= N), return the maximum element in every contiguous window of length K moving from left to right. Stdin: line 1 `N K`, line 2 `N` integers. Stdout: space-separated window maxima.",
        "reasoning_steps": [
            "Brute force rescans all K elements per window in O(N * K), which times out for N = 10^5.",
            "Maintain a monotonic decreasing deque of indices: any earlier element <= current value can never become a future maximum, so pop it from the back.",
            "Evict the front index once it falls outside the window boundary (`idx <= i - k`).",
            "Every index is pushed once and popped at most once, guaranteeing O(N) total time with the window max always at `dq[0]`."
        ],
        "time_complexity": "O(n)",
        "space_complexity": "O(k)",
        "edge_cases": [
            "k == 1 (every element is its own window maximum)",
            "k == n (single output equal to global maximum)",
            "All negative numbers or strictly decreasing array",
            "Duplicate maximum values inside the same window"
        ],
        "solution_code": solution_code,
        "suggested_test_cases": [
            {
                "label": "Standard window k=3",
                "input": "8 3\n1 3 -1 -3 5 3 6 7\n",
                "expected_output": "3 3 5 5 6 7"
            },
            {
                "label": "Strictly decreasing & negatives",
                "input": "5 2\n-1 -2 -3 -4 -5\n",
                "expected_output": "-1 -2 -3 -4"
            },
            {
                "label": "Window size one",
                "input": "3 1\n4 2 9\n",
                "expected_output": "4 2 9"
            }
        ],
        "note": "Demo mode preview: deterministic offline walkthrough (zero network calls). Run `hunt serve` with GEMINI_API_KEY set for live multimodal screenshot analysis."
    })
}

struct IsolatedTempDir {
    path: PathBuf,
}

impl IsolatedTempDir {
    fn create(prefix: &str) -> Result<Self, String> {
        let seq = PRACTICE_RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path =
            std::env::temp_dir().join(format!("{prefix}-{}-{seq}-{nanos}", std::process::id()));
        fs::create_dir_all(&path)
            .map_err(|err| format!("failed to create isolated run dir: {err}"))?;
        Ok(Self { path })
    }
}

impl Drop for IsolatedTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct PracticeRunReport {
    passed: usize,
    total: usize,
    all_passed: bool,
    compile_error: Option<String>,
    runtime_ms: u64,
    results: Vec<Value>,
}

struct ChildRunOutcome {
    stdout: String,
    stderr: String,
    success: bool,
    timed_out: bool,
    elapsed_ms: u64,
}

fn execute_practice_test_suite(
    language: PracticeLanguage,
    code: &str,
    test_cases: &[PracticeTestCase],
) -> PracticeRunReport {
    let total = test_cases.len();
    let sandbox = match IsolatedTempDir::create("hunt-practice") {
        Ok(dir) => dir,
        Err(msg) => {
            return PracticeRunReport {
                passed: 0,
                total,
                all_passed: false,
                compile_error: Some(msg),
                runtime_ms: 0,
                results: Vec::new(),
            };
        }
    };

    let (exec_program, exec_args): (PathBuf, Vec<String>) =
        match language {
            PracticeLanguage::Python => {
                let script_path = sandbox.path.join("solution.py");
                if let Err(err) = fs::write(&script_path, code) {
                    return PracticeRunReport {
                        passed: 0,
                        total,
                        all_passed: false,
                        compile_error: Some(format!("failed to stage Python source: {err}")),
                        runtime_ms: 0,
                        results: Vec::new(),
                    };
                }
                (
                    PathBuf::from("python3"),
                    vec!["-I".to_owned(), script_path.to_string_lossy().into_owned()],
                )
            }
            PracticeLanguage::Rust => {
                let src_path = sandbox.path.join("solution.rs");
                let bin_path = sandbox.path.join("solution_bin");
                if let Err(err) = fs::write(&src_path, code) {
                    return PracticeRunReport {
                        passed: 0,
                        total,
                        all_passed: false,
                        compile_error: Some(format!("failed to stage Rust source: {err}")),
                        runtime_ms: 0,
                        results: Vec::new(),
                    };
                }
                match run_child_with_timeout(
                    Path::new("rustc"),
                    &[
                        "--edition",
                        "2021",
                        "-O",
                        &src_path.to_string_lossy(),
                        "-o",
                        &bin_path.to_string_lossy(),
                    ],
                    &sandbox.path,
                    "",
                    PRACTICE_COMPILE_TIMEOUT,
                ) {
                    Ok(out) if out.success && !out.timed_out => (bin_path, Vec::new()),
                    Ok(out) => {
                        let msg = if out.timed_out {
                            "Rust compilation timed out".to_owned()
                        } else if !out.stderr.trim().is_empty() {
                            out.stderr.trim().to_owned()
                        } else {
                            "rustc exited with non-zero status".to_owned()
                        };
                        return PracticeRunReport {
                            passed: 0,
                            total,
                            all_passed: false,
                            compile_error: Some(msg),
                            runtime_ms: out.elapsed_ms,
                            results: Vec::new(),
                        };
                    }
                    Err(msg) => {
                        return PracticeRunReport {
                            passed: 0,
                            total,
                            all_passed: false,
                            compile_error: Some(msg),
                            runtime_ms: 0,
                            results: Vec::new(),
                        };
                    }
                }
            }
            PracticeLanguage::Cpp => {
                let src_path = sandbox.path.join("solution.cpp");
                let bin_path = sandbox.path.join("solution_bin");
                if let Err(err) = fs::write(&src_path, code) {
                    return PracticeRunReport {
                        passed: 0,
                        total,
                        all_passed: false,
                        compile_error: Some(format!("failed to stage C++ source: {err}")),
                        runtime_ms: 0,
                        results: Vec::new(),
                    };
                }
                let src_arg = src_path.to_string_lossy().into_owned();
                let bin_arg = bin_path.to_string_lossy().into_owned();
                let compile_args = ["-std=c++20", "-O2", &src_arg, "-o", &bin_arg];

                let mut last_err: Option<String> = None;
                let mut compiled = false;
                let mut compile_ms = 0_u64;
                for compiler in ["c++", "g++", "clang++"] {
                    match run_child_with_timeout(
                        Path::new(compiler),
                        &compile_args,
                        &sandbox.path,
                        "",
                        PRACTICE_COMPILE_TIMEOUT,
                    ) {
                        Ok(out) if out.success && !out.timed_out => {
                            compiled = true;
                            break;
                        }
                        Ok(out) => {
                            compile_ms = out.elapsed_ms;
                            last_err = Some(if out.timed_out {
                                format!("{compiler} compilation timed out")
                            } else if !out.stderr.trim().is_empty() {
                                out.stderr.trim().to_owned()
                            } else {
                                format!("{compiler} exited with non-zero status")
                            });
                            break;
                        }
                        Err(msg) => {
                            last_err = Some(msg);
                        }
                    }
                }
                if !compiled {
                    return PracticeRunReport {
                        passed: 0,
                        total,
                        all_passed: false,
                        compile_error: Some(last_err.unwrap_or_else(|| {
                            "tool_unavailable: no C++ compiler found".to_owned()
                        })),
                        runtime_ms: compile_ms,
                        results: Vec::new(),
                    };
                }
                (bin_path, Vec::new())
            }
        };

    let arg_refs: Vec<&str> = exec_args.iter().map(String::as_str).collect();
    let mut results = Vec::with_capacity(total);
    let mut passed_count = 0_usize;
    let mut total_ms = 0_u64;

    for tc in test_cases {
        match run_child_with_timeout(
            &exec_program,
            &arg_refs,
            &sandbox.path,
            &tc.input,
            PRACTICE_CASE_TIMEOUT,
        ) {
            Ok(outcome) => {
                total_ms = total_ms.saturating_add(outcome.elapsed_ms);
                let actual_norm = normalize_practice_output(&outcome.stdout);
                let expected_norm = normalize_practice_output(&tc.expected_output);
                let case_passed =
                    outcome.success && !outcome.timed_out && actual_norm == expected_norm;
                if case_passed {
                    passed_count += 1;
                }
                results.push(json!({
                    "label": tc.label,
                    "input": tc.input,
                    "expected_output": expected_norm,
                    "actual_output": actual_norm,
                    "stderr": outcome.stderr.trim(),
                    "passed": case_passed,
                    "timed_out": outcome.timed_out,
                    "elapsed_ms": outcome.elapsed_ms
                }));
            }
            Err(tool_err) => {
                return PracticeRunReport {
                    passed: 0,
                    total,
                    all_passed: false,
                    compile_error: Some(tool_err),
                    runtime_ms: total_ms,
                    results: Vec::new(),
                };
            }
        }
    }

    PracticeRunReport {
        passed: passed_count,
        total,
        all_passed: total > 0 && passed_count == total,
        compile_error: None,
        runtime_ms: total_ms,
        results,
    }
}

fn normalize_practice_output(raw: &str) -> String {
    raw.replace("\r\n", "\n")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn read_capped_stream<R: Read>(mut reader: R) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remaining = MAX_PRACTICE_OUTPUT_BYTES.saturating_sub(buf.len());
                if remaining > 0 {
                    buf.extend_from_slice(&chunk[..n.min(remaining)]);
                }
            }
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn run_child_with_timeout(
    program: &Path,
    args: &[&str],
    workdir: &Path,
    stdin_data: &str,
    timeout: Duration,
) -> Result<ChildRunOutcome, String> {
    let start = Instant::now();
    let mut child = ProcessCommand::new(program)
        .args(args)
        .current_dir(workdir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "tool_unavailable: required toolchain '{}' was not found on PATH",
                    program.display()
                )
            } else {
                format!("failed to spawn '{}': {err}", program.display())
            }
        })?;

    if let Some(mut stdin_pipe) = child.stdin.take() {
        let _ = stdin_pipe.write_all(stdin_data.as_bytes());
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread =
        thread::spawn(move || stdout_pipe.map(read_capped_stream).unwrap_or_default());
    let stderr_thread =
        thread::spawn(move || stderr_pipe.map(read_capped_stream).unwrap_or_default());

    let deadline = start + timeout;
    let mut timed_out = false;
    let mut exit_success = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_success = status.success();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }

    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);

    Ok(ChildRunOutcome {
        stdout,
        stderr,
        success: exit_success,
        timed_out,
        elapsed_ms,
    })
}

fn serve_static_asset(config: &LocalServerConfig, raw_path: &str) -> HttpResponse {
    // Reject obvious traversal / control characters before decoding.
    if raw_path.contains("..") || raw_path.contains('\\') || raw_path.contains('\0') {
        return HttpResponse::json_error(403, "Forbidden", "invalid static asset path");
    }

    let Some(decoded_path) = percent_decode_path(raw_path) else {
        return HttpResponse::json_error(403, "Forbidden", "invalid percent-encoded asset path");
    };

    if decoded_path.contains("..") || decoded_path.contains('\\') || decoded_path.contains('\0') {
        return HttpResponse::json_error(403, "Forbidden", "invalid static asset path");
    }

    let rel = if decoded_path == "/" || decoded_path.is_empty() {
        "index.html"
    } else {
        let Some(stripped) = decoded_path.strip_prefix('/') else {
            return HttpResponse::json_error(403, "Forbidden", "invalid static asset path");
        };
        if stripped.is_empty() {
            "index.html"
        } else {
            stripped
        }
    };

    if rel.starts_with('/') || !is_safe_relative_path(Path::new(rel)) {
        return HttpResponse::json_error(403, "Forbidden", "invalid static asset path");
    }

    let ui_root = match config.ui_dir.as_deref() {
        Some(dir) => dir,
        None => Path::new("apps/ui/static"),
    };
    let Ok(canonical_root) = fs::canonicalize(ui_root) else {
        return HttpResponse::json_error(
            404,
            "Not Found",
            format!("UI directory '{}' not found", ui_root.display()),
        );
    };

    let candidate = canonical_root.join(rel);
    let Ok(canonical_file) = fs::canonicalize(&candidate) else {
        return HttpResponse::json_error(404, "Not Found", format!("asset not found: {rel}"));
    };
    if !canonical_file.starts_with(&canonical_root) || !canonical_file.is_file() {
        return HttpResponse::json_error(403, "Forbidden", "path outside UI root");
    }

    match fs::read(&canonical_file) {
        Ok(bytes) => HttpResponse::static_bytes(content_type_for_path(&canonical_file), bytes),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn is_safe_relative_path(path: &Path) -> bool {
    let mut has_component = false;
    for component in path.components() {
        match component {
            Component::Normal(_) => has_component = true,
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => return false,
        }
    }
    has_component
}

fn percent_decode_path(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            let decoded = (hi << 4) | lo;
            if decoded == 0 || decoded == b'\\' {
                return None;
            }
            out.push(decoded);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn content_type_for_path(path: &Path) -> &'static str {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return "application/octet-stream";
    };
    match ext.to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "svg" => "image/svg+xml; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn parse_query_params(query: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

struct SwarmEnvState {
    ls_address: Option<String>,
    csrf_token: Option<String>,
    active_conversation_id: Option<String>,
    project_id: Option<String>,
    gemini_api_configured: bool,
}

impl SwarmEnvState {
    fn from_env() -> Self {
        let non_empty = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        Self {
            ls_address: non_empty("ANTIGRAVITY_LS_ADDRESS"),
            csrf_token: non_empty("ANTIGRAVITY_CSRF_TOKEN"),
            active_conversation_id: non_empty("ANTIGRAVITY_CONVERSATION_ID"),
            project_id: non_empty("ANTIGRAVITY_PROJECT_ID"),
            gemini_api_configured: non_empty("GEMINI_API_KEY").is_some(),
        }
    }

    fn antigravity_ls_connected(&self) -> bool {
        self.ls_address.is_some() && self.csrf_token.is_some()
    }
}

fn compute_swarm_db_summary(
    store: &SqliteStore,
    config: &LocalServerConfig,
) -> Result<Value, StoreError> {
    let updated_at = resolve_live_updated_at(config, None);
    let stats = store.compute_stats(
        config.daily_goal,
        &config.campaign_name,
        &updated_at,
        &config.clock.today(),
    )?;
    let threads_count = store.list_recruiter_threads()?.len();
    let practice_problems_count = store.count_practice_problems()?;
    Ok(json!({
        "total_records": stats.totals.all,
        "submitted_total": stats.totals.submitted_campaign,
        "submitted_active": stats.totals.submitted,
        "interviews": stats.totals.interviews,
        "queued": stats.totals.queued + stats.totals.ready_to_submit,
        "threads_count": threads_count,
        "practice_problems_count": practice_problems_count
    }))
}

fn ensure_attached_conversation_listed(
    conversations: &mut Vec<Value>,
    active_conversation_id: Option<&str>,
) {
    let Some(active_id) = active_conversation_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let already_listed = conversations
        .iter()
        .any(|c| c.get("id").and_then(Value::as_str) == Some(active_id));
    if !already_listed {
        conversations.insert(
            0,
            json!({
                "id": active_id,
                "title": "Current Antigravity Session (Attached)",
                "status": "RUNNING",
                "run_state": "RUNNING",
                "runState": "RUN_STATE_RUNNING",
                "tags": ["attached", "live"],
                "updated_at": format!("{}T00:00:00Z", today_iso_utc())
            }),
        );
    }
}

fn api_swarm_status(config: &LocalServerConfig) -> HttpResponse {
    let env_state = SwarmEnvState::from_env();
    let is_demo = config.demo_info.is_some();

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let _ = seed_default_practice_problems_if_empty(&mut store);
    let _ = store.seed_default_prep_studio_if_empty();

    let db_summary = match compute_swarm_db_summary(&store, config) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let messages = match store.list_swarm_messages(100) {
        Ok(m) => m,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let proposals = match store.list_self_improvement_proposals() {
        Ok(p) => p,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let antigravity_ls_connected = if is_demo {
        false
    } else {
        env_state.antigravity_ls_connected()
    };

    let mode = if is_demo {
        "demo"
    } else if antigravity_ls_connected {
        "live_connected"
    } else {
        "live_local_only"
    };

    let mut conversations = if is_demo {
        demo_swarm_conversations()
    } else if let (Some(addr), Some(token)) = (
        env_state.ls_address.as_deref(),
        env_state.csrf_token.as_deref(),
    ) {
        fetch_antigravity_conversations(addr, token)
    } else {
        Vec::new()
    };

    if !is_demo {
        ensure_attached_conversation_listed(
            &mut conversations,
            env_state.active_conversation_id.as_deref(),
        );
    }

    // Never return raw secret values (CSRF token, Gemini API key, or LS address).
    HttpResponse::json_ok(&json!({
        "antigravity_ls_connected": antigravity_ls_connected,
        "active_conversation_id": env_state.active_conversation_id,
        "gemini_api_configured": env_state.gemini_api_configured,
        "mode": mode,
        "db_summary": db_summary,
        "conversations": conversations,
        "messages": messages,
        "proposals": proposals
    }))
}

/// One read of the local agent board for the Swarm Overview panel.
/// The panel renders this document and never opens the database itself.
fn api_swarm_overview() -> HttpResponse {
    let path = board_db_path(None);
    let store = match BoardStore::open(&path) {
        Ok(store) => store,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let reply = match store.execute(BoardCommand::Export) {
        Ok(reply) => reply,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match serde_json::to_value(&reply) {
        Ok(payload) => HttpResponse::json_ok(&payload),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_swarm_chat(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let message = match required_non_empty_str(&parsed, "message") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let action = parsed
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("chat");
    if !matches!(action, "chat" | "spawn_antigravity" | "sync_pipeline") {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            format!(
                "invalid action '{action}'; expected chat, spawn_antigravity, or sync_pipeline"
            ),
        );
    }

    let env_state = SwarmEnvState::from_env();
    let is_demo = config.demo_info.is_some();

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let _ = seed_default_practice_problems_if_empty(&mut store);
    let _ = store.seed_default_prep_studio_if_empty();

    let db_summary = match compute_swarm_db_summary(&store, config) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let created_at = format!("{}T00:00:00Z", today_iso_utc());
    let user_seq = SWARM_EVENT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    let user_msg = SwarmMessage {
        id: format!("swarm-user-{user_seq}-{nanos}"),
        role: SwarmMessageRole::User,
        content: message.to_owned(),
        mode: action.to_owned(),
        conversation_id: env_state.active_conversation_id.clone(),
        created_at: created_at.clone(),
    };
    if let Err(err) = store.append_swarm_message(&user_msg) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }

    let (reply_mode, reply_text, spawned_conversation_id) = match action {
        "spawn_antigravity" => {
            if is_demo {
                let conv_id = format!("conv-demo-spawn-{user_seq}");
                (
                    "demo_fallback".to_owned(),
                    format!(
                        "Demo Swarm Dispatch: queued synthetic Antigravity conversation `{conv_id}` (run_state=RUNNING) for prompt: \"{}\". Launch `hunt serve` inside an Antigravity session to spawn live conversations.",
                        truncate_label(message, 90)
                    ),
                    Some(conv_id),
                )
            } else if let (Some(addr), Some(token)) = (
                env_state.ls_address.as_deref(),
                env_state.csrf_token.as_deref(),
            ) {
                let title = format!("HuntOS: {}", truncate_label(message, 60));
                match create_antigravity_conversation(
                    addr,
                    token,
                    env_state.project_id.as_deref(),
                    &title,
                    &["huntos", "swarm"],
                    message,
                ) {
                    Ok((conv_id, run_state)) => (
                        "antigravity_live".to_owned(),
                        format!(
                            "Dispatched to Antigravity Swarm conversation `{conv_id}` (run_state={run_state}). Open `conversation://{conv_id}` to follow execution."
                        ),
                        Some(conv_id),
                    ),
                    Err(err) => (
                        "local_context_fallback".to_owned(),
                        format!(
                            "Could not reach local Antigravity Language Server ({err}). Launch `hunt serve` inside an active Antigravity session or set `GEMINI_API_KEY` for direct Co-Pilot chat."
                        ),
                        None,
                    ),
                }
            } else {
                (
                    "local_context_fallback".to_owned(),
                    "Antigravity Language Server is not attached to this `hunt serve` process. Launch `hunt serve` from inside an Antigravity terminal session (so `ANTIGRAVITY_LS_ADDRESS` is inherited) or set `GEMINI_API_KEY` for standalone Gemini Co-Pilot replies.".to_owned(),
                    None,
                )
            }
        }
        "sync_pipeline" => {
            let mode_label = if is_demo {
                "demo_fallback"
            } else {
                "local_context_fallback"
            };
            let text = format!(
                "Live Pipeline Pulse — {} total tracked opportunities ({} submitted, {} active interviews, {} queued/ready), {} recruiter threads, {} offline coding drills. Run `hunt sync-gmail --db <db>` or `hunt import <json> --db <db>` for non-destructive inbox/ledger refresh.",
                db_summary["total_records"],
                db_summary["submitted_total"],
                db_summary["interviews"],
                db_summary["queued"],
                db_summary["threads_count"],
                db_summary["practice_problems_count"]
            );
            (mode_label.to_owned(), text, None)
        }
        _ => {
            let recent_interviews = collect_recent_interviews_json(&store);
            let recent_threads = collect_recent_threads_json(&store);
            if is_demo {
                (
                    "demo_fallback".to_owned(),
                    build_local_context_reply(message, &db_summary, &recent_interviews, true),
                    None,
                )
            } else {
                let chat_payload = json!({
                    "message": message,
                    "db_summary": db_summary,
                    "recent_interviews": recent_interviews,
                    "recent_threads": recent_threads,
                    "demo_mode": false
                });
                match invoke_swarm_chat_subprocess(&chat_payload) {
                    Some((mode_str, reply_str)) => (mode_str, reply_str, None),
                    None => (
                        "local_context_fallback".to_owned(),
                        build_local_context_reply(message, &db_summary, &recent_interviews, false),
                        None,
                    ),
                }
            }
        }
    };

    let asst_seq = SWARM_EVENT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let asst_msg = SwarmMessage {
        id: format!("swarm-asst-{asst_seq}-{nanos}"),
        role: SwarmMessageRole::Assistant,
        content: reply_text,
        mode: reply_mode,
        conversation_id: spawned_conversation_id
            .clone()
            .or(env_state.active_conversation_id),
        created_at,
    };
    if let Err(err) = store.append_swarm_message(&asst_msg) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }

    HttpResponse::json(
        201,
        "Created",
        &json!({
            "user_message": user_msg,
            "assistant_message": asst_msg,
            "spawned_conversation_id": spawned_conversation_id
        }),
    )
}

fn api_swarm_self_improve(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let title = match required_non_empty_str(&parsed, "title") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let rationale = match required_non_empty_str(&parsed, "rationale") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let area_raw = parsed
        .get("target_area")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("swarm");
    let target_area = match ImprovementTargetArea::parse(area_raw) {
        Ok(a) => a,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };
    let dispatch_to_antigravity = parsed
        .get("dispatch_to_antigravity")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if let Err(violation) = validate_no_pii("title", title) {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            format!("proposal title rejected by zero-PII guard: {violation}"),
        );
    }
    if let Err(violation) = validate_no_pii("rationale", rationale) {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            format!("proposal rationale rejected by zero-PII guard: {violation}"),
        );
    }

    let env_state = SwarmEnvState::from_env();
    let is_demo = config.demo_info.is_some();
    let seq = SWARM_EVENT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());

    let dispatched_conversation_id = if dispatch_to_antigravity {
        if is_demo {
            Some(format!("conv-demo-improve-{seq}"))
        } else if let (Some(addr), Some(token)) = (
            env_state.ls_address.as_deref(),
            env_state.csrf_token.as_deref(),
        ) {
            let scoped_prompt = format!(
                "HuntOS PR-Gated Self-Improvement Proposal (target_area={}): {title}\n\nRationale: {rationale}\n\nSafety rule: Implement strictly on a new feature branch, run full dev-check CI, and open a PR for human review. NEVER commit or push directly to main.",
                target_area.as_str()
            );
            let conv_title = format!(
                "HuntOS Improve [{}]: {}",
                target_area.as_str(),
                truncate_label(title, 52)
            );
            create_antigravity_conversation(
                addr,
                token,
                env_state.project_id.as_deref(),
                &conv_title,
                &["huntos", "self-improve"],
                &scoped_prompt,
            )
            .ok()
            .map(|(cid, _)| cid)
        } else {
            None
        }
    } else {
        None
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let proposal = SelfImprovementProposal {
        id: format!("proposal-{seq}-{nanos}"),
        title: title.to_owned(),
        rationale: rationale.to_owned(),
        target_area,
        status: "queued_for_pr".to_owned(),
        conversation_id: dispatched_conversation_id.clone(),
        created_at: format!("{}T00:00:00Z", today_iso_utc()),
    };

    match store.create_self_improvement_proposal(&proposal) {
        Ok(saved) => HttpResponse::json(
            201,
            "Created",
            &json!({
                "proposal": saved,
                "dispatched_conversation_id": dispatched_conversation_id
            }),
        ),
        Err(StoreError::PiiDetected(violation)) => HttpResponse::json_error(
            400,
            "Bad Request",
            format!("proposal rejected by zero-PII guard: {violation}"),
        ),
        Err(StoreError::Backend(msg)) => HttpResponse::json_error(400, "Bad Request", msg),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn collect_recent_interviews_json(store: &SqliteStore) -> Vec<Value> {
    store
        .list_opportunities()
        .unwrap_or_default()
        .into_iter()
        .filter(|o| o.status == ApplicationStatus::Interview)
        .take(5)
        .map(|o| {
            json!({
                "id": o.id,
                "company": o.company_name,
                "role": o.role,
                "track": o.track.as_str(),
                "applied_date": o.applied_date
            })
        })
        .collect()
}

fn collect_recent_threads_json(store: &SqliteStore) -> Vec<Value> {
    store
        .list_recruiter_threads()
        .unwrap_or_default()
        .into_iter()
        .take(5)
        .map(|t| {
            json!({
                "thread_id": t.thread_id,
                "company_slug": t.company_slug,
                "channel": t.channel.as_str(),
                "counterpart_label": t.counterpart_label,
                "has_unapproved_drafts": t.has_unapproved_drafts()
            })
        })
        .collect()
}

fn build_local_context_reply(
    user_message: &str,
    db_summary: &Value,
    recent_interviews: &[Value],
    is_demo: bool,
) -> String {
    let prefix = if is_demo {
        "HuntOS Demo Co-Pilot"
    } else {
        "HuntOS Local Co-Pilot"
    };
    let interview_list = if recent_interviews.is_empty() {
        "none currently active".to_owned()
    } else {
        recent_interviews
            .iter()
            .filter_map(|v| {
                let c = v["company"].as_str()?;
                let r = v["role"].as_str()?;
                Some(format!("{c} ({r})"))
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "{prefix} — Live SQLite state: {} opportunities tracked ({} submitted, {} active interviews: {}, {} queued/ready), {} recruiter threads, {} practice drills. Regarding \"{}\": prioritize active interview prep packs first, review any unapproved recruiter reply drafts (never auto-sent), and queue policy-cleared roles via Discover.",
        db_summary["total_records"],
        db_summary["submitted_total"],
        db_summary["interviews"],
        interview_list,
        db_summary["queued"],
        db_summary["threads_count"],
        db_summary["practice_problems_count"],
        truncate_label(user_message, 80)
    )
}

fn invoke_swarm_chat_subprocess(payload: &Value) -> Option<(String, String)> {
    let orch_dir = [Path::new("orchestrator"), Path::new("../../orchestrator")]
        .into_iter()
        .find(|p| p.join("hunt_orchestrator/swarm_chat.py").is_file())
        .and_then(|p| fs::canonicalize(p).ok())?;

    let stdin_json = serde_json::to_string(payload).ok()?;
    let start = Instant::now();
    let mut child = ProcessCommand::new("python3")
        .args(["-m", "hunt_orchestrator.swarm_chat"])
        .env("PYTHONPATH", &orch_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    if let Some(mut stdin_pipe) = child.stdin.take() {
        let _ = stdin_pipe.write_all(stdin_json.as_bytes());
    }

    let stdout_pipe = child.stdout.take();
    let stdout_thread =
        thread::spawn(move || stdout_pipe.map(read_capped_stream).unwrap_or_default());

    let deadline = start + SWARM_CHAT_TIMEOUT;
    let mut ok = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                ok = status.success();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }

    let stdout = stdout_thread.join().unwrap_or_default();
    if !ok {
        return None;
    }
    let parsed: Value = serde_json::from_str(stdout.trim()).ok()?;
    let reply = parsed.get("reply")?.as_str()?.trim().to_owned();
    if reply.is_empty() {
        return None;
    }
    let mode = parsed
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("local_context_fallback")
        .to_owned();
    Some((mode, reply))
}

fn fetch_antigravity_conversations(ls_address: &str, csrf_token: &str) -> Vec<Value> {
    let req_body = json!({
        "pageSize": 10,
        "includeArchived": false
    });
    let Ok(resp) = post_antigravity_connect_json(
        ls_address,
        "/product.v1.ConversationService/ListConversations",
        csrf_token,
        &req_body,
        SWARM_LS_TIMEOUT,
    ) else {
        return Vec::new();
    };
    resp.get("conversations")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(normalize_antigravity_conversation)
                .collect()
        })
        .unwrap_or_default()
}

fn create_antigravity_conversation(
    ls_address: &str,
    csrf_token: &str,
    project_id: Option<&str>,
    title: &str,
    tags: &[&str],
    prompt_text: &str,
) -> Result<(String, String), String> {
    let mut body = json!({
        "title": title,
        "tags": tags,
        "model": "flash",
        "prompt": [{ "text": prompt_text }]
    });
    if let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("projectId".to_owned(), json!(pid));
        }
    }
    let resp = post_antigravity_connect_json(
        ls_address,
        "/product.v1.ConversationService/CreateConversation",
        csrf_token,
        &body,
        SWARM_LS_TIMEOUT,
    )?;
    let conv = resp.get("conversation").unwrap_or(&resp);
    let id = conv
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "CreateConversation response missing conversation.id".to_owned())?
        .to_owned();
    let run_state = conv
        .get("state")
        .and_then(|s| s.get("runState"))
        .and_then(Value::as_str)
        .unwrap_or("RUN_STATE_RUNNING")
        .to_owned();
    Ok((id, run_state))
}

fn normalize_antigravity_conversation(raw: &Value) -> Value {
    let id = raw.get("id").and_then(Value::as_str).unwrap_or("");
    let title = raw
        .get("annotations")
        .and_then(|a| a.get("title"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            raw.get("state")
                .and_then(|s| s.get("summary"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or("Antigravity Conversation");
    let raw_state = raw
        .get("state")
        .and_then(|s| s.get("runState"))
        .and_then(Value::as_str)
        .unwrap_or("RUN_STATE_IDLE");
    let short_state = raw_state.strip_prefix("RUN_STATE_").unwrap_or(raw_state);
    let updated_at = raw
        .get("state")
        .and_then(|s| s.get("updateTime"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let tags = raw
        .get("metadata")
        .and_then(|m| m.get("tags"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    json!({
        "id": id,
        "title": title,
        "run_state": short_state,
        "runState": raw_state,
        "tags": tags,
        "updated_at": updated_at
    })
}

/// Sends a strict loopback-only HTTP/1.1 Connect JSON POST request to `ANTIGRAVITY_LS_ADDRESS`.
/// Never sends the CSRF token to any non-loopback address.
fn post_antigravity_connect_json(
    ls_address: &str,
    path: &str,
    csrf_token: &str,
    payload: &Value,
    timeout: Duration,
) -> Result<Value, String> {
    let trimmed_addr = ls_address
        .trim()
        .strip_prefix("http://")
        .unwrap_or(ls_address.trim());
    let addrs: Vec<SocketAddr> = trimmed_addr
        .to_socket_addrs()
        .map_err(|err| format!("invalid loopback address: {err}"))?
        .collect();
    let target = addrs
        .into_iter()
        .find(|a| a.ip().is_loopback())
        .ok_or_else(|| {
            "refusing to send Antigravity CSRF token to non-loopback address".to_owned()
        })?;

    let mut stream = TcpStream::connect_timeout(&target, timeout)
        .map_err(|err| format!("connect failed: {err}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let body_bytes =
        serde_json::to_vec(payload).map_err(|err| format!("JSON encode error: {err}"))?;
    let req_head = format!(
        "POST {path} HTTP/1.1\r\nHost: {trimmed_addr}\r\nContent-Type: application/json\r\nConnect-Protocol-Version: 1\r\nx-antigravity-csrf-token: {csrf_token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body_bytes.len()
    );
    stream
        .write_all(req_head.as_bytes())
        .map_err(|err| format!("write headers failed: {err}"))?;
    stream
        .write_all(&body_bytes)
        .map_err(|err| format!("write body failed: {err}"))?;
    let _ = stream.flush();

    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response from Antigravity LS".to_owned())?;
    let head_str = std::str::from_utf8(&raw[..split])
        .map_err(|err| format!("invalid UTF-8 headers: {err}"))?;
    let status_code = head_str
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(500);
    let is_chunked = head_str.lines().any(|l| {
        l.to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
    });
    let body_slice = &raw[split + 4..];
    let decoded = if is_chunked {
        decode_http_chunked(body_slice)
    } else {
        body_slice.to_vec()
    };
    if !(200..300).contains(&status_code) {
        return Err(format!("Antigravity LS returned HTTP {status_code}"));
    }
    serde_json::from_slice(&decoded)
        .map_err(|err| format!("invalid JSON from Antigravity LS: {err}"))
}

fn decode_http_chunked(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < input.len() {
        let Some(rel_end) = input[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = std::str::from_utf8(&input[pos..pos + rel_end]).unwrap_or("0");
        let size_hex = size_line.split(';').next().unwrap_or("0").trim();
        let Ok(chunk_len) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        pos += rel_end + 2;
        if chunk_len == 0 || pos + chunk_len > input.len() {
            break;
        }
        out.extend_from_slice(&input[pos..pos + chunk_len]);
        pos += chunk_len + 2;
    }
    out
}

fn truncate_label(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().count() <= max_chars {
        cleaned
    } else {
        let mut s: String = cleaned.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

const ANSWERS_STORAGE_NOTICE: &str =
    "Local-only SQLite + encrypted Vault — never exported to public GitHub Pages";

fn api_list_answers(config: &LocalServerConfig, query: &str) -> HttpResponse {
    let params = parse_query_params(query);
    let category = match params
        .get("category")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
    {
        Some(raw) => match AnswerCategory::parse(raw) {
            Ok(c) => Some(c),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        None => None,
    };
    let status = match params
        .get("status")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
    {
        Some(raw) => match AnswerStatus::parse(raw) {
            Ok(s) => Some(s),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        None => None,
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let _ = store.seed_default_candidate_answers_if_empty();

    match store.list_candidate_answers(category, status) {
        Ok((answers, summary)) => HttpResponse::json_ok(&json!({
            "answers": answers,
            "summary": summary,
            "storage_notice": ANSWERS_STORAGE_NOTICE
        })),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_create_answer(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let question_pattern = match required_non_empty_str(&parsed, "question_pattern") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let category_raw = parsed
        .get("category")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("custom");
    let category = match AnswerCategory::parse(category_raw) {
        Ok(c) => c,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };

    let status_raw = parsed
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("needs_input");
    let status = match AnswerStatus::parse(status_raw) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
    };

    let answer_text = parsed
        .get("answer_text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let notes = parsed
        .get("notes")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let hit_count = parsed
        .get("hit_count")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(1);

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let explicit_id = parsed
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let candidate_id = match explicit_id {
        Some(id) => id,
        None => {
            let base = slugify_answer_route_id(&question_pattern);
            let mut chosen = base.clone();
            let mut suffix = 2_usize;
            while store.get_candidate_answer(&chosen).is_ok() {
                chosen = format!("{base}_{suffix}");
                suffix += 1;
            }
            chosen
        }
    };

    let row = CandidateAnswer {
        id: candidate_id,
        category,
        question_pattern,
        answer_text,
        status,
        notes,
        hit_count,
        updated_at: format!("{}T00:00:00Z", today_iso_utc()),
    };

    match store.upsert_candidate_answer(&row) {
        Ok(saved) => HttpResponse::json(201, "Created", &json!({ "answer": saved })),
        Err(StoreError::InvalidCandidateAnswer(msg)) => {
            HttpResponse::json_error(400, "Bad Request", msg)
        }
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_update_answer(config: &LocalServerConfig, answer_id: &str, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let category = match parsed.get("category") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match AnswerCategory::parse(raw) {
            Ok(c) => Some(c),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'category' must be a string",
            );
        }
    };

    let status = match parsed.get("status") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match AnswerStatus::parse(raw) {
            Ok(s) => Some(s),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'status' must be a string");
        }
    };

    let question_pattern = match parsed.get("question_pattern") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'question_pattern' must be a string",
            );
        }
    };

    let answer_text = match parsed.get("answer_text") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'answer_text' must be a string",
            );
        }
    };

    let notes = match parsed.get("notes") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'notes' must be a string");
        }
    };

    let hit_count = match parsed.get("hit_count") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => n.as_u64().and_then(|v| u32::try_from(v).ok()),
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'hit_count' must be a non-negative integer",
            );
        }
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let patch = CandidateAnswerPatch {
        category,
        question_pattern,
        answer_text,
        status,
        notes,
        hit_count,
        updated_at: Some(format!("{}T00:00:00Z", today_iso_utc())),
    };

    match store.update_candidate_answer(answer_id, &patch) {
        Ok(updated) => HttpResponse::json_ok(&json!({ "answer": updated })),
        Err(StoreError::AnswerNotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("candidate answer '{answer_id}' not found"),
        ),
        Err(StoreError::InvalidCandidateAnswer(msg)) => {
            HttpResponse::json_error(400, "Bad Request", msg)
        }
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_delete_answer(config: &LocalServerConfig, answer_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.delete_candidate_answer(answer_id) {
        Ok(()) => HttpResponse::json_ok(&json!({
            "deleted": true,
            "id": answer_id
        })),
        Err(StoreError::AnswerNotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("candidate answer '{answer_id}' not found"),
        ),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn slugify_answer_route_id(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let cleaned: String = out.trim_matches('_').chars().take(56).collect();
    if cleaned.is_empty() {
        "custom_answer".to_owned()
    } else {
        cleaned
    }
}

const B2B_STORAGE_NOTICE: &str = "Local-only SQLite — never exported to public GitHub Pages";

fn optional_string_field(parsed: &Value, key: &str) -> Result<Option<String>, String> {
    match parsed.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("field '{key}' must be a string")),
    }
}

const FUNDRAISING_STORAGE_NOTICE: &str =
    "Private local SQLite only. Never exported publicly. HuntOS has no send, connect or schedule action for investors.";

fn fundraising_store_error(err: StoreError) -> HttpResponse {
    match err {
        StoreError::FundraisingFirmNotFound(id) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("fundraising firm '{id}' not found"),
        ),
        StoreError::InvalidFundraising(_) | StoreError::Json(_) | StoreError::Domain(_) => {
            HttpResponse::json_error(400, "Bad Request", err.to_string())
        }
        other => HttpResponse::json_error(500, "Internal Server Error", other.to_string()),
    }
}

fn fundraising_firm_response(firm: &hunt_store::FundraisingFirm) -> HttpResponse {
    HttpResponse::json_ok(&json!({ "firm": firm }))
}

fn api_list_fundraising(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let today = config.clock.today().to_string();
    match store.list_fundraising_firms() {
        Ok(firms) => {
            let summary = FundraisingSummary::compute(&firms, &today);
            HttpResponse::json_ok(&json!({
                "firms": firms,
                "summary": summary,
                "today": today,
                "storage_notice": FUNDRAISING_STORAGE_NOTICE
            }))
        }
        Err(err) => fundraising_store_error(err),
    }
}

/// Accepts the schema-version-1 research file as the raw request body.
fn api_import_fundraising(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let Ok(raw) = std::str::from_utf8(body) else {
        return HttpResponse::json_error(400, "Bad Request", "import body must be UTF-8 JSON");
    };
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.import_fundraising_json(raw) {
        Ok(report) => HttpResponse::json_ok(&json!({ "report": report })),
        Err(err) => fundraising_store_error(err),
    }
}

/// Reads a string field where absence means "unchanged" and `null` means "clear".
fn nullable_string_field(parsed: &Value, key: &str) -> Result<Option<Option<String>>, String> {
    match parsed.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err(format!("field '{key}' must be a string or null")),
    }
}

fn fundraising_patch_from_json(parsed: &Value) -> Result<FundraisingFirmPatch, String> {
    const KNOWN: [&str; 6] = [
        "stage",
        "preferred_channel",
        "next_action",
        "follow_up_on",
        "do_not_contact",
        "notes",
    ];
    let Some(obj) = parsed.as_object() else {
        return Err("patch body must be a JSON object".to_owned());
    };
    if let Some(unknown) = obj.keys().find(|k| !KNOWN.contains(&k.as_str())) {
        return Err(format!("unknown field '{unknown}'"));
    }
    let stage = optional_string_field(parsed, "stage")?
        .map(|raw| FundraisingStage::parse(&raw))
        .transpose()
        .map_err(|err| err.to_string())?;
    let preferred_channel = nullable_string_field(parsed, "preferred_channel")?
        .map(|v| v.map(|raw| OutreachChannel::parse(&raw)).transpose())
        .transpose()
        .map_err(|err| err.to_string())?;
    Ok(FundraisingFirmPatch {
        stage,
        preferred_channel,
        next_action: optional_string_field(parsed, "next_action")?,
        follow_up_on: nullable_string_field(parsed, "follow_up_on")?,
        do_not_contact: nullable_string_field(parsed, "do_not_contact")?,
        notes: optional_string_field(parsed, "notes")?,
    })
}

fn api_update_fundraising_firm(config: &LocalServerConfig, id: &str, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };
    let patch = match fundraising_patch_from_json(&parsed) {
        Ok(p) => p,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.update_fundraising_firm(id, &patch) {
        Ok(firm) => fundraising_firm_response(&firm),
        Err(err) => fundraising_store_error(err),
    }
}

fn api_save_fundraising_draft(config: &LocalServerConfig, id: &str, body: &[u8]) -> HttpResponse {
    let input: DraftInput = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid draft: {err}"));
        }
    };
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.save_fundraising_draft(id, input) {
        Ok(firm) => fundraising_firm_response(&firm),
        Err(err) => fundraising_store_error(err),
    }
}

fn api_list_assessments(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.list_assessments() {
        Ok((assessments, summary)) => HttpResponse::json_ok(&json!({
            "assessments": assessments,
            "summary": summary
        })),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_create_assessment(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let company = match required_non_empty_str(&parsed, "company") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let title = match required_non_empty_str(&parsed, "title") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let due_at = match required_non_empty_str(&parsed, "due_at") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let kind = match parsed.get("kind") {
        None | Some(Value::Null) => AssessmentKind::CodingOa,
        Some(Value::String(raw)) => match AssessmentKind::parse(raw) {
            Ok(k) => k,
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'kind' must be a string");
        }
    };

    let status = match parsed.get("status") {
        None | Some(Value::Null) => AssessmentStatus::Upcoming,
        Some(Value::String(raw)) => match AssessmentStatus::parse(raw) {
            Ok(s) => s,
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'status' must be a string");
        }
    };

    let duration_minutes = match parsed.get("duration_minutes") {
        None | Some(Value::Null) => 60_u32,
        Some(Value::Number(n)) => match n.as_u64().and_then(|v| u32::try_from(v).ok()) {
            Some(v) => v,
            None => {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    "field 'duration_minutes' must be a positive integer",
                );
            }
        },
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'duration_minutes' must be a positive integer",
            );
        }
    };

    let prep_notes = match optional_string_field(&parsed, "prep_notes") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let url = match optional_string_field(&parsed, "url") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let explicit_id = parsed
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let assessment_id = match explicit_id {
        Some(id) => id,
        None => {
            let base = slugify_answer_route_id(&format!("{company}_{title}"));
            let mut chosen = base.clone();
            let mut suffix = 2_usize;
            while store.get_assessment(&chosen).is_ok() {
                chosen = format!("{base}_{suffix}");
                suffix += 1;
            }
            chosen
        }
    };

    let row = Assessment {
        id: assessment_id,
        company,
        title,
        kind,
        due_at,
        duration_minutes,
        status,
        prep_notes,
        url,
        updated_at: String::new(),
    };

    match store.upsert_assessment(&row) {
        Ok(saved) => HttpResponse::json(201, "Created", &json!({ "assessment": saved })),
        Err(StoreError::InvalidAssessment(msg)) => {
            HttpResponse::json_error(400, "Bad Request", msg)
        }
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_update_assessment(
    config: &LocalServerConfig,
    assessment_id: &str,
    body: &[u8],
) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let company = match optional_string_field(&parsed, "company") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let title = match optional_string_field(&parsed, "title") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let due_at = match optional_string_field(&parsed, "due_at") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let prep_notes = match optional_string_field(&parsed, "prep_notes") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let url = match optional_string_field(&parsed, "url") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let kind = match parsed.get("kind") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match AssessmentKind::parse(raw) {
            Ok(k) => Some(k),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'kind' must be a string");
        }
    };

    let status = match parsed.get("status") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match AssessmentStatus::parse(raw) {
            Ok(s) => Some(s),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'status' must be a string");
        }
    };

    let duration_minutes = match parsed.get("duration_minutes") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => match n.as_u64().and_then(|v| u32::try_from(v).ok()) {
            Some(v) => Some(v),
            None => {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    "field 'duration_minutes' must be a positive integer",
                );
            }
        },
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'duration_minutes' must be a positive integer",
            );
        }
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let patch = AssessmentPatch {
        company,
        title,
        kind,
        due_at,
        duration_minutes,
        status,
        prep_notes,
        url,
        updated_at: None,
    };

    match store.update_assessment(assessment_id, &patch) {
        Ok(updated) => HttpResponse::json_ok(&json!({ "assessment": updated })),
        Err(StoreError::AssessmentNotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("assessment '{assessment_id}' not found"),
        ),
        Err(StoreError::InvalidAssessment(msg)) => {
            HttpResponse::json_error(400, "Bad Request", msg)
        }
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_delete_assessment(config: &LocalServerConfig, assessment_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.delete_assessment(assessment_id) {
        Ok(()) => HttpResponse::json_ok(&json!({
            "deleted": true,
            "id": assessment_id
        })),
        Err(StoreError::AssessmentNotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("assessment '{assessment_id}' not found"),
        ),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_list_b2b_leads(config: &LocalServerConfig, query_str: &str) -> HttpResponse {
    let params = parse_query_params(query_str);
    let vertical = match params.get("vertical").map(String::as_str) {
        None | Some("") | Some("all") => None,
        Some(raw) => match B2bVertical::parse(raw) {
            Ok(v) => Some(v),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
    };
    let stage = match params.get("stage").map(String::as_str) {
        None | Some("") | Some("all") => None,
        Some(raw) => match B2bStage::parse(raw) {
            Ok(s) => Some(s),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
    };

    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    match store.list_b2b_leads(vertical, stage) {
        Ok((leads, summary)) => HttpResponse::json_ok(&json!({
            "leads": leads,
            "summary": summary,
            "storage_notice": B2B_STORAGE_NOTICE
        })),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_create_b2b_lead(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let organization = match required_non_empty_str(&parsed, "organization") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let vertical = match parsed.get("vertical") {
        None | Some(Value::Null) => B2bVertical::Other,
        Some(Value::String(raw)) => match B2bVertical::parse(raw) {
            Ok(v) => v,
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'vertical' must be a string",
            );
        }
    };

    let stage = match parsed.get("stage") {
        None | Some(Value::Null) => B2bStage::Prospect,
        Some(Value::String(raw)) => match B2bStage::parse(raw) {
            Ok(s) => s,
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'stage' must be a string");
        }
    };

    let location = match optional_string_field(&parsed, "location") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let contact_name = match optional_string_field(&parsed, "contact_name") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let contact_channel = match optional_string_field(&parsed, "contact_channel") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let rate_or_retainer = match optional_string_field(&parsed, "rate_or_retainer") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let pitch_angle = match optional_string_field(&parsed, "pitch_angle") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let last_draft = match optional_string_field(&parsed, "last_draft") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let explicit_id = parsed
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let lead_id = match explicit_id {
        Some(id) => id,
        None => {
            let base = slugify_answer_route_id(&organization);
            let mut chosen = base.clone();
            let mut suffix = 2_usize;
            while store.get_b2b_lead(&chosen).is_ok() {
                chosen = format!("{base}_{suffix}");
                suffix += 1;
            }
            chosen
        }
    };

    let row = B2bLead {
        id: lead_id,
        organization,
        vertical,
        location,
        contact_name,
        contact_channel,
        rate_or_retainer,
        stage,
        pitch_angle,
        last_draft,
        updated_at: String::new(),
    };

    match store.upsert_b2b_lead(&row) {
        Ok(saved) => HttpResponse::json(201, "Created", &json!({ "lead": saved })),
        Err(StoreError::InvalidB2bLead(msg)) => HttpResponse::json_error(400, "Bad Request", msg),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_update_b2b_lead(config: &LocalServerConfig, lead_id: &str, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let organization = match optional_string_field(&parsed, "organization") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let location = match optional_string_field(&parsed, "location") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let contact_name = match optional_string_field(&parsed, "contact_name") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let contact_channel = match optional_string_field(&parsed, "contact_channel") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let rate_or_retainer = match optional_string_field(&parsed, "rate_or_retainer") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let pitch_angle = match optional_string_field(&parsed, "pitch_angle") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let last_draft = match optional_string_field(&parsed, "last_draft") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let vertical = match parsed.get("vertical") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match B2bVertical::parse(raw) {
            Ok(v) => Some(v),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'vertical' must be a string",
            );
        }
    };

    let stage = match parsed.get("stage") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match B2bStage::parse(raw) {
            Ok(s) => Some(s),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'stage' must be a string");
        }
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let patch = B2bLeadPatch {
        organization,
        vertical,
        location,
        contact_name,
        contact_channel,
        rate_or_retainer,
        stage,
        pitch_angle,
        last_draft,
        updated_at: None,
    };

    match store.update_b2b_lead(lead_id, &patch) {
        Ok(updated) => HttpResponse::json_ok(&json!({ "lead": updated })),
        Err(StoreError::B2bLeadNotFound(_)) => {
            HttpResponse::json_error(404, "Not Found", format!("b2b lead '{lead_id}' not found"))
        }
        Err(StoreError::InvalidB2bLead(msg)) => HttpResponse::json_error(400, "Bad Request", msg),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_delete_b2b_lead(config: &LocalServerConfig, lead_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.delete_b2b_lead(lead_id) {
        Ok(()) => HttpResponse::json_ok(&json!({
            "deleted": true,
            "id": lead_id
        })),
        Err(StoreError::B2bLeadNotFound(_)) => {
            HttpResponse::json_error(404, "Not Found", format!("b2b lead '{lead_id}' not found"))
        }
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

/// Generates a strictly human-gated, vertical-tailored B2B consulting outreach draft for a lead,
/// persists `last_draft` in local SQLite, and NEVER sends any external message automatically.
fn api_draft_b2b_pitch(config: &LocalServerConfig, lead_id: &str, body: &[u8]) -> HttpResponse {
    let custom_focus = if body.iter().all(u8::is_ascii_whitespace) {
        None
    } else {
        match serde_json::from_slice::<Value>(body) {
            Ok(val) => match optional_string_field(&val, "focus") {
                Ok(v) => v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
                Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
            },
            Err(err) => {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    format!("invalid JSON: {err}"),
                );
            }
        }
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let lead = match store.get_b2b_lead(lead_id) {
        Ok(l) => l,
        Err(StoreError::B2bLeadNotFound(_)) => {
            return HttpResponse::json_error(
                404,
                "Not Found",
                format!("b2b lead '{lead_id}' not found"),
            );
        }
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let (subject, draft_body) = build_b2b_pitch_draft(&lead, custom_focus.as_deref());
    let persisted_draft = format!("Subject: {subject}\n\n{draft_body}");

    let updated = match store.update_b2b_lead(
        lead_id,
        &B2bLeadPatch {
            last_draft: Some(persisted_draft),
            ..B2bLeadPatch::default()
        },
    ) {
        Ok(l) => l,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    HttpResponse::json_ok(&json!({
        "subject": subject,
        "body": draft_body,
        "requires_human_send": true,
        "lead": updated
    }))
}

fn build_b2b_pitch_draft(lead: &B2bLead, custom_focus: Option<&str>) -> (String, String) {
    let greeting = if lead.contact_name.trim().is_empty() {
        format!("Hi {} team,", lead.organization)
    } else {
        format!("Hi {},", lead.contact_name.trim())
    };

    let (subject_tag, capability_line, proof_line) = match lead.vertical {
        B2bVertical::LegalAi => (
            "Deterministic Legal AI Verification & Rust Pipelines",
            "building auditable Rust retrieval, citation-verification, and fail-closed agent evaluation harnesses for legal AI products",
            "Dabney.moe ships formal state-machine verification (TLA+/Kani), deterministic extraction pipelines, and zero-leakage document boundaries so legal outputs remain defensible under audit.",
        ),
        B2bVertical::BoutiqueLaw => (
            "Confidential Local-First AI & E-Discovery Automation",
            "deploying private, local-first document indexing, matter-intake workflows, and verifiable drafting assistants tailored for boutique law practices",
            "Dabney.moe emphasizes strict client-confidentiality boundaries (local SQLite/on-prem execution, zero third-party training retention, and human-in-the-loop review gates).",
        ),
        B2bVertical::GpuCompute => (
            "GPU Compute, CUDA/Vulkan Optimization & Rust Control Planes",
            "hardening GPU scheduling control planes, CUDA/Vulkan kernel throughput, and OpenTelemetry cluster observability",
            "Dabney.moe brings hands-on Rust systems engineering, low-overhead telemetry, and deterministic benchmark harnesses to cut tail latency and improve accelerator utilization.",
        ),
        B2bVertical::HealthcareCompliance => (
            "Zero-PHI Clinical Systems & Verifiable HIPAA Architecture",
            "architecting zero-PHI data boundaries, TLA+-verified clinical workflows, and automated HIPAA compliance evidence pipelines",
            "Dabney.moe specializes in fail-closed privacy gates and formally checked state transitions so healthcare AI teams can ship rapidly without compliance surprises.",
        ),
        B2bVertical::RustSystems => (
            "High-Assurance Rust Systems & Formal Verification Consulting",
            "delivering production Rust architecture, memory-safe refactors, Kani/TLA+ verification, and sandboxed CI infrastructure",
            "Dabney.moe helps engineering teams eliminate concurrency and boundary defects with minimal runtime overhead and clean, maintainable Rust crates.",
        ),
        B2bVertical::Other => (
            "Senior Systems, AI Infrastructure & Verification Consulting",
            "accelerating high-reliability Rust/AI systems, deterministic agent tooling, and observability-first infrastructure",
            "Dabney.moe partners with technical teams on tightly scoped sprints or fractional retainers with clear deliverables and auditable engineering quality.",
        ),
    };

    let subject = format!("{} — {subject_tag} (Dabney.moe)", lead.organization);

    let trimmed_angle = lead.pitch_angle.trim().trim_end_matches('.');
    let angle_line = if !trimmed_angle.is_empty() {
        format!(
            "Specifically for {}, I noticed a strong fit around: {trimmed_angle}.",
            lead.organization
        )
    } else {
        format!(
            "I would be glad to compare notes on where deterministic engineering can unblock {}'s current roadmap.",
            lead.organization
        )
    };

    let focus_clause = custom_focus
        .map(|f| format!("\n\nAdditional focus: {f}"))
        .unwrap_or_default();

    let scope_line = if !lead.rate_or_retainer.trim().is_empty() {
        format!(
            "We typically structure engagements as a focused sprint or fractional retainer (indicative target: {}).",
            lead.rate_or_retainer.trim()
        )
    } else {
        "We typically start with a fixed-scope 2-week architecture/implementation sprint or a fractional monthly retainer.".to_owned()
    };

    let body = format!(
        "{greeting}\n\n\
        I run Dabney.moe, an independent systems and AI engineering consultancy focused on {capability_line}.\n\n\
        {angle_line} {proof_line}{focus_clause}\n\n\
        {scope_line} Would you be open to a brief 20-minute scoping call next week?\n\n\
        Best regards,\n\
        Dabney.moe Consulting\n\
        [Human-Gated Draft — review, personalize, and send manually; never auto-sent]"
    );

    (subject, body)
}

/// Local-only candidate profile JSON stored beside the database.
pub(crate) fn resolve_apply_profile_path(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("profile.local.json")
}

fn resolve_apply_orchestrator_dir() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("HUNT_ORCHESTRATOR_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let candidate = Path::new(trimmed);
            if candidate
                .join("hunt_orchestrator/apply_runner.py")
                .is_file()
            {
                return fs::canonicalize(candidate).ok();
            }
        }
    }
    [
        Path::new("orchestrator"),
        Path::new("../orchestrator"),
        Path::new("../../orchestrator"),
        Path::new("../../../orchestrator"),
    ]
    .into_iter()
    .find(|p| p.join("hunt_orchestrator/apply_runner.py").is_file())
    .and_then(|p| fs::canonicalize(p).ok())
}

fn probe_python_and_playwright() -> (bool, bool) {
    *APPLY_CAPABILITIES_CACHE.get_or_init(|| {
        let output = ProcessCommand::new("python3")
            .args([
                "-c",
                "import importlib.util, sys; sys.exit(0 if importlib.util.find_spec('playwright') else 42)",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        match output {
            Ok(st) if st.success() => (true, true),
            Ok(st) if st.code() == Some(42) => (true, false),
            Ok(_) => (true, false),
            Err(_) => (false, false),
        }
    })
}

fn load_apply_profile_json(profile_path: &Path) -> (bool, Value) {
    let Ok(raw) = fs::read_to_string(profile_path) else {
        return (false, json!({}));
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => {
            let configured = map.values().any(|v| match v {
                Value::String(s) => !s.trim().is_empty(),
                Value::Bool(_) | Value::Number(_) => true,
                _ => false,
            });
            (configured, Value::Object(map))
        }
        _ => (false, json!({})),
    }
}

fn api_list_apply_runs(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let runs = match store.list_apply_runs() {
        Ok(r) => r,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let verified_answers_count = store
        .list_candidate_answers(None, Some(AnswerStatus::Verified))
        .map_or(0, |(_, summary)| summary.verified);
    let profile_path = resolve_apply_profile_path(&config.db_path);
    let (profile_configured, _) = load_apply_profile_json(&profile_path);
    let (python_available, playwright_available) = if config.demo_info.is_some() {
        (true, false)
    } else {
        probe_python_and_playwright()
    };
    let resume_dir = resolve_live_resume_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    HttpResponse::json_ok(&json!({
        "runs": runs,
        "capabilities": {
            "playwright_available": playwright_available,
            "python_available": python_available,
            "profile_configured": profile_configured,
            "verified_answers_count": verified_answers_count,
            "resume_dir": resume_dir,
            "supported_ats": SUPPORTED_APPLY_ATS
        },
        "storage_notice": APPLY_STORAGE_NOTICE
    }))
}

fn api_create_apply_run(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let (parsed, unique_ids, mode) = match parse_apply_batch_request(body) {
        Ok(parts) => parts,
        Err(resp) => return resp,
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let mut gate = match ApplyGate::open(&store, config.clock.today()) {
        Ok(g) => g,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let verdicts = match judge_apply_batch(&store, &mut gate, &unique_ids) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let Some(review_token) = parsed.get("review_token").and_then(Value::as_str) else {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            "field 'review_token' is required: review the exact batch via POST /api/apply/review first",
        );
    };
    let blocked: Vec<Value> = verdicts
        .iter()
        .filter_map(|(opp, verdict)| {
            verdict.as_ref().err().map(|block| {
                json!({
                    "opportunity_id": opp.id.as_str(),
                    "reason": block.reason(),
                    "next_action": block.next_action(),
                })
            })
        })
        .collect();
    if !blocked.is_empty() {
        return HttpResponse::json(
            409,
            "Conflict",
            &json!({
                "error": "pre-flight recheck blocked roles in this batch; remove them and review again",
                "blocked": blocked,
            }),
        );
    }
    if review_token != apply_review_token(mode, &gate.today, &verdicts) {
        return HttpResponse::json_error(
            409,
            "Conflict",
            "batch changed since review: the IDs, mode, records or campaign day differ; review again",
        );
    }

    let seq = APPLY_RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let run_id = format!("apply-{seq}-{nanos}");

    let items: Vec<ApplyRunItem> = verdicts
        .into_iter()
        .enumerate()
        .map(|(idx, (opp, verdict))| {
            let resume_path = match verdict {
                Ok(ResumeEvidence::Verified(path)) => path.display().to_string(),
                _ => opp.resume.trim().to_owned(),
            };
            ApplyRunItem {
                id: format!("{run_id}-item-{}", idx + 1),
                run_id: run_id.clone(),
                opportunity_id: opp.id.as_str().to_owned(),
                company: opp.company_name.clone(),
                role: opp.role.clone(),
                ats: opp.ats.as_str().to_ascii_lowercase(),
                apply_url: opp.url.clone(),
                resume_path,
                status: ApplyItemStatus::Pending,
                missing_questions: Vec::new(),
                provided_code: None,
                confirmation_url: None,
                last_message: "Pre-flight safety checks passed; batch approved after review."
                    .to_owned(),
                updated_at: String::new(),
            }
        })
        .collect();

    match store.create_apply_run(&run_id, mode, &items) {
        Ok(created) => HttpResponse::json(201, "Created", &json!({ "run": created })),
        Err(StoreError::InvalidApplyRun(msg)) => HttpResponse::json_error(400, "Bad Request", msg),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn parse_apply_batch_request(body: &[u8]) -> Result<(Value, Vec<String>, ApplyMode), HttpResponse> {
    let parsed: Value = serde_json::from_slice(body).map_err(|err| {
        HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"))
    })?;
    let Some(raw_ids) = parsed.get("opportunity_ids").and_then(Value::as_array) else {
        return Err(HttpResponse::json_error(
            400,
            "Bad Request",
            "field 'opportunity_ids' must be a non-empty array of strings",
        ));
    };
    let mut unique_ids: Vec<String> = Vec::new();
    for entry in raw_ids {
        let Some(s) = entry.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(HttpResponse::json_error(
                400,
                "Bad Request",
                "every entry in 'opportunity_ids' must be a non-empty string",
            ));
        };
        if !unique_ids.iter().any(|existing| existing == s) {
            unique_ids.push(s.to_owned());
        }
    }
    if unique_ids.is_empty() {
        return Err(HttpResponse::json_error(
            400,
            "Bad Request",
            "field 'opportunity_ids' must contain at least one opportunity id",
        ));
    }
    let mode = match parsed.get("mode") {
        None | Some(Value::Null) => ApplyMode::DryRun,
        Some(Value::String(raw)) => ApplyMode::parse(raw)
            .map_err(|err| HttpResponse::json_error(400, "Bad Request", err.to_string()))?,
        Some(_) => {
            return Err(HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'mode' must be a string",
            ));
        }
    };
    Ok((parsed, unique_ids, mode))
}

type ApplyVerdict = (Opportunity, Result<ResumeEvidence, ApplyBlock>);

/// Loads each requested opportunity in order and runs it through the shared gate,
/// reserving rolling-cap slots for earlier eligible roles at the same employer.
fn judge_apply_batch(
    store: &SqliteStore,
    gate: &mut ApplyGate,
    ids: &[String],
) -> Result<Vec<ApplyVerdict>, HttpResponse> {
    let mut reserved: BTreeMap<String, usize> = BTreeMap::new();
    let mut verdicts = Vec::with_capacity(ids.len());
    for raw in ids {
        let opp_id = OpportunityId::parse(raw)
            .map_err(|err| HttpResponse::json_error(400, "Bad Request", err.to_string()))?;
        let opp = match store.get_opportunity(&opp_id) {
            Ok(o) => o,
            Err(StoreError::NotFound(_)) => {
                return Err(HttpResponse::json_error(
                    404,
                    "Not Found",
                    format!("opportunity '{opp_id}' not found"),
                ));
            }
            Err(err) => {
                return Err(HttpResponse::json_error(
                    500,
                    "Internal Server Error",
                    err.to_string(),
                ))
            }
        };
        let slot = reserved
            .entry(opp.company_slug.as_str().to_owned())
            .or_default();
        let verdict = gate.check(store, &opp, *slot, None).map_err(|err| {
            HttpResponse::json_error(500, "Internal Server Error", err.to_string())
        })?;
        if verdict.is_ok() {
            *slot += 1;
        }
        verdicts.push((opp, verdict));
    }
    Ok(verdicts)
}

/// Binds an approval to the exact reviewed batch: order of IDs, mode, campaign day and
/// every field the operator saw. Any change produces a different token.
fn apply_review_token(mode: ApplyMode, today: &CalendarDate, verdicts: &[ApplyVerdict]) -> String {
    let mut canonical = format!("v1\u{1f}{}\u{1f}{today}", mode.as_str());
    for (opp, _) in verdicts {
        for field in [
            opp.id.as_str(),
            opp.req_id.as_str(),
            opp.company_name.as_str(),
            opp.role.as_str(),
            opp.ats.as_str(),
            opp.url.as_str(),
            opp.resume.as_str(),
            opp.status.as_tracker_str(),
        ] {
            canonical.push('\u{1e}');
            canonical.push_str(field);
        }
    }
    sha256_hex(canonical.as_bytes())
}

fn apply_verdict_json(opp: &Opportunity, verdict: &Result<ResumeEvidence, ApplyBlock>) -> Value {
    let (eligible, resume_verified, reason, next_action) = match verdict {
        Ok(ResumeEvidence::Verified(_)) => (true, true, Value::Null, Value::Null),
        Ok(ResumeEvidence::Unchecked) => (true, false, Value::Null, Value::Null),
        Err(block) => (
            false,
            false,
            Value::String(block.reason()),
            Value::String(block.next_action().to_owned()),
        ),
    };
    json!({
        "opportunity_id": opp.id.as_str(),
        "company": opp.company_name,
        "role": opp.role,
        "req_id": opp.req_id,
        "ats": opp.ats.as_str(),
        "url": opp.url,
        "resume": opp.resume,
        "status": opp.status.as_tracker_str(),
        "eligible": eligible,
        "resume_verified": resume_verified,
        "reason": reason,
        "next_action": next_action,
    })
}

/// Pre-flight triage of every pre-submission role, judged one at a time.
fn api_apply_queue(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let mut gate = match ApplyGate::open(&store, config.clock.today()) {
        Ok(g) => g,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let opps = match store.list_opportunities() {
        Ok(o) => o,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let mut roles = Vec::new();
    for opp in opps.iter().filter(|o| o.status.is_pre_submission()) {
        match gate.check(&store, opp, 0, None) {
            Ok(verdict) => roles.push(apply_verdict_json(opp, &verdict)),
            Err(err) => {
                return HttpResponse::json_error(500, "Internal Server Error", err.to_string())
            }
        }
    }
    HttpResponse::json_ok(&json!({
        "today": gate.today.to_string(),
        "roles": roles,
    }))
}

/// Rechecks an exact batch and, when every role passes, issues a token binding approval to it.
fn api_apply_review(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let (_, ids, mode) = match parse_apply_batch_request(body) {
        Ok(parts) => parts,
        Err(resp) => return resp,
    };
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let mut gate = match ApplyGate::open(&store, config.clock.today()) {
        Ok(g) => g,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let verdicts = match judge_apply_batch(&store, &mut gate, &ids) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let blocked_count = verdicts.iter().filter(|(_, v)| v.is_err()).count();
    let review_token =
        (blocked_count == 0).then(|| apply_review_token(mode, &gate.today, &verdicts));
    HttpResponse::json_ok(&json!({
        "mode": mode.as_str(),
        "today": gate.today.to_string(),
        "items": verdicts
            .iter()
            .map(|(opp, verdict)| apply_verdict_json(opp, verdict))
            .collect::<Vec<_>>(),
        "blocked_count": blocked_count,
        "review_token": review_token,
    }))
}

/// Reruns the shared gate over every dispatchable item immediately before the runner
/// starts, marking any role that no longer passes as `preflight_blocked`.
fn recheck_apply_run_before_dispatch(
    store: &mut SqliteStore,
    run: ApplyRunWithItems,
    today: CalendarDate,
) -> Result<ApplyRunWithItems, StoreError> {
    let mut gate = ApplyGate::open(store, today)?;
    let mut reserved: BTreeMap<String, usize> = BTreeMap::new();
    let mut blocks: Vec<(String, String)> = Vec::new();
    for item in run.items.iter().filter(|i| i.status.is_dispatchable()) {
        let reason = match OpportunityId::parse(&item.opportunity_id) {
            Err(err) => Some(format!("Pre-flight recheck: invalid opportunity id: {err}")),
            Ok(opp_id) => match store.get_opportunity(&opp_id) {
                Err(StoreError::NotFound(_)) => {
                    Some("Pre-flight recheck: opportunity no longer exists".to_owned())
                }
                Err(err) => return Err(err),
                Ok(opp) => {
                    let slot = reserved
                        .entry(opp.company_slug.as_str().to_owned())
                        .or_default();
                    match gate.check(store, &opp, *slot, Some(run.run.id.as_str()))? {
                        Ok(_) => {
                            *slot += 1;
                            None
                        }
                        Err(block) => Some(block.reason()),
                    }
                }
            },
        };
        if let Some(reason) = reason {
            blocks.push((item.id.clone(), reason));
        }
    }
    if blocks.is_empty() {
        return Ok(run);
    }
    let mut latest = run;
    for (item_id, reason) in blocks {
        latest = store.update_apply_item(
            &latest.run.id.clone(),
            &item_id,
            &ApplyItemUpdate {
                status: ApplyItemStatus::PreflightBlocked,
                missing_questions: None,
                confirmation_url: None,
                clear_provided_code: true,
                last_message: reason,
            },
        )?;
    }
    Ok(latest)
}

fn spawn_apply_runner_process(
    config: &LocalServerConfig,
    run_id: &str,
    mode: ApplyMode,
    provide_code: Option<(&str, &str)>,
) -> Result<bool, String> {
    let Some(orch_dir) = resolve_apply_orchestrator_dir() else {
        return Err("orchestrator/hunt_orchestrator/apply_runner.py not found".to_owned());
    };
    let profile_path = resolve_apply_profile_path(&config.db_path);
    let resume_dir = resolve_live_resume_dir();

    let mut cmd = ProcessCommand::new("python3");
    cmd.args(["-m", "hunt_orchestrator.apply_runner"])
        .arg("--db")
        .arg(&config.db_path)
        .arg("--run-id")
        .arg(run_id)
        .arg("--mode")
        .arg(mode.as_str())
        .arg("--profile")
        .arg(&profile_path)
        .env("PYTHONPATH", &orch_dir)
        .stdin(Stdio::null());

    if let Some(ref dir) = resume_dir {
        cmd.arg("--resume-dir").arg(dir);
    }
    if let Some((item_id, code)) = provide_code {
        cmd.args(["--provide-code", item_id, code]);
    }

    if mode == ApplyMode::DryRun {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|err| format!("failed to launch python3 apply_runner: {err}"))?;
        let deadline = Instant::now() + APPLY_DRY_RUN_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        return Ok(true);
                    }
                    let mut stderr_buf = String::new();
                    if let Some(mut err_pipe) = child.stderr.take() {
                        let _ = err_pipe.read_to_string(&mut stderr_buf);
                    }
                    return Err(format!(
                        "apply_runner dry_run exited with status {:?}: {}",
                        status.code(),
                        stderr_buf.trim()
                    ));
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("apply_runner dry_run timed out".to_owned());
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("error waiting for apply_runner: {err}"));
                }
            }
        }
    } else {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        let _child = cmd
            .spawn()
            .map_err(|err| format!("failed to spawn python3 apply_runner: {err}"))?;
        Ok(true)
    }
}

fn api_start_apply_run(config: &LocalServerConfig, run_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let existing = match store.get_apply_run(run_id) {
        Ok(r) => r,
        Err(StoreError::ApplyRunNotFound(_)) => {
            return HttpResponse::json_error(
                404,
                "Not Found",
                format!("apply run '{run_id}' not found"),
            );
        }
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    if matches!(
        existing.run.status,
        ApplyRunStatus::Completed | ApplyRunStatus::Cancelled
    ) {
        return HttpResponse::json_error(
            409,
            "Conflict",
            format!(
                "apply run '{run_id}' is {}; review a new batch instead",
                existing.run.status.as_str()
            ),
        );
    }
    let existing =
        match recheck_apply_run_before_dispatch(&mut store, existing, config.clock.today()) {
            Ok(run) => run,
            Err(err) => {
                return HttpResponse::json_error(500, "Internal Server Error", err.to_string())
            }
        };
    if !existing
        .items
        .iter()
        .any(|item| item.status.is_dispatchable())
    {
        return HttpResponse::json(
            409,
            "Conflict",
            &json!({
                "error": "pre-flight recheck left no dispatchable roles in this run",
                "run": existing,
            }),
        );
    }

    if config.demo_info.is_some() {
        let pending_items: Vec<ApplyRunItem> = existing
            .items
            .iter()
            .filter(|i| i.status == ApplyItemStatus::Pending)
            .cloned()
            .collect();
        let mut latest = existing;
        for (idx, item) in pending_items.iter().enumerate() {
            let update = match idx {
                0 => ApplyItemUpdate {
                    status: ApplyItemStatus::Confirmed,
                    missing_questions: Some(Vec::new()),
                    confirmation_url: Some(format!(
                        "https://example.org/jobs/{}/confirmation",
                        item.opportunity_id
                    )),
                    clear_provided_code: true,
                    last_message: "Demo simulation: pre-flight clean, application confirmed."
                        .to_owned(),
                },
                1 => ApplyItemUpdate {
                    status: ApplyItemStatus::NeedsInput,
                    missing_questions: Some(vec![
                        "What is your earliest available start date and notice period?".to_owned(),
                    ]),
                    confirmation_url: None,
                    clear_provided_code: false,
                    last_message:
                        "Demo simulation: paused on unverified question — add to Answer Vault."
                            .to_owned(),
                },
                2 => ApplyItemUpdate {
                    status: ApplyItemStatus::CodeRequired,
                    missing_questions: Some(Vec::new()),
                    confirmation_url: None,
                    clear_provided_code: false,
                    last_message:
                        "Demo simulation: awaiting 8-character email security code to resume."
                            .to_owned(),
                },
                _ => ApplyItemUpdate {
                    status: ApplyItemStatus::Drafted,
                    missing_questions: Some(Vec::new()),
                    confirmation_url: None,
                    clear_provided_code: false,
                    last_message: "Demo simulation: draft filled and paused before Submit."
                        .to_owned(),
                },
            };
            latest = match store.update_apply_item(run_id, &item.id, &update) {
                Ok(updated) => updated,
                Err(err) => {
                    return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
                }
            };
        }
        return HttpResponse::json_ok(&json!({ "run": latest, "launched": true }));
    }

    // Live mode: mark running before launching subprocess
    if let Err(err) = store.update_apply_run_status(run_id, ApplyRunStatus::Running) {
        return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
    }
    let mode = existing.run.mode;
    drop(store);

    if let Err(err) = spawn_apply_runner_process(config, run_id, mode, None) {
        if let Ok(mut fallback_store) = SqliteStore::open(&config.db_path) {
            let _ = fallback_store.update_apply_run_status(run_id, ApplyRunStatus::Failed);
        }
        return HttpResponse::json_error(500, "Internal Server Error", err);
    }

    let refreshed_store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match refreshed_store.get_apply_run(run_id) {
        Ok(run) => HttpResponse::json_ok(&json!({ "run": run, "launched": true })),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_provide_apply_code(config: &LocalServerConfig, run_id: &str, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };
    let item_id = match required_non_empty_str(&parsed, "item_id") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let code = match required_non_empty_str(&parsed, "code") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let updated = match store.set_apply_item_code(run_id, &item_id, &code) {
        Ok(r) => r,
        Err(StoreError::ApplyRunNotFound(_)) | Err(StoreError::ApplyRunItemNotFound { .. }) => {
            return HttpResponse::json_error(
                404,
                "Not Found",
                format!("apply run '{run_id}' or item '{item_id}' not found"),
            );
        }
        Err(StoreError::InvalidApplyRun(msg)) => {
            return HttpResponse::json_error(400, "Bad Request", msg);
        }
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    if config.demo_info.is_some() {
        let update = ApplyItemUpdate {
            status: ApplyItemStatus::Confirmed,
            missing_questions: None,
            confirmation_url: Some(format!("https://example.org/confirmation/{item_id}")),
            clear_provided_code: true,
            last_message: "Security code accepted in demo mode; application confirmed.".to_owned(),
        };
        return match store.update_apply_item(run_id, &item_id, &update) {
            Ok(confirmed_run) => HttpResponse::json_ok(&json!({ "run": confirmed_run })),
            Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
        };
    }

    let mode = updated.run.mode;
    drop(store);
    if resolve_apply_orchestrator_dir().is_some() {
        let _ = spawn_apply_runner_process(config, run_id, mode, Some((&item_id, &code)));
    }

    let refreshed_store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match refreshed_store.get_apply_run(run_id) {
        Ok(run) => HttpResponse::json_ok(&json!({ "run": run })),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_cancel_apply_run(config: &LocalServerConfig, run_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.cancel_apply_run(run_id) {
        Ok(run) => HttpResponse::json_ok(&json!({ "run": run })),
        Err(StoreError::ApplyRunNotFound(_)) => {
            HttpResponse::json_error(404, "Not Found", format!("apply run '{run_id}' not found"))
        }
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_get_apply_profile(config: &LocalServerConfig) -> HttpResponse {
    let profile_path = resolve_apply_profile_path(&config.db_path);
    let (configured, profile) = load_apply_profile_json(&profile_path);
    HttpResponse::json_ok(&json!({
        "configured": configured,
        "profile": profile
    }))
}

fn api_put_apply_profile(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };
    let profile_obj = match parsed {
        Value::Object(mut top) => match top.remove("profile") {
            Some(Value::Object(nested)) => Value::Object(nested),
            Some(_) => {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    "field 'profile' must be a JSON object",
                );
            }
            None => Value::Object(top),
        },
        _ => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "profile payload must be a JSON object",
            );
        }
    };

    let profile_path = resolve_apply_profile_path(&config.db_path);
    if let Some(parent) = profile_path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(err) = fs::create_dir_all(parent) {
                return HttpResponse::json_error(
                    500,
                    "Internal Server Error",
                    format!("failed to create profile directory: {err}"),
                );
            }
        }
    }
    let serialized = match serde_json::to_string_pretty(&profile_obj) {
        Ok(s) => format!("{s}\n"),
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    if let Err(err) = fs::write(&profile_path, serialized) {
        return HttpResponse::json_error(
            500,
            "Internal Server Error",
            format!("failed to save local profile: {err}"),
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&profile_path, fs::Permissions::from_mode(0o600));
    }

    let (configured, saved) = load_apply_profile_json(&profile_path);
    HttpResponse::json_ok(&json!({
        "configured": configured,
        "profile": saved
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BitwardenVaultStatus {
    installed: bool,
    status: &'static str,
    server_url: Option<String>,
    hint: String,
}

impl BitwardenVaultStatus {
    fn to_json(&self) -> Value {
        json!({
            "installed": self.installed,
            "status": self.status,
            "server_url": self.server_url,
            "hint": self.hint,
            "unlock_command": BW_UNLOCK_COMMAND_HINT,
            "supported_ats": SUPPORTED_APPLY_ATS
        })
    }
}

fn bitwarden_status_hint(status: &str, installed: bool) -> String {
    if !installed || status == "unavailable" {
        return "Install Bitwarden CLI (`bw`) to enable Workday credential autofill.".to_owned();
    }
    match status {
        "unlocked" => {
            "Bitwarden vault unlocked — ready for Workday credential lookup and creation."
                .to_owned()
        }
        "locked" => {
            format!("Bitwarden vault is locked — run `{BW_UNLOCK_COMMAND_HINT}` in your shell.")
        }
        "unauthenticated" => format!(
            "Bitwarden CLI is not logged in — run `{BW_UNLOCK_COMMAND_HINT}` in your shell."
        ),
        _ => "Bitwarden CLI status unavailable.".to_owned(),
    }
}

fn parse_bitwarden_status_json(stdout: &str) -> BitwardenVaultStatus {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(stdout.trim()) else {
        return BitwardenVaultStatus {
            installed: true,
            status: "unavailable",
            server_url: None,
            hint: bitwarden_status_hint("unavailable", true),
        };
    };

    let status = match map
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("unlocked") => "unlocked",
        Some("locked") => "locked",
        Some("unauthenticated") => "unauthenticated",
        _ => "unavailable",
    };

    // Strictly extract only non-secret serverUrl; NEVER forward userEmail, userId, or tokens.
    let server_url = map
        .get("serverUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            if status == "unavailable" {
                None
            } else {
                Some("https://vault.bitwarden.com".to_owned())
            }
        });

    BitwardenVaultStatus {
        installed: true,
        status,
        server_url,
        hint: bitwarden_status_hint(status, true),
    }
}

fn probe_bitwarden_vault_status(bw_bin: &str) -> BitwardenVaultStatus {
    let mut child = match ProcessCommand::new(bw_bin)
        .arg("status")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return BitwardenVaultStatus {
                installed: false,
                status: "unavailable",
                server_url: None,
                hint: bitwarden_status_hint("unavailable", false),
            };
        }
        Err(_) => {
            return BitwardenVaultStatus {
                installed: true,
                status: "unavailable",
                server_url: None,
                hint: bitwarden_status_hint("unavailable", true),
            };
        }
    };

    let deadline = Instant::now() + BW_STATUS_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_exit_status)) => {
                let mut buf = String::new();
                if let Some(stdout_pipe) = child.stdout.take() {
                    let _ = stdout_pipe.take(8192).read_to_string(&mut buf);
                }
                return parse_bitwarden_status_json(&buf);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return BitwardenVaultStatus {
                        installed: true,
                        status: "unavailable",
                        server_url: None,
                        hint: "Bitwarden CLI (`bw status`) timed out after 3s.".to_owned(),
                    };
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return BitwardenVaultStatus {
                    installed: true,
                    status: "unavailable",
                    server_url: None,
                    hint: bitwarden_status_hint("unavailable", true),
                };
            }
        }
    }
}

fn api_get_apply_vault_status(config: &LocalServerConfig) -> HttpResponse {
    if config.demo_info.is_some() {
        let demo_status = BitwardenVaultStatus {
            installed: true,
            status: "locked",
            server_url: Some("https://vault.bitwarden.com".to_owned()),
            hint: format!(
                "Demo mode — unlock Bitwarden locally with `{BW_UNLOCK_COMMAND_HINT}` for Workday autofill."
            ),
        };
        return HttpResponse::json_ok(&demo_status.to_json());
    }

    let bw_bin = std::env::var("HUNT_BW_BIN")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "bw".to_owned());
    let status = probe_bitwarden_vault_status(&bw_bin);
    HttpResponse::json_ok(&status.to_json())
}

const HYBRID_SEARCH_ENGINE_LABEL: &str = "hunt-search (BM25 + 256d HashedNgram Vector + RRF-60)";

fn api_hybrid_search(config: &LocalServerConfig, query_str: &str) -> HttpResponse {
    let started = Instant::now();
    let params = parse_query_params(query_str);
    let q = params.get("q").map(String::as_str).unwrap_or("").trim();
    let kind_raw = params
        .get("kind")
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("all")
        .to_ascii_lowercase();

    if !matches!(
        kind_raw.as_str(),
        "all"
            | "opportunity"
            | "answer"
            | "b2b_lead"
            | "thread"
            | "practice"
            | "assessment"
            | "watchlist"
            | "watched_company"
            | "discovered_posting"
            | "prep_module"
            | "citation"
    ) {
        return HttpResponse::json_error(
            400,
            "Bad Request",
            format!(
                "invalid search kind '{kind_raw}'; expected all, opportunity, answer, b2b_lead, thread, practice, assessment, watchlist, watched_company, discovered_posting, prep_module, or citation"
            ),
        );
    }

    let limit = match params.get("limit") {
        None => 20_usize,
        Some(raw) => match raw.trim().parse::<usize>() {
            Ok(v) if (1..=50).contains(&v) => v,
            _ => {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    "query parameter 'limit' must be an integer between 1 and 50",
                );
            }
        },
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let _ = seed_default_practice_problems_if_empty(&mut store);
    let _ = store.seed_default_prep_studio_if_empty();

    let mut docs = Vec::new();
    let mut meta: BTreeMap<(String, String), (&'static str, String)> = BTreeMap::new();

    // 1. Opportunities (Ledger)
    if let Ok(opps) = store.list_opportunities() {
        for opp in opps {
            meta.insert(
                ("opportunity".to_owned(), opp.id.as_str().to_owned()),
                ("ledger", opp.status.as_tracker_str().to_owned()),
            );
            docs.push(opportunity_search_document(&opp));
        }
    }

    // 2. Candidate Answers (Answer Vault)
    if let Ok((answers, _)) = store.list_candidate_answers(None, None) {
        for ans in answers {
            let status_str = ans.status.as_str().to_owned();
            let cat_str = ans.category.as_str().to_owned();
            let body = format!("{} {}", ans.answer_text, ans.notes);
            let mut facets = BTreeMap::new();
            facets.insert("status".to_owned(), vec![status_str.clone()]);
            facets.insert("category".to_owned(), vec![cat_str.clone()]);

            meta.insert(
                ("answer".to_owned(), ans.id.clone()),
                ("answers", status_str),
            );
            docs.push(SearchDocument {
                id: ans.id,
                kind: "answer".to_owned(),
                title: ans.question_pattern,
                subtitle: format!("{cat_str} · hits {}", ans.hit_count),
                body,
                tags: vec![cat_str, ans.status.as_str().to_owned()],
                facets,
            });
        }
    }

    // 3. B2B Contracting Leads (Contracts & B2B)
    if let Ok((leads, _)) = store.list_b2b_leads(None, None) {
        for lead in leads {
            let stage_str = lead.stage.as_str().to_owned();
            let vertical_str = lead.vertical.as_str().to_owned();
            let body = format!(
                "{} | {} | {} | {}",
                lead.pitch_angle, lead.contact_name, lead.contact_channel, lead.rate_or_retainer
            );
            let mut facets = BTreeMap::new();
            facets.insert("vertical".to_owned(), vec![vertical_str.clone()]);
            facets.insert("stage".to_owned(), vec![stage_str.clone()]);

            meta.insert(
                ("b2b_lead".to_owned(), lead.id.clone()),
                ("contracts", stage_str),
            );
            docs.push(SearchDocument {
                id: lead.id,
                kind: "b2b_lead".to_owned(),
                title: lead.organization,
                subtitle: format!(
                    "{vertical_str} · {} · {}",
                    lead.location, lead.rate_or_retainer
                ),
                body,
                tags: vec![
                    vertical_str,
                    lead.stage.as_str().to_owned(),
                    "b2b".to_owned(),
                ],
                facets,
            });
        }
    }

    // 4. Recruiter Threads
    if let Ok(threads) = store.list_recruiter_threads() {
        for thread in threads {
            let chan_str = thread.channel.as_str().to_owned();
            let joined_msgs = thread
                .messages
                .iter()
                .map(|m| format!("{} {}", m.subject.as_deref().unwrap_or(""), m.body.as_str()))
                .collect::<Vec<_>>()
                .join(" ");
            let mut facets = BTreeMap::new();
            facets.insert("channel".to_owned(), vec![chan_str.clone()]);

            meta.insert(
                ("thread".to_owned(), thread.thread_id.clone()),
                ("threads", chan_str.clone()),
            );
            docs.push(SearchDocument {
                id: thread.thread_id,
                kind: "thread".to_owned(),
                title: thread.counterpart_label,
                subtitle: format!("{} · {}", thread.company_slug.as_str(), chan_str),
                body: joined_msgs,
                tags: vec![thread.company_slug.as_str().to_owned(), chan_str],
                facets,
            });
        }
    }

    // 5. Practice Lab Problems
    if let Ok(problems) = store.list_practice_problems() {
        for prob in problems {
            let diff_str = prob.difficulty.as_str().to_owned();
            let mut facets = BTreeMap::new();
            facets.insert("difficulty".to_owned(), vec![diff_str.clone()]);
            facets.insert("category".to_owned(), vec![prob.category.clone()]);

            meta.insert(
                ("practice".to_owned(), prob.id.clone()),
                ("practice", diff_str.clone()),
            );
            docs.push(SearchDocument {
                id: prob.id,
                kind: "practice".to_owned(),
                title: prob.title,
                subtitle: format!("{} · {}", diff_str, prob.category),
                body: format!("{} {}", prob.prompt_md, prob.constraints),
                tags: vec![diff_str, prob.category, "coding".to_owned()],
                facets,
            });
        }
    }

    // 6. Active Deadlines & Assessments
    if let Ok((assessments, _)) = store.list_assessments() {
        for assess in assessments {
            let status_str = assess.status.as_str().to_owned();
            let kind_str = assess.kind.as_str().to_owned();
            let mut facets = BTreeMap::new();
            facets.insert("status".to_owned(), vec![status_str.clone()]);
            facets.insert("assessment_kind".to_owned(), vec![kind_str.clone()]);

            meta.insert(
                ("assessment".to_owned(), assess.id.clone()),
                ("overview", status_str.clone()),
            );
            docs.push(SearchDocument {
                id: assess.id,
                kind: "assessment".to_owned(),
                title: format!("{} — {}", assess.company, assess.title),
                subtitle: format!(
                    "{} · due {} · {}m",
                    kind_str, assess.due_at, assess.duration_minutes
                ),
                body: assess.prep_notes,
                tags: vec![assess.company, kind_str, status_str],
                facets,
            });
        }
    }

    // 7. Watched Companies & New Discovered Postings (Watchlist Monitor)
    if let Ok(companies) = store.list_watched_companies() {
        let company_names: BTreeMap<String, (String, String)> = companies
            .iter()
            .map(|c| (c.id.clone(), (c.name.clone(), c.slug.clone())))
            .collect();

        for company in companies {
            let ats_str = company.ats.as_str().to_owned();
            let priority_str = company.priority.as_str().to_owned();
            let badge = if company.new_count > 0 {
                format!("{} new", company.new_count)
            } else {
                priority_str.clone()
            };
            let mut facets = BTreeMap::new();
            facets.insert("group".to_owned(), vec!["watchlist".to_owned()]);
            facets.insert("ats".to_owned(), vec![ats_str.clone()]);
            facets.insert("priority".to_owned(), vec![priority_str.clone()]);

            meta.insert(
                ("watched_company".to_owned(), company.id.clone()),
                ("watchlist", badge),
            );
            docs.push(SearchDocument {
                id: company.id,
                kind: "watched_company".to_owned(),
                title: company.name,
                subtitle: format!(
                    "{ats_str} · {} applied · {} new · {} open",
                    company.applied_count, company.new_count, company.open_count
                ),
                body: format!(
                    "{} {} {} {}",
                    company.board_token, company.keyword_filter, company.notes, company.careers_url
                ),
                tags: vec![company.slug, ats_str, priority_str, "watchlist".to_owned()],
                facets,
            });
        }

        if let Ok(postings) = store.list_discovered_postings(None, Some(PostingStatus::New)) {
            for posting in postings {
                let (comp_name, comp_slug) = if !posting.company_name.is_empty() {
                    (posting.company_name.clone(), posting.company_slug.clone())
                } else {
                    company_names
                        .get(&posting.company_id)
                        .cloned()
                        .unwrap_or_else(|| (posting.company_id.clone(), posting.company_id.clone()))
                };
                let status_str = posting.status.as_str().to_owned();
                let mut facets = BTreeMap::new();
                facets.insert("group".to_owned(), vec!["watchlist".to_owned()]);
                facets.insert("status".to_owned(), vec![status_str.clone()]);

                meta.insert(
                    ("discovered_posting".to_owned(), posting.id.clone()),
                    ("watchlist", status_str.clone()),
                );
                docs.push(SearchDocument {
                    id: posting.id,
                    kind: "discovered_posting".to_owned(),
                    title: format!("{comp_name} — {}", posting.title),
                    subtitle: format!(
                        "New Posting · {} · Req {}",
                        if posting.location.is_empty() {
                            "Unspecified"
                        } else {
                            posting.location.as_str()
                        },
                        posting.req_id
                    ),
                    body: format!(
                        "{} {} {} {}",
                        posting.ats.as_str(),
                        posting.location,
                        posting.req_id,
                        posting.url
                    ),
                    tags: vec![
                        comp_slug,
                        posting.req_id,
                        status_str,
                        "watchlist".to_owned(),
                    ],
                    facets,
                });
            }
        }
    }

    // 8. Interactive Interview Prep Modules
    if let Ok(modules) = store.list_prep_modules(None) {
        for module in modules {
            let track_str = module.track.as_str().to_owned();
            let diff_str = module.difficulty.as_str().to_owned();
            let mut facets = BTreeMap::new();
            facets.insert("track".to_owned(), vec![track_str.clone()]);
            facets.insert("difficulty".to_owned(), vec![diff_str.clone()]);

            meta.insert(
                ("prep_module".to_owned(), module.id.clone()),
                ("prep", format!("{}%", module.mastery_pct)),
            );
            docs.push(SearchDocument {
                id: module.id,
                kind: "prep_module".to_owned(),
                title: module.title,
                subtitle: format!("{track_str} · {diff_str} · {}% mastery", module.mastery_pct),
                body: format!("{} {}", module.plain_english_summary, module.body_markdown),
                tags: vec![track_str, diff_str, "prep".to_owned(), "study".to_owned()],
                facets,
            });
        }
    }

    // 8. Verified Educational Citations
    if let Ok(citations) = store.list_prep_citations(None) {
        for cite in citations {
            let mut facets = BTreeMap::new();
            facets.insert("topic_tag".to_owned(), vec![cite.topic_tag.clone()]);

            meta.insert(
                ("citation".to_owned(), cite.cite_key.clone()),
                ("prep", cite.topic_tag.clone()),
            );
            docs.push(SearchDocument {
                id: cite.cite_key.clone(),
                kind: "citation".to_owned(),
                title: cite.title,
                subtitle: cite.source_org,
                body: format!("{} {}", cite.plain_english_note, cite.key_takeaway),
                tags: vec![cite.cite_key, cite.topic_tag, "citation".to_owned()],
                facets,
            });
        }
    }

    let index = match HybridIndex::from_documents(docs) {
        Ok(idx) => idx,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let mut search_query = SearchQuery::new(q).with_limit(limit);
    if kind_raw == "watchlist" {
        search_query = search_query.with_facet("group", "watchlist");
    } else if kind_raw != "all" {
        search_query = search_query.with_facet("kind", kind_raw.clone());
    }

    let page = match index.search(&search_query) {
        Ok(p) => p,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let hits: Vec<Value> = page
        .hits
        .into_iter()
        .map(|h| {
            let (tab, badge) = meta
                .get(&(h.kind.clone(), h.id.clone()))
                .cloned()
                .unwrap_or(("overview", String::new()));
            json!({
                "id": h.id,
                "kind": h.kind,
                "title": h.title,
                "subtitle": h.subtitle,
                "tab": tab,
                "score": h.score,
                "lexical_score": h.lexical_score,
                "vector_score": h.vector_score,
                "match_mode": h.match_mode,
                "matched_terms": h.matched_terms,
                "snippet": h.snippet,
                "badge": badge
            })
        })
        .collect();

    let took_ms = (started.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

    HttpResponse::json_ok(&json!({
        "query": page.query,
        "kind": kind_raw,
        "total": page.total,
        "engine": HYBRID_SEARCH_ENGINE_LABEL,
        "took_ms": took_ms,
        "hits": hits
    }))
}

fn watchlist_mode_label(config: &LocalServerConfig) -> &'static str {
    if config.demo_info.is_some() {
        "demo_fixture"
    } else {
        "live_ats"
    }
}

fn watchlist_target_for_company(company: &WatchedCompany) -> WatchlistTarget {
    WatchlistTarget {
        company_id: company.id.clone(),
        company_name: company.name.clone(),
        ats: company.ats.as_str().to_owned(),
        board_token: company.board_token.clone(),
        careers_url: company.careers_url.clone(),
        keyword_filter: company.keyword_filter.clone(),
    }
}

fn api_get_watchlist(config: &LocalServerConfig, query_str: &str) -> HttpResponse {
    let params = parse_query_params(query_str);
    let company_filter = params
        .get("company_id")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let posting_status = match params.get("posting_status").map(String::as_str) {
        None | Some("") | Some("all") => None,
        Some(raw) => match PostingStatus::parse(raw) {
            Ok(st) => Some(st),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let auto_synced = match store.list_watched_companies() {
        Ok(existing) if existing.is_empty() => store.sync_watchlist_from_applications().ok(),
        Ok(_) => None,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let companies = match store.list_watched_companies() {
        Ok(list) => list,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let postings = match store.list_discovered_postings(company_filter, posting_status) {
        Ok(list) => list,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let summary = match store.watchlist_summary() {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    HttpResponse::json_ok(&json!({
        "companies": companies,
        "postings": postings,
        "summary": summary,
        "auto_synced": auto_synced,
        "mode": watchlist_mode_label(config)
    }))
}

fn api_create_watched_company(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let name = match required_non_empty_str(&parsed, "name") {
        Ok(v) => v.to_owned(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let slug = match optional_string_field(&parsed, "slug") {
        Ok(v) => v.filter(|s| !s.trim().is_empty()),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let ats = match parsed.get("ats") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw))
            if raw.trim().is_empty() || raw.trim().eq_ignore_ascii_case("unknown") =>
        {
            None
        }
        Some(Value::String(raw)) => match WatchAts::parse(raw) {
            Ok(v) => Some(v),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'ats' must be a string");
        }
    };
    let priority = match parsed.get("priority") {
        None | Some(Value::Null) => WatchPriority::Normal,
        Some(Value::String(raw)) if raw.trim().is_empty() => WatchPriority::Normal,
        Some(Value::String(raw)) => match WatchPriority::parse(raw) {
            Ok(v) => v,
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'priority' must be a string",
            );
        }
    };
    let watch_enabled = match parsed.get("watch_enabled") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'watch_enabled' must be a boolean",
            );
        }
    };
    let board_token = match optional_string_field(&parsed, "board_token") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let careers_url = match optional_string_field(&parsed, "careers_url") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let keyword_filter = match optional_string_field(&parsed, "keyword_filter") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let notes = match optional_string_field(&parsed, "notes") {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let input = NewWatchedCompany {
        slug,
        name,
        ats,
        board_token,
        careers_url,
        priority,
        watch_enabled,
        keyword_filter,
        notes,
    };

    match store.upsert_watched_company(&input) {
        Ok(company) => {
            let summary = store.watchlist_summary().ok();
            HttpResponse::json(
                201,
                "Created",
                &json!({ "company": company, "summary": summary }),
            )
        }
        Err(StoreError::InvalidWatchedCompany(msg)) => {
            HttpResponse::json_error(400, "Bad Request", msg)
        }
        Err(StoreError::PiiDetected(err)) => {
            HttpResponse::json_error(400, "Bad Request", err.to_string())
        }
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_update_watched_company(
    config: &LocalServerConfig,
    company_id: &str,
    body: &[u8],
) -> HttpResponse {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(val) => val,
        Err(err) => {
            return HttpResponse::json_error(400, "Bad Request", format!("invalid JSON: {err}"));
        }
    };

    let name = match optional_string_field(&parsed, "name") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let ats = match parsed.get("ats") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match WatchAts::parse(raw) {
            Ok(v) => Some(v),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(400, "Bad Request", "field 'ats' must be a string");
        }
    };
    let board_token = match optional_string_field(&parsed, "board_token") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let careers_url = match optional_string_field(&parsed, "careers_url") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let priority = match parsed.get("priority") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => match WatchPriority::parse(raw) {
            Ok(v) => Some(v),
            Err(err) => return HttpResponse::json_error(400, "Bad Request", err.to_string()),
        },
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'priority' must be a string",
            );
        }
    };
    let watch_enabled = match parsed.get("watch_enabled") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => {
            return HttpResponse::json_error(
                400,
                "Bad Request",
                "field 'watch_enabled' must be a boolean",
            );
        }
    };
    let keyword_filter = match optional_string_field(&parsed, "keyword_filter") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };
    let notes = match optional_string_field(&parsed, "notes") {
        Ok(v) => v,
        Err(msg) => return HttpResponse::json_error(400, "Bad Request", msg),
    };

    let patch = WatchedCompanyPatch {
        name,
        ats,
        board_token,
        careers_url,
        priority,
        watch_enabled,
        keyword_filter,
        notes,
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    match store.update_watched_company(company_id, &patch) {
        Ok(company) => {
            let summary = store.watchlist_summary().ok();
            HttpResponse::json_ok(&json!({ "company": company, "summary": summary }))
        }
        Err(StoreError::WatchedCompanyNotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("watched company '{company_id}' not found"),
        ),
        Err(StoreError::InvalidWatchedCompany(msg)) => {
            HttpResponse::json_error(400, "Bad Request", msg)
        }
        Err(StoreError::PiiDetected(err)) => {
            HttpResponse::json_error(400, "Bad Request", err.to_string())
        }
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_delete_watched_company(config: &LocalServerConfig, company_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    match store.delete_watched_company(company_id) {
        Ok(()) => {
            let summary = store.watchlist_summary().ok();
            HttpResponse::json_ok(&json!({
                "deleted": true,
                "id": company_id,
                "summary": summary
            }))
        }
        Err(StoreError::WatchedCompanyNotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("watched company '{company_id}' not found"),
        ),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_sync_watchlist_from_apps(config: &LocalServerConfig) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let report = match store.sync_watchlist_from_applications() {
        Ok(r) => r,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let companies = match store.list_watched_companies() {
        Ok(list) => list,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let postings = match store.list_discovered_postings(None, None) {
        Ok(list) => list,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    let summary = match store.watchlist_summary() {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    HttpResponse::json_ok(&json!({
        "report": report,
        "companies": companies,
        "postings": postings,
        "summary": summary,
        "mode": watchlist_mode_label(config)
    }))
}

fn api_scan_watched_company(config: &LocalServerConfig, company_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let company = match store.get_watched_company(company_id) {
        Ok(c) => c,
        Err(StoreError::WatchedCompanyNotFound(_)) => {
            return HttpResponse::json_error(
                404,
                "Not Found",
                format!("watched company '{company_id}' not found"),
            );
        }
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let scanned_at = today_iso_utc();
    let (status, report, skipped_reason, scan_error) = if config.demo_info.is_some() {
        let upserts = demo_watchlist_scan_postings(&company);
        match store.ingest_discovered_postings(&company.id, &upserts, &scanned_at) {
            Ok(ingest) => ("scanned", Some(ingest), None, None),
            Err(err) => {
                return HttpResponse::json_error(500, "Internal Server Error", err.to_string());
            }
        }
    } else {
        let transport = UreqTransport::new().with_timeout(WATCHLIST_SCAN_TIMEOUT);
        let scanner = WatchlistScanner::new();
        let target = watchlist_target_for_company(&company);
        match scanner.scan_one(&transport, &target) {
            WatchlistScanOutcome::Scanned { postings, .. } => {
                let upserts: Vec<UpsertDiscoveredPosting> = postings
                    .into_iter()
                    .map(|p| UpsertDiscoveredPosting {
                        req_id: p.req_id,
                        title: p.title,
                        location: p.location,
                        remote_eligible: p.remote_eligible,
                        url: p.url,
                        ats: company.ats,
                    })
                    .collect();
                match store.ingest_discovered_postings(&company.id, &upserts, &scanned_at) {
                    Ok(ingest) => ("scanned", Some(ingest), None, None),
                    Err(err) => {
                        return HttpResponse::json_error(
                            500,
                            "Internal Server Error",
                            err.to_string(),
                        );
                    }
                }
            }
            WatchlistScanOutcome::Skipped { reason, .. } => ("skipped", None, Some(reason), None),
            WatchlistScanOutcome::Failed { error, .. } => ("failed", None, None, Some(error)),
        }
    };

    let updated_company = store.get_watched_company(company_id).ok();
    let postings = store
        .list_discovered_postings(Some(company_id), None)
        .unwrap_or_default();
    let summary = store.watchlist_summary().ok();

    HttpResponse::json_ok(&json!({
        "status": status,
        "report": report,
        "skipped_reason": skipped_reason,
        "error": scan_error,
        "company": updated_company,
        "postings": postings,
        "summary": summary,
        "mode": watchlist_mode_label(config)
    }))
}

fn api_scan_watchlist_batch(config: &LocalServerConfig, body: &[u8]) -> HttpResponse {
    let limit = if body.is_empty() {
        WATCHLIST_DEFAULT_BATCH_LIMIT
    } else {
        match serde_json::from_slice::<Value>(body) {
            Ok(val) => match val.get("limit") {
                None | Some(Value::Null) => WATCHLIST_DEFAULT_BATCH_LIMIT,
                Some(Value::Number(n)) => n
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .map(|v| v.clamp(1, WATCHLIST_MAX_BATCH_LIMIT))
                    .unwrap_or(WATCHLIST_DEFAULT_BATCH_LIMIT),
                Some(_) => {
                    return HttpResponse::json_error(
                        400,
                        "Bad Request",
                        "field 'limit' must be a positive integer",
                    );
                }
            },
            Err(err) => {
                return HttpResponse::json_error(
                    400,
                    "Bad Request",
                    format!("invalid JSON: {err}"),
                );
            }
        }
    };

    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    if store
        .list_watched_companies()
        .map(|v| v.is_empty())
        .unwrap_or(false)
    {
        let _ = store.sync_watchlist_from_applications();
    }

    let enabled_companies: Vec<WatchedCompany> = match store.list_watched_companies() {
        Ok(list) => list
            .into_iter()
            .filter(|c| c.watch_enabled)
            .take(limit)
            .collect(),
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    let mut scanned = 0_usize;
    let mut skipped = 0_usize;
    let mut failed = 0_usize;
    let mut newly_discovered = 0_usize;
    let mut results = Vec::new();
    let scanned_at = today_iso_utc();
    let company_map: BTreeMap<String, &WatchedCompany> = enabled_companies
        .iter()
        .map(|c| (c.id.clone(), c))
        .collect();

    if config.demo_info.is_some() {
        for company in &enabled_companies {
            let upserts = demo_watchlist_scan_postings(company);
            match store.ingest_discovered_postings(&company.id, &upserts, &scanned_at) {
                Ok(ingest) => {
                    scanned += 1;
                    newly_discovered += ingest.new_count;
                    results.push(json!({
                        "company_id": company.id,
                        "company_name": company.name,
                        "status": "scanned",
                        "report": ingest
                    }));
                }
                Err(err) => {
                    failed += 1;
                    results.push(json!({
                        "company_id": company.id,
                        "company_name": company.name,
                        "status": "failed",
                        "error": err.to_string()
                    }));
                }
            }
        }
    } else {
        let targets: Vec<WatchlistTarget> = enabled_companies
            .iter()
            .map(watchlist_target_for_company)
            .collect();
        let transport = UreqTransport::new().with_timeout(WATCHLIST_SCAN_TIMEOUT);
        let scanner = WatchlistScanner::new();
        let outcomes = scanner.scan_batch(&transport, &targets, WATCHLIST_SCAN_CONCURRENCY);

        for outcome in outcomes {
            match outcome {
                WatchlistScanOutcome::Scanned {
                    company_id,
                    postings,
                    ..
                } => {
                    let (company_name, company_ats) = company_map
                        .get(&company_id)
                        .map(|c| (c.name.clone(), c.ats))
                        .unwrap_or_else(|| (company_id.clone(), WatchAts::Unknown));
                    let upserts: Vec<UpsertDiscoveredPosting> = postings
                        .into_iter()
                        .map(|p| UpsertDiscoveredPosting {
                            req_id: p.req_id,
                            title: p.title,
                            location: p.location,
                            remote_eligible: p.remote_eligible,
                            url: p.url,
                            ats: company_ats,
                        })
                        .collect();
                    match store.ingest_discovered_postings(&company_id, &upserts, &scanned_at) {
                        Ok(ingest) => {
                            scanned += 1;
                            newly_discovered += ingest.new_count;
                            results.push(json!({
                                "company_id": company_id,
                                "company_name": company_name,
                                "status": "scanned",
                                "report": ingest
                            }));
                        }
                        Err(err) => {
                            failed += 1;
                            results.push(json!({
                                "company_id": company_id,
                                "company_name": company_name,
                                "status": "failed",
                                "error": err.to_string()
                            }));
                        }
                    }
                }
                WatchlistScanOutcome::Skipped { company_id, reason } => {
                    let company_name = company_map
                        .get(&company_id)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| company_id.clone());
                    skipped += 1;
                    results.push(json!({
                        "company_id": company_id,
                        "company_name": company_name,
                        "status": "skipped",
                        "reason": reason
                    }));
                }
                WatchlistScanOutcome::Failed { company_id, error } => {
                    let company_name = company_map
                        .get(&company_id)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| company_id.clone());
                    failed += 1;
                    results.push(json!({
                        "company_id": company_id,
                        "company_name": company_name,
                        "status": "failed",
                        "error": error
                    }));
                }
            }
        }
    }

    let companies = store.list_watched_companies().unwrap_or_default();
    let postings = store
        .list_discovered_postings(None, None)
        .unwrap_or_default();
    let summary = store.watchlist_summary().ok();

    HttpResponse::json_ok(&json!({
        "targeted": enabled_companies.len(),
        "scanned": scanned,
        "skipped": skipped,
        "failed": failed,
        "newly_discovered": newly_discovered,
        "results": results,
        "companies": companies,
        "postings": postings,
        "summary": summary,
        "mode": watchlist_mode_label(config)
    }))
}

fn api_queue_discovered_posting(config: &LocalServerConfig, posting_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    match store.promote_discovered_posting_to_opportunity(posting_id) {
        Ok((posting, opportunity)) => {
            let summary = store.watchlist_summary().ok();
            HttpResponse::json_ok(&json!({
                "posting": posting,
                "opportunity": opportunity,
                "summary": summary
            }))
        }
        Err(StoreError::DiscoveredPostingNotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("discovered posting '{posting_id}' not found"),
        ),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

fn api_dismiss_discovered_posting(config: &LocalServerConfig, posting_id: &str) -> HttpResponse {
    let mut store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };

    match store.update_discovered_posting_status(posting_id, PostingStatus::Dismissed) {
        Ok(posting) => {
            let summary = store.watchlist_summary().ok();
            HttpResponse::json_ok(&json!({
                "posting": posting,
                "summary": summary
            }))
        }
        Err(StoreError::DiscoveredPostingNotFound(_)) => HttpResponse::json_error(
            404,
            "Not Found",
            format!("discovered posting '{posting_id}' not found"),
        ),
        Err(err) => HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hunt_domain::{CompanyPolicy, RecruiterChannel, RecruiterLock};

    use super::*;

    struct MockAtsTransport {
        responses: BTreeMap<String, Value>,
    }

    impl HttpTransport for MockAtsTransport {
        fn get_json(&self, url: &str, _headers: &[(&str, &str)]) -> Result<Value, AtsError> {
            self.responses
                .get(url)
                .cloned()
                .ok_or_else(|| AtsError::HttpStatus {
                    method: "GET",
                    url: url.to_owned(),
                    status: 404,
                })
        }

        fn post_json(
            &self,
            url: &str,
            _body: &Value,
            _headers: &[(&str, &str)],
        ) -> Result<Value, AtsError> {
            self.responses
                .get(url)
                .cloned()
                .ok_or_else(|| AtsError::HttpStatus {
                    method: "POST",
                    url: url.to_owned(),
                    status: 404,
                })
        }

        fn head_status(&self, _url: &str) -> Result<u16, AtsError> {
            Ok(200)
        }
    }

    #[test]
    fn live_discover_api_evaluates_sqlite_duplicates_and_company_policies() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let db_path = std::env::temp_dir().join(format!(
            "hunt-live-discover-{}-{nanos}.db",
            std::process::id()
        ));

        {
            let mut store = SqliteStore::open(&db_path).expect("open db");
            let tracked = Opportunity {
                id: OpportunityId::parse("anduril-gh-101").expect("id"),
                company_slug: CompanySlug::parse("anduril").expect("slug"),
                company_name: "Anduril".to_owned(),
                role: "Already Tracked Rust Engineer".to_owned(),
                req_id: "GH-101".to_owned(),
                ats: AtsPlatform::Greenhouse,
                track: RoleTrack::RustAndSystems,
                kind: OpportunityKind::FullTime {
                    level: None,
                    compensation_range: None,
                },
                location: "Costa Mesa, CA".to_owned(),
                remote_eligible: false,
                resume: String::new(),
                url: "https://job-boards.greenhouse.io/anduril/jobs/101".to_owned(),
                wave: "Wave 1".to_owned(),
                status: ApplicationStatus::Submitted,
                applied_date: Some("2026-12-14".to_owned()),
                submitted_via: SubmittedVia::User1Click,
                notes: String::new(),
            };
            store.upsert_opportunity(&tracked).expect("seed tracked");

            let locked_slug = CompanySlug::parse("locked-corp").expect("slug");
            store
                .upsert_company_policy(&CompanyPolicy::new(
                    locked_slug,
                    None,
                    RecruiterLock::Locked {
                        channel: RecruiterChannel::AgencyOutreach,
                        reason: "Active agency representation".to_owned(),
                    },
                ))
                .expect("seed lock");
        }

        let mut responses = BTreeMap::new();
        responses.insert(
            "https://boards-api.greenhouse.io/v1/boards/anduril/jobs?content=true".to_owned(),
            json!({
                "jobs": [
                    {
                        "id": 101,
                        "requisition_id": "GH-101",
                        "title": "Already Tracked Rust Engineer",
                        "absolute_url": "https://job-boards.greenhouse.io/anduril/jobs/101",
                        "location": { "name": "Costa Mesa, CA" },
                        "departments": [{ "name": "Systems" }],
                        "content": "<p>Rust systems</p>"
                    },
                    {
                        "id": 102,
                        "requisition_id": "GH-102",
                        "title": "Fresh Rust Compiler Engineer",
                        "absolute_url": "https://job-boards.greenhouse.io/anduril/jobs/102",
                        "location": { "name": "Seattle, WA (Remote)" },
                        "departments": [{ "name": "Systems" }],
                        "content": "<p>Rust LLVM</p>"
                    }
                ]
            }),
        );
        responses.insert(
            "https://boards-api.greenhouse.io/v1/boards/locked-corp/jobs?content=true".to_owned(),
            json!({
                "jobs": [
                    {
                        "id": 201,
                        "requisition_id": "LC-201",
                        "title": "Core Rust Systems Engineer",
                        "absolute_url": "https://job-boards.greenhouse.io/locked-corp/jobs/201",
                        "location": { "name": "New York, NY" },
                        "departments": [{ "name": "Core" }],
                        "content": "<p>Low latency Rust</p>"
                    }
                ]
            }),
        );
        let transport = MockAtsTransport { responses };
        let config = LocalServerConfig::new(db_path.clone(), None, 0);

        let resp = api_discover_with_transport(
            &config,
            br#"{"ats":"greenhouse","board":"anduril","query":"Rust","limit":10}"#,
            &transport,
        );
        assert_eq!(resp.status_code, 200);
        let payload: Value = serde_json::from_slice(&resp.body).expect("json");
        assert_eq!(payload["mode"], json!("live"));
        assert_eq!(payload["ats"], json!("greenhouse"));
        assert_eq!(payload["board"], json!("anduril"));
        let results = payload["results"].as_array().expect("results array");
        assert_eq!(results.len(), 2);

        let r101 = results
            .iter()
            .find(|r| r["req_id"] == json!("GH-101"))
            .expect("GH-101");
        assert_eq!(r101["policy"]["allowed"], json!(false));
        assert_eq!(r101["policy"]["decision"], json!("already_tracked"));

        let r102 = results
            .iter()
            .find(|r| r["req_id"] == json!("GH-102"))
            .expect("GH-102");
        assert_eq!(r102["policy"]["allowed"], json!(true));
        assert_eq!(r102["policy"]["decision"], json!("allowed"));

        let locked_resp = api_discover_with_transport(
            &config,
            br#"{"ats":"greenhouse","board":"locked-corp"}"#,
            &transport,
        );
        assert_eq!(locked_resp.status_code, 200);
        let locked_payload: Value = serde_json::from_slice(&locked_resp.body).expect("json");
        assert_eq!(
            locked_payload["results"][0]["policy"]["decision"],
            json!("blocked_recruiter_lock")
        );
        assert_eq!(
            locked_payload["results"][0]["policy"]["allowed"],
            json!(false)
        );

        let _ = fs::remove_file(&db_path);
    }

    #[test]
    fn attached_conversation_synthesis_and_b2b_draft_period_normalization() {
        let mut conversations = Vec::new();
        ensure_attached_conversation_listed(&mut conversations, Some("conv-live-123"));
        assert_eq!(conversations.len(), 1);
        assert_eq!(conversations[0]["id"], json!("conv-live-123"));
        assert_eq!(
            conversations[0]["title"],
            json!("Current Antigravity Session (Attached)")
        );
        assert_eq!(conversations[0]["status"], json!("RUNNING"));

        // Calling again does not duplicate an already-listed conversation.
        ensure_attached_conversation_listed(&mut conversations, Some("conv-live-123"));
        assert_eq!(conversations.len(), 1);

        // Trailing periods in pitch_angle never produce double periods ("..").
        let lead = B2bLead {
            id: "lex-1".to_owned(),
            organization: "LexForge AI".to_owned(),
            vertical: B2bVertical::LegalAi,
            location: "New York, NY".to_owned(),
            contact_name: "Partner".to_owned(),
            contact_channel: "LinkedIn DM".to_owned(),
            rate_or_retainer: "$18k/mo".to_owned(),
            stage: B2bStage::Prospect,
            pitch_angle: "Deterministic citation verification over legal corpuses...".to_owned(),
            last_draft: String::new(),
            updated_at: String::new(),
        };
        let (_subject, body) = build_b2b_pitch_draft(&lead, None);
        assert!(!body.contains(".."), "body must never contain '..': {body}");
        assert!(body.contains("over legal corpuses."));
    }

    #[test]
    fn parse_bitwarden_status_strips_pii_and_handles_missing_binary() {
        let unlocked = parse_bitwarden_status_json(
            r#"{"serverUrl":"https://vault.example.test","status":"unlocked","userEmail":"candidate@example.test","userId":"uid-123"}"#,
        );
        assert!(unlocked.installed);
        assert_eq!(unlocked.status, "unlocked");
        assert_eq!(
            unlocked.server_url.as_deref(),
            Some("https://vault.example.test")
        );
        let serialized = unlocked.to_json().to_string();
        assert!(!serialized.contains("candidate@example.test"));
        assert!(!serialized.contains("uid-123"));

        let locked = parse_bitwarden_status_json(r#"{"serverUrl":null,"status":"locked"}"#);
        assert_eq!(locked.status, "locked");
        assert_eq!(
            locked.server_url.as_deref(),
            Some("https://vault.bitwarden.com")
        );

        let unauth = parse_bitwarden_status_json(r#"{"status":"unauthenticated"}"#);
        assert_eq!(unauth.status, "unauthenticated");

        let malformed = parse_bitwarden_status_json("not json");
        assert_eq!(malformed.status, "unavailable");

        let missing = probe_bitwarden_vault_status("hunt-nonexistent-bw-binary-xyz");
        assert!(!missing.installed);
        assert_eq!(missing.status, "unavailable");
    }

    #[test]
    fn live_updated_at_tracks_db_mtime_and_manifest_content_type_is_valid() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let db_path = std::env::temp_dir().join(format!("hunt-os-ux-qa-ts-{nanos}.sqlite"));
        let _store = SqliteStore::open(&db_path).expect("open sqlite db");

        let config = LocalServerConfig::new(db_path.clone(), None, 0);
        let live_ts = resolve_live_updated_at(&config, None);
        assert_ne!(
            live_ts, DEFAULT_UPDATED_AT,
            "live server must resolve DB mtime instead of stale DEFAULT_UPDATED_AT"
        );
        assert!(
            live_ts.ends_with('Z') && live_ts.len() == 20 && live_ts.as_bytes()[10] == b'T',
            "expected RFC-3339 UTC timestamp, got {live_ts}"
        );

        let mut custom = config.clone();
        custom.updated_at = "2027-01-02T03:04:05Z".to_owned();
        assert_eq!(
            resolve_live_updated_at(&custom, None),
            "2027-01-02T03:04:05Z"
        );

        assert_eq!(
            content_type_for_path(Path::new("manifest.webmanifest")),
            "application/manifest+json; charset=utf-8"
        );
        // WebAssembly.instantiateStreaming rejects any other MIME type.
        assert_eq!(
            content_type_for_path(Path::new("assets/wasm/hunt_wasm_bg.wasm")),
            "application/wasm"
        );

        let _ = fs::remove_file(&db_path);
    }
}

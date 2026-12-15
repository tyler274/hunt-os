#![forbid(unsafe_code)]

use std::fmt;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use hunt_comms::{render_interview_pack_markdown, ReplyDispatcher};
use hunt_domain::{CompanySlug, OpportunityId, ReplyApprovalState};
use hunt_store::{SqliteStore, StoreError, TrackerApplicationRow, TrackerLedgerFile};
use serde_json::{json, Value};

use crate::{CliError, DEFAULT_CAMPAIGN_NAME, DEFAULT_DAILY_GOAL, DEFAULT_UPDATED_AT};

pub const DEFAULT_SERVE_PORT: u16 = 8787;
const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;
const CONNECTION_TIMEOUT_SECS: u64 = 5;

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
    // Validate SQLite DB opens cleanly before binding the listener.
    let _ = SqliteStore::open(&config.db_path)?;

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
    let _ = SqliteStore::open(&config.db_path)?;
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
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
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

    let mut content_length: usize = 0;
    loop {
        let mut header_line = String::new();
        let bytes = reader
            .read_line(&mut header_line)
            .map_err(|err| format!("failed to read header: {err}"))?;
        if bytes == 0 || header_line == "\r\n" || header_line == "\n" {
            break;
        }
        if let Some((name, value)) = header_line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = value
                    .trim()
                    .parse::<usize>()
                    .map_err(|err| format!("invalid Content-Length: {err}"))?;
                if content_length > MAX_REQUEST_BODY_BYTES {
                    return Err("request body exceeds maximum allowed size".to_owned());
                }
            }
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
        return HttpResponse::json_ok(&json!({ "ok": true, "mode": "local_live" }));
    }

    if raw_path == "/api/demo/info" && req.method == "GET" {
        return match config.demo_info.as_ref() {
            Some(info) => HttpResponse::json_ok(&json!({
                "demo": info.demo,
                "vaultPassphrase": info.vault_passphrase,
                "recruiterLockCompany": info.recruiter_lock_company,
                "capCompany": info.cap_company,
                "interviewOpportunityId": info.interview_opportunity_id
            })),
            None => HttpResponse::json_error(404, "Not Found", "demo mode is not active"),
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

    if raw_path == "/api/contracts" && req.method == "GET" {
        return api_contracts(config);
    }

    if raw_path == "/api/threads" && req.method == "GET" {
        return api_threads(config);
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

    if let Some(rest) = raw_path.strip_prefix("/api/threads/") {
        if let Some(tid_segment) = rest.strip_suffix("/approve") {
            if req.method == "POST" {
                let thread_id = percent_decode(tid_segment);
                return api_approve_thread_draft(config, &thread_id, &req.body);
            }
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

fn api_stats(config: &LocalServerConfig) -> HttpResponse {
    let store = match SqliteStore::open(&config.db_path) {
        Ok(s) => s,
        Err(err) => return HttpResponse::json_error(500, "Internal Server Error", err.to_string()),
    };
    match store.compute_stats(config.daily_goal, &config.campaign_name, &config.updated_at) {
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
    let ledger = TrackerLedgerFile {
        schema_version: 1,
        updated_at: config.updated_at.clone(),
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

    match store.check_submission_policy(&company, &opp_id) {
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

    let approved_at = parsed_body
        .get("approved_at")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&config.updated_at);

    match ReplyDispatcher::approve_reply(&mut store, thread_id, &message_id, approved_at) {
        Ok(msg) => HttpResponse::json_ok(&json!({
            "ok": true,
            "thread_id": thread_id,
            "message": msg
        })),
        Err(err) => HttpResponse::json_error(409, "Conflict", err.to_string()),
    }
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
        "svg" => "image/svg+xml; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

fn parse_query_params(query: &str) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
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

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use agent_board::{board_db_path, BoardCommand, BoardStore};
use hunt_ats::{
    compile_and_verify_resume, discover_opportunities, inspect_pdf_file, verify_one_page_resume,
    DiscoveryFilter, DiscoveryTarget, HttpTransport, ResumeCompiler, TailoredClaims, UreqTransport,
};
use hunt_credentials::{BitwardenProvider, CredentialProvider};
use hunt_domain::{
    validate_iso_date, ApplicationStatus, CompanySlug, DomainError, EmailEventRecord, FactGraph,
    InterviewPack, Opportunity, OpportunityId, PolicyViolation, RecruiterLock, RecruiterMessage,
    SubmittedVia,
};
use hunt_store::{campaign_today, SqliteStore, StoreError, TrackerApplicationRow, UpsertOutcome};
use serde_json::{json, Value};
use thiserror::Error;

use hunt_comms::{parse_gmail_messages, reconcile_receipts, GmailAccount};
use hunt_domain::{CalendarDate, CampaignTimeZone};
use hunt_store::TrackerLedgerFile;

use crate::{RegistryError, ToolRegistry};

const PROTOCOL_VERSION_DEFAULT: &str = "2025-03-26";
const PROTOCOL_VERSION_COMPAT: &str = "2024-11-05";
const SERVER_NAME: &str = "hunt-mcp";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Typed errors raised while starting or serving the stdio MCP server.
#[derive(Debug, Error)]
pub enum McpServerError {
    #[error("failed to initialize tool registry: {0}")]
    Registry(#[from] RegistryError),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("failed to read fact graph {path}: {source}")]
    FactGraphIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse fact graph JSON {path}: {source}")]
    FactGraphParse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("stdio transport error: {0}")]
    Io(#[from] std::io::Error),
}

/// Stateful HuntOS MCP JSON-RPC 2.0 server backed by SQLite, ATS connectors, and a FactGraph.
pub struct McpServer {
    registry: ToolRegistry,
    board_path: Option<PathBuf>,
    board: Option<BoardStore>,
    store: SqliteStore,
    fact_graph: FactGraph,
    transport: Box<dyn HttpTransport>,
    credentials: Box<dyn CredentialProvider>,
}

impl fmt::Debug for McpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpServer")
            .field("tool_count", &self.registry.list().len())
            .field("fact_graph_skills", &self.fact_graph.skills.len())
            .finish()
    }
}

impl McpServer {
    /// Opens an MCP server backed by a SQLite database file (or `:memory:` when `db_path` is `None`).
    pub fn open(
        db_path: Option<&Path>,
        fact_graph_path: Option<&Path>,
    ) -> Result<Self, McpServerError> {
        Self::open_with_board(db_path, fact_graph_path, None)
    }

    /// The separate board database is opened only on the first board command.
    pub fn open_with_board(
        db_path: Option<&Path>,
        fact_graph_path: Option<&Path>,
        board_path: Option<&Path>,
    ) -> Result<Self, McpServerError> {
        let store = match db_path {
            Some(path) if path != Path::new(":memory:") => SqliteStore::open(path)?,
            _ => SqliteStore::open_in_memory()?,
        };
        let fact_graph = match fact_graph_path {
            Some(path) => load_fact_graph(path)?,
            None => FactGraph::default(),
        };
        let mut server = Self::with_components(store, fact_graph, Box::new(UreqTransport::new()))?;
        server.board_path = board_path.map(Path::to_owned);
        Ok(server)
    }

    /// Constructs an MCP server with explicit components (useful for deterministic unit tests).
    pub fn with_components(
        store: SqliteStore,
        fact_graph: FactGraph,
        transport: Box<dyn HttpTransport>,
    ) -> Result<Self, McpServerError> {
        let registry = ToolRegistry::default_hunt_tools()?;
        Ok(Self {
            registry,
            board_path: None,
            board: None,
            store,
            fact_graph,
            transport,
            credentials: Box::new(BitwardenProvider::from_env()),
        })
    }

    /// Replaces the credential provider (tests inject a fake `bw`; nothing touches a real vault).
    pub fn with_credential_provider(mut self, provider: Box<dyn CredentialProvider>) -> Self {
        self.credentials = provider;
        self
    }

    /// Runs the newline-delimited JSON-RPC 2.0 stdio loop until EOF.
    pub fn serve_stdio<R: BufRead, W: Write>(
        &mut self,
        mut reader: R,
        mut writer: W,
    ) -> Result<(), McpServerError> {
        let mut line = String::new();
        loop {
            line.clear();
            let bytes = reader.read_line(&mut line)?;
            if bytes == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Some(response) = self.handle_line(trimmed) {
                let encoded = serde_json::to_string(&response).unwrap_or_else(|err| {
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {
                            "code": -32603,
                            "message": format!("response serialization failed: {err}")
                        }
                    })
                    .to_string()
                });
                writeln!(writer, "{encoded}")?;
                writer.flush()?;
            }
        }
        Ok(())
    }

    /// Processes a single JSON-RPC 2.0 line and returns `Some(response)` for requests or `None` for notifications.
    pub fn handle_line(&mut self, line: &str) -> Option<Value> {
        let request: Value = match serde_json::from_str(line) {
            Ok(val) => val,
            Err(err) => {
                return Some(jsonrpc_error(
                    Value::Null,
                    -32700,
                    format!("Parse error: {err}"),
                ));
            }
        };

        let id = request.get("id").cloned();
        let method = match request.get("method").and_then(Value::as_str) {
            Some(m) => m,
            None => {
                return Some(jsonrpc_error(
                    id.unwrap_or(Value::Null),
                    -32600,
                    "Invalid Request: missing string 'method'".to_owned(),
                ));
            }
        };

        if method == "notifications/initialized"
            || (id.is_none() && method.starts_with("notifications/"))
        {
            return None;
        }

        let req_id = id.unwrap_or(Value::Null);
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));

        let response = match method {
            "initialize" => self.handle_initialize(req_id, &params),
            "ping" => jsonrpc_ok(req_id, json!({})),
            "tools/list" => self.handle_tools_list(req_id),
            "tools/call" => self.handle_tools_call(req_id, &params),
            other => jsonrpc_error(req_id, -32601, format!("Method not found: {other}")),
        };
        Some(response)
    }

    fn handle_initialize(&self, id: Value, params: &Value) -> Value {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or(PROTOCOL_VERSION_DEFAULT);
        let negotiated = match requested {
            PROTOCOL_VERSION_COMPAT => PROTOCOL_VERSION_COMPAT,
            _ => PROTOCOL_VERSION_DEFAULT,
        };
        jsonrpc_ok(
            id,
            json!({
                "protocolVersion": negotiated,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION
                }
            }),
        )
    }

    fn handle_tools_list(&self, id: Value) -> Value {
        let tools: Vec<Value> = self
            .registry
            .list()
            .into_iter()
            .map(|spec| {
                json!({
                    "name": spec.name,
                    "description": spec.description,
                    "inputSchema": spec.input_schema
                })
            })
            .collect();
        jsonrpc_ok(id, json!({ "tools": tools }))
    }

    fn handle_tools_call(&mut self, id: Value, params: &Value) -> Value {
        let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
            return jsonrpc_error(
                id,
                -32602,
                "Invalid params: missing string 'name'".to_owned(),
            );
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let spec = match self.registry.get(tool_name) {
            Ok(spec) => spec.clone(),
            Err(err) => return jsonrpc_error(id, -32602, err.to_string()),
        };

        if spec.requires_human_approval {
            let approved = args
                .get("human_approved")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !approved {
                let pause = json!({
                    "status": "paused",
                    "pause_reason": "HUMAN_APPROVAL_REQUIRED",
                    "tool": spec.name,
                    "message": format!(
                        "Explicit human_approved=true confirmation is required before invoking '{}'.",
                        spec.name
                    )
                });
                return jsonrpc_ok(id, mcp_tool_result(&pause, false));
            }
        }

        let result = if spec.capability == crate::ToolCapability::AgentCoordination {
            crate::board::command(&spec, args).and_then(|command| self.execute_board(command))
        } else if spec.name.starts_with("credential_") {
            crate::credentials::call(&spec, self.credentials.as_ref(), &self.store, &args)
        } else {
            self.dispatch_tool(spec.name, &args)
        };
        match result {
            Ok(payload) => jsonrpc_ok(id, mcp_tool_result(&payload, false)),
            Err(err_msg) => {
                let payload = json!({
                    "status": "error",
                    "tool": spec.name,
                    "error": err_msg
                });
                jsonrpc_ok(id, mcp_tool_result(&payload, true))
            }
        }
    }

    fn execute_board(&mut self, command: BoardCommand) -> Result<Value, String> {
        let board = match &mut self.board {
            Some(board) => board,
            None => self.board.insert(
                BoardStore::open(board_db_path(self.board_path.clone()))
                    .map_err(|_private_error| "failed to open board database")?,
            ),
        };
        let reply = board.execute(command).map_err(|error| match error {
            agent_board::StoreError::Board(reason) => reason.to_string(),
            _ => "board database operation failed".to_owned(),
        })?;
        serde_json::to_value(reply)
            .map_err(|_private_error| "failed to serialize board reply".to_owned())
    }

    fn dispatch_tool(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        match name {
            "list_opportunities" => self.tool_list_opportunities(args),
            "get_opportunity" => self.tool_get_opportunity(args),
            "check_company_policy" => self.tool_check_company_policy(args),
            "check_recruiter_lock" => self.tool_check_recruiter_lock(args),
            "check_candidate_home_dedupe" => self.tool_check_candidate_home_dedupe(args),
            "search_ats_openings" => self.tool_search_ats_openings(args),
            "verify_opening_liveness" => self.tool_verify_opening_liveness(args),
            "get_fact_graph" => self.tool_get_fact_graph(),
            "verify_resume_pdf" => self.tool_verify_resume_pdf(args),
            "list_inbox_events" => self.tool_list_inbox_events(args),
            "reconcile_receipts" => self.tool_reconcile_receipts(args),
            "get_interview_pack" => self.tool_get_interview_pack(args),
            "upsert_opportunity" => self.tool_upsert_opportunity(args),
            "compile_tailored_resume" => self.tool_compile_tailored_resume(args),
            "prepare_application_draft" => self.tool_prepare_application_draft(args),
            "record_application_submission" => self.tool_record_application_submission(args),
            "reconcile_email_event" => self.tool_reconcile_email_event(args),
            "save_interview_pack" => self.tool_save_interview_pack(args),
            "send_outbound_message" => self.tool_send_outbound_message(args),
            crate::assessment::START => crate::assessment::start(&mut self.store, args),
            crate::assessment::SUBMIT => crate::assessment::submit(&mut self.store, args),
            crate::assessment::REPORT => crate::assessment::report(&self.store, args),
            crate::assessment::HISTORY => crate::assessment::history(&self.store, args),
            other => Err(format!("unhandled tool: {other}")),
        }
    }

    fn tool_list_opportunities(&self, args: &Value) -> Result<Value, String> {
        let mut opps = match args.get("company_slug").and_then(Value::as_str) {
            Some(raw) if !raw.trim().is_empty() => {
                let slug = CompanySlug::parse(raw).map_err(|e| e.to_string())?;
                self.store
                    .list_opportunities_by_company(&slug)
                    .map_err(|e| e.to_string())?
            }
            _ => self.store.list_opportunities().map_err(|e| e.to_string())?,
        };

        if let Some(raw_status) = args.get("status").and_then(Value::as_str) {
            let status =
                ApplicationStatus::parse_tracker_str(raw_status).map_err(|e| e.to_string())?;
            opps.retain(|o| o.status == status);
        }

        if let Some(limit) = args.get("limit").and_then(Value::as_u64) {
            opps.truncate(limit as usize);
        }

        Ok(json!({
            "count": opps.len(),
            "opportunities": opps
        }))
    }

    fn tool_get_opportunity(&self, args: &Value) -> Result<Value, String> {
        let id = parse_opportunity_id(args, "opportunity_id")?;
        let opp = self.store.get_opportunity(&id).map_err(|e| e.to_string())?;
        serde_json::to_value(opp).map_err(|e| e.to_string())
    }

    fn tool_check_company_policy(&self, args: &Value) -> Result<Value, String> {
        let company = parse_company_slug(args, "company_slug")?;
        let opportunity = parse_opportunity_id(args, "opportunity_id")?;
        match self
            .store
            .check_submission_policy(&company, &opportunity, &campaign_today())
        {
            Ok(()) => Ok(json!({
                "status": "allowed",
                "allowed": true,
                "company_slug": company,
                "opportunity_id": opportunity
            })),
            Err(StoreError::Policy(violation)) => {
                Ok(policy_violation_pause("check_company_policy", &violation))
            }
            Err(other) => Err(other.to_string()),
        }
    }

    fn tool_check_recruiter_lock(&self, args: &Value) -> Result<Value, String> {
        let company = parse_company_slug(args, "company_slug")?;
        let policy = self
            .store
            .get_company_policy(&company)
            .map_err(|e| e.to_string())?;
        match policy.as_ref().map(|p| p.recruiter_lock()) {
            Some(RecruiterLock::Locked { channel, reason }) => Ok(json!({
                "status": "paused",
                "pause_reason": "RECRUITER_LOCK",
                "locked": true,
                "company_slug": company,
                "channel": channel,
                "reason": reason
            })),
            _ => Ok(json!({
                "status": "clear",
                "locked": false,
                "company_slug": company
            })),
        }
    }

    fn tool_check_candidate_home_dedupe(&self, args: &Value) -> Result<Value, String> {
        let company = parse_company_slug(args, "company_slug")?;
        let req_id = required_str(args, "req_id")?;
        let opps = self
            .store
            .list_opportunities_by_company(&company)
            .map_err(|e| e.to_string())?;
        let existing = opps
            .into_iter()
            .find(|o| o.req_id.eq_ignore_ascii_case(req_id));
        match existing {
            Some(opp) => Ok(json!({
                "duplicate": true,
                "company_slug": company,
                "req_id": req_id,
                "existing_opportunity_id": opp.id,
                "existing_status": opp.status.as_tracker_str()
            })),
            None => Ok(json!({
                "duplicate": false,
                "company_slug": company,
                "req_id": req_id
            })),
        }
    }

    fn tool_search_ats_openings(&self, args: &Value) -> Result<Value, String> {
        let ats = required_str(args, "ats")?.to_ascii_lowercase();
        let board = args
            .get("board")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let locations: Vec<String> = args
            .get("locations")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let excluded_req_ids: BTreeSet<String> = args
            .get("exclude_req_ids")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let remote_only = args
            .get("remote_only")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let verify_liveness = args
            .get("verify_liveness")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let api_limit = limit.unwrap_or(20).min(100) as u16;
        let target = match ats.as_str() {
            "greenhouse" => DiscoveryTarget::Greenhouse {
                board: board.ok_or_else(|| "greenhouse requires 'board'".to_owned())?,
            },
            "ashby" => DiscoveryTarget::Ashby {
                board: board.ok_or_else(|| "ashby requires 'board'".to_owned())?,
            },
            "lever" => DiscoveryTarget::Lever {
                board: board.ok_or_else(|| "lever requires 'board'".to_owned())?,
            },
            "smartrecruiters" => DiscoveryTarget::SmartRecruiters {
                board: board.ok_or_else(|| "smartrecruiters requires 'board'".to_owned())?,
                query: query.clone(),
                limit: api_limit,
                offset: 0,
            },
            "workday" => {
                let spec = board.ok_or_else(|| {
                    "workday requires 'board' in '<tenant>:<wdN>:<site>' format".to_owned()
                })?;
                DiscoveryTarget::parse_workday_board(
                    &spec,
                    query.clone().unwrap_or_default(),
                    api_limit,
                )
                .map_err(|e| e.to_string())?
            }
            "usajobs" => DiscoveryTarget::Usajobs {
                query: query
                    .clone()
                    .or(board)
                    .ok_or_else(|| "usajobs requires 'query'".to_owned())?,
                location: locations.first().cloned(),
                results_per_page: api_limit,
            },
            other => return Err(format!("unsupported ATS provider: {other}")),
        };

        let filter = DiscoveryFilter {
            query,
            locations,
            remote_only,
            excluded_req_ids,
            limit,
            verify_liveness,
            ..DiscoveryFilter::default()
        };

        let report = discover_opportunities(self.transport.as_ref(), &target, &filter)
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "provider": report.provider.as_str(),
            "endpoint_url": report.endpoint_url,
            "fetched_raw": report.fetched_raw,
            "excluded_by_req_id": report.excluded_by_req_id,
            "excluded_by_filter": report.excluded_by_filter,
            "excluded_by_liveness": report.excluded_by_liveness,
            "matched": report.opportunities.len(),
            "opportunities": report.opportunities
        }))
    }

    fn tool_verify_opening_liveness(&self, args: &Value) -> Result<Value, String> {
        let url = required_str(args, "url")?;
        let status = self.transport.head_status(url).map_err(|e| e.to_string())?;
        Ok(json!({
            "url": url,
            "status_code": status,
            "live": (200..300).contains(&status)
        }))
    }

    fn tool_get_fact_graph(&self) -> Result<Value, String> {
        serde_json::to_value(&self.fact_graph).map_err(|e| e.to_string())
    }

    fn tool_verify_resume_pdf(&self, args: &Value) -> Result<Value, String> {
        let pdf_path = Path::new(required_str(args, "pdf_path")?);
        let inspection = inspect_pdf_file(pdf_path).map_err(|e| e.to_string())?;
        let gate = verify_one_page_resume(&inspection.report);
        Ok(json!({
            "passed": gate.is_ok(),
            "path": inspection.path.display().to_string(),
            "pages": inspection.report.page_count,
            "width_pts": inspection.report.dimensions.width,
            "height_pts": inspection.report.dimensions.height,
            "extracted_chars": inspection.report.extracted_chars,
            "file_bytes": inspection.file_bytes,
            "sha256": inspection.sha256,
            "gate_error": gate.err().map(|e| e.to_string())
        }))
    }

    fn tool_list_inbox_events(&self, args: &Value) -> Result<Value, String> {
        let company = parse_company_slug(args, "company_slug")?;
        let events = self
            .store
            .list_email_events(&company)
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "company_slug": company,
            "count": events.len(),
            "events": events
        }))
    }

    fn tool_reconcile_receipts(&self, args: &Value) -> Result<Value, String> {
        let account =
            GmailAccount::parse(required_str(args, "account")?).map_err(|e| e.to_string())?;
        let gmail_raw = match (args.get("gmail_json_path"), args.get("gmail_json")) {
            (Some(_), Some(_)) => {
                return Err("pass gmail_json_path or gmail_json, not both".to_owned());
            }
            (Some(_), None) => {
                let path = required_str(args, "gmail_json_path")?;
                fs::read_to_string(path).map_err(|e| format!("failed to read {path}: {e}"))?
            }
            (None, Some(inline)) => inline.to_string(),
            (None, None) => return Err("missing gmail_json_path or gmail_json".to_owned()),
        };
        let messages =
            parse_gmail_messages(&gmail_raw, Some(&account)).map_err(|e| e.to_string())?;
        let opportunities = match args.get("ledger_path") {
            Some(_) => {
                let path = required_str(args, "ledger_path")?;
                let raw =
                    fs::read_to_string(path).map_err(|e| format!("failed to read {path}: {e}"))?;
                let ledger: TrackerLedgerFile = serde_json::from_str(&raw)
                    .map_err(|e| format!("invalid tracker ledger {path}: {e}"))?;
                ledger
                    .into_opportunities()
                    .map_err(|e| format!("invalid tracker ledger {path}: {e}"))?
            }
            None => self.store.list_opportunities().map_err(|e| e.to_string())?,
        };
        let zone = CampaignTimeZone::AmericaPhoenix;
        let day = match args.get("day") {
            Some(_) => {
                CalendarDate::parse(required_str(args, "day")?).map_err(|e| e.to_string())?
            }
            None => zone.date_at(now_unix_secs()),
        };
        let report = reconcile_receipts(&opportunities, &messages, &day, zone);
        serde_json::to_value(report).map_err(|e| e.to_string())
    }

    fn tool_get_interview_pack(&self, args: &Value) -> Result<Value, String> {
        let id = parse_opportunity_id(args, "opportunity_id")?;
        let pack = self
            .store
            .get_interview_pack(&id)
            .map_err(|e| e.to_string())?;
        serde_json::to_value(pack).map_err(|e| e.to_string())
    }

    fn tool_upsert_opportunity(&mut self, args: &Value) -> Result<Value, String> {
        let opp_val = args.get("opportunity").unwrap_or(args);
        let opp: Opportunity = match serde_json::from_value::<Opportunity>(opp_val.clone()) {
            Ok(opp) => opp,
            Err(primary_err) => serde_json::from_value::<TrackerApplicationRow>(opp_val.clone())
                .map_err(|tracker_err| {
                    format!("invalid opportunity ({primary_err}; tracker row: {tracker_err})")
                })?
                .into_opportunity()
                .map_err(|e| format!("invalid opportunity: {e}"))?,
        };
        let outcome = self
            .store
            .upsert_opportunity(&opp)
            .map_err(|e| e.to_string())?;
        let outcome_str = match outcome {
            UpsertOutcome::Inserted => "inserted",
            UpsertOutcome::Updated => "updated",
        };
        Ok(json!({
            "status": "ok",
            "outcome": outcome_str,
            "opportunity_id": opp.id
        }))
    }

    fn tool_compile_tailored_resume(&self, args: &Value) -> Result<Value, String> {
        let compiler_raw = required_str(args, "compiler")?.to_ascii_lowercase();
        let compiler = match compiler_raw.as_str() {
            "tectonic" => ResumeCompiler::Tectonic,
            "typst" => ResumeCompiler::Typst,
            other => {
                return Err(format!(
                    "unsupported compiler {other:?}; expected tectonic or typst"
                ))
            }
        };
        let source_path = Path::new(required_str(args, "source_path")?);
        let output_pdf = Path::new(required_str(args, "output_pdf")?);
        let base_source_path = Path::new(required_str(args, "base_source_path")?);
        let claims_obj = args
            .get("claims")
            .ok_or_else(|| "missing required object 'claims'".to_owned())?;
        let claims = TailoredClaims {
            employers: string_array(claims_obj.get("employers")),
            projects: string_array(claims_obj.get("projects")),
            skills: string_array(claims_obj.get("skills")),
        };

        let inspection = compile_and_verify_resume(
            compiler,
            source_path,
            output_pdf,
            base_source_path,
            &self.fact_graph,
            &claims,
        )
        .map_err(|e| e.to_string())?;

        Ok(json!({
            "status": "ok",
            "path": inspection.path.display().to_string(),
            "pages": inspection.report.page_count,
            "extracted_chars": inspection.report.extracted_chars,
            "sha256": inspection.sha256
        }))
    }

    fn tool_prepare_application_draft(&self, args: &Value) -> Result<Value, String> {
        let company = parse_company_slug(args, "company_slug")?;
        let opportunity = parse_opportunity_id(args, "opportunity_id")?;
        if let Err(err) =
            self.store
                .check_submission_policy(&company, &opportunity, &campaign_today())
        {
            return match err {
                StoreError::Policy(violation) => Ok(policy_violation_pause(
                    "prepare_application_draft",
                    &violation,
                )),
                other => Err(other.to_string()),
            };
        }

        let mut verified_sha256: Option<String> = None;
        if let Some(resume_path) = args
            .get("resume_path")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            let inspection = inspect_pdf_file(Path::new(resume_path)).map_err(|e| e.to_string())?;
            verify_one_page_resume(&inspection.report).map_err(|e| e.to_string())?;
            verified_sha256 = Some(inspection.sha256);
        }

        Ok(json!({
            "status": "paused",
            "pause_reason": "STOP_BEFORE_SUBMIT",
            "company_slug": company,
            "opportunity_id": opportunity,
            "resume_sha256": verified_sha256,
            "message": "Policy and artifact gates passed; stopped before final Submit for human review."
        }))
    }

    fn tool_record_application_submission(&mut self, args: &Value) -> Result<Value, String> {
        let company = parse_company_slug(args, "company_slug")?;
        let opportunity_id = parse_opportunity_id(args, "opportunity_id")?;
        let applied_date = required_str(args, "applied_date")?;
        validate_iso_date(applied_date).map_err(|e| e.to_string())?;

        if let Err(err) =
            self.store
                .check_submission_policy(&company, &opportunity_id, &campaign_today())
        {
            return match err {
                StoreError::Policy(violation) => Ok(policy_violation_pause(
                    "record_application_submission",
                    &violation,
                )),
                other => Err(other.to_string()),
            };
        }

        let mut opp = self
            .store
            .get_opportunity(&opportunity_id)
            .map_err(|e| e.to_string())?;
        opp.status = opp
            .status
            .transition_to(ApplicationStatus::Submitted)
            .map_err(|e| e.to_string())?;
        opp.applied_date = Some(applied_date.to_owned());
        if let Some(via_raw) = args.get("submitted_via").and_then(Value::as_str) {
            opp.submitted_via = SubmittedVia::parse(via_raw).map_err(|e| e.to_string())?;
        } else {
            opp.submitted_via = SubmittedVia::User1Click;
        }
        if let Some(notes) = args.get("notes").and_then(Value::as_str) {
            opp.notes = notes.to_owned();
        }

        self.store
            .upsert_opportunity(&opp)
            .map_err(|e| e.to_string())?;

        Ok(json!({
            "status": "ok",
            "opportunity_id": opp.id,
            "applied_date": opp.applied_date,
            "submitted_via": opp.submitted_via.as_str()
        }))
    }

    fn tool_reconcile_email_event(&mut self, args: &Value) -> Result<Value, String> {
        let record_val = args.get("record").unwrap_or(args);
        let record: EmailEventRecord = serde_json::from_value(record_val.clone())
            .map_err(|e| format!("invalid EmailEventRecord: {e}"))?;
        let apply_transition = args
            .get("apply_status_transition")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let event_row_id = self
            .store
            .record_email_event(&record)
            .map_err(|e| e.to_string())?;

        let mut updated_status: Option<&'static str> = None;
        if apply_transition {
            if let (Some(opp_id), Some(next_status)) = (
                record.opportunity_id.as_ref(),
                record.event.suggested_status(),
            ) {
                if let Ok(mut opp) = self.store.get_opportunity(opp_id) {
                    if opp.status.can_transition_to(next_status) {
                        opp.status = next_status;
                        self.store
                            .upsert_opportunity(&opp)
                            .map_err(|e| e.to_string())?;
                        updated_status = Some(next_status.as_tracker_str());
                    }
                }
            }
        }

        Ok(json!({
            "status": "ok",
            "event_row_id": event_row_id,
            "updated_status": updated_status
        }))
    }

    fn tool_save_interview_pack(&mut self, args: &Value) -> Result<Value, String> {
        let pack_val = args.get("pack").unwrap_or(args);
        let pack: InterviewPack = serde_json::from_value(pack_val.clone())
            .map_err(|e| format!("invalid InterviewPack: {e}"))?;
        self.store
            .upsert_interview_pack(&pack)
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "status": "ok",
            "opportunity_id": pack.opportunity_id
        }))
    }

    fn tool_send_outbound_message(&self, args: &Value) -> Result<Value, String> {
        let msg_val = args
            .get("message")
            .ok_or_else(|| "missing required object 'message'".to_owned())?;
        let mut msg: RecruiterMessage = serde_json::from_value(msg_val.clone())
            .map_err(|e| format!("invalid RecruiterMessage: {e}"))?;
        let sent_at = required_str(args, "sent_at")?;
        let external_id = args
            .get("external_message_id")
            .and_then(Value::as_str)
            .map(str::to_owned);

        match msg.mark_sent(sent_at, external_id) {
            Ok(()) => Ok(json!({
                "status": "sent",
                "message": msg
            })),
            Err(DomainError::UnapprovedMessageDispatch { state }) => Ok(json!({
                "status": "paused",
                "pause_reason": "HUMAN_APPROVAL_REQUIRED",
                "tool": "send_outbound_message",
                "approval_state": state,
                "message": format!(
                    "Refused outbound dispatch: RecruiterMessage must be in ReplyApprovalState::Approved, found '{state}'."
                )
            })),
            Err(other) => Err(other.to_string()),
        }
    }
}

fn load_fact_graph(path: &Path) -> Result<FactGraph, McpServerError> {
    let raw = fs::read_to_string(path).map_err(|source| McpServerError::FactGraphIo {
        path: path.to_path_buf(),
        source,
    })?;
    serde_json::from_str(&raw).map_err(|source| McpServerError::FactGraphParse {
        path: path.to_path_buf(),
        source,
    })
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i32, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn mcp_tool_result(payload: &Value, is_error: bool) -> Value {
    let text = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_owned());
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": is_error
    })
}

fn policy_violation_pause(tool: &'static str, violation: &PolicyViolation) -> Value {
    let pause_reason = match violation {
        PolicyViolation::RecruiterLockActive { .. } => "RECRUITER_LOCK",
        PolicyViolation::RollingCapReached { .. } => "POLICY_CAP_EXCEEDED",
        PolicyViolation::DuplicateOpportunity { .. } => "DUPLICATE_OPPORTUNITY",
    };
    json!({
        "status": "paused",
        "allowed": false,
        "pause_reason": pause_reason,
        "tool": tool,
        "message": violation.to_string()
    })
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn required_str<'a>(args: &'a Value, field: &'static str) -> Result<&'a str, String> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing required non-empty string field '{field}'"))
}

fn parse_company_slug(args: &Value, field: &'static str) -> Result<CompanySlug, String> {
    let raw = required_str(args, field)?;
    CompanySlug::parse(raw).map_err(|e| e.to_string())
}

fn parse_opportunity_id(args: &Value, field: &'static str) -> Result<OpportunityId, String> {
    let raw = required_str(args, field)?;
    OpportunityId::parse(raw).map_err(|e| e.to_string())
}

fn string_array(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

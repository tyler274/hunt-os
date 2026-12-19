#![forbid(unsafe_code)]

mod assessment;
mod board;
mod credentials;
pub mod server;

use std::collections::BTreeMap;
use std::fmt;

use hunt_ats::{verify_one_page_resume, ResumeArtifactReport, ResumeGateError};
use hunt_domain::{ApplicationStatus, CompanyPolicy, OpportunityId, PolicyViolation};
use hunt_store::{validate_public_record, LedgerRecord, PiiViolation};
use serde_json::{json, Value};

pub use server::{McpServer, McpServerError};

/// High-level authorization boundary of an MCP tool exposed to the orchestrator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolCapability {
    ReadOnlyQuery,
    AgentCoordination,
    /// Private local practice state (Work Style Assessment sessions); never outbound or exported.
    LocalPracticeSession,
    LocalLedgerMutation,
    ArtifactVerification,
    HumanGatedDraft,
    OutboundDispatch,
    /// Reads a stored career-site login from the operator-unlocked vault. Sensitive: the password
    /// is returned only on explicit `reveal=true`, and every call is audited.
    SensitiveCredentialRead,
    /// Creates a career-site login in the vault; always gated on explicit operator approval.
    CredentialCreation,
}

impl ToolCapability {
    /// True for tools whose results can contain a secret; callers must not log their payloads.
    pub fn is_sensitive(self) -> bool {
        matches!(self, Self::SensitiveCredentialRead)
    }
}

/// Typed descriptor for one HuntOS MCP tool matching the Python-identifier contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub capability: ToolCapability,
    pub requires_human_approval: bool,
    pub input_schema: Value,
}

/// Errors raised when constructing or querying the MCP tool registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    DuplicateToolName(&'static str),
    UnknownTool(String),
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateToolName(name) => write!(f, "duplicate MCP tool name: {name}"),
            Self::UnknownTool(name) => write!(f, "unknown MCP tool: {name}"),
        }
    }
}

impl std::error::Error for RegistryError {}

/// Typed registry of MCP tools exposed by `hunt-mcp`.
#[derive(Debug, Default)]
pub struct ToolRegistry {
    tools: BTreeMap<&'static str, McpToolSpec>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, spec: McpToolSpec) -> Result<(), RegistryError> {
        if self.tools.contains_key(spec.name) {
            return Err(RegistryError::DuplicateToolName(spec.name));
        }
        self.tools.insert(spec.name, spec);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Result<&McpToolSpec, RegistryError> {
        self.tools
            .get(name)
            .ok_or_else(|| RegistryError::UnknownTool(name.to_owned()))
    }

    pub fn list(&self) -> Vec<&McpToolSpec> {
        self.tools.values().collect()
    }

    /// Constructs the canonical HuntOS MCP registry matching
    /// `orchestrator/hunt_orchestrator/config.py`.
    pub fn default_hunt_tools() -> Result<Self, RegistryError> {
        let mut registry = Self::new();
        for spec in canonical_tool_specs()
            .into_iter()
            .chain(board::specs())
            .chain(assessment::specs())
            .chain(credentials::specs())
        {
            registry.register(spec)?;
        }
        Ok(registry)
    }
}

fn canonical_tool_specs() -> Vec<McpToolSpec> {
    vec![
        // 11 Read-Only Tools (requires_human_approval: false)
        McpToolSpec {
            name: "list_opportunities",
            description: "List tracked W-2 and B2B consulting opportunities from the local SQLite ledger.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "company_slug": { "type": "string" },
                    "status": {
                        "type": "string",
                        "enum": ApplicationStatus::ALL.map(ApplicationStatus::as_tracker_str)
                    },
                    "limit": { "type": "integer", "minimum": 1 }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "get_opportunity",
            description: "Fetch a single tracked opportunity by its canonical OpportunityId.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["opportunity_id"],
                "properties": {
                    "opportunity_id": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "check_company_policy",
            description: "Evaluate rolling application caps, duplicate opportunity IDs, and active recruiter locks before drafting.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["company_slug", "opportunity_id"],
                "properties": {
                    "company_slug": { "type": "string" },
                    "opportunity_id": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "check_recruiter_lock",
            description: "Check whether a company currently has an active recruiter exclusivity lock.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["company_slug"],
                "properties": {
                    "company_slug": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "check_candidate_home_dedupe",
            description: "Check whether a company and Req ID already exist in the local application ledger.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["company_slug", "req_id"],
                "properties": {
                    "company_slug": { "type": "string" },
                    "req_id": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "search_ats_openings",
            description: "Query public read-only ATS boards (Greenhouse, Ashby, Lever, Workday CXS, SmartRecruiters, USAJOBS).",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["ats"],
                "properties": {
                    "ats": {
                        "type": "string",
                        "enum": ["greenhouse", "ashby", "lever", "workday", "smartrecruiters", "usajobs"]
                    },
                    "board": { "type": "string" },
                    "query": { "type": "string" },
                    "locations": { "type": "array", "items": { "type": "string" } },
                    "exclude_req_ids": { "type": "array", "items": { "type": "string" } },
                    "remote_only": { "type": "boolean" },
                    "verify_liveness": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1 }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "verify_opening_liveness",
            description: "Check HTTPS liveness status code for a public job posting URL.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "get_fact_graph",
            description: "Return the verified FactGraph of candidate skills, employers, projects, and grounded claims.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "verify_resume_pdf",
            description: "Verify a compiled resume PDF satisfies the 1-page US Letter clean-text gate and compute its SHA-256.",
            capability: ToolCapability::ArtifactVerification,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["pdf_path"],
                "properties": {
                    "pdf_path": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "list_inbox_events",
            description: "List persisted inbound recruiting email events for a company slug.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["company_slug"],
                "properties": {
                    "company_slug": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "reconcile_receipts",
            description: "Read-only receipt report for one America/Phoenix campaign day: pairs submitted applications with ATS receipt emails from saved Gmail JSON and lists applications with no receipt, receipts with no application, and ambiguous receipts. Never needs Gmail credentials and never writes.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["account"],
                "properties": {
                    "account": { "type": "string", "description": "Mailbox the Gmail messages were read from." },
                    "gmail_json_path": { "type": "string", "description": "Saved Gmail MCP, Gmail API or RawInboundMessage JSON file." },
                    "gmail_json": { "description": "The same JSON inline, instead of gmail_json_path." },
                    "ledger_path": { "type": "string", "description": "Tracker applications.json; defaults to the server's ledger." },
                    "day": { "type": "string", "description": "Campaign day YYYY-MM-DD; defaults to today in America/Phoenix." }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "get_interview_pack",
            description: "Fetch the persisted InterviewPack for an opportunity.",
            capability: ToolCapability::ReadOnlyQuery,
            requires_human_approval: false,
            input_schema: json!({
                "type": "object",
                "required": ["opportunity_id"],
                "properties": {
                    "opportunity_id": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        // 7 Human-Gated Mutating Tools (requires_human_approval: true)
        McpToolSpec {
            name: "upsert_opportunity",
            description: "Insert or update a canonical Opportunity in SQLite (requires explicit human_approved=true).",
            capability: ToolCapability::LocalLedgerMutation,
            requires_human_approval: true,
            input_schema: json!({
                "type": "object",
                "required": ["opportunity"],
                "properties": {
                    "human_approved": { "type": "boolean" },
                    "opportunity": { "type": "object" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "compile_tailored_resume",
            description: "Compile a tailored resume variant via Tectonic/Typst after FactGraph verification and base immutability checks.",
            capability: ToolCapability::HumanGatedDraft,
            requires_human_approval: true,
            input_schema: json!({
                "type": "object",
                "required": ["compiler", "source_path", "output_pdf", "base_source_path", "claims"],
                "properties": {
                    "human_approved": { "type": "boolean" },
                    "compiler": { "type": "string", "enum": ["tectonic", "typst"] },
                    "source_path": { "type": "string" },
                    "output_pdf": { "type": "string" },
                    "base_source_path": { "type": "string" },
                    "claims": {
                        "type": "object",
                        "properties": {
                            "employers": { "type": "array", "items": { "type": "string" } },
                            "projects": { "type": "array", "items": { "type": "string" } },
                            "skills": { "type": "array", "items": { "type": "string" } }
                        }
                    }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "prepare_application_draft",
            description: "Verify company policy and optional resume artifact, preparing an application draft halted at Stop-Before-Submit.",
            capability: ToolCapability::HumanGatedDraft,
            requires_human_approval: true,
            input_schema: json!({
                "type": "object",
                "required": ["company_slug", "opportunity_id"],
                "properties": {
                    "human_approved": { "type": "boolean" },
                    "company_slug": { "type": "string" },
                    "opportunity_id": { "type": "string" },
                    "resume_path": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "record_application_submission",
            description: "Record a verified application submission after enforcing CompanyPolicy and RecruiterLock.",
            capability: ToolCapability::LocalLedgerMutation,
            requires_human_approval: true,
            input_schema: json!({
                "type": "object",
                "required": ["company_slug", "opportunity_id", "applied_date"],
                "properties": {
                    "human_approved": { "type": "boolean" },
                    "company_slug": { "type": "string" },
                    "opportunity_id": { "type": "string" },
                    "applied_date": { "type": "string" },
                    "submitted_via": { "type": "string" },
                    "notes": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "reconcile_email_event",
            description: "Persist an inbound EmailEventRecord and optionally apply its suggested lifecycle status transition.",
            capability: ToolCapability::LocalLedgerMutation,
            requires_human_approval: true,
            input_schema: json!({
                "type": "object",
                "required": ["record"],
                "properties": {
                    "human_approved": { "type": "boolean" },
                    "record": { "type": "object" },
                    "apply_status_transition": { "type": "boolean" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "save_interview_pack",
            description: "Persist an InterviewPack bound to an opportunity and its submitted resume artifact.",
            capability: ToolCapability::LocalLedgerMutation,
            requires_human_approval: true,
            input_schema: json!({
                "type": "object",
                "required": ["pack"],
                "properties": {
                    "human_approved": { "type": "boolean" },
                    "pack": { "type": "object" }
                },
                "additionalProperties": false
            }),
        },
        McpToolSpec {
            name: "send_outbound_message",
            description: "Dispatch an outbound recruiter message only when both human_approved=true and ReplyApprovalState::Approved hold.",
            capability: ToolCapability::OutboundDispatch,
            requires_human_approval: true,
            input_schema: json!({
                "type": "object",
                "required": ["message", "sent_at"],
                "properties": {
                    "human_approved": { "type": "boolean" },
                    "message": { "type": "object" },
                    "sent_at": { "type": "string" },
                    "external_message_id": { "type": "string" }
                },
                "additionalProperties": false
            }),
        },
    ]
}

/// Delegates submission policy checks to `hunt-domain`.
pub fn check_policy_gate(
    policy: &CompanyPolicy,
    opportunity: &OpportunityId,
    recent_submissions: u16,
    existing_ids: &[OpportunityId],
) -> Result<(), PolicyViolation> {
    policy.evaluate_submission(opportunity, recent_submissions, existing_ids)
}

/// Delegates single-page resume checks to `hunt-ats`.
pub fn check_resume_gate(report: &ResumeArtifactReport) -> Result<(), ResumeGateError> {
    verify_one_page_resume(report)
}

/// Delegates zero-PII export validation to `hunt-store`.
pub fn check_public_export_gate(record: &LedgerRecord) -> Result<(), PiiViolation> {
    validate_public_record(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPECTED_READ_ONLY: [&str; 12] = [
        "list_opportunities",
        "get_opportunity",
        "check_company_policy",
        "check_recruiter_lock",
        "check_candidate_home_dedupe",
        "search_ats_openings",
        "verify_opening_liveness",
        "get_fact_graph",
        "verify_resume_pdf",
        "list_inbox_events",
        "reconcile_receipts",
        "get_interview_pack",
    ];

    const EXPECTED_HUMAN_GATED: [&str; 7] = [
        "upsert_opportunity",
        "compile_tailored_resume",
        "prepare_application_draft",
        "record_application_submission",
        "reconcile_email_event",
        "save_interview_pack",
        "send_outbound_message",
    ];

    #[test]
    fn default_registry_contains_all_34_python_identifier_tools_with_exact_gates() {
        let registry = ToolRegistry::default_hunt_tools().expect("valid default registry");
        assert_eq!(registry.list().len(), 45);

        let status = registry
            .get("credential_status")
            .expect("credential status");
        assert_eq!(status.capability, ToolCapability::ReadOnlyQuery);
        assert!(!status.requires_human_approval);
        let get = registry.get("credential_get").expect("credential get");
        assert!(get.capability.is_sensitive(), "credential_get is sensitive");
        assert!(!get.requires_human_approval);
        assert_eq!(get.input_schema["properties"]["reveal"]["default"], false);
        let create = registry
            .get("credential_create")
            .expect("credential create");
        assert_eq!(create.capability, ToolCapability::CredentialCreation);
        assert!(create.requires_human_approval);
        assert!(create.input_schema["required"]
            .as_array()
            .expect("required")
            .contains(&Value::from("human_approved")));
        for spec in [status, get, create] {
            assert_eq!(spec.input_schema["additionalProperties"], false);
            assert!(spec.input_schema["properties"].get("password").is_none());
        }

        for name in [
            "assessment_start_session",
            "assessment_submit_response",
            "assessment_get_report",
            "assessment_list_history",
        ] {
            let spec = registry.get(name).expect("practice tool registered");
            assert_eq!(spec.capability, ToolCapability::LocalPracticeSession);
            assert!(!spec.requires_human_approval);
        }

        for name in [
            "board_join",
            "board_post",
            "board_read",
            "board_wait",
            "board_claim",
            "board_release",
            "board_status",
            "board_roster",
            "board_graph",
            "board_reap",
            "board_brief",
            "board_task",
            "board_overview",
            "board_monitor",
            "board_export",
            "board_title",
            "board_model",
            "board_kill",
            "board_channel",
        ] {
            let spec = registry.get(name).expect("coordination tool registered");
            assert_eq!(spec.capability, ToolCapability::AgentCoordination);
            assert!(!spec.requires_human_approval);
            assert_eq!(spec.input_schema["additionalProperties"], false);
            let fields = &spec.input_schema["properties"];
            assert!(fields.get("action").is_none());
            assert!(fields.get("human_approved").is_none());
        }

        for name in EXPECTED_READ_ONLY {
            let spec = registry.get(name).expect("read-only tool registered");
            assert!(!spec.requires_human_approval, "{name} must be read-only");
            assert!(
                spec.input_schema.get("type") == Some(&Value::String("object".to_owned())),
                "{name} schema must be object"
            );
        }

        for name in EXPECTED_HUMAN_GATED {
            let spec = registry.get(name).expect("mutating tool registered");
            assert!(
                spec.requires_human_approval,
                "{name} must require human approval"
            );
            assert!(
                spec.input_schema.get("type") == Some(&Value::String("object".to_owned())),
                "{name} schema must be object"
            );
        }
    }

    #[test]
    fn registry_rejects_duplicate_names_and_unknown_lookups() {
        let mut registry = ToolRegistry::default_hunt_tools().expect("valid registry");
        let dup = registry
            .register(McpToolSpec {
                name: "verify_resume_pdf",
                description: "duplicate",
                capability: ToolCapability::ArtifactVerification,
                requires_human_approval: false,
                input_schema: json!({ "type": "object" }),
            })
            .expect_err("duplicate must fail");
        assert_eq!(dup, RegistryError::DuplicateToolName("verify_resume_pdf"));

        let missing = registry
            .get("nonexistent_tool")
            .expect_err("unknown tool must fail");
        assert_eq!(
            missing,
            RegistryError::UnknownTool("nonexistent_tool".to_owned())
        );
    }
}

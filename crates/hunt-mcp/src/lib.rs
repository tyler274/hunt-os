#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;

use hunt_ats::{verify_one_page_resume, ResumeArtifactReport, ResumeGateError};
use hunt_domain::{CompanyPolicy, OpportunityId, PolicyViolation};
use hunt_store::{validate_public_record, LedgerRecord, PiiViolation};

/// High-level authorization boundary of an MCP tool exposed to the orchestrator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolCapability {
    ReadOnlyQuery,
    LocalLedgerMutation,
    ArtifactVerification,
    HumanGatedDraft,
}

/// Typed descriptor for one HuntOS MCP tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub capability: ToolCapability,
    pub requires_human_approval: bool,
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

    /// Constructs the canonical HuntOS MCP tool registry.
    pub fn default_hunt_tools() -> Result<Self, RegistryError> {
        let mut registry = Self::new();
        for spec in [
            McpToolSpec {
                name: "hunt.query_opportunities",
                description: "Query public read-only ATS boards with location and Req ID exclusion filters.",
                capability: ToolCapability::ReadOnlyQuery,
                requires_human_approval: false,
            },
            McpToolSpec {
                name: "hunt.check_company_policy",
                description: "Evaluate rolling application caps, duplicates, and active recruiter locks before drafting.",
                capability: ToolCapability::ReadOnlyQuery,
                requires_human_approval: false,
            },
            McpToolSpec {
                name: "hunt.verify_resume_pdf",
                description: "Verify compiled resume PDFs meet the strict 1-page US Letter clean-text gate.",
                capability: ToolCapability::ArtifactVerification,
                requires_human_approval: false,
            },
            McpToolSpec {
                name: "hunt.upsert_application",
                description: "Upsert a zero-PII opportunity record into the local ledger and rebuild stats.",
                capability: ToolCapability::LocalLedgerMutation,
                requires_human_approval: false,
            },
            McpToolSpec {
                name: "hunt.prepare_application_draft",
                description: "Stage verified resume artifacts and prepare an application draft up to the human Review gate.",
                capability: ToolCapability::HumanGatedDraft,
                requires_human_approval: true,
            },
        ] {
            registry.register(spec)?;
        }
        Ok(registry)
    }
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

    #[test]
    fn default_registry_contains_core_tools_and_enforces_human_gate() {
        let registry = ToolRegistry::default_hunt_tools().expect("valid default registry");
        assert_eq!(registry.list().len(), 5);

        let draft_tool = registry
            .get("hunt.prepare_application_draft")
            .expect("draft tool present");
        assert!(draft_tool.requires_human_approval);
        assert_eq!(draft_tool.capability, ToolCapability::HumanGatedDraft);

        let query_tool = registry
            .get("hunt.query_opportunities")
            .expect("query tool present");
        assert!(!query_tool.requires_human_approval);
        assert_eq!(query_tool.capability, ToolCapability::ReadOnlyQuery);
    }

    #[test]
    fn registry_rejects_duplicate_names_and_unknown_lookups() {
        let mut registry = ToolRegistry::default_hunt_tools().expect("valid registry");
        let dup = registry
            .register(McpToolSpec {
                name: "hunt.verify_resume_pdf",
                description: "duplicate",
                capability: ToolCapability::ArtifactVerification,
                requires_human_approval: false,
            })
            .expect_err("duplicate must fail");
        assert_eq!(
            dup,
            RegistryError::DuplicateToolName("hunt.verify_resume_pdf")
        );

        let missing = registry
            .get("hunt.nonexistent")
            .expect_err("unknown tool must fail");
        assert_eq!(
            missing,
            RegistryError::UnknownTool("hunt.nonexistent".to_owned())
        );
    }
}

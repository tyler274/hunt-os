//! B2B consulting CRM wire types: `/api/b2b-leads*`.

use serde::{Deserialize, Serialize};

use crate::error::{WireFamily, WireParseError};

/// Target consulting vertical for Dabney.moe B2B leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum B2bVertical {
    LegalAi,
    BoutiqueLaw,
    GpuCompute,
    HealthcareCompliance,
    RustSystems,
    Other,
}

impl B2bVertical {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LegalAi => "legal_ai",
            Self::BoutiqueLaw => "boutique_law",
            Self::GpuCompute => "gpu_compute",
            Self::HealthcareCompliance => "healthcare_compliance",
            Self::RustSystems => "rust_systems",
            Self::Other => "other",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WireParseError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "legal_ai" => Ok(Self::LegalAi),
            "boutique_law" => Ok(Self::BoutiqueLaw),
            "gpu_compute" => Ok(Self::GpuCompute),
            "healthcare_compliance" => Ok(Self::HealthcareCompliance),
            "rust_systems" => Ok(Self::RustSystems),
            "other" => Ok(Self::Other),
            other => Err(WireParseError::new(WireFamily::B2bLead, format!("invalid b2b vertical '{other}'; expected legal_ai, boutique_law, gpu_compute, healthcare_compliance, rust_systems, or other"))),
        }
    }
}

/// Commercial pipeline stage for a local-only B2B consulting lead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum B2bStage {
    Prospect,
    Pitched,
    Discovery,
    Proposal,
    ActiveRetainer,
    Won,
    Passed,
}

impl B2bStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prospect => "prospect",
            Self::Pitched => "pitched",
            Self::Discovery => "discovery",
            Self::Proposal => "proposal",
            Self::ActiveRetainer => "active_retainer",
            Self::Won => "won",
            Self::Passed => "passed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WireParseError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "prospect" => Ok(Self::Prospect),
            "pitched" => Ok(Self::Pitched),
            "discovery" => Ok(Self::Discovery),
            "proposal" => Ok(Self::Proposal),
            "active_retainer" => Ok(Self::ActiveRetainer),
            "won" => Ok(Self::Won),
            "passed" => Ok(Self::Passed),
            other => Err(WireParseError::new(WireFamily::B2bLead, format!("invalid b2b stage '{other}'; expected prospect, pitched, discovery, proposal, active_retainer, won, or passed"))),
        }
    }

    pub fn is_active_pipeline(self) -> bool {
        matches!(
            self,
            Self::Prospect | Self::Pitched | Self::Discovery | Self::Proposal
        )
    }

    pub fn sort_rank(self) -> u8 {
        match self {
            Self::ActiveRetainer => 0,
            Self::Proposal => 1,
            Self::Discovery => 2,
            Self::Pitched => 3,
            Self::Prospect => 4,
            Self::Won => 5,
            Self::Passed => 6,
        }
    }
}

/// Local-only B2B consulting lead record stored strictly in SQLite (never exported publicly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLead {
    pub id: String,
    pub organization: String,
    pub vertical: B2bVertical,
    pub location: String,
    pub contact_name: String,
    pub contact_channel: String,
    pub rate_or_retainer: String,
    pub stage: B2bStage,
    pub pitch_angle: String,
    pub last_draft: String,
    pub updated_at: String,
}

/// Partial update patch for `SqliteStore::update_b2b_lead`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLeadPatch {
    pub organization: Option<String>,
    pub vertical: Option<B2bVertical>,
    pub location: Option<String>,
    pub contact_name: Option<String>,
    pub contact_channel: Option<String>,
    pub rate_or_retainer: Option<String>,
    pub stage: Option<B2bStage>,
    pub pitch_angle: Option<String>,
    pub last_draft: Option<String>,
    pub updated_at: Option<String>,
}

/// Aggregate CRM counters returned alongside `GET /api/b2b-leads`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLeadSummary {
    pub total: usize,
    pub active_pipeline: usize,
    pub pitched: usize,
    pub discovery: usize,
    pub active_retainer: usize,
    pub won: usize,
}

/// `GET /api/b2b-leads` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLeadListResponse {
    pub leads: Vec<B2bLead>,
    pub summary: B2bLeadSummary,
    pub storage_notice: String,
}

/// `GET /api/b2b-leads` query filter. `None` means every vertical or stage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLeadFilter {
    pub vertical: Option<B2bVertical>,
    pub stage: Option<B2bStage>,
}

/// `PATCH /api/b2b-leads/{id}` body, and the `POST /api/b2b-leads` body when
/// `organization` is set. Only present fields change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLeadUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical: Option<B2bVertical>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_or_retainer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<B2bStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch_angle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_draft: Option<String>,
}

/// `POST /api/b2b-leads` and `PATCH /api/b2b-leads/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct B2bLeadResponse {
    pub lead: B2bLead,
}

/// `POST /api/b2b-leads/{id}/draft-pitch` body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftPitchRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
}

/// `POST /api/b2b-leads/{id}/draft-pitch` response. The draft is never sent automatically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftPitchResponse {
    pub subject: String,
    pub body: String,
    pub requires_human_send: bool,
    pub lead: B2bLead,
}

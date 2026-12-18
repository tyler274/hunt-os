//! Answer vault wire types: `/api/answers*`.

use serde::{Deserialize, Serialize};

use crate::error::{WireFamily, WireParseError};

/// Category grouping for reusable local-only candidate ATS answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerCategory {
    Engineering,
    Compliance,
    Compensation,
    Relocation,
    Accreditation,
    Motivation,
    Custom,
}

impl AnswerCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Engineering => "engineering",
            Self::Compliance => "compliance",
            Self::Compensation => "compensation",
            Self::Relocation => "relocation",
            Self::Accreditation => "accreditation",
            Self::Motivation => "motivation",
            Self::Custom => "custom",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WireParseError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "engineering" => Ok(Self::Engineering),
            "compliance" => Ok(Self::Compliance),
            "compensation" => Ok(Self::Compensation),
            "relocation" => Ok(Self::Relocation),
            "accreditation" => Ok(Self::Accreditation),
            "motivation" => Ok(Self::Motivation),
            "custom" => Ok(Self::Custom),
            other => Err(WireParseError::new(WireFamily::CandidateAnswer, format!("invalid answer category '{other}'; expected engineering, compliance, compensation, relocation, accreditation, motivation, or custom"))),
        }
    }
}

/// Verification state of a reusable candidate answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerStatus {
    Verified,
    NeedsInput,
    SkipAlways,
}

impl AnswerStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::NeedsInput => "needs_input",
            Self::SkipAlways => "skip_always",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WireParseError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "verified" => Ok(Self::Verified),
            "needs_input" => Ok(Self::NeedsInput),
            "skip_always" => Ok(Self::SkipAlways),
            other => Err(WireParseError::new(WireFamily::CandidateAnswer, format!("invalid answer status '{other}'; expected verified, needs_input, or skip_always"))),
        }
    }
}

/// Local-only reusable candidate answer record stored strictly in SQLite (never exported publicly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateAnswer {
    pub id: String,
    pub category: AnswerCategory,
    pub question_pattern: String,
    pub answer_text: String,
    pub status: AnswerStatus,
    pub notes: String,
    pub hit_count: u32,
    pub updated_at: String,
}

/// Partial update patch for `SqliteStore::update_candidate_answer`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateAnswerPatch {
    pub category: Option<AnswerCategory>,
    pub question_pattern: Option<String>,
    pub answer_text: Option<String>,
    pub status: Option<AnswerStatus>,
    pub notes: Option<String>,
    pub hit_count: Option<u32>,
    pub updated_at: Option<String>,
}

/// Aggregate vault counters returned alongside `GET /api/answers`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerSummary {
    pub total: usize,
    pub verified: usize,
    pub needs_input: usize,
    pub skip_always: usize,
}

/// `GET /api/answers` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerListResponse {
    pub answers: Vec<CandidateAnswer>,
    pub summary: AnswerSummary,
    pub storage_notice: String,
}

/// `GET /api/answers` query filter. `None` means every category or status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerFilter {
    pub category: Option<AnswerCategory>,
    pub status: Option<AnswerStatus>,
}

/// `POST /api/answers` body. Omitted fields take the server defaults
/// (`custom`, `needs_input`, empty text, one hit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewCandidateAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub question_pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<AnswerCategory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AnswerStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_count: Option<u32>,
}

/// `PATCH /api/answers/{id}` body. Only present fields change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<AnswerCategory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AnswerStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_count: Option<u32>,
}

/// `POST /api/answers` and `PATCH /api/answers/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerResponse {
    pub answer: CandidateAnswer,
}

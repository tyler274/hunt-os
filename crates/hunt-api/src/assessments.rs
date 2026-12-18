//! Deadline and assessment wire types: `/api/assessments*`.

use serde::{Deserialize, Serialize};

use crate::error::{WireFamily, WireParseError};

/// Kind of scheduled interview, assessment, or consulting discovery call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssessmentKind {
    AiInterview,
    CodingOa,
    RecruiterScreen,
    TechnicalLoop,
    TakeHome,
    B2bDiscovery,
}

impl AssessmentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AiInterview => "ai_interview",
            Self::CodingOa => "coding_oa",
            Self::RecruiterScreen => "recruiter_screen",
            Self::TechnicalLoop => "technical_loop",
            Self::TakeHome => "take_home",
            Self::B2bDiscovery => "b2b_discovery",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WireParseError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ai_interview" => Ok(Self::AiInterview),
            "coding_oa" => Ok(Self::CodingOa),
            "recruiter_screen" => Ok(Self::RecruiterScreen),
            "technical_loop" => Ok(Self::TechnicalLoop),
            "take_home" => Ok(Self::TakeHome),
            "b2b_discovery" => Ok(Self::B2bDiscovery),
            other => Err(WireParseError::new(WireFamily::Assessment, format!("invalid assessment kind '{other}'; expected ai_interview, coding_oa, recruiter_screen, technical_loop, take_home, or b2b_discovery"))),
        }
    }
}

/// Lifecycle state of an active deadline or assessment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssessmentStatus {
    Upcoming,
    InProgress,
    Completed,
    Skipped,
}

impl AssessmentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upcoming => "upcoming",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Skipped => "skipped",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, WireParseError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "upcoming" => Ok(Self::Upcoming),
            "in_progress" => Ok(Self::InProgress),
            "completed" => Ok(Self::Completed),
            "skipped" => Ok(Self::Skipped),
            other => Err(WireParseError::new(WireFamily::Assessment, format!("invalid assessment status '{other}'; expected upcoming, in_progress, completed, or skipped"))),
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Upcoming | Self::InProgress)
    }
}

/// Local-only active deadline / assessment record stored strictly in SQLite (never exported publicly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assessment {
    pub id: String,
    pub company: String,
    pub title: String,
    pub kind: AssessmentKind,
    pub due_at: String,
    pub duration_minutes: u32,
    pub status: AssessmentStatus,
    pub prep_notes: String,
    pub url: String,
    pub updated_at: String,
}

/// Partial update patch for `SqliteStore::update_assessment`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssessmentPatch {
    pub company: Option<String>,
    pub title: Option<String>,
    pub kind: Option<AssessmentKind>,
    pub due_at: Option<String>,
    pub duration_minutes: Option<u32>,
    pub status: Option<AssessmentStatus>,
    pub prep_notes: Option<String>,
    pub url: Option<String>,
    pub updated_at: Option<String>,
}

/// Aggregate assessment counters returned alongside `GET /api/assessments`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssessmentSummary {
    pub total: usize,
    pub upcoming: usize,
    pub in_progress: usize,
    pub completed: usize,
    pub skipped: usize,
}

/// `GET /api/assessments` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssessmentListResponse {
    pub assessments: Vec<Assessment>,
    pub summary: AssessmentSummary,
}

/// `POST /api/assessments` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewAssessment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub company: String,
    pub title: String,
    pub due_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<AssessmentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AssessmentStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prep_notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `PATCH /api/assessments/{id}` body. Only present fields change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssessmentUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<AssessmentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AssessmentStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prep_notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `POST /api/assessments` and `PATCH /api/assessments/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssessmentResponse {
    pub assessment: Assessment,
}

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

use crate::ids::{CompanySlug, DomainError, OpportunityId};
use crate::policy::PolicyViolation;

/// Lifecycle state of a tracked job opportunity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationStatus {
    Queued,
    ReadyToSubmit,
    ActionNeeded,
    Submitted,
    Interview,
    #[serde(rename = "already_applied_prior")]
    PriorActive,
    /// The employer rejected the candidate.
    Declined,
    /// The employer closed or filled the posting. Terminal, and not a rejection of the candidate.
    Closed,
}

impl ApplicationStatus {
    /// Every status in dashboard lifecycle order.
    pub const ALL: [Self; 8] = [
        Self::Interview,
        Self::Submitted,
        Self::ReadyToSubmit,
        Self::ActionNeeded,
        Self::PriorActive,
        Self::Queued,
        Self::Declined,
        Self::Closed,
    ];

    /// Returns `true` when the lifecycle allows moving from `self` to `next`.
    ///
    /// `closed` is terminal. A posting can close while it is still a draft or after the
    /// application was submitted, but not once an interview or a decision exists.
    pub fn can_transition_to(self, next: Self) -> bool {
        match (self, next) {
            (from, to) if from == to => true,
            (Self::Closed, _) => false,
            (from, Self::Closed) => matches!(
                from,
                Self::Queued
                    | Self::ReadyToSubmit
                    | Self::ActionNeeded
                    | Self::Submitted
                    | Self::PriorActive
            ),
            _ => true,
        }
    }

    /// Validates a lifecycle transition, returning `next` when [`Self::can_transition_to`] allows it.
    pub fn transition_to(self, next: Self) -> Result<Self, DomainError> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(DomainError::InvalidStatusTransition {
                from: self.as_tracker_str(),
                to: next.as_tracker_str(),
            })
        }
    }

    /// Returns `true` when this status counts against an employer's rolling application cap.
    pub fn counts_toward_rolling_cap(self) -> bool {
        matches!(self, Self::Submitted | Self::Interview | Self::PriorActive)
    }

    /// Returns `true` for drafts that have not been submitted to the employer yet.
    pub fn is_pre_submission(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::ReadyToSubmit | Self::ActionNeeded
        )
    }

    /// Canonical wire string matching `job-search-tracker/data/applications.json`.
    pub fn as_tracker_str(self) -> &'static str {
        match self {
            Self::Interview => "interview",
            Self::Submitted => "submitted",
            Self::ReadyToSubmit => "ready_to_submit",
            Self::ActionNeeded => "action_needed",
            Self::PriorActive => "already_applied_prior",
            Self::Queued => "queued",
            Self::Declined => "declined",
            Self::Closed => "closed",
        }
    }

    pub fn parse_tracker_str(raw: &str) -> Result<Self, DomainError> {
        match raw.trim() {
            "interview" => Ok(Self::Interview),
            "submitted" => Ok(Self::Submitted),
            "ready_to_submit" => Ok(Self::ReadyToSubmit),
            "action_needed" => Ok(Self::ActionNeeded),
            "already_applied_prior" => Ok(Self::PriorActive),
            "queued" => Ok(Self::Queued),
            "declined" => Ok(Self::Declined),
            "closed" => Ok(Self::Closed),
            other => Err(DomainError::UnknownEnumValue {
                kind: "ApplicationStatus",
                value: other.to_owned(),
            }),
        }
    }

    /// Canonical sort rank matching dashboard lifecycle priority (`interview` first).
    pub fn sort_rank(self) -> u8 {
        match self {
            Self::Interview => 0,
            Self::Submitted => 1,
            Self::ReadyToSubmit => 2,
            Self::ActionNeeded => 3,
            Self::PriorActive => 4,
            Self::Queued => 5,
            Self::Declined => 6,
            Self::Closed => 7,
        }
    }
}

/// Normalized role track across W-2 search and B2B consulting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RoleTrack {
    #[serde(rename = "GPU & Silicon")]
    GpuAndSilicon,
    #[serde(rename = "Rust & Systems")]
    RustAndSystems,
    #[serde(rename = "AI Agents & ML")]
    AiAgentsAndMl,
    #[serde(rename = "Cloud & Observability")]
    CloudAndObservability,
    #[serde(rename = "Healthcare & Genomics")]
    HealthcareAndGenomics,
    #[serde(rename = "Finance & Fintech")]
    FinanceAndFintech,
    #[serde(rename = "Union & Web")]
    UnionAndWeb,
    #[serde(rename = "B2B Consulting")]
    B2bConsulting,
}

impl RoleTrack {
    pub const ALL: [Self; 8] = [
        Self::GpuAndSilicon,
        Self::RustAndSystems,
        Self::AiAgentsAndMl,
        Self::CloudAndObservability,
        Self::HealthcareAndGenomics,
        Self::FinanceAndFintech,
        Self::UnionAndWeb,
        Self::B2bConsulting,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::GpuAndSilicon => "GPU & Silicon",
            Self::RustAndSystems => "Rust & Systems",
            Self::AiAgentsAndMl => "AI Agents & ML",
            Self::CloudAndObservability => "Cloud & Observability",
            Self::HealthcareAndGenomics => "Healthcare & Genomics",
            Self::FinanceAndFintech => "Finance & Fintech",
            Self::UnionAndWeb => "Union & Web",
            Self::B2bConsulting => "B2B Consulting",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw.trim() {
            "GPU & Silicon" => Ok(Self::GpuAndSilicon),
            "Rust & Systems" => Ok(Self::RustAndSystems),
            "AI Agents & ML" => Ok(Self::AiAgentsAndMl),
            "Cloud & Observability" => Ok(Self::CloudAndObservability),
            "Healthcare & Genomics" => Ok(Self::HealthcareAndGenomics),
            "Finance & Fintech" => Ok(Self::FinanceAndFintech),
            "Union & Web" => Ok(Self::UnionAndWeb),
            "B2B Consulting" => Ok(Self::B2bConsulting),
            other => Err(DomainError::UnknownEnumValue {
                kind: "RoleTrack",
                value: other.to_owned(),
            }),
        }
    }
}

/// Normalized ATS / channel platform for an opportunity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AtsPlatform {
    Workday,
    Ashby,
    Greenhouse,
    Lever,
    Gem,
    #[serde(rename = "iCIMS")]
    Icims,
    Oxide,
    Amazon,
    Google,
    #[serde(rename = "BambooHR")]
    BambooHr,
    SmartRecruiters,
    #[serde(rename = "Oracle Cloud")]
    OracleCloud,
    Rippling,
    #[serde(rename = "USAJOBS")]
    Usajobs,
    Custom,
}

impl AtsPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workday => "Workday",
            Self::Ashby => "Ashby",
            Self::Greenhouse => "Greenhouse",
            Self::Lever => "Lever",
            Self::Gem => "Gem",
            Self::Icims => "iCIMS",
            Self::Oxide => "Oxide",
            Self::Amazon => "Amazon",
            Self::Google => "Google",
            Self::BambooHr => "BambooHR",
            Self::SmartRecruiters => "SmartRecruiters",
            Self::OracleCloud => "Oracle Cloud",
            Self::Rippling => "Rippling",
            Self::Usajobs => "USAJOBS",
            Self::Custom => "Custom",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw.trim() {
            "Workday" => Ok(Self::Workday),
            "Ashby" => Ok(Self::Ashby),
            "Greenhouse" => Ok(Self::Greenhouse),
            "Lever" => Ok(Self::Lever),
            "Gem" => Ok(Self::Gem),
            "iCIMS" => Ok(Self::Icims),
            "Oxide" => Ok(Self::Oxide),
            "Amazon" => Ok(Self::Amazon),
            "Google" => Ok(Self::Google),
            "BambooHR" => Ok(Self::BambooHr),
            "SmartRecruiters" => Ok(Self::SmartRecruiters),
            "Oracle Cloud" => Ok(Self::OracleCloud),
            "Rippling" => Ok(Self::Rippling),
            "USAJOBS" => Ok(Self::Usajobs),
            "Custom" => Ok(Self::Custom),
            other => Err(DomainError::UnknownEnumValue {
                kind: "AtsPlatform",
                value: other.to_owned(),
            }),
        }
    }
}

/// How an application was submitted (or whether it is still pending).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmittedVia {
    AgentAuto,
    #[serde(rename = "user_1click")]
    User1Click,
    UserSubmitted,
    Prior,
    Pending,
}

impl SubmittedVia {
    /// Returns `true` when the candidate or an agent submitted the application during this campaign.
    pub fn is_campaign_submission(self) -> bool {
        matches!(
            self,
            Self::AgentAuto | Self::User1Click | Self::UserSubmitted
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentAuto => "agent_auto",
            Self::User1Click => "user_1click",
            Self::UserSubmitted => "user_submitted",
            Self::Prior => "prior",
            Self::Pending => "pending",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw.trim() {
            "agent_auto" => Ok(Self::AgentAuto),
            "user_1click" => Ok(Self::User1Click),
            "user_submitted" => Ok(Self::UserSubmitted),
            "prior" => Ok(Self::Prior),
            "pending" => Ok(Self::Pending),
            other => Err(DomainError::UnknownEnumValue {
                kind: "SubmittedVia",
                value: other.to_owned(),
            }),
        }
    }
}

/// Billing engagement model for B2B consulting contracts (e.g. under Dabney.moe).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngagementModel {
    Hourly,
    Retainer,
    FixedScope,
    Fractional,
}

/// Statement-of-work funnel stage for B2B consulting opportunities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SowStage {
    Lead,
    DiscoveryCall,
    ProposalSent,
    SowNegotiation,
    Active,
    Closed,
}

/// Distinguishes W-2 full-time employment from B2B consulting contracts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OpportunityKind {
    FullTime {
        level: Option<String>,
        compensation_range: Option<String>,
    },
    ContractB2B {
        billing_entity: String,
        rate_range: Option<String>,
        engagement_model: EngagementModel,
        sow_stage: SowStage,
    },
}

impl OpportunityKind {
    pub fn is_contract_b2b(&self) -> bool {
        matches!(self, Self::ContractB2B { .. })
    }

    pub fn compensation_display(&self) -> &str {
        match self {
            Self::FullTime {
                compensation_range, ..
            } => compensation_range.as_deref().unwrap_or(""),
            Self::ContractB2B { rate_range, .. } => rate_range.as_deref().unwrap_or(""),
        }
    }
}

/// Canonical tracked job or consulting opportunity across the entire HuntOS pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opportunity {
    pub id: OpportunityId,
    pub company_slug: CompanySlug,
    pub company_name: String,
    pub role: String,
    pub req_id: String,
    pub ats: AtsPlatform,
    pub track: RoleTrack,
    pub kind: OpportunityKind,
    pub location: String,
    pub remote_eligible: bool,
    pub resume: String,
    pub url: String,
    pub wave: String,
    pub status: ApplicationStatus,
    pub applied_date: Option<String>,
    pub submitted_via: SubmittedVia,
    pub notes: String,
}

impl Opportunity {
    /// Returns `true` when an application for this posting reached the employer, in this
    /// campaign or a prior search. A posting that closed before submission never did.
    pub fn reached_employer(&self) -> bool {
        match self.status {
            ApplicationStatus::Submitted
            | ApplicationStatus::Interview
            | ApplicationStatus::PriorActive
            | ApplicationStatus::Declined => true,
            ApplicationStatus::Closed => self.submitted_via != SubmittedVia::Pending,
            ApplicationStatus::Queued
            | ApplicationStatus::ReadyToSubmit
            | ApplicationStatus::ActionNeeded => false,
        }
    }

    /// Returns `true` when this opportunity counts as a campaign submission event
    /// (preserving historical daily volume across later interview invites or declines).
    pub fn is_campaign_submission_event(&self, campaign_start_date: &str) -> bool {
        let Some(date) = self.applied_date.as_deref() else {
            return false;
        };
        if date.is_empty() {
            return false;
        }
        match self.status {
            ApplicationStatus::Submitted | ApplicationStatus::Interview => true,
            ApplicationStatus::Declined => {
                self.submitted_via != SubmittedVia::Prior && date >= campaign_start_date
            }
            // A posting that closed before submission was never an application.
            ApplicationStatus::Closed => {
                self.submitted_via.is_campaign_submission() && date >= campaign_start_date
            }
            ApplicationStatus::Queued
            | ApplicationStatus::ReadyToSubmit
            | ApplicationStatus::ActionNeeded
            | ApplicationStatus::PriorActive => false,
        }
    }
}

/// Result of a single application drafting or submission attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AttemptOutcome {
    DraftPrepared,
    PausedForHuman { reason: String },
    Submitted,
    BlockedByPolicy { violation: String },
}

impl From<PolicyViolation> for AttemptOutcome {
    fn from(value: PolicyViolation) -> Self {
        Self::BlockedByPolicy {
            violation: value.to_string(),
        }
    }
}

/// Audited record of an application attempt tied to an exact tailored resume artifact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplicationAttempt {
    pub opportunity_id: OpportunityId,
    pub attempt_number: u16,
    pub resume_artifact: String,
    pub occurred_at_epoch: u64,
    pub outcome: AttemptOutcome,
}

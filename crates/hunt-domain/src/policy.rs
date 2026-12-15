#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ids::{CompanySlug, DomainError, OpportunityId};

/// Employer-enforced rolling application limit (for example, 3 applications per 30 days).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollingCap {
    max_applications: u16,
    window_days: u16,
}

impl RollingCap {
    pub fn new(max_applications: u16, window_days: u16) -> Result<Self, DomainError> {
        if max_applications == 0 || window_days == 0 {
            return Err(DomainError::InvalidRollingCap {
                max_applications,
                window_days,
            });
        }
        Ok(Self {
            max_applications,
            window_days,
        })
    }

    pub fn max_applications(self) -> u16 {
        self.max_applications
    }

    pub fn window_days(self) -> u16 {
        self.window_days
    }
}

/// Channel through which a recruiter lock was established.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecruiterChannel {
    InternalRecruiter,
    AgencyOutreach,
    EmployeeReferral,
}

impl RecruiterChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InternalRecruiter => "internal_recruiter",
            Self::AgencyOutreach => "agency_outreach",
            Self::EmployeeReferral => "employee_referral",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw.trim() {
            "internal_recruiter" => Ok(Self::InternalRecruiter),
            "agency_outreach" => Ok(Self::AgencyOutreach),
            "employee_referral" => Ok(Self::EmployeeReferral),
            other => Err(DomainError::UnknownEnumValue {
                kind: "RecruiterChannel",
                value: other.to_owned(),
            }),
        }
    }
}

/// Represents whether direct ATS submission is locked pending recruiter coordination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RecruiterLock {
    Unlocked,
    Locked {
        channel: RecruiterChannel,
        reason: String,
    },
}

/// Company-level submission guardrails evaluated before drafting or submitting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyPolicy {
    company: CompanySlug,
    rolling_cap: Option<RollingCap>,
    recruiter_lock: RecruiterLock,
}

impl CompanyPolicy {
    pub fn new(
        company: CompanySlug,
        rolling_cap: Option<RollingCap>,
        recruiter_lock: RecruiterLock,
    ) -> Self {
        Self {
            company,
            rolling_cap,
            recruiter_lock,
        }
    }

    pub fn company(&self) -> &CompanySlug {
        &self.company
    }

    pub fn rolling_cap(&self) -> Option<RollingCap> {
        self.rolling_cap
    }

    pub fn recruiter_lock(&self) -> &RecruiterLock {
        &self.recruiter_lock
    }

    /// Counts how many submission timestamps (Unix seconds) fall within `window_days` of `now_epoch`.
    pub fn count_recent_in_window(applied_epochs: &[u64], now_epoch: u64, window_days: u16) -> u16 {
        let window_secs = u64::from(window_days).saturating_mul(86_400);
        let cutoff = now_epoch.saturating_sub(window_secs);
        let count = applied_epochs
            .iter()
            .filter(|&&ts| ts >= cutoff && ts <= now_epoch)
            .count();
        u16::try_from(count).unwrap_or(u16::MAX)
    }

    /// Single owning policy gate: validates that submitting `opportunity` violates no active
    /// recruiter lock, duplicate constraint, or rolling application cap.
    pub fn evaluate_submission(
        &self,
        opportunity: &OpportunityId,
        recent_submissions: u16,
        existing_ids: &[OpportunityId],
    ) -> Result<(), PolicyViolation> {
        if let RecruiterLock::Locked { channel, reason } = &self.recruiter_lock {
            return Err(PolicyViolation::RecruiterLockActive {
                company: self.company.clone(),
                channel: *channel,
                reason: reason.clone(),
            });
        }

        if existing_ids.iter().any(|id| id == opportunity) {
            return Err(PolicyViolation::DuplicateOpportunity {
                id: opportunity.clone(),
            });
        }

        if let Some(cap) = self.rolling_cap {
            if recent_submissions >= cap.max_applications() {
                return Err(PolicyViolation::RollingCapReached {
                    company: self.company.clone(),
                    used: recent_submissions,
                    max: cap.max_applications(),
                    window_days: cap.window_days(),
                });
            }
        }

        Ok(())
    }
}

/// Structured policy error explaining why a direct submission is blocked.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PolicyViolation {
    #[error("direct submission blocked for {company} due to active {channel:?} recruiter lock: {reason}")]
    RecruiterLockActive {
        company: CompanySlug,
        channel: RecruiterChannel,
        reason: String,
    },
    #[error("opportunity {id} has already been applied to or tracked")]
    DuplicateOpportunity { id: OpportunityId },
    #[error(
        "rolling cap reached for {company}: {used}/{max} applications within {window_days} days"
    )]
    RollingCapReached {
        company: CompanySlug,
        used: u16,
        max: u16,
        window_days: u16,
    },
}

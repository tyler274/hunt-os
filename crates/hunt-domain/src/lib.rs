#![forbid(unsafe_code)]

use std::fmt;

/// Typed validation error raised when parsing domain identifiers or policies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainError {
    EmptyIdentifier {
        kind: &'static str,
    },
    InvalidIdentifierCharacter {
        kind: &'static str,
        value: String,
    },
    InvalidRollingCap {
        max_applications: u16,
        window_days: u16,
    },
}

impl fmt::Display for DomainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyIdentifier { kind } => write!(f, "{kind} must not be empty"),
            Self::InvalidIdentifierCharacter { kind, value } => {
                write!(f, "{kind} contains invalid characters: {value:?}")
            }
            Self::InvalidRollingCap {
                max_applications,
                window_days,
            } => write!(
                f,
                "rolling cap requires positive max_applications ({max_applications}) and window_days ({window_days})"
            ),
        }
    }
}

impl std::error::Error for DomainError {}

fn is_valid_slug_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.')
}

/// Validated canonical opportunity identifier (e.g. `nvidia-jr2029015`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpportunityId(String);

impl OpportunityId {
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let trimmed = raw.as_ref().trim();
        if trimmed.is_empty() {
            return Err(DomainError::EmptyIdentifier {
                kind: "OpportunityId",
            });
        }
        if !trimmed.chars().all(is_valid_slug_char) {
            return Err(DomainError::InvalidIdentifierCharacter {
                kind: "OpportunityId",
                value: trimmed.to_owned(),
            });
        }
        Ok(Self(trimmed.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for OpportunityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validated company slug identifier (e.g. `google`, `tower-research-capital`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CompanySlug(String);

impl CompanySlug {
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let trimmed = raw.as_ref().trim();
        if trimmed.is_empty() {
            return Err(DomainError::EmptyIdentifier {
                kind: "CompanySlug",
            });
        }
        if !trimmed.chars().all(is_valid_slug_char) {
            return Err(DomainError::InvalidIdentifierCharacter {
                kind: "CompanySlug",
                value: trimmed.to_owned(),
            });
        }
        Ok(Self(trimmed.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CompanySlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Lifecycle state of a tracked job opportunity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApplicationStatus {
    Queued,
    ReadyToSubmit,
    ActionNeeded,
    Submitted,
    Interview,
    PriorActive,
    Declined,
}

impl ApplicationStatus {
    /// Returns `true` when this status counts against an employer's rolling application cap.
    pub fn counts_toward_rolling_cap(self) -> bool {
        matches!(self, Self::Submitted | Self::Interview | Self::PriorActive)
    }
}

/// Employer-enforced rolling application limit (for example, 3 applications per 30 days).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecruiterChannel {
    InternalRecruiter,
    AgencyOutreach,
    EmployeeReferral,
}

/// Represents whether direct ATS submission is locked pending recruiter coordination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecruiterLock {
    Unlocked,
    Locked {
        channel: RecruiterChannel,
        reason: String,
    },
}

/// Company-level submission guardrails evaluated before drafting or submitting.
#[derive(Debug, Clone, PartialEq, Eq)]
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

    /// Single owning policy gate: validates that submitting `opportunity` violates no lock,
    /// duplicate constraint, or rolling application cap.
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyViolation {
    RecruiterLockActive {
        company: CompanySlug,
        channel: RecruiterChannel,
        reason: String,
    },
    DuplicateOpportunity {
        id: OpportunityId,
    },
    RollingCapReached {
        company: CompanySlug,
        used: u16,
        max: u16,
        window_days: u16,
    },
}

impl fmt::Display for PolicyViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RecruiterLockActive {
                company,
                channel,
                reason,
            } => write!(
                f,
                "direct submission blocked for {company} due to active {channel:?} recruiter lock: {reason}"
            ),
            Self::DuplicateOpportunity { id } => {
                write!(f, "opportunity {id} has already been applied to or tracked")
            }
            Self::RollingCapReached {
                company,
                used,
                max,
                window_days,
            } => write!(
                f,
                "rolling cap reached for {company}: {used}/{max} applications within {window_days} days"
            ),
        }
    }
}

impl std::error::Error for PolicyViolation {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opportunity_id_validates_and_normalizes() {
        let id = OpportunityId::parse("  NVIDIA-JR2029015 ").expect("valid id");
        assert_eq!(id.as_str(), "nvidia-jr2029015");

        assert!(matches!(
            OpportunityId::parse("   "),
            Err(DomainError::EmptyIdentifier { .. })
        ));
        assert!(matches!(
            OpportunityId::parse("bad id/slash"),
            Err(DomainError::InvalidIdentifierCharacter { .. })
        ));
    }

    #[test]
    fn company_policy_blocks_rolling_cap_and_recruiter_lock() {
        let google = CompanySlug::parse("google").expect("valid company");
        let cap = RollingCap::new(3, 30).expect("valid cap");
        let google_policy = CompanyPolicy::new(google.clone(), Some(cap), RecruiterLock::Unlocked);

        let opp_new = OpportunityId::parse("google-81025931946140358").expect("valid opp");
        let opp_existing = OpportunityId::parse("google-123875894824444614").expect("valid opp");

        assert!(google_policy
            .evaluate_submission(&opp_new, 2, std::slice::from_ref(&opp_existing))
            .is_ok());

        let cap_err = google_policy
            .evaluate_submission(&opp_new, 3, std::slice::from_ref(&opp_existing))
            .expect_err("cap must block 4th submission");
        assert_eq!(
            cap_err,
            PolicyViolation::RollingCapReached {
                company: google,
                used: 3,
                max: 3,
                window_days: 30,
            }
        );

        let dup_err = google_policy
            .evaluate_submission(&opp_existing, 1, std::slice::from_ref(&opp_existing))
            .expect_err("duplicate must be blocked");
        assert_eq!(
            dup_err,
            PolicyViolation::DuplicateOpportunity { id: opp_existing }
        );

        let tower = CompanySlug::parse("tower-research-capital").expect("valid company");
        let locked_policy = CompanyPolicy::new(
            tower.clone(),
            None,
            RecruiterLock::Locked {
                channel: RecruiterChannel::AgencyOutreach,
                reason: "Hold direct ATS apply pending recruiter coordination".to_owned(),
            },
        );
        let tower_opp = OpportunityId::parse("tower-8099780").expect("valid opp");
        let lock_err = locked_policy
            .evaluate_submission(&tower_opp, 0, &[])
            .expect_err("recruiter lock must block direct submit");
        assert!(matches!(
            lock_err,
            PolicyViolation::RecruiterLockActive {
                company,
                channel: RecruiterChannel::AgencyOutreach,
                ..
            } if company == tower
        ));
    }

    #[test]
    fn rolling_cap_status_accounting_matches_domain_rules() {
        assert!(ApplicationStatus::Submitted.counts_toward_rolling_cap());
        assert!(ApplicationStatus::Interview.counts_toward_rolling_cap());
        assert!(ApplicationStatus::PriorActive.counts_toward_rolling_cap());
        assert!(!ApplicationStatus::Queued.counts_toward_rolling_cap());
        assert!(!ApplicationStatus::ReadyToSubmit.counts_toward_rolling_cap());
        assert!(!ApplicationStatus::ActionNeeded.counts_toward_rolling_cap());
        assert!(!ApplicationStatus::Declined.counts_toward_rolling_cap());
    }
}

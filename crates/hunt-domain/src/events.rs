#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

use crate::ids::{CompanySlug, DomainError, OpportunityId};
use crate::opportunity::ApplicationStatus;
use crate::policy::RecruiterChannel;

/// Structured inbound email or recruiting signal reconciled against the ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event_type", rename_all = "snake_case")]
pub enum EmailEvent {
    SubmissionReceipt {
        confirmation_id: Option<String>,
    },
    VerificationCode {
        code: String,
        received_at_epoch: u64,
    },
    InterviewInvite {
        stage: String,
        scheduled_at: Option<String>,
    },
    Assessment {
        provider: String,
        due_date: Option<String>,
    },
    Rejection {
        reason: Option<String>,
    },
    ReqClosed,
    RecruiterOutreach {
        channel: RecruiterChannel,
        summary: String,
    },
}

impl EmailEvent {
    /// Returns the lifecycle status transition implied by this email signal, if any.
    pub fn suggested_status(&self) -> Option<ApplicationStatus> {
        match self {
            Self::SubmissionReceipt { .. } => Some(ApplicationStatus::Submitted),
            Self::InterviewInvite { .. } => Some(ApplicationStatus::Interview),
            Self::Rejection { .. } => Some(ApplicationStatus::Declined),
            Self::ReqClosed => Some(ApplicationStatus::Closed),
            Self::Assessment { .. } => Some(ApplicationStatus::ActionNeeded),
            Self::VerificationCode { .. } | Self::RecruiterOutreach { .. } => None,
        }
    }

    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::SubmissionReceipt { .. } => "submission_receipt",
            Self::VerificationCode { .. } => "verification_code",
            Self::InterviewInvite { .. } => "interview_invite",
            Self::Assessment { .. } => "assessment",
            Self::Rejection { .. } => "rejection",
            Self::ReqClosed => "req_closed",
            Self::RecruiterOutreach { .. } => "recruiter_outreach",
        }
    }
}

/// Persisted email event bound to a company and optionally a specific opportunity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailEventRecord {
    pub opportunity_id: Option<OpportunityId>,
    pub company_slug: CompanySlug,
    pub received_at_epoch: u64,
    pub event: EmailEvent,
}

/// Interview preparation bundle tied to the exact resume artifact submitted for an opportunity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterviewPack {
    pub opportunity_id: OpportunityId,
    pub company_slug: CompanySlug,
    pub resume_artifact: String,
    pub jd_summary: String,
    pub company_brief: String,
    pub prep_topics: Vec<String>,
}

/// Messaging channel used for recruiter conversations and reply dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommunicationChannel {
    Email,
    #[serde(rename = "linkedin_inmail")]
    LinkedInInMail,
    #[serde(rename = "linkedin_chat")]
    LinkedInChat,
}

impl CommunicationChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::LinkedInInMail => "linkedin_inmail",
            Self::LinkedInChat => "linkedin_chat",
        }
    }
}

/// Direction of a recruiter message relative to the candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageDirection {
    Inbound,
    Outbound,
}

/// Explicit approval lifecycle governing every outbound recruiter reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ReplyApprovalState {
    Draft,
    Approved {
        approved_at: String,
    },
    Sent {
        sent_at: String,
        external_message_id: Option<String>,
    },
}

impl ReplyApprovalState {
    pub fn state_label(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Approved { .. } => "approved",
            Self::Sent { .. } => "sent",
        }
    }
}

/// Single inbound or outbound message within a recruiter thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecruiterMessage {
    pub id: String,
    pub company_slug: CompanySlug,
    pub opportunity_id: Option<OpportunityId>,
    pub sender_label: String,
    pub channel: CommunicationChannel,
    pub direction: MessageDirection,
    pub subject: Option<String>,
    pub body: String,
    pub timestamp: String,
    pub approval_state: ReplyApprovalState,
}

impl RecruiterMessage {
    /// Transitions a `Draft` reply into `Approved` after explicit human confirmation.
    pub fn approve(&mut self, approved_at: impl Into<String>) -> Result<(), DomainError> {
        let approved_at = approved_at.into();
        if approved_at.trim().is_empty() {
            return Err(DomainError::EmptyTimestamp);
        }
        match self.approval_state {
            ReplyApprovalState::Draft => {
                self.approval_state = ReplyApprovalState::Approved { approved_at };
                Ok(())
            }
            ReplyApprovalState::Approved { .. } | ReplyApprovalState::Sent { .. } => {
                Err(DomainError::InvalidReplyApprovalTransition {
                    state: self.approval_state.state_label(),
                })
            }
        }
    }

    /// Marks a message as dispatched. Refuses unapproved dispatch unless currently `Approved`.
    pub fn mark_sent(
        &mut self,
        sent_at: impl Into<String>,
        external_message_id: Option<String>,
    ) -> Result<(), DomainError> {
        let sent_at = sent_at.into();
        if sent_at.trim().is_empty() {
            return Err(DomainError::EmptyTimestamp);
        }
        match self.approval_state {
            ReplyApprovalState::Approved { .. } => {
                self.approval_state = ReplyApprovalState::Sent {
                    sent_at,
                    external_message_id,
                };
                Ok(())
            }
            ReplyApprovalState::Draft | ReplyApprovalState::Sent { .. } => {
                Err(DomainError::UnapprovedMessageDispatch {
                    state: self.approval_state.state_label(),
                })
            }
        }
    }
}

/// Unified recruiter conversation thread spanning email and LinkedIn channels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecruiterThread {
    pub thread_id: String,
    pub company_slug: CompanySlug,
    pub opportunity_id: Option<OpportunityId>,
    pub channel: CommunicationChannel,
    pub counterpart_label: String,
    pub messages: Vec<RecruiterMessage>,
}

impl RecruiterThread {
    pub fn has_unapproved_drafts(&self) -> bool {
        self.messages
            .iter()
            .any(|msg| matches!(msg.approval_state, ReplyApprovalState::Draft))
    }

    pub fn latest_message(&self) -> Option<&RecruiterMessage> {
        self.messages.last()
    }
}

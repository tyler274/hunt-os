//! Recruiter-thread wire types: `GET /api/threads`,
//! `POST /api/threads/{id}/draft-reply` and `POST /api/threads/{id}/approve`.
//!
//! Staging a reply only ever creates a draft. Approving one records the
//! operator's decision and still sends nothing; dispatch is a separate,
//! explicit step the dashboard does not offer.

use serde::{Deserialize, Serialize};

use hunt_domain::events::RecruiterMessage;

/// `POST /api/threads/{id}/draft-reply` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftReplyRequest {
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

impl DraftReplyRequest {
    pub fn new(body: impl Into<String>) -> Self {
        Self {
            body: body.into(),
            subject: None,
        }
    }

    pub fn with_subject(mut self, subject: impl Into<String>) -> Self {
        let subject = subject.into();
        self.subject = (!subject.trim().is_empty()).then_some(subject);
        self
    }
}

/// `POST /api/threads/{id}/draft-reply` response.
///
/// `message` is present on the desktop IPC path and absent on loopback HTTP,
/// which returns the draft identifiers only. Both paths lock the reply to a
/// draft that a person must approve before anything can be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftReplyResponse {
    pub thread_id: String,
    pub message_id: String,
    pub approval_state: String,
    pub requires_explicit_human_approval: bool,
    pub auto_send_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<RecruiterMessage>,
}

impl DraftReplyResponse {
    /// A staged reply is only a draft when the server says so on every flag.
    pub fn is_staged_draft(&self) -> bool {
        self.approval_state == "draft"
            && self.requires_explicit_human_approval
            && self.auto_send_blocked
    }
}

/// `POST /api/threads/{id}/approve` body.
///
/// Omitting `message_id` approves the thread's newest draft. `approved_at`
/// records when the person approved; the loopback host fills it in when the
/// field is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApproveReplyRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
}

impl ApproveReplyRequest {
    pub fn for_message(message_id: impl Into<String>) -> Self {
        Self {
            message_id: Some(message_id.into()),
            approved_at: None,
        }
    }
}

/// `POST /api/threads/{id}/approve` response.
///
/// Loopback HTTP wraps the approved message; desktop IPC returns the message
/// itself. Approving never dispatches mail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ApproveReplyResponse {
    Envelope {
        ok: bool,
        thread_id: String,
        message: RecruiterMessage,
    },
    Message(RecruiterMessage),
}

impl ApproveReplyResponse {
    pub fn message(&self) -> &RecruiterMessage {
        match self {
            Self::Envelope { message, .. } => message,
            Self::Message(message) => message,
        }
    }
}

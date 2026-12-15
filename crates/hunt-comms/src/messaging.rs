#![forbid(unsafe_code)]

use std::env;

use hunt_domain::{
    CommunicationChannel, CompanyPolicy, FactGraph, MessageDirection, RecruiterChannel,
    RecruiterLock, RecruiterMessage, ReplyApprovalState,
};
use hunt_store::SqliteStore;

use crate::CommsError;

/// Runtime credential boundary abstraction (env or OS keychain; never reads secrets from repo files).
pub trait SecretStore {
    fn get_secret(&self, key: &str) -> Option<String>;
}

/// Process-environment implementation of `SecretStore`.
#[derive(Debug, Default, Clone, Copy)]
pub struct EnvSecretStore;

impl SecretStore for EnvSecretStore {
    fn get_secret(&self, key: &str) -> Option<String> {
        env::var(key)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    }
}

/// Outbound delivery route selected for an approved recruiter reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyRoute {
    /// Reply via email bridge (standard recruiter email or LinkedIn `inmail-hit-reply` thread).
    LinkedInEmailBridge {
        reply_to: String,
        in_reply_to: Option<String>,
    },
    /// Reply via sanctioned LinkedIn Messaging API connector for LinkedIn Chat threads.
    LinkedInApiConnector { thread_urn: String },
    /// Standard direct email reply.
    DirectEmail {
        to: String,
        in_reply_to: Option<String>,
    },
}

/// Sanctioned outbound reply transport abstraction (testable offline via mock transports).
pub trait ReplyTransport {
    fn send_email_reply(
        &self,
        to: &str,
        subject: &str,
        body: &str,
        in_reply_to: Option<&str>,
    ) -> Result<String, CommsError>;

    fn send_linkedin_message(&self, thread_urn: &str, body: &str) -> Result<String, CommsError>;
}

/// Fail-closed reply drafter, approver, and dispatcher enforcing `FactGraph` grounding,
/// `ReplyApprovalState::Approved` before dispatch, and atomic `RecruiterLock` activation.
#[derive(Debug, Default, Clone, Copy)]
pub struct ReplyDispatcher;

impl ReplyDispatcher {
    /// Verifies every claim in `claims` against `fact_graph` and saves a new outbound
    /// message strictly in `ReplyApprovalState::Draft`.
    #[allow(clippy::too_many_arguments)]
    pub fn draft_fact_grounded_reply(
        store: &mut SqliteStore,
        thread_id: &str,
        message_id: &str,
        sender_label: &str,
        subject: Option<String>,
        draft_body: &str,
        timestamp: &str,
        fact_graph: &FactGraph,
        claims: &[String],
    ) -> Result<RecruiterMessage, CommsError> {
        fact_graph
            .verify_claims_subset(claims)
            .map_err(|ungrounded| CommsError::UngroundedDraftClaims { claims: ungrounded })?;

        let thread = store.get_recruiter_thread(thread_id)?;
        let draft = RecruiterMessage {
            id: message_id.to_owned(),
            company_slug: thread.company_slug,
            opportunity_id: thread.opportunity_id,
            sender_label: sender_label.to_owned(),
            channel: thread.channel,
            direction: MessageDirection::Outbound,
            subject,
            body: draft_body.to_owned(),
            timestamp: timestamp.to_owned(),
            approval_state: ReplyApprovalState::Draft,
        };

        store.append_recruiter_message(thread_id, &draft)?;
        Ok(draft)
    }

    /// Transitions a persisted `Draft` reply into `ReplyApprovalState::Approved`.
    pub fn approve_reply(
        store: &mut SqliteStore,
        thread_id: &str,
        message_id: &str,
        approved_at: &str,
    ) -> Result<RecruiterMessage, CommsError> {
        let thread = store.get_recruiter_thread(thread_id)?;
        let mut msg = thread
            .messages
            .into_iter()
            .find(|m| m.id == message_id)
            .ok_or_else(|| {
                CommsError::Store(hunt_store::StoreError::MessageNotFound {
                    thread_id: thread_id.to_owned(),
                    message_id: message_id.to_owned(),
                })
            })?;

        msg.approve(approved_at)?;
        store.update_recruiter_message_state(thread_id, message_id, &msg.approval_state)?;
        Ok(msg)
    }

    /// Dispatches an outbound reply ONLY when currently in `ReplyApprovalState::Approved`.
    /// Refuses unapproved dispatch before invoking `transport`, persists `Sent`, and atomically
    /// activates `RecruiterLock::Locked` on the company.
    pub fn dispatch_approved_reply(
        store: &mut SqliteStore,
        transport: &dyn ReplyTransport,
        thread_id: &str,
        message_id: &str,
        route: &ReplyRoute,
        sent_at: &str,
    ) -> Result<RecruiterMessage, CommsError> {
        let thread = store.get_recruiter_thread(thread_id)?;
        let mut msg = thread
            .messages
            .into_iter()
            .find(|m| m.id == message_id)
            .ok_or_else(|| {
                CommsError::Store(hunt_store::StoreError::MessageNotFound {
                    thread_id: thread_id.to_owned(),
                    message_id: message_id.to_owned(),
                })
            })?;

        // Fail closed BEFORE touching transport unless currently Approved.
        if !matches!(msg.approval_state, ReplyApprovalState::Approved { .. }) {
            msg.mark_sent(sent_at, None)?;
        }

        let subject = msg
            .subject
            .as_deref()
            .unwrap_or("Re: Recruiting Conversation");

        let external_id = match route {
            ReplyRoute::LinkedInEmailBridge {
                reply_to,
                in_reply_to,
            } => {
                transport.send_email_reply(reply_to, subject, &msg.body, in_reply_to.as_deref())?
            }
            ReplyRoute::DirectEmail { to, in_reply_to } => {
                transport.send_email_reply(to, subject, &msg.body, in_reply_to.as_deref())?
            }
            ReplyRoute::LinkedInApiConnector { thread_urn } => {
                if msg.channel != CommunicationChannel::LinkedInChat
                    && msg.channel != CommunicationChannel::LinkedInInMail
                {
                    return Err(CommsError::RouteChannelMismatch {
                        channel: msg.channel.as_str(),
                        route: "LinkedInApiConnector",
                    });
                }
                transport.send_linkedin_message(thread_urn, &msg.body)?
            }
        };

        msg.mark_sent(sent_at, Some(external_id))?;
        store.update_recruiter_message_state(thread_id, message_id, &msg.approval_state)?;

        // Atomically ensure RecruiterLock is active on this company while preserving any existing rolling cap and channel.
        let existing_policy = store.get_company_policy(&thread.company_slug)?;
        let existing_cap = existing_policy.as_ref().and_then(|p| p.rolling_cap());
        let lock_channel = existing_policy
            .as_ref()
            .and_then(|p| match p.recruiter_lock() {
                RecruiterLock::Locked { channel, .. } => Some(*channel),
                RecruiterLock::Unlocked => None,
            })
            .unwrap_or(RecruiterChannel::InternalRecruiter);
        let locked_policy = CompanyPolicy::new(
            thread.company_slug,
            existing_cap,
            RecruiterLock::Locked {
                channel: lock_channel,
                reason: format!("Active recruiter reply dispatched in thread {thread_id}"),
            },
        );
        store.upsert_company_policy(&locked_policy)?;

        Ok(msg)
    }
}

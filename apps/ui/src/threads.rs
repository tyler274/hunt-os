//! Pure Threads model: cards, approval badges, the composer, and the lock.
//!
//! Recruiter threads live in the local ledger. This module never stores them
//! and never sends mail: staging a reply produces a draft request, and
//! approving one produces an approval request. A company on the locked list
//! renders `RECRUITER_LOCK` and offers neither action. A static snapshot has
//! no thread export, so the tab stays read-only instead of inventing threads.

use hunt_api::{ApproveReplyRequest, DraftReplyRequest};
use hunt_domain::events::{
    CommunicationChannel, MessageDirection, RecruiterMessage, RecruiterThread, ReplyApprovalState,
};

/// Notice shown when the dashboard has no live host.
pub const READONLY_NOTE: &str = "Read-only static mode: composing human-gated reply drafts requires running hunt serve or hunt demo locally.";

/// Badge text for a company whose recruiter lock is active.
pub const RECRUITER_LOCK_BADGE: &str = "RECRUITER_LOCK";

/// CSS class of the recruiter-lock badge.
pub const RECRUITER_LOCK_CLASS: &str = "policy-badge policy-blocked_recruiter_lock";

/// Why the composer cannot stage or approve a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadWriteBlock {
    /// A static Pages snapshot accepts no thread writes.
    ReadOnlySnapshot,
    /// The company holds a recruiter lock, so no outbound action is offered.
    RecruiterLock,
    /// The draft body is empty or whitespace.
    EmptyBody,
    /// The host rejected the write for a reason other than the snapshot gate.
    Host(String),
}

impl ThreadWriteBlock {
    /// Why the write stopped, including the host's own reason when it gave one.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::ReadOnlySnapshot => {
                "threads are read-only without a live host; a static snapshot cannot stage replies"
                    .to_owned()
            }
            Self::RecruiterLock => {
                "this company holds a recruiter lock, so no reply can be staged or approved"
                    .to_owned()
            }
            Self::EmptyBody => "a reply draft needs a message body".to_owned(),
            Self::Host(reason) => reason.clone(),
        }
    }
}

/// One message row inside a thread card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageView {
    pub id: String,
    pub sender: String,
    pub direction: MessageDirection,
    pub subject: Option<String>,
    pub body: String,
    pub timestamp: String,
    pub state: ReplyApprovalState,
}

impl MessageView {
    fn from_message(message: &RecruiterMessage) -> Self {
        Self {
            id: message.id.clone(),
            sender: message.sender_label.clone(),
            direction: message.direction,
            subject: message.subject.clone(),
            body: message.body.clone(),
            timestamp: message.timestamp.clone(),
            state: message.approval_state.clone(),
        }
    }

    /// Approval-state label rendered on the row.
    pub fn state_label(&self) -> &'static str {
        self.state.state_label()
    }

    /// Badge class for the approval state. Inbound mail is recorded, not drafted.
    pub fn badge_class(&self) -> &'static str {
        // Inbound mail is recorded as already sent by the other party.
        if self.direction == MessageDirection::Inbound {
            return "msg-state-badge msg-state-recorded";
        }
        match self.state {
            ReplyApprovalState::Draft => "msg-state-badge msg-state-draft",
            ReplyApprovalState::Approved { .. } => "msg-state-badge msg-state-approved",
            ReplyApprovalState::Sent { .. } => "msg-state-badge msg-state-sent",
        }
    }

    /// Only a draft that a person has not approved yet can be approved.
    pub fn can_approve(&self) -> bool {
        matches!(self.state, ReplyApprovalState::Draft)
    }
}

/// One thread card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadCard {
    pub thread_id: String,
    pub company: String,
    pub counterpart: String,
    pub channel: CommunicationChannel,
    pub subject: String,
    pub last_activity: String,
    pub messages: Vec<MessageView>,
    /// The company's recruiter lock is active, so the card offers no send path.
    pub recruiter_locked: bool,
}

impl ThreadCard {
    /// Newest draft, the one an approval with no message id would cover.
    pub fn pending_draft(&self) -> Option<&MessageView> {
        self.messages
            .iter()
            .rev()
            .find(|message| message.can_approve())
    }

    /// A card offers approval only for an unlocked company with a pending draft.
    pub fn offers_approval(&self) -> bool {
        !self.recruiter_locked && self.pending_draft().is_some()
    }
}

/// What the composer is about to stage. It never carries an approval.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplyDraft {
    pub body: String,
    pub subject: String,
}

impl ReplyDraft {
    pub fn set_body(&mut self, body: String) {
        self.body = body;
    }

    pub fn set_subject(&mut self, subject: String) {
        self.subject = subject;
    }
}

/// The rendered page: every thread, with locked companies flagged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadPage {
    pub cards: Vec<ThreadCard>,
}

/// Builds the page. `locked_companies` is the set of company slugs whose
/// recruiter lock is active; the model does not look that up itself.
pub fn thread_page(threads: &[RecruiterThread], locked_companies: &[String]) -> ThreadPage {
    ThreadPage {
        cards: threads
            .iter()
            .map(|thread| ThreadCard {
                thread_id: thread.thread_id.clone(),
                company: thread.company_slug.as_str().to_owned(),
                counterpart: thread.counterpart_label.clone(),
                channel: thread.channel,
                subject: thread_subject(thread),
                last_activity: thread
                    .latest_message()
                    .map(|message| message.timestamp.clone())
                    .unwrap_or_default(),
                recruiter_locked: company_locked(thread.company_slug.as_str(), locked_companies),
                messages: thread
                    .messages
                    .iter()
                    .map(MessageView::from_message)
                    .collect(),
            })
            .collect(),
    }
}

fn thread_subject(thread: &RecruiterThread) -> String {
    thread
        .messages
        .iter()
        .rev()
        .find_map(|message| message.subject.clone())
        .filter(|subject| !subject.trim().is_empty())
        .unwrap_or_else(|| thread.counterpart_label.clone())
}

fn company_locked(company: &str, locked: &[String]) -> bool {
    locked
        .iter()
        .any(|locked| locked.eq_ignore_ascii_case(company))
}

/// The request a staged reply sends. Empty bodies and locked companies are
/// refused here, before any request exists, so the view cannot post them.
pub fn stage_reply(
    draft: &ReplyDraft,
    card: &ThreadCard,
    read_only: bool,
) -> Result<DraftReplyRequest, ThreadWriteBlock> {
    if read_only {
        return Err(ThreadWriteBlock::ReadOnlySnapshot);
    }
    if card.recruiter_locked {
        return Err(ThreadWriteBlock::RecruiterLock);
    }
    if draft.body.trim().is_empty() {
        return Err(ThreadWriteBlock::EmptyBody);
    }
    let mut request = DraftReplyRequest::new(draft.body.trim());
    if !draft.subject.trim().is_empty() {
        request = request.with_subject(draft.subject.trim());
    }
    Ok(request)
}

/// The request an explicit approval sends. Approving a locked company's draft
/// is refused, because that approval is what would let a later send proceed.
pub fn approve_reply(
    card: &ThreadCard,
    message_id: &str,
    read_only: bool,
) -> Result<ApproveReplyRequest, ThreadWriteBlock> {
    if read_only {
        return Err(ThreadWriteBlock::ReadOnlySnapshot);
    }
    if card.recruiter_locked {
        return Err(ThreadWriteBlock::RecruiterLock);
    }
    let pending = card
        .messages
        .iter()
        .any(|message| message.id == message_id && message.can_approve());
    if !pending {
        return Err(ThreadWriteBlock::EmptyBody);
    }
    Ok(ApproveReplyRequest::for_message(message_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hunt_domain::{CompanySlug, OpportunityId};

    fn message(
        id: &str,
        direction: MessageDirection,
        state: ReplyApprovalState,
        subject: &str,
        timestamp: &str,
    ) -> RecruiterMessage {
        RecruiterMessage {
            id: id.to_owned(),
            company_slug: CompanySlug::parse("apex-quant-labs").expect("slug"),
            opportunity_id: Some(OpportunityId::parse("apex-quant-2026").expect("id")),
            sender_label: match direction {
                MessageDirection::Inbound => "Recruiter".to_owned(),
                MessageDirection::Outbound => "Candidate".to_owned(),
            },
            channel: CommunicationChannel::Email,
            direction,
            subject: Some(subject.to_owned()),
            body: "Thanks for the note.".to_owned(),
            timestamp: timestamp.to_owned(),
            approval_state: state,
        }
    }

    fn thread(messages: Vec<RecruiterMessage>) -> RecruiterThread {
        RecruiterThread {
            thread_id: "thread-apex".to_owned(),
            company_slug: CompanySlug::parse("apex-quant-labs").expect("slug"),
            opportunity_id: Some(OpportunityId::parse("apex-quant-2026").expect("id")),
            channel: CommunicationChannel::Email,
            counterpart_label: "Apex recruiting".to_owned(),
            messages,
        }
    }

    #[test]
    fn page_renders_subject_company_activity_and_state() {
        let threads = vec![thread(vec![
            message(
                "m1",
                MessageDirection::Inbound,
                ReplyApprovalState::Sent {
                    sent_at: "2026-12-01T00:00:00Z".to_owned(),
                    external_message_id: None,
                },
                "Systems role",
                "2026-12-01T00:00:00Z",
            ),
            message(
                "m2",
                MessageDirection::Outbound,
                ReplyApprovalState::Draft,
                "Re: Systems role",
                "2026-12-02T00:00:00Z",
            ),
        ])];
        let page = thread_page(&threads, &[]);
        let card = &page.cards[0];
        assert_eq!(card.company, "apex-quant-labs");
        assert_eq!(card.subject, "Re: Systems role");
        assert_eq!(card.last_activity, "2026-12-02T00:00:00Z");
        assert_eq!(card.messages[1].state_label(), "draft");
        assert!(card.messages[1].badge_class().contains("msg-state-draft"));
        assert!(card.offers_approval());
    }

    #[test]
    fn staging_a_reply_is_a_draft_request_and_never_an_approval() {
        let page = thread_page(&[thread(vec![])], &[]);
        let draft = ReplyDraft {
            body: "  Happy to talk.  ".to_owned(),
            subject: " Re: Systems role ".to_owned(),
        };
        let request = stage_reply(&draft, &page.cards[0], false).expect("draft");
        assert_eq!(request.body, "Happy to talk.");
        assert_eq!(request.subject.as_deref(), Some("Re: Systems role"));
    }

    #[test]
    fn empty_draft_is_refused() {
        let page = thread_page(&[thread(vec![])], &[]);
        let draft = ReplyDraft {
            body: "   ".to_owned(),
            subject: String::new(),
        };
        assert_eq!(
            stage_reply(&draft, &page.cards[0], false),
            Err(ThreadWriteBlock::EmptyBody)
        );
    }

    #[test]
    fn a_locked_company_shows_the_badge_and_offers_no_send() {
        let threads = vec![thread(vec![message(
            "m2",
            MessageDirection::Outbound,
            ReplyApprovalState::Draft,
            "Re: Systems role",
            "2026-12-02T00:00:00Z",
        )])];
        let page = thread_page(&threads, &["Apex-Quant-Labs".to_owned()]);
        let card = &page.cards[0];
        assert!(card.recruiter_locked);
        assert!(!card.offers_approval());
        let draft = ReplyDraft {
            body: "Following up.".to_owned(),
            subject: String::new(),
        };
        assert_eq!(
            stage_reply(&draft, card, false),
            Err(ThreadWriteBlock::RecruiterLock)
        );
        assert_eq!(
            approve_reply(card, "m2", false),
            Err(ThreadWriteBlock::RecruiterLock)
        );
    }

    #[test]
    fn approving_a_draft_names_that_draft_and_sends_nothing() {
        let page = thread_page(
            &[thread(vec![message(
                "m2",
                MessageDirection::Outbound,
                ReplyApprovalState::Draft,
                "Re: Systems role",
                "2026-12-02T00:00:00Z",
            )])],
            &[],
        );
        let request = approve_reply(&page.cards[0], "m2", false).expect("approval");
        assert_eq!(request.message_id.as_deref(), Some("m2"));
        assert_eq!(request.approved_at, None);
    }

    #[test]
    fn a_snapshot_refuses_every_write() {
        let page = thread_page(&[thread(vec![])], &[]);
        let draft = ReplyDraft {
            body: "Hello.".to_owned(),
            subject: String::new(),
        };
        assert_eq!(
            stage_reply(&draft, &page.cards[0], true),
            Err(ThreadWriteBlock::ReadOnlySnapshot)
        );
    }

    #[test]
    fn an_approved_message_cannot_be_approved_again() {
        let page = thread_page(
            &[thread(vec![message(
                "m3",
                MessageDirection::Outbound,
                ReplyApprovalState::Approved {
                    approved_at: "2026-12-03T00:00:00Z".to_owned(),
                },
                "Re: Systems role",
                "2026-12-03T00:00:00Z",
            )])],
            &[],
        );
        assert!(!page.cards[0].offers_approval());
        assert_eq!(
            approve_reply(&page.cards[0], "m3", false),
            Err(ThreadWriteBlock::EmptyBody)
        );
    }
}

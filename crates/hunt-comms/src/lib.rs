#![forbid(unsafe_code)]

pub mod classifier;
pub mod gmail;
pub mod interview_prep;
pub mod matching;
#[cfg(feature = "store")]
pub mod messaging;
pub mod receipts;
#[cfg(feature = "store")]
pub mod reconciler;

use hunt_domain::DomainError;
#[cfg(feature = "store")]
use hunt_store::StoreError;
use thiserror::Error;

pub use classifier::{
    classify_inbound_message, extract_bare_email, is_self_sent_message, ClassifiedMessage,
    RawInboundMessage,
};
pub use gmail::{
    format_utc_timestamp, gmail_dedupe_key, parse_gmail_messages, parse_timestamp_epoch,
    GmailAccount, GmailParseError,
};
pub use interview_prep::{generate_interview_pack, render_interview_pack_markdown};
pub use matching::{match_opportunity, MatchBasis, OpportunityMatch};
#[cfg(feature = "store")]
pub use messaging::{EnvSecretStore, ReplyDispatcher, ReplyRoute, ReplyTransport, SecretStore};
pub use receipts::{
    reconcile_receipts, AmbiguousReceipt, CountMatchedGroup, MatchedReceipt, ReceiptLedgerRecord,
    ReceiptReport, ReceiptReportCounts, ReceiptSummary,
};
#[cfg(feature = "store")]
pub use reconciler::{
    reconcile_inbound_message, reconcile_inbound_message_with_config, IgnoreReason,
    ReconcileConfig, ReconcileOutcome,
};

/// Typed errors produced by closed-loop communications reconciliation and gated reply dispatch.
#[derive(Debug, Error)]
pub enum CommsError {
    #[error("domain invariant error: {0}")]
    Domain(#[from] DomainError),
    #[cfg(feature = "store")]
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("draft contains ungrounded claims absent from FactGraph: {}", claims.join(", "))]
    UngroundedDraftClaims { claims: Vec<String> },
    #[error("reply route '{route}' incompatible with message channel '{channel}'")]
    RouteChannelMismatch {
        channel: &'static str,
        route: &'static str,
    },
    #[error("outbound reply transport error: {0}")]
    Transport(String),
}

#[cfg(all(test, feature = "store"))]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use hunt_ats::sha256_hex;
    use hunt_domain::{
        slugify_company, ApplicationStatus, AtsPlatform, CommunicationChannel, CompanySlug,
        EmailEvent, EmployerFact, FactGraph, Opportunity, OpportunityId, OpportunityKind,
        PolicyViolation, ProjectFact, RecruiterLock, ReplyApprovalState, RoleTrack, SubmittedVia,
    };
    use hunt_store::SqliteStore;

    use super::*;

    fn synthetic_addr(local: &str, domain: &str) -> String {
        format!("{local}@{domain}")
    }

    fn sample_fact_graph() -> FactGraph {
        FactGraph {
            skills: vec!["Rust".to_owned(), "CUDA".to_owned(), "TLA+".to_owned()],
            employers: vec![EmployerFact {
                organization: "Coda Health".to_owned(),
                title: "Founding Senior Software Engineer".to_owned(),
                date_range: "2026-10..2026-11".to_owned(),
                verified_claims: vec!["TLA+ verified clinical platform".to_owned()],
            }],
            projects: vec![ProjectFact {
                name: "ElyMalloc".to_owned(),
                repo_url: Some("https://github.com/example/ElyMalloc".to_owned()),
                verified_claims: vec!["Deterministic Rust memory allocator".to_owned()],
            }],
            verified_claims: vec![],
        }
    }

    fn sample_submitted_opp(
        id: &str,
        company_name: &str,
        role: &str,
        req_id: &str,
        ats: AtsPlatform,
        track: RoleTrack,
        applied_date: &str,
    ) -> Opportunity {
        Opportunity {
            id: OpportunityId::parse(id).expect("valid id"),
            company_slug: slugify_company(company_name).expect("valid slug"),
            company_name: company_name.to_owned(),
            role: role.to_owned(),
            req_id: req_id.to_owned(),
            ats,
            track,
            kind: OpportunityKind::FullTime {
                level: Some("Senior".to_owned()),
                compensation_range: Some("$180k-$260k".to_owned()),
            },
            location: "US Remote".to_owned(),
            remote_eligible: true,
            resume: "resume-rust-systems-agents.pdf".to_owned(),
            url: "https://example.org/jobs/role".to_owned(),
            wave: "Wave 1".to_owned(),
            status: ApplicationStatus::Submitted,
            applied_date: Some(applied_date.to_owned()),
            submitted_via: SubmittedVia::User1Click,
            notes: "Initial verified submission".to_owned(),
        }
    }

    struct SentEmail {
        to: String,
        in_reply_to: Option<String>,
    }

    struct RecordingTransport {
        emails_sent: RefCell<Vec<SentEmail>>,
        linkedin_sent: RefCell<Vec<(String, String)>>,
    }

    impl RecordingTransport {
        fn new() -> Self {
            Self {
                emails_sent: RefCell::new(Vec::new()),
                linkedin_sent: RefCell::new(Vec::new()),
            }
        }
    }

    impl ReplyTransport for RecordingTransport {
        fn send_email_reply(
            &self,
            to: &str,
            _subject: &str,
            _body: &str,
            in_reply_to: Option<&str>,
        ) -> Result<String, CommsError> {
            self.emails_sent.borrow_mut().push(SentEmail {
                to: to.to_owned(),
                in_reply_to: in_reply_to.map(str::to_owned),
            });
            Ok(format!("email-ext-{}", self.emails_sent.borrow().len()))
        }

        fn send_linkedin_message(
            &self,
            thread_urn: &str,
            body: &str,
        ) -> Result<String, CommsError> {
            self.linkedin_sent
                .borrow_mut()
                .push((thread_urn.to_owned(), body.to_owned()));
            Ok(format!("li-ext-{}", self.linkedin_sent.borrow().len()))
        }
    }

    #[test]
    fn ac1_classifies_all_ats_emails_and_deduplicates_re_ingestion() {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");
        let nvidia = sample_submitted_opp(
            "nvidia-jr2029015",
            "NVIDIA",
            "Senior Compiler Engineer",
            "JR2029015",
            AtsPlatform::Workday,
            RoleTrack::GpuAndSilicon,
            "2026-12-13",
        );
        store.upsert_opportunity(&nvidia).expect("seed nvidia");

        // Greenhouse 8-char alphanumeric verification code
        let gh_code = RawInboundMessage {
            message_id: "msg-gh-code-1".to_owned(),
            from_address: synthetic_addr("no-reply", "example.com"),
            reply_to: None,
            subject: "Security code for your application with Anthropic".to_owned(),
            snippet: "Enter security code A7K9P2M4 to confirm your application".to_owned(),
            body_text: "Please enter the verification code A7K9P2M4 on the application form."
                .to_owned(),
            received_at: "2026-12-14T18:00:00Z".to_owned(),
            received_at_epoch: 1_797_300_000,
            headers: BTreeMap::new(),
        };
        let cls_code = classify_inbound_message(&gh_code);
        assert_eq!(
            cls_code.event,
            EmailEvent::VerificationCode {
                code: "A7K9P2M4".to_owned(),
                received_at_epoch: 1_797_300_000,
            }
        );

        // Greenhouse submission receipt
        let gh_receipt = RawInboundMessage {
            message_id: "msg-gh-receipt-1".to_owned(),
            from_address: synthetic_addr("careers", "example.com"),
            reply_to: None,
            subject: "Thank you for applying to Acme AI".to_owned(),
            snippet: "We received your application for Staff Rust Engineer".to_owned(),
            body_text: "Application received. Req ID: GH-90123.".to_owned(),
            received_at: "2026-12-14T18:05:00Z".to_owned(),
            received_at_epoch: 1_797_300_300,
            headers: BTreeMap::new(),
        };
        assert!(matches!(
            classify_inbound_message(&gh_receipt).event,
            EmailEvent::SubmissionReceipt { .. }
        ));

        // Workday requisition closure -> `closed`, reconciles once, ignores duplicate re-ingestion
        let wd_closed = RawInboundMessage {
            message_id: "msg-wd-close-1".to_owned(),
            from_address: synthetic_addr("workday-noreply", "example.com"),
            reply_to: None,
            subject: "Update on your application at NVIDIA — JR2029015".to_owned(),
            snippet: "The requisition has been closed".to_owned(),
            body_text:
                "Requisition JR2029015 has been closed and is no longer accepting applications."
                    .to_owned(),
            received_at: "2026-12-14T19:00:00Z".to_owned(),
            received_at_epoch: 1_797_303_600,
            headers: BTreeMap::new(),
        };
        let first = reconcile_inbound_message(&mut store, &wd_closed).expect("first reconcile");
        assert!(matches!(
            first,
            ReconcileOutcome::Reconciled {
                updated_status: Some(ApplicationStatus::Closed),
                preserved_applied_date: Some(ref d),
                ..
            } if d == "2026-12-13"
        ));

        let dup = reconcile_inbound_message(&mut store, &wd_closed).expect("dup reconcile");
        assert_eq!(
            dup,
            ReconcileOutcome::DuplicateIgnored {
                message_id: "msg-wd-close-1".to_owned()
            }
        );
        assert_eq!(
            store
                .list_email_events(&CompanySlug::parse("nvidia").expect("slug"))
                .expect("list events")
                .len(),
            1
        );
    }

    #[test]
    fn ac2_and_ac3_reconciliation_preserves_applied_date_and_generates_resume_bound_interview_pack()
    {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");

        let opp_interview = sample_submitted_opp(
            "hippocratic-ai-16bc4536",
            "Hippocratic AI",
            "Senior AI Systems Engineer",
            "16BC4536",
            AtsPlatform::Ashby,
            RoleTrack::HealthcareAndGenomics,
            "2026-12-13",
        );
        let opp_rejected = sample_submitted_opp(
            "databricks-6544383002",
            "Databricks",
            "Senior Database Engine SWE",
            "6544383002",
            AtsPlatform::Greenhouse,
            RoleTrack::RustAndSystems,
            "2026-12-13",
        );
        store
            .upsert_opportunity(&opp_interview)
            .expect("seed interview opp");
        store
            .upsert_opportunity(&opp_rejected)
            .expect("seed rejected opp");

        let expected_sha = sha256_hex(b"verified-one-page-pdf-bytes");
        let mut sha_map = BTreeMap::new();
        sha_map.insert(
            "resume-rust-systems-agents.pdf".to_owned(),
            expected_sha.clone(),
        );
        let config = ReconcileConfig {
            fact_graph: sample_fact_graph(),
            resume_sha256_by_artifact: sha_map,
            ..ReconcileConfig::default()
        };

        // Ashby interview invite
        let invite = RawInboundMessage {
            message_id: "msg-ashby-invite-1".to_owned(),
            from_address: format!("Recruiter <{}>", synthetic_addr("recruiting", "example.com")),
            reply_to: None,
            subject: "Interview invitation at Hippocratic AI".to_owned(),
            snippet: "Schedule your recruiter screen via you.ashbyhq.com".to_owned(),
            body_text: "We would love to invite you to interview for Senior AI Systems Engineer. Pick a slot at https://you.ashbyhq.com/book/123".to_owned(),
            received_at: "2026-12-14T15:00:00Z".to_owned(),
            received_at_epoch: 1_797_289_200,
            headers: BTreeMap::new(),
        };
        let inv_res = reconcile_inbound_message_with_config(&mut store, &invite, &config)
            .expect("reconcile invite");
        assert!(matches!(
            inv_res,
            ReconcileOutcome::Reconciled {
                updated_status: Some(ApplicationStatus::Interview),
                preserved_applied_date: Some(ref d),
                interview_pack_generated: true,
                ..
            } if d == "2026-12-13"
        ));

        // Rejection email
        let rejection = RawInboundMessage {
            message_id: "msg-gh-reject-1".to_owned(),
            from_address: synthetic_addr("no-reply", "example.com"),
            reply_to: None,
            subject: "Update regarding your application with Databricks".to_owned(),
            snippet: "We have decided to pursue other candidates".to_owned(),
            body_text: "Unfortunately, we will not be moving forward with your application for Senior Database Engine SWE (Job ID: 6544383002).".to_owned(),
            received_at: "2026-12-14T16:00:00Z".to_owned(),
            received_at_epoch: 1_797_292_800,
            headers: BTreeMap::new(),
        };
        let rej_res = reconcile_inbound_message_with_config(&mut store, &rejection, &config)
            .expect("reconcile rejection");
        assert!(matches!(
            rej_res,
            ReconcileOutcome::Reconciled {
                updated_status: Some(ApplicationStatus::Declined),
                preserved_applied_date: Some(ref d),
                ..
            } if d == "2026-12-13"
        ));

        // AC2: Verify both original applied_date values remain preserved in daily stats!
        let stats = store
            .compute_stats(
                100,
                "Search Campaign",
                "2026-12-14T23:59:00Z",
                &hunt_domain::CalendarDate::parse("2026-12-14").expect("date"),
            )
            .expect("compute stats");
        assert_eq!(stats.totals.submitted_campaign, 2);
        assert_eq!(stats.totals.interviews, 1);
        assert_eq!(stats.totals.declined, 1);
        assert_eq!(stats.by_date.len(), 1);
        assert_eq!(stats.by_date[0].date, "2026-12-13");
        assert_eq!(stats.by_date[0].submitted, 2);

        // AC3: Verify resume-bound InterviewPack persisted with exact SHA-256 + Markdown preview!
        let pack = store
            .get_interview_pack(&opp_interview.id)
            .expect("interview pack persisted");
        assert!(pack
            .resume_artifact
            .contains("resume-rust-systems-agents.pdf"));
        assert!(pack.resume_artifact.contains(&expected_sha));
        assert!(!pack.prep_topics.is_empty());

        let loaded_opp = store.get_opportunity(&opp_interview.id).expect("opp");
        let md = render_interview_pack_markdown(&pack, Some(&loaded_opp));
        assert!(md.contains("Hippocratic AI"));
        assert!(md.contains(&expected_sha));
        assert!(md.contains("Coda Health"));
    }

    #[test]
    fn ac4_linkedin_inmail_and_chat_threads_enforce_fact_grounding_approval_gate_and_recruiter_lock(
    ) {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");
        let tower_opp = sample_submitted_opp(
            "tower-8099780",
            "Tower Research",
            "Core Systems Engineer",
            "8099780",
            AtsPlatform::Greenhouse,
            RoleTrack::FinanceAndFintech,
            "2026-12-14",
        );
        store.upsert_opportunity(&tower_opp).expect("seed tower");

        // 1. Ingest sanitized LinkedIn InMail notification
        let inmail_reply_addr = synthetic_addr("inmail-hit-reply", "linkedin.com");
        let mut inmail_headers = BTreeMap::new();
        inmail_headers.insert("X-Hunt-Company".to_owned(), "Tower Research".to_owned());
        let inmail = RawInboundMessage {
            message_id: "li-inmail-001".to_owned(),
            from_address: format!("Technical Recruiter <{inmail_reply_addr}>"),
            reply_to: Some(inmail_reply_addr.clone()),
            subject: "InMail: Core Systems Engineer at Tower Research".to_owned(),
            snippet: "Interested in chatting about our low-latency Rust systems team".to_owned(),
            body_text:
                "Hi Candidate, reaching out regarding Core Systems Engineer (Job ID: 8099780)."
                    .to_owned(),
            received_at: "2026-12-14T19:30:00Z".to_owned(),
            received_at_epoch: 1_797_305_400,
            headers: inmail_headers,
        };
        let inmail_outcome =
            reconcile_inbound_message(&mut store, &inmail).expect("reconcile inmail");
        let ReconcileOutcome::Reconciled {
            classified: inmail_cls,
            thread_id: Some(inmail_tid),
            matched_opportunity_id: Some(matched_id),
            ..
        } = inmail_outcome
        else {
            panic!("expected reconciled LinkedIn InMail thread");
        };
        assert_eq!(inmail_cls.channel, CommunicationChannel::LinkedInInMail);
        assert_eq!(matched_id, tower_opp.id);

        // 2. FactGraph grounding rejects fabricated claims in draft
        let graph = sample_fact_graph();
        let fabricated_err = ReplyDispatcher::draft_fact_grounded_reply(
            &mut store,
            &inmail_tid,
            "reply-bad",
            "Candidate",
            Some("Re: InMail".to_owned()),
            "I built COBOL mainframes at FakeCorp.",
            "2026-12-14T19:40:00Z",
            &graph,
            &["FakeCorp".to_owned(), "COBOL".to_owned()],
        )
        .expect_err("ungrounded draft must fail");
        assert!(matches!(
            fabricated_err,
            CommsError::UngroundedDraftClaims { .. }
        ));

        // 3. Valid grounded draft starts in Draft and refuses dispatch before approval
        let draft = ReplyDispatcher::draft_fact_grounded_reply(
            &mut store,
            &inmail_tid,
            "reply-1",
            "Candidate",
            Some("Re: Core Systems Engineer at Tower Research".to_owned()),
            "Happy to connect — I build low-latency Rust systems including ElyMalloc.",
            "2026-12-14T19:41:00Z",
            &graph,
            &["Rust".to_owned(), "ElyMalloc".to_owned()],
        )
        .expect("grounded draft saved");
        assert_eq!(draft.approval_state, ReplyApprovalState::Draft);

        let transport = RecordingTransport::new();
        let bridge_route = ReplyRoute::LinkedInEmailBridge {
            reply_to: inmail_reply_addr.clone(),
            in_reply_to: Some("li-inmail-001".to_owned()),
        };

        let unapproved = ReplyDispatcher::dispatch_approved_reply(
            &mut store,
            &transport,
            &inmail_tid,
            "reply-1",
            &bridge_route,
            "2026-12-14T19:42:00Z",
        )
        .expect_err("draft reply cannot be dispatched without approval");
        assert!(matches!(unapproved, CommsError::Domain(_)));
        assert!(transport.emails_sent.borrow().is_empty());

        // 4. Explicit approval -> dispatches via Email-Reply Bridge & activates RecruiterLock!
        let approved = ReplyDispatcher::approve_reply(
            &mut store,
            &inmail_tid,
            "reply-1",
            "2026-12-14T19:43:00Z",
        )
        .expect("approve reply");
        assert!(matches!(
            approved.approval_state,
            ReplyApprovalState::Approved { .. }
        ));

        let sent = ReplyDispatcher::dispatch_approved_reply(
            &mut store,
            &transport,
            &inmail_tid,
            "reply-1",
            &bridge_route,
            "2026-12-14T19:44:00Z",
        )
        .expect("approved reply dispatches");
        assert!(matches!(
            sent.approval_state,
            ReplyApprovalState::Sent { .. }
        ));
        assert_eq!(transport.emails_sent.borrow().len(), 1);
        assert_eq!(transport.emails_sent.borrow()[0].to, inmail_reply_addr);
        assert_eq!(
            transport.emails_sent.borrow()[0].in_reply_to.as_deref(),
            Some("li-inmail-001")
        );

        // Verify RecruiterLock was activated automatically on Tower Research!
        let policy = store
            .get_company_policy(&tower_opp.company_slug)
            .expect("load policy")
            .expect("policy exists");
        assert!(matches!(
            policy.recruiter_lock(),
            RecruiterLock::Locked { .. }
        ));
        let next_opp = OpportunityId::parse("tower-9999999").expect("id");
        assert!(matches!(
            store.check_submission_policy(
                &tower_opp.company_slug,
                &next_opp,
                &hunt_domain::CalendarDate::parse("2026-12-14").expect("date"),
            ),
            Err(StoreError::Policy(
                PolicyViolation::RecruiterLockActive { .. }
            ))
        ));

        // 5. Ingest LinkedIn Chat notification and dispatch approved reply via LinkedInApiConnector!
        let chat_from = synthetic_addr("messages-noreply", "linkedin.com");
        let mut chat_headers = BTreeMap::new();
        chat_headers.insert("X-Hunt-Company".to_owned(), "Tower Research".to_owned());
        let chat_msg = RawInboundMessage {
            message_id: "li-chat-002".to_owned(),
            from_address: format!("Recruiter <{chat_from}>"),
            reply_to: None,
            subject: "Recruiter sent you a message on LinkedIn".to_owned(),
            snippet: "Are you free Thursday for a quick intro?".to_owned(),
            body_text: "Are you free Thursday for a quick intro about Core Systems Engineer?"
                .to_owned(),
            received_at: "2026-12-14T20:00:00Z".to_owned(),
            received_at_epoch: 1_797_307_200,
            headers: chat_headers,
        };
        let chat_res = reconcile_inbound_message(&mut store, &chat_msg).expect("reconcile chat");
        let ReconcileOutcome::Reconciled {
            classified: chat_cls,
            thread_id: Some(chat_tid),
            ..
        } = chat_res
        else {
            panic!("expected LinkedIn Chat thread");
        };
        assert_eq!(chat_cls.channel, CommunicationChannel::LinkedInChat);

        ReplyDispatcher::draft_fact_grounded_reply(
            &mut store,
            &chat_tid,
            "chat-reply-1",
            "Candidate",
            None,
            "Thursday afternoon works well — happy to discuss Rust and Coda Health.",
            "2026-12-14T20:05:00Z",
            &graph,
            &["Rust".to_owned(), "Coda Health".to_owned()],
        )
        .expect("draft chat reply");
        ReplyDispatcher::approve_reply(
            &mut store,
            &chat_tid,
            "chat-reply-1",
            "2026-12-14T20:06:00Z",
        )
        .expect("approve chat reply");

        let api_route = ReplyRoute::LinkedInApiConnector {
            thread_urn: "urn:li:messagingThread:12345".to_owned(),
        };
        let chat_sent = ReplyDispatcher::dispatch_approved_reply(
            &mut store,
            &transport,
            &chat_tid,
            "chat-reply-1",
            &api_route,
            "2026-12-14T20:07:00Z",
        )
        .expect("dispatch via LinkedIn API connector");
        assert!(matches!(
            chat_sent.approval_state,
            ReplyApprovalState::Sent { .. }
        ));
        assert_eq!(transport.linkedin_sent.borrow().len(), 1);
        assert_eq!(
            transport.linkedin_sent.borrow()[0].0,
            "urn:li:messagingThread:12345"
        );
    }

    #[test]
    fn linkedin_hit_reply_classifies_as_inmail_and_extracts_thread_url() {
        let hit_reply_addr = synthetic_addr("hit-reply", "linkedin.com");
        let raw = RawInboundMessage {
            message_id: "li-hit-reply-001".to_owned(),
            from_address: format!("Recruiter Lead <{hit_reply_addr}>"),
            reply_to: Some(hit_reply_addr.clone()),
            subject: "Message replied: Core Systems Role at Acme Systems".to_owned(),
            snippet: "Thanks for replying — let us schedule a quick intro.".to_owned(),
            body_text: "View thread at https://www.linkedin.com/messaging/thread/2-abc123XYZ/ to respond directly.".to_owned(),
            received_at: "2026-12-15T10:00:00Z".to_owned(),
            received_at_epoch: 1_797_357_600,
            headers: BTreeMap::new(),
        };

        let classified = classify_inbound_message(&raw);
        assert_eq!(classified.channel, CommunicationChannel::LinkedInInMail);
        assert!(classified.is_recruiter_thread);
        assert_eq!(classified.company_hint.as_deref(), Some("Acme Systems"));
        assert_eq!(
            classified.reply_to_address.as_deref(),
            Some(hit_reply_addr.as_str())
        );
        assert_eq!(
            classified.linkedin_thread_url.as_deref(),
            Some("https://www.linkedin.com/messaging/thread/2-abc123XYZ/")
        );
    }

    #[test]
    fn newsletters_linkedin_impressions_and_self_sent_emails_never_create_recruiter_threads() {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");
        let databricks = sample_submitted_opp(
            "databricks-6544383002",
            "Databricks",
            "Senior Database Engine SWE",
            "6544383002",
            AtsPlatform::Greenhouse,
            RoleTrack::RustAndSystems,
            "2026-12-13",
        );
        store
            .upsert_opportunity(&databricks)
            .expect("seed databricks");

        let mut self_addresses = std::collections::BTreeSet::new();
        let candidate_email = synthetic_addr("candidate", "example.com");
        self_addresses.insert(candidate_email.clone());
        let config = ReconcileConfig {
            self_addresses,
            ..ReconcileConfig::default()
        };

        // 1. Recruiter newsletter mentioning tracked company "Databricks" with List-Unsubscribe + "Tech Recap"
        let mut newsletter_headers = BTreeMap::new();
        newsletter_headers.insert(
            "List-Unsubscribe".to_owned(),
            "<https://example.org/unsubscribe>".to_owned(),
        );
        let newsletter = RawInboundMessage {
            message_id: "news-001".to_owned(),
            from_address: format!("Tech Digest <{}>", synthetic_addr("digest", "example.org")),
            reply_to: None,
            subject: "Weekly Tech Recap: Databricks engineering updates".to_owned(),
            snippet: "Top stories in our Tech Recap newsletter".to_owned(),
            body_text: "Databricks announced new lakehouse benchmarks in this weekly roundup."
                .to_owned(),
            received_at: "2026-12-15T08:00:00Z".to_owned(),
            received_at_epoch: 1_797_350_400,
            headers: newsletter_headers,
        };
        let news_res =
            reconcile_inbound_message_with_config(&mut store, &newsletter, &config).expect("news");
        assert_eq!(
            news_res,
            ReconcileOutcome::FilteredIgnored {
                message_id: "news-001".to_owned(),
                reason: IgnoreReason::AutomatedBulkNewsletter,
            }
        );

        // 2. LinkedIn automated post-impressions notification from notifications-noreply
        let li_notif = RawInboundMessage {
            message_id: "li-impr-002".to_owned(),
            from_address: format!(
                "LinkedIn <{}>",
                synthetic_addr("notifications-noreply", "linkedin.com")
            ),
            reply_to: None,
            subject: "Your posts got 21 impressions last week".to_owned(),
            snippet: "See who engaged with your posts".to_owned(),
            body_text: "Your posts got 21 impressions on LinkedIn.".to_owned(),
            received_at: "2026-12-15T08:15:00Z".to_owned(),
            received_at_epoch: 1_797_351_300,
            headers: BTreeMap::new(),
        };
        let notif_res =
            reconcile_inbound_message_with_config(&mut store, &li_notif, &config).expect("notif");
        assert_eq!(
            notif_res,
            ReconcileOutcome::FilteredIgnored {
                message_id: "li-impr-002".to_owned(),
                reason: IgnoreReason::AutomatedBulkNewsletter,
            }
        );

        // 3. Candidate's own self-sent email is skipped and never creates a spurious thread
        let self_sent = RawInboundMessage {
            message_id: "self-003".to_owned(),
            from_address: format!("Candidate <{candidate_email}>"),
            reply_to: None,
            subject: "Re: Availability for Databricks screen".to_owned(),
            snippet: "Tuesday afternoon works great for me".to_owned(),
            body_text: "Tuesday afternoon works great for me.".to_owned(),
            received_at: "2026-12-15T08:30:00Z".to_owned(),
            received_at_epoch: 1_797_352_200,
            headers: BTreeMap::new(),
        };
        let self_res =
            reconcile_inbound_message_with_config(&mut store, &self_sent, &config).expect("self");
        assert_eq!(
            self_res,
            ReconcileOutcome::FilteredIgnored {
                message_id: "self-003".to_owned(),
                reason: IgnoreReason::SelfSentAccount,
            }
        );

        assert!(store.list_recruiter_threads().expect("threads").is_empty());

        // 4. Real hit-reply LinkedIn recruiter message (even with List-Unsubscribe) DOES create a thread!
        let hit_reply_addr = synthetic_addr("hit-reply", "linkedin.com");
        let mut li_reply_headers = BTreeMap::new();
        li_reply_headers.insert(
            "List-Unsubscribe".to_owned(),
            "<https://example.org/li-unsub>".to_owned(),
        );
        let real_reply = RawInboundMessage {
            message_id: "li-real-004".to_owned(),
            from_address: format!("Technical Recruiter <{hit_reply_addr}>"),
            reply_to: Some(hit_reply_addr),
            subject: "Message replied: Senior Database Engine SWE at Databricks".to_owned(),
            snippet: "Let us schedule a 30-minute intro".to_owned(),
            body_text: "Thread: https://www.linkedin.com/messaging/thread/2-real999/".to_owned(),
            received_at: "2026-12-15T09:00:00Z".to_owned(),
            received_at_epoch: 1_797_354_000,
            headers: li_reply_headers,
        };
        let real_res =
            reconcile_inbound_message_with_config(&mut store, &real_reply, &config).expect("real");
        assert!(matches!(
            real_res,
            ReconcileOutcome::Reconciled {
                classified,
                thread_id: Some(_),
                ..
            } if classified.channel == CommunicationChannel::LinkedInInMail
        ));
        assert_eq!(store.list_recruiter_threads().expect("threads").len(), 1);
    }

    #[test]
    fn automated_ats_receipts_rejections_and_security_codes_reconcile_without_spawning_threads() {
        let mut store = SqliteStore::open_in_memory().expect("open sqlite");

        let mut anduril = sample_submitted_opp(
            "anduril-rust-01",
            "Anduril",
            "Senior Rust Systems Engineer",
            "GH-77101",
            AtsPlatform::Greenhouse,
            RoleTrack::RustAndSystems,
            "2026-12-14",
        );
        anduril.status = ApplicationStatus::ReadyToSubmit;
        store.upsert_opportunity(&anduril).expect("seed anduril");

        let mut snorkel = sample_submitted_opp(
            "snorkel-ai-02",
            "Snorkel AI",
            "Staff Systems Engineer",
            "ASH-4410",
            AtsPlatform::Ashby,
            RoleTrack::AiAgentsAndMl,
            "2026-12-14",
        );
        snorkel.status = ApplicationStatus::ReadyToSubmit;
        store.upsert_opportunity(&snorkel).expect("seed snorkel");

        let zocdoc = sample_submitted_opp(
            "zocdoc-03",
            "Zocdoc",
            "Senior Platform Engineer",
            "GH-88202",
            AtsPlatform::Greenhouse,
            RoleTrack::HealthcareAndGenomics,
            "2026-12-13",
        );
        store.upsert_opportunity(&zocdoc).expect("seed zocdoc");

        let acme = sample_submitted_opp(
            "acme-systems-04",
            "Acme Systems",
            "Staff Rust Engineer",
            "REQ-9940",
            AtsPlatform::Greenhouse,
            RoleTrack::RustAndSystems,
            "2026-12-13",
        );
        store.upsert_opportunity(&acme).expect("seed acme");

        // 1. Greenhouse no-reply receipt ("Thank you for applying to Anduril")
        let gh_receipt = RawInboundMessage {
            message_id: "ats-gh-anduril-1".to_owned(),
            from_address: synthetic_addr("no-reply", "us.greenhouse-mail.io"),
            reply_to: None,
            subject: "Thank you for applying to Anduril".to_owned(),
            snippet: "We have received your application for Senior Rust Systems Engineer."
                .to_owned(),
            body_text: "Thank you for applying to Anduril. Req ID: GH-77101.".to_owned(),
            received_at: "2026-12-15T10:00:00Z".to_owned(),
            received_at_epoch: 1_797_357_600,
            headers: BTreeMap::new(),
        };
        let r1 = reconcile_inbound_message(&mut store, &gh_receipt).expect("reconcile gh receipt");
        let ReconcileOutcome::Reconciled {
            classified: c1,
            matched_opportunity_id: m1,
            updated_status: s1,
            thread_id: t1,
            ..
        } = r1
        else {
            panic!("expected Reconciled for Greenhouse receipt");
        };
        assert!(matches!(c1.event, EmailEvent::SubmissionReceipt { .. }));
        assert_eq!(c1.company_hint.as_deref(), Some("Anduril"));
        assert!(!c1.is_recruiter_thread);
        assert_eq!(m1, Some(anduril.id.clone()));
        assert_eq!(s1, Some(ApplicationStatus::Submitted));
        assert_eq!(t1, None);

        // 2. Ashby mail subdomain no-reply receipt ("Thank you for your application")
        let ashby_receipt = RawInboundMessage {
            message_id: "ats-ashby-snorkel-2".to_owned(),
            from_address: synthetic_addr("no-reply", "mail.ashbyhq.com"),
            reply_to: None,
            subject: "Thank you for your application".to_owned(),
            snippet: "Thank you for your application for Staff Systems Engineer at Snorkel AI."
                .to_owned(),
            body_text: "Thank you for your application to Snorkel AI (Job ID: ASH-4410)."
                .to_owned(),
            received_at: "2026-12-15T10:05:00Z".to_owned(),
            received_at_epoch: 1_797_357_900,
            headers: BTreeMap::new(),
        };
        let r2 =
            reconcile_inbound_message(&mut store, &ashby_receipt).expect("reconcile ashby receipt");
        let ReconcileOutcome::Reconciled {
            classified: c2,
            matched_opportunity_id: m2,
            updated_status: s2,
            thread_id: t2,
            ..
        } = r2
        else {
            panic!("expected Reconciled for Ashby receipt");
        };
        assert!(matches!(c2.event, EmailEvent::SubmissionReceipt { .. }));
        assert_ne!(c2.company_hint.as_deref(), Some("mail"));
        assert_eq!(c2.company_hint, None);
        assert!(!c2.is_recruiter_thread);
        assert_eq!(m2, Some(snorkel.id.clone()));
        assert_eq!(s2, Some(ApplicationStatus::Submitted));
        assert_eq!(t2, None);

        // 3. Greenhouse security code email extracts 8-char code, never invents "us", 0 threads
        let gh_code = RawInboundMessage {
            message_id: "ats-gh-code-3".to_owned(),
            from_address: synthetic_addr("no-reply", "us.greenhouse-mail.io"),
            reply_to: None,
            subject: "Security code for your application".to_owned(),
            snippet: "Copy and paste this code into the security code field: K9M4P2Q7".to_owned(),
            body_text: "Security code for your application: K9M4P2Q7".to_owned(),
            received_at: "2026-12-15T10:06:00Z".to_owned(),
            received_at_epoch: 1_797_357_960,
            headers: BTreeMap::new(),
        };
        let r3 = reconcile_inbound_message(&mut store, &gh_code).expect("reconcile security code");
        let ReconcileOutcome::Reconciled {
            classified: c3,
            thread_id: t3,
            ..
        } = r3
        else {
            panic!("expected Reconciled for security code");
        };
        assert_eq!(
            c3.event,
            EmailEvent::VerificationCode {
                code: "K9M4P2Q7".to_owned(),
                received_at_epoch: 1_797_357_960,
            }
        );
        assert_ne!(c3.company_hint.as_deref(), Some("us"));
        assert!(!c3.is_recruiter_thread);
        assert_eq!(t3, None);

        // 4. Truncated security code email (no extractable code) STILL creates 0 threads
        let gh_code_truncated = RawInboundMessage {
            message_id: "ats-gh-code-trunc-4".to_owned(),
            from_address: synthetic_addr("no-reply", "us.greenhouse-mail.io"),
            reply_to: None,
            subject: "Security code for your application".to_owned(),
            snippet: "Copy and paste the security code into your browser.".to_owned(),
            body_text: "Copy and paste the security code into your browser.".to_owned(),
            received_at: "2026-12-15T10:07:00Z".to_owned(),
            received_at_epoch: 1_797_358_020,
            headers: BTreeMap::new(),
        };
        let r4 = reconcile_inbound_message(&mut store, &gh_code_truncated)
            .expect("reconcile truncated code");
        assert!(matches!(
            r4,
            ReconcileOutcome::Reconciled {
                thread_id: None,
                updated_status: None,
                ..
            }
        ));

        // 5. Automated no-reply rejection reconciles to Declined preserving applied_date, 0 threads
        let gh_reject = RawInboundMessage {
            message_id: "ats-gh-reject-5".to_owned(),
            from_address: synthetic_addr("no-reply", "us.greenhouse-mail.io"),
            reply_to: None,
            subject: "Update on your application with Zocdoc".to_owned(),
            snippet: "Unfortunately, we will not be moving forward.".to_owned(),
            body_text:
                "Thank you for your application to Zocdoc. Unfortunately, we will not be moving forward (Req ID: GH-88202)."
                    .to_owned(),
            received_at: "2026-12-15T10:10:00Z".to_owned(),
            received_at_epoch: 1_797_358_200,
            headers: BTreeMap::new(),
        };
        let r5 = reconcile_inbound_message(&mut store, &gh_reject).expect("reconcile rejection");
        assert!(matches!(
            r5,
            ReconcileOutcome::Reconciled {
                matched_opportunity_id: Some(ref id),
                updated_status: Some(ApplicationStatus::Declined),
                preserved_applied_date: Some(ref d),
                thread_id: None,
                ..
            } if *id == zocdoc.id && d == "2026-12-13"
        ));

        // 6. Generic no-reply automated portal notice from a non-ATS relay domain strips `mail.`
        let generic_noreply = RawInboundMessage {
            message_id: "ats-generic-6".to_owned(),
            from_address: synthetic_addr("donotreply", "mail.northstar-ai.invalid"),
            reply_to: None,
            subject: "Your application for Systems Engineer".to_owned(),
            snippet: "We will review your qualifications and be in touch.".to_owned(),
            body_text: "Your application for Systems Engineer is under review.".to_owned(),
            received_at: "2026-12-15T10:12:00Z".to_owned(),
            received_at_epoch: 1_797_358_320,
            headers: BTreeMap::new(),
        };
        let c6 = classify_inbound_message(&generic_noreply);
        assert_eq!(c6.company_hint.as_deref(), Some("northstar-ai"));
        assert!(!c6.is_recruiter_thread);
        let r6 = reconcile_inbound_message(&mut store, &generic_noreply)
            .expect("reconcile generic noreply");
        assert!(matches!(
            r6,
            ReconcileOutcome::Reconciled {
                thread_id: None,
                ..
            }
        ));

        // All 6 automated ATS messages must have created ZERO recruiter threads!
        assert!(store.list_recruiter_threads().expect("threads").is_empty());

        // Verify no bogus "mail" or "us" company slugs were persisted in email_events!
        assert!(store
            .list_email_events(&CompanySlug::parse("mail").expect("slug"))
            .expect("events")
            .is_empty());
        assert!(store
            .list_email_events(&CompanySlug::parse("us").expect("slug"))
            .expect("events")
            .is_empty());

        // 7. Genuine human recruiter interview invite, LinkedIn InMail, and contract invitation DO spawn threads!
        let human_invite = RawInboundMessage {
            message_id: "human-invite-7".to_owned(),
            from_address: format!("Recruiter <{}>", synthetic_addr("recruiter", "example.com")),
            reply_to: None,
            subject: "Interview invitation at Acme Systems".to_owned(),
            snippet: "Would love to schedule your technical screen.".to_owned(),
            body_text: "We would love to invite you to interview for Staff Rust Engineer (Req ID: REQ-9940).".to_owned(),
            received_at: "2026-12-15T10:20:00Z".to_owned(),
            received_at_epoch: 1_797_358_800,
            headers: BTreeMap::new(),
        };
        let r7 = reconcile_inbound_message(&mut store, &human_invite).expect("reconcile invite");
        assert!(matches!(
            r7,
            ReconcileOutcome::Reconciled {
                updated_status: Some(ApplicationStatus::Interview),
                thread_id: Some(_),
                interview_pack_generated: true,
                ..
            }
        ));

        let hit_reply = synthetic_addr("hit-reply", "linkedin.com");
        let li_inmail = RawInboundMessage {
            message_id: "li-inmail-8".to_owned(),
            from_address: format!("Alex <{hit_reply}>"),
            reply_to: Some(hit_reply),
            subject: "Message replied: Senior Rust Engineer at Anduril".to_owned(),
            snippet: "Great connecting — let us chat this week.".to_owned(),
            body_text: "Reply at https://www.linkedin.com/messaging/thread/2-alex888/".to_owned(),
            received_at: "2026-12-15T10:25:00Z".to_owned(),
            received_at_epoch: 1_797_359_100,
            headers: BTreeMap::new(),
        };
        let r8 = reconcile_inbound_message(&mut store, &li_inmail).expect("reconcile inmail");
        assert!(matches!(
            r8,
            ReconcileOutcome::Reconciled {
                thread_id: Some(_),
                ..
            }
        ));

        let contract_invite = RawInboundMessage {
            message_id: "contract-invite-9".to_owned(),
            from_address: format!("Platform <{}>", synthetic_addr("no-reply", "example.org")),
            reply_to: None,
            subject: "Contract invitation: Senior Rust Systems Architect".to_owned(),
            snippet: "You have been selected for a high-rate B2B contract opportunity.".to_owned(),
            body_text: "Contract invitation for a 6-month Rust systems consulting engagement."
                .to_owned(),
            received_at: "2026-12-15T10:30:00Z".to_owned(),
            received_at_epoch: 1_797_359_400,
            headers: BTreeMap::new(),
        };
        let r9 = reconcile_inbound_message(&mut store, &contract_invite)
            .expect("reconcile contract invite");
        assert!(matches!(
            r9,
            ReconcileOutcome::Reconciled {
                thread_id: Some(_),
                ..
            }
        ));

        assert_eq!(store.list_recruiter_threads().expect("threads").len(), 3);
    }

    #[test]
    fn consumer_order_and_shipping_noise_never_reconciles_while_amazon_recruiting_passes() {
        let mut store = SqliteStore::open_in_memory().expect("in-memory store");

        let amazon = sample_submitted_opp(
            "amazon-aws-systems-2026",
            "Amazon",
            "Software Development Engineer - AWS Systems",
            "AMZN-304912",
            AtsPlatform::Workday,
            RoleTrack::RustAndSystems,
            "2026-12-10",
        );
        let apple = sample_submitted_opp(
            "apple-coreos-2026",
            "Apple",
            "Senior Systems Engineer - CoreOS",
            "APL-90112",
            AtsPlatform::Workday,
            RoleTrack::RustAndSystems,
            "2026-12-11",
        );
        let google = sample_submitted_opp(
            "google-cloud-2026",
            "Google",
            "Senior Software Engineer - Cloud Infrastructure",
            "GOOG-55102",
            AtsPlatform::Greenhouse,
            RoleTrack::RustAndSystems,
            "2026-12-12",
        );
        store.upsert_opportunity(&amazon).expect("seed amazon");
        store.upsert_opportunity(&apple).expect("seed apple");
        store.upsert_opportunity(&google).expect("seed google");

        // 1. Exact dogfood regression: Whole Foods Market order update from Amazon.com
        let whole_foods_order = RawInboundMessage {
            message_id: "amzn-whole-foods-1".to_owned(),
            from_address: format!("\"Amazon.com\" <{}>", synthetic_addr("order-update", "amazon.com")),
            reply_to: None,
            subject: "Your Whole Foods Market order is out for delivery".to_owned(),
            snippet: "Your Amazon Fresh / Whole Foods Market order is out for delivery today."
                .to_owned(),
            body_text:
                "Your Whole Foods Market order is out for delivery. Delivery verification code: 482910."
                    .to_owned(),
            received_at: "2026-12-15T11:00:00Z".to_owned(),
            received_at_epoch: 1_797_361_200,
            headers: BTreeMap::new(),
        };
        let wf_classified = classify_inbound_message(&whole_foods_order);
        assert!(wf_classified.is_automated_bulk);
        assert!(!wf_classified.is_recruiter_thread);
        let wf_outcome =
            reconcile_inbound_message(&mut store, &whole_foods_order).expect("reconcile wf");
        assert_eq!(
            wf_outcome,
            ReconcileOutcome::FilteredIgnored {
                message_id: "amzn-whole-foods-1".to_owned(),
                reason: IgnoreReason::AutomatedBulkNewsletter,
            }
        );

        // 2. Additional consumer e-commerce, shipping, billing, and statement notifications
        let noise_cases: Vec<(&str, String, &str, &str)> = vec![
            (
                "noise-ship-confirm",
                format!(
                    "\"Amazon.com\" <{}>",
                    synthetic_addr("ship-confirm", "amazon.com")
                ),
                "Your Amazon.com order has shipped",
                "Package shipped via Amazon Logistics.",
            ),
            (
                "noise-shipment-tracking",
                format!(
                    "\"Google Store\" <{}>",
                    synthetic_addr("shipment-tracking", "google.com")
                ),
                "Delivery update for your Google Store item",
                "Tracking number: 1Z999AA10123456784.",
            ),
            (
                "noise-delivery-local",
                format!("\"Apple\" <{}>", synthetic_addr("delivery", "apple.com")),
                "Update from Apple",
                "Your shipment is scheduled for tomorrow.",
            ),
            (
                "noise-billing-local",
                format!(
                    "\"Google Cloud Billing\" <{}>",
                    synthetic_addr("billing", "google.com")
                ),
                "Monthly invoice ready",
                "Your monthly invoice is available in the console.",
            ),
            (
                "noise-receipts-local",
                format!("\"Apple\" <{}>", synthetic_addr("receipts", "apple.com")),
                "Receipt for your purchase",
                "Thank you for your App Store purchase.",
            ),
            (
                "noise-statements-local",
                format!(
                    "\"Amazon Card\" <{}>",
                    synthetic_addr("statements", "amazon.com")
                ),
                "Your statement is now available",
                "Log in to view your monthly statement.",
            ),
            (
                "noise-store-news-local",
                format!(
                    "\"Apple Store\" <{}>",
                    synthetic_addr("store-news", "apple.com")
                ),
                "New accessories available now",
                "Explore our latest store lineup.",
            ),
            (
                "noise-generic-sender-subject",
                format!(
                    "\"Amazon.com\" <{}>",
                    synthetic_addr("auto-confirm", "amazon.com")
                ),
                "Order confirmation: Your order #114-2948102",
                "Thank you for shopping with Amazon.",
            ),
            (
                "noise-generic-sender-delivered",
                format!(
                    "\"Google Store\" <{}>",
                    synthetic_addr("noreply", "google.com")
                ),
                "Package delivered today",
                "Your package delivered at the front door. Tracking number: 1Z999AA1.",
            ),
        ];

        for (idx, (msg_id, from_addr, subject, body)) in noise_cases.into_iter().enumerate() {
            let msg = RawInboundMessage {
                message_id: msg_id.to_owned(),
                from_address: from_addr,
                reply_to: None,
                subject: subject.to_owned(),
                snippet: body.to_owned(),
                body_text: body.to_owned(),
                received_at: "2026-12-15T11:05:00Z".to_owned(),
                received_at_epoch: 1_797_361_500 + (idx as u64),
                headers: BTreeMap::new(),
            };
            let classified = classify_inbound_message(&msg);
            assert!(
                classified.is_automated_bulk,
                "expected consumer noise to be filtered: {msg_id}"
            );
            assert!(
                !classified.is_recruiter_thread,
                "consumer noise must never spawn recruiter thread: {msg_id}"
            );
            let outcome = reconcile_inbound_message(&mut store, &msg).expect("reconcile noise");
            assert_eq!(
                outcome,
                ReconcileOutcome::FilteredIgnored {
                    message_id: msg_id.to_owned(),
                    reason: IgnoreReason::AutomatedBulkNewsletter,
                },
                "expected FilteredIgnored for {msg_id}"
            );
        }

        // Zero email events persisted, zero recruiter threads created, and Amazon status untouched.
        assert!(store
            .list_email_events(&CompanySlug::parse("amazon").expect("slug"))
            .expect("amazon events")
            .is_empty());
        assert!(store.list_recruiter_threads().expect("threads").is_empty());
        let untouched_amazon = store.get_opportunity(&amazon.id).expect("get amazon");
        assert_eq!(untouched_amazon.status, ApplicationStatus::Submitted);

        // 3. Legitimate Amazon Recruiting outreach MUST still classify & reconcile cleanly
        let amazon_recruiter = RawInboundMessage {
            message_id: "amzn-recruiter-1".to_owned(),
            from_address: format!(
                "\"Amazon Recruiting\" <{}>",
                synthetic_addr("recruiter", "amazon.com")
            ),
            reply_to: None,
            subject: "AWS Opportunity - Interview Availability".to_owned(),
            snippet: "Hi, I would love to share details on an AWS Systems Engineering role and coordinate your interview availability."
                .to_owned(),
            body_text: "Hi, I am recruiting for AWS Systems Engineering (Req ID: AMZN-304912). Please share your interview availability for a recruiter screen this week."
                .to_owned(),
            received_at: "2026-12-15T11:30:00Z".to_owned(),
            received_at_epoch: 1_797_363_000,
            headers: BTreeMap::new(),
        };
        let rec_classified = classify_inbound_message(&amazon_recruiter);
        assert!(!rec_classified.is_automated_bulk);
        assert!(rec_classified.is_recruiter_thread);
        assert_eq!(rec_classified.company_hint.as_deref(), Some("amazon"));

        let rec_outcome =
            reconcile_inbound_message(&mut store, &amazon_recruiter).expect("reconcile recruiter");
        assert!(matches!(
            rec_outcome,
            ReconcileOutcome::Reconciled {
                matched_opportunity_id: Some(ref id),
                updated_status: Some(ApplicationStatus::Interview),
                thread_id: Some(_),
                interview_pack_generated: true,
                ..
            } if *id == amazon.id
        ));

        // 4. Legitimate amazon.jobs application receipt MUST NOT be filtered
        let amazon_jobs_receipt = RawInboundMessage {
            message_id: "amzn-jobs-receipt-2".to_owned(),
            from_address: format!(
                "\"Amazon Jobs\" <{}>",
                synthetic_addr("no-reply", "amazon.jobs")
            ),
            reply_to: None,
            subject: "Thank you for applying to Whole Foods Market Engineering at Amazon"
                .to_owned(),
            snippet: "We have received your application for Software Development Engineer."
                .to_owned(),
            body_text: "Thank you for applying to Amazon (Req ID: AMZN-304912).".to_owned(),
            received_at: "2026-12-15T11:35:00Z".to_owned(),
            received_at_epoch: 1_797_363_300,
            headers: BTreeMap::new(),
        };
        let jobs_classified = classify_inbound_message(&amazon_jobs_receipt);
        assert!(!jobs_classified.is_automated_bulk);
        assert!(!jobs_classified.is_recruiter_thread);
        assert!(matches!(
            jobs_classified.event,
            EmailEvent::SubmissionReceipt { .. }
        ));
        let jobs_outcome = reconcile_inbound_message(&mut store, &amazon_jobs_receipt)
            .expect("reconcile amazon.jobs");
        assert!(matches!(
            jobs_outcome,
            ReconcileOutcome::Reconciled {
                matched_opportunity_id: Some(ref id),
                thread_id: None,
                ..
            } if *id == amazon.id
        ));

        // 5. Conversational human recruiter email without explicit interview-invite keywords still opens a thread
        let amazon_outreach = RawInboundMessage {
            message_id: "amzn-recruiter-chat-3".to_owned(),
            from_address: format!(
                "\"Amazon Recruiting\" <{}>",
                synthetic_addr("recruiter", "amazon.com")
            ),
            reply_to: None,
            subject: "AWS Opportunity - Interview Availability".to_owned(),
            snippet: "Would you have 15 minutes this week to connect about an AWS role?".to_owned(),
            body_text: "Would you have 15 minutes this week to connect about an AWS Systems role?"
                .to_owned(),
            received_at: "2026-12-15T11:40:00Z".to_owned(),
            received_at_epoch: 1_797_363_600,
            headers: BTreeMap::new(),
        };
        let chat_classified = classify_inbound_message(&amazon_outreach);
        assert!(!chat_classified.is_automated_bulk);
        assert!(chat_classified.is_recruiter_thread);
        assert!(matches!(
            chat_classified.event,
            EmailEvent::RecruiterOutreach { .. }
        ));

        assert_eq!(store.list_recruiter_threads().expect("threads").len(), 1);
    }
}

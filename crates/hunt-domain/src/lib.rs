#![forbid(unsafe_code)]

pub mod action_needed;
pub mod assessment;
pub mod calendar;
pub mod credentials;
pub mod events;
pub mod facts;
pub mod fundraising;
pub mod ids;
pub mod opportunity;
pub mod policy;

pub use action_needed::{
    mark_answered, needs_input_question, ActionNeededReason, ANSWERED_MARKER, NEEDS_INPUT_MARKER,
};
pub use calendar::{parse_utc_timestamp, CalendarDate, CampaignTimeZone};
pub use credentials::{
    AgentId, CredentialAction, CredentialAuditEvent, CredentialIdError, CredentialOutcome,
    SiteDomain,
};
pub use events::{
    CommunicationChannel, EmailEvent, EmailEventRecord, InterviewPack, MessageDirection,
    RecruiterMessage, RecruiterThread, ReplyApprovalState,
};
pub use facts::{EmployerFact, FactGraph, ProjectFact};
pub use fundraising::{
    check_stage, ContactSuppression, FirmKey, FundraisingStage, FundraisingViolation,
    OutreachChannel, OutreachReadiness,
};
pub use ids::{slugify_company, validate_iso_date, CompanySlug, DomainError, OpportunityId};
pub use opportunity::{
    ApplicationAttempt, ApplicationStatus, AtsPlatform, AttemptOutcome, EngagementModel,
    Opportunity, OpportunityKind, RoleTrack, SowStage, SubmittedVia,
};
pub use policy::{CompanyPolicy, PolicyViolation, RecruiterChannel, RecruiterLock, RollingCap};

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
    fn company_policy_blocks_rolling_cap_recruiter_lock_and_duplicates() {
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

        // Squarepoint 1 active role cap
        let squarepoint = CompanySlug::parse("squarepoint").expect("valid company");
        let sp_cap = RollingCap::new(1, 90).expect("valid cap");
        let sp_policy =
            CompanyPolicy::new(squarepoint.clone(), Some(sp_cap), RecruiterLock::Unlocked);
        let sp_opp = OpportunityId::parse("squarepoint-2").expect("valid opp");
        assert!(matches!(
            sp_policy.evaluate_submission(&sp_opp, 1, &[]),
            Err(PolicyViolation::RollingCapReached {
                company,
                used: 1,
                max: 1,
                window_days: 90,
            }) if company == squarepoint
        ));

        // Tower Research warm agency recruiter lock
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
    fn rolling_cap_window_counts_recent_and_undated_submissions() {
        let cap = RollingCap::new(3, 30).expect("valid cap");
        let today = CalendarDate::parse("2026-12-15").expect("date");
        let on = |raw: &str| CalendarDate::parse(raw).expect("date");
        assert!(!cap.counts_on(Some(&on("2026-11-14")), &today));
        assert!(cap.counts_on(Some(&on("2026-11-15")), &today));
        assert!(cap.counts_on(Some(&on("2026-12-15")), &today));
        assert!(cap.counts_on(Some(&on("2026-12-16")), &today));
        assert!(cap.counts_on(None, &today));
    }

    #[test]
    fn b2b_contracting_opportunity_roundtrips_json_cleanly() {
        let kind = OpportunityKind::ContractB2B {
            billing_entity: "Dabney.moe".to_owned(),
            rate_range: Some("$200-$275/hr".to_owned()),
            engagement_model: EngagementModel::Retainer,
            sow_stage: SowStage::ProposalSent,
        };
        assert!(kind.is_contract_b2b());
        assert_eq!(kind.compensation_display(), "$200-$275/hr");

        let json = serde_json::to_string(&kind).expect("serialize");
        let decoded: OpportunityKind = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, kind);
    }

    #[test]
    fn fact_graph_rejects_ungrounded_claims_and_accepts_verified_subset() {
        let graph = FactGraph {
            skills: vec!["Rust".to_owned(), "CUDA C++".to_owned(), "TLA+".to_owned()],
            employers: vec![EmployerFact {
                organization: "Coda Health".to_owned(),
                title: "Founding Senior Software Engineer".to_owned(),
                date_range: "Oct 2026 - Nov 2026".to_owned(),
                verified_claims: vec!["Firecracker-sandboxed CI".to_owned()],
            }],
            projects: vec![ProjectFact {
                name: "ElyMalloc".to_owned(),
                repo_url: Some("https://github.com/tyler274/ElyMalloc".to_owned()),
                verified_claims: vec!["Kani formal proofs".to_owned()],
            }],
            verified_claims: vec!["Caltech B.S. Computer Science".to_owned()],
        };

        assert!(graph
            .verify_claims_subset(&[
                "  rust ".to_owned(),
                "Firecracker-sandboxed CI".to_owned(),
                "kani formal proofs".to_owned(),
            ])
            .is_ok());

        let missing = graph
            .verify_claims_subset(&[
                "Rust".to_owned(),
                "10 years COBOL".to_owned(),
                "PhD in Physics".to_owned(),
            ])
            .expect_err("fabricated claims must fail");
        assert_eq!(
            missing,
            vec!["10 years COBOL".to_owned(), "PhD in Physics".to_owned()]
        );
    }

    #[test]
    fn email_events_map_deterministically_to_status_transitions() {
        assert_eq!(
            EmailEvent::InterviewInvite {
                stage: "Recruiter Screen".to_owned(),
                scheduled_at: None,
            }
            .suggested_status(),
            Some(ApplicationStatus::Interview)
        );
        assert_eq!(
            EmailEvent::Rejection { reason: None }.suggested_status(),
            Some(ApplicationStatus::Declined)
        );
        assert_eq!(
            EmailEvent::ReqClosed.suggested_status(),
            Some(ApplicationStatus::Closed)
        );
        assert_eq!(
            EmailEvent::VerificationCode {
                code: "ABCD1234".to_owned(),
                received_at_epoch: 1_797_300_000,
            }
            .suggested_status(),
            None
        );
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
        assert!(!ApplicationStatus::Closed.counts_toward_rolling_cap());
    }

    #[test]
    fn closed_status_is_reachable_before_a_decision_and_terminal() {
        use ApplicationStatus::*;
        for from in [Queued, ReadyToSubmit, ActionNeeded, Submitted, PriorActive] {
            assert_eq!(from.transition_to(Closed), Ok(Closed), "{from:?} -> closed");
        }
        for from in [Interview, Declined] {
            assert_eq!(
                from.transition_to(Closed),
                Err(DomainError::InvalidStatusTransition {
                    from: from.as_tracker_str(),
                    to: "closed",
                })
            );
        }
        for to in ApplicationStatus::ALL {
            assert_eq!(
                Closed.can_transition_to(to),
                to == Closed,
                "closed -> {to:?}"
            );
        }
    }

    #[test]
    fn closed_status_round_trips_through_serde_and_tracker_strings() {
        let json = serde_json::to_string(&ApplicationStatus::Closed).expect("serialize");
        assert_eq!(json, "\"closed\"");
        let parsed: ApplicationStatus = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, ApplicationStatus::Closed);
        for status in ApplicationStatus::ALL {
            assert_eq!(
                ApplicationStatus::parse_tracker_str(status.as_tracker_str()),
                Ok(status)
            );
        }
    }

    #[test]
    fn closed_posting_counts_as_a_submission_only_when_it_was_submitted() {
        let mut opp = Opportunity {
            id: OpportunityId::parse("yacht-club-games-gameplay").expect("valid id"),
            company_slug: CompanySlug::parse("yacht-club-games").expect("valid slug"),
            company_name: "Yacht Club Games".to_owned(),
            role: "Gameplay Programmer".to_owned(),
            req_id: "1".to_owned(),
            ats: AtsPlatform::Ashby,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: None,
                compensation_range: None,
            },
            location: "Remote".to_owned(),
            remote_eligible: true,
            resume: "resume.pdf".to_owned(),
            url: "https://example.com/job".to_owned(),
            wave: "Wave 1".to_owned(),
            status: ApplicationStatus::Closed,
            applied_date: Some("2026-12-17".to_owned()),
            submitted_via: SubmittedVia::Pending,
            notes: "This position has been filled".to_owned(),
        };
        assert!(!opp.reached_employer());
        assert!(!opp.is_campaign_submission_event("2026-12-01"));

        opp.submitted_via = SubmittedVia::UserSubmitted;
        assert!(opp.reached_employer());
        assert!(opp.is_campaign_submission_event("2026-12-01"));
    }

    #[test]
    fn recruiter_message_enforces_explicit_approval_before_send() {
        let mut msg = RecruiterMessage {
            id: "msg-001".to_owned(),
            company_slug: CompanySlug::parse("tower-research-capital").expect("valid company"),
            opportunity_id: Some(OpportunityId::parse("tower-8099780").expect("valid opp")),
            sender_label: "Candidate".to_owned(),
            channel: CommunicationChannel::LinkedInInMail,
            direction: MessageDirection::Outbound,
            subject: Some("Re: Core Systems Engineer".to_owned()),
            body: "Happy to connect next week.".to_owned(),
            timestamp: "2026-12-14T20:00:00Z".to_owned(),
            approval_state: ReplyApprovalState::Draft,
        };

        // Draft -> Sent must fail closed.
        assert_eq!(
            msg.mark_sent("2026-12-14T20:05:00Z", Some("li-msg-42".to_owned())),
            Err(DomainError::UnapprovedMessageDispatch { state: "draft" })
        );
        assert_eq!(msg.approval_state, ReplyApprovalState::Draft);

        // Empty timestamps are rejected.
        assert_eq!(msg.approve("   "), Err(DomainError::EmptyTimestamp));

        // Draft -> Approved -> Sent succeeds.
        msg.approve("2026-12-14T20:04:00Z")
            .expect("draft approval succeeds");
        assert_eq!(
            msg.approval_state,
            ReplyApprovalState::Approved {
                approved_at: "2026-12-14T20:04:00Z".to_owned(),
            }
        );

        // Re-approving an already approved message fails.
        assert_eq!(
            msg.approve("2026-12-14T20:04:30Z"),
            Err(DomainError::InvalidReplyApprovalTransition { state: "approved" })
        );

        msg.mark_sent("2026-12-14T20:05:00Z", Some("li-msg-42".to_owned()))
            .expect("approved dispatch succeeds");
        assert_eq!(
            msg.approval_state,
            ReplyApprovalState::Sent {
                sent_at: "2026-12-14T20:05:00Z".to_owned(),
                external_message_id: Some("li-msg-42".to_owned()),
            }
        );

        // Double-send must also fail.
        assert_eq!(
            msg.mark_sent("2026-12-14T20:06:00Z", None),
            Err(DomainError::UnapprovedMessageDispatch { state: "sent" })
        );

        // Thread serialization round-trip across channels.
        let thread = RecruiterThread {
            thread_id: "thread-li-1".to_owned(),
            company_slug: CompanySlug::parse("tower-research-capital").expect("valid company"),
            opportunity_id: Some(OpportunityId::parse("tower-8099780").expect("valid opp")),
            channel: CommunicationChannel::LinkedInChat,
            counterpart_label: "External Recruiter".to_owned(),
            messages: vec![msg],
        };
        assert!(!thread.has_unapproved_drafts());
        assert!(thread.latest_message().is_some());
        assert_eq!(CommunicationChannel::Email.as_str(), "email");
        assert_eq!(
            CommunicationChannel::LinkedInInMail.as_str(),
            "linkedin_inmail"
        );
        assert_eq!(CommunicationChannel::LinkedInChat.as_str(), "linkedin_chat");

        let json = serde_json::to_string(&thread).expect("serialize thread");
        let decoded: RecruiterThread = serde_json::from_str(&json).expect("deserialize thread");
        assert_eq!(decoded, thread);
    }
}

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use hunt_ats::sha256_file;
use hunt_domain::{
    slugify_company, ApplicationStatus, CompanySlug, EmailEventRecord, FactGraph, MessageDirection,
    Opportunity, OpportunityId, RecruiterMessage, RecruiterThread, ReplyApprovalState,
};
use hunt_store::SqliteStore;

use crate::classifier::{
    classify_inbound_message, is_self_sent_message, ClassifiedMessage, RawInboundMessage,
};
use crate::interview_prep::generate_interview_pack;
use crate::CommsError;

/// Optional context supplied to closed-loop reconciliation (FactGraph, precomputed PDF SHA-256
/// digests, and candidate self-sent email addresses to exclude from inbound recruiter threads).
#[derive(Debug, Clone, Default)]
pub struct ReconcileConfig {
    pub fact_graph: FactGraph,
    pub resume_sha256_by_artifact: BTreeMap<String, String>,
    pub self_addresses: BTreeSet<String>,
}

/// Reason why a non-duplicate inbound message was filtered without mutating the ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoreReason {
    AutomatedBulkNewsletter,
    SelfSentAccount,
}

/// Outcome of reconciling one inbound email or LinkedIn notification against SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileOutcome {
    /// Inbound `message_id` was already ingested earlier; zero database writes occurred.
    DuplicateIgnored { message_id: String },
    /// Message was ignored as a newsletter/automated digest or candidate self-sent email.
    FilteredIgnored {
        message_id: String,
        reason: IgnoreReason,
    },
    /// Inbound message was classified, persisted, and reconciled against matching ledger records.
    Reconciled {
        classified: Box<ClassifiedMessage>,
        matched_opportunity_id: Option<OpportunityId>,
        updated_status: Option<ApplicationStatus>,
        preserved_applied_date: Option<String>,
        thread_id: Option<String>,
        interview_pack_generated: bool,
    },
}

/// Reconciles an inbound message using default empty `ReconcileConfig`.
pub fn reconcile_inbound_message(
    store: &mut SqliteStore,
    raw: &RawInboundMessage,
) -> Result<ReconcileOutcome, CommsError> {
    reconcile_inbound_message_with_config(store, raw, &ReconcileConfig::default())
}

/// Closed-loop reconciliation:
/// 1. Deduplicates strictly on `raw.message_id` (zero mutations on repeat ingestion).
/// 2. Classifies the message and matches the owning `Opportunity` by Req ID or company/role.
/// 3. Persists `EmailEventRecord` and transitions status while preserving original `applied_date`.
/// 4. Creates/updates a `RecruiterThread` for recruiter & LinkedIn messages.
/// 5. Automatically builds and persists a resume-bound `InterviewPack` when entering `Interview`.
pub fn reconcile_inbound_message_with_config(
    store: &mut SqliteStore,
    raw: &RawInboundMessage,
    config: &ReconcileConfig,
) -> Result<ReconcileOutcome, CommsError> {
    let trimmed_msg_id = raw.message_id.trim();
    if !trimmed_msg_id.is_empty() && store.has_email_message_id(trimmed_msg_id)? {
        return Ok(ReconcileOutcome::DuplicateIgnored {
            message_id: trimmed_msg_id.to_owned(),
        });
    }

    if is_self_sent_message(raw, &config.self_addresses) {
        return Ok(ReconcileOutcome::FilteredIgnored {
            message_id: trimmed_msg_id.to_owned(),
            reason: IgnoreReason::SelfSentAccount,
        });
    }

    let classified = classify_inbound_message(raw);
    if classified.is_automated_bulk {
        return Ok(ReconcileOutcome::FilteredIgnored {
            message_id: trimmed_msg_id.to_owned(),
            reason: IgnoreReason::AutomatedBulkNewsletter,
        });
    }

    let opportunities = store.list_opportunities()?;
    let matched_opp = match_opportunity(&opportunities, &classified, raw);

    let company_slug = match &matched_opp {
        Some(opp) => opp.company_slug.clone(),
        None => resolve_company_slug(&classified)?,
    };

    let event_record = EmailEventRecord {
        opportunity_id: matched_opp.as_ref().map(|o| o.id.clone()),
        company_slug: company_slug.clone(),
        received_at_epoch: raw.received_at_epoch,
        event: classified.event.clone(),
    };
    let inserted = store.record_email_event_dedup(trimmed_msg_id, &event_record)?;
    if inserted.is_none() {
        return Ok(ReconcileOutcome::DuplicateIgnored {
            message_id: trimmed_msg_id.to_owned(),
        });
    }

    let mut updated_status: Option<ApplicationStatus> = None;
    let mut preserved_applied_date: Option<String> = None;
    let mut interview_pack_generated = false;

    if let Some(opp) = &matched_opp {
        preserved_applied_date = opp.applied_date.clone();
        if let Some(next_status) = classified.event.suggested_status() {
            let note = format!(
                "Reconciled {} ({})",
                classified.event.kind_str(),
                raw.received_at
            );
            let updated_opp = store.reconcile_opportunity_status_preserving_applied_date(
                &opp.id,
                next_status,
                Some(&note),
            )?;
            updated_status = Some(updated_opp.status);
            preserved_applied_date = updated_opp.applied_date.clone();

            if next_status == ApplicationStatus::Interview {
                let sha256 = resolve_resume_sha256(&updated_opp.resume, config);
                let jd_summary = if raw.snippet.trim().is_empty() {
                    raw.subject.trim()
                } else {
                    raw.snippet.trim()
                };
                let pack = generate_interview_pack(
                    &updated_opp,
                    sha256.as_deref(),
                    jd_summary,
                    &config.fact_graph,
                );
                store.upsert_interview_pack(&pack)?;
                interview_pack_generated = true;
            }
        }
    }

    let mut thread_id: Option<String> = None;
    if classified.is_recruiter_thread {
        let tid = build_thread_id(
            &company_slug,
            classified.channel.as_str(),
            matched_opp.as_ref(),
        );
        let inbound_msg = RecruiterMessage {
            id: if trimmed_msg_id.is_empty() {
                format!("{tid}-in-{}", raw.received_at_epoch)
            } else {
                trimmed_msg_id.to_owned()
            },
            company_slug: company_slug.clone(),
            opportunity_id: matched_opp.as_ref().map(|o| o.id.clone()),
            sender_label: classified.counterpart_label.clone(),
            channel: classified.channel,
            direction: MessageDirection::Inbound,
            subject: Some(raw.subject.clone()),
            body: if raw.body_text.trim().is_empty() {
                raw.snippet.clone()
            } else {
                raw.body_text.clone()
            },
            timestamp: raw.received_at.clone(),
            approval_state: ReplyApprovalState::Sent {
                sent_at: raw.received_at.clone(),
                external_message_id: if trimmed_msg_id.is_empty() {
                    None
                } else {
                    Some(trimmed_msg_id.to_owned())
                },
            },
        };

        let thread = RecruiterThread {
            thread_id: tid.clone(),
            company_slug,
            opportunity_id: matched_opp.as_ref().map(|o| o.id.clone()),
            channel: classified.channel,
            counterpart_label: classified.counterpart_label.clone(),
            messages: vec![inbound_msg],
        };
        store.upsert_recruiter_thread(&thread)?;
        thread_id = Some(tid);
    }

    Ok(ReconcileOutcome::Reconciled {
        classified: Box::new(classified),
        matched_opportunity_id: matched_opp.map(|o| o.id),
        updated_status,
        preserved_applied_date,
        thread_id,
        interview_pack_generated,
    })
}

fn match_opportunity(
    opportunities: &[Opportunity],
    classified: &ClassifiedMessage,
    raw: &RawInboundMessage,
) -> Option<Opportunity> {
    // 1. Exact Req ID match
    if let Some(req_hint) = classified.req_id_hint.as_deref() {
        if let Some(found) = opportunities
            .iter()
            .find(|opp| !opp.req_id.is_empty() && opp.req_id.eq_ignore_ascii_case(req_hint))
        {
            return Some(found.clone());
        }
    }

    let combined_lower =
        format!("{} {} {}", raw.subject, raw.snippet, raw.body_text).to_ascii_lowercase();

    // 2. Company hint match (slug or company name), disambiguated by role tokens
    let mut company_candidates: Vec<&Opportunity> = Vec::new();
    if let Some(hint) = classified.company_hint.as_deref() {
        let hint_slug = slugify_company(hint).ok();
        let hint_lower = hint.to_ascii_lowercase();
        for opp in opportunities {
            let slug_match = hint_slug.as_ref().is_some_and(|s| s == &opp.company_slug);
            let name_match = opp.company_name.to_ascii_lowercase().contains(&hint_lower)
                || hint_lower.contains(&opp.company_name.to_ascii_lowercase());
            if slug_match || name_match {
                company_candidates.push(opp);
            }
        }
    }

    // 3. Fallback: scan all opportunities whose company name appears in subject/body
    if company_candidates.is_empty() {
        for opp in opportunities {
            let cname = opp.company_name.to_ascii_lowercase();
            if cname.len() >= 3 && combined_lower.contains(&cname) {
                company_candidates.push(opp);
            }
        }
    }

    if company_candidates.len() == 1 {
        return Some(company_candidates[0].clone());
    }

    if !company_candidates.is_empty() {
        let mut best: Option<(&Opportunity, usize)> = None;
        for opp in company_candidates {
            let score = role_overlap_score(&opp.role, &combined_lower);
            if best.is_none_or(|(_, best_score)| score > best_score) {
                best = Some((opp, score));
            }
        }
        return best.map(|(opp, _)| opp.clone());
    }

    None
}

fn role_overlap_score(role: &str, text_lower: &str) -> usize {
    role.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| tok.len() >= 3)
        .filter(|tok| text_lower.contains(&tok.to_ascii_lowercase()))
        .count()
}

fn resolve_company_slug(classified: &ClassifiedMessage) -> Result<CompanySlug, CommsError> {
    if let Some(hint) = classified.company_hint.as_deref() {
        if let Ok(slug) = slugify_company(hint) {
            return Ok(slug);
        }
    }
    Ok(CompanySlug::parse("unknown-sender")?)
}

fn resolve_resume_sha256(resume_field: &str, config: &ReconcileConfig) -> Option<String> {
    let trimmed = resume_field.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(digest) = config.resume_sha256_by_artifact.get(trimmed) {
        return Some(digest.clone());
    }
    let path = Path::new(trimmed);
    if path.is_file() {
        return sha256_file(path).ok();
    }
    None
}

fn build_thread_id(
    company_slug: &CompanySlug,
    channel_str: &str,
    matched_opp: Option<&Opportunity>,
) -> String {
    match matched_opp {
        Some(opp) => format!("thread-{}-{channel_str}", opp.id),
        None => format!("thread-{company_slug}-{channel_str}"),
    }
}

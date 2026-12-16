#![forbid(unsafe_code)]

//! Read-only receipt report: for one campaign day, pairs the ledger's submitted applications
//! with ATS submission receipts from saved Gmail messages. Pure and WASM-safe; it reads only its
//! arguments and never mutates the ledger.

use std::collections::{BTreeMap, BTreeSet};

use hunt_domain::{
    ApplicationStatus, CalendarDate, CampaignTimeZone, EmailEvent, Opportunity, OpportunityId,
};
use serde::Serialize;

use crate::classifier::{classify_inbound_message, RawInboundMessage};
use crate::matching::{match_opportunity, MatchBasis, OpportunityMatch};

/// Ledger application as shown in the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReceiptLedgerRecord {
    pub opportunity_id: OpportunityId,
    pub company: String,
    pub role: String,
    pub req_id: String,
    pub ats: &'static str,
    pub status: ApplicationStatus,
}

impl ReceiptLedgerRecord {
    fn from_opportunity(opp: &Opportunity) -> Self {
        Self {
            opportunity_id: opp.id.clone(),
            company: opp.company_name.clone(),
            role: opp.role.clone(),
            req_id: opp.req_id.clone(),
            ats: opp.ats.as_str(),
            status: opp.status,
        }
    }
}

/// Receipt email as shown in the report. Bodies are never copied into the report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReceiptSummary {
    pub message_id: String,
    pub received_at: String,
    pub sender: String,
    pub subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company_hint: Option<String>,
}

/// One application paired with the one receipt that names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchedReceipt {
    pub record: ReceiptLedgerRecord,
    pub receipt: ReceiptSummary,
    pub basis: MatchBasis,
}

/// `k` receipts that fit exactly the same `k` applications equally well (for example two identical
/// "thank you for applying" emails for two roles at one company). Every application in the group
/// has a receipt, but no receipt is credited to any single application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CountMatchedGroup {
    pub records: Vec<ReceiptLedgerRecord>,
    pub receipts: Vec<ReceiptSummary>,
}

/// Receipt that fits several applications equally well, or shares its only candidate with
/// another receipt, and cannot be settled by count. It is not credited to any application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AmbiguousReceipt {
    pub receipt: ReceiptSummary,
    pub candidate_ids: Vec<OpportunityId>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ReceiptReportCounts {
    /// Applications submitted on the campaign day.
    pub records: usize,
    /// Submission receipts received during the campaign day.
    pub receipts: usize,
    /// Applications paired one-to-one with a receipt.
    pub matched: usize,
    /// Applications in a `CountMatchedGroup`: they have a receipt, but not a specific one.
    pub matched_by_count: usize,
    /// Receipts that could not be credited to exactly one application.
    pub ambiguous_receipts: usize,
    /// Unmatched applications that an ambiguous receipt may belong to.
    pub ambiguous_records: usize,
    /// Applications with no candidate receipt at all.
    pub missing_receipt: usize,
    /// Receipts that match no application submitted that day.
    pub orphan_receipts: usize,
}

/// Campaign-day receipt reconciliation. Every application appears in exactly one of `matched`,
/// `matched_by_count`, `ambiguous_records` or `missing_receipt`, and every receipt in exactly one
/// of `matched`, `matched_by_count`, `ambiguous` or `orphan_receipts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReceiptReport {
    pub campaign_day: CalendarDate,
    pub time_zone: &'static str,
    pub counts: ReceiptReportCounts,
    pub matched: Vec<MatchedReceipt>,
    pub matched_by_count: Vec<CountMatchedGroup>,
    pub ambiguous: Vec<AmbiguousReceipt>,
    pub ambiguous_records: Vec<ReceiptLedgerRecord>,
    pub missing_receipt: Vec<ReceiptLedgerRecord>,
    pub orphan_receipts: Vec<ReceiptSummary>,
}

/// Builds the receipt report for `day` in `zone`.
///
/// Records are ledger applications whose `applied_date` is `day` and that count as a campaign
/// submission. Receipts are messages classified as submission receipts whose received time falls
/// on `day` in `zone`. Each receipt is credited to at most one application; ties and duplicate
/// receipts for one application are reported as ambiguous.
pub fn reconcile_receipts(
    opportunities: &[Opportunity],
    messages: &[RawInboundMessage],
    day: &CalendarDate,
    zone: CampaignTimeZone,
) -> ReceiptReport {
    let day_str = day.to_string();
    let records: Vec<Opportunity> = opportunities
        .iter()
        .filter(|opp| {
            opp.applied_date.as_deref() == Some(day_str.as_str())
                && opp.is_campaign_submission_event(&day_str)
        })
        .cloned()
        .collect();

    let mut seen_keys = BTreeSet::new();
    let receipts: Vec<(&RawInboundMessage, ReceiptSummary, OpportunityMatch<'_>)> = messages
        .iter()
        .filter(|raw| seen_keys.insert(raw.message_id.trim().to_owned()))
        .filter(|raw| {
            i64::try_from(raw.received_at_epoch).is_ok_and(|secs| zone.date_at(secs) == *day)
        })
        .filter_map(|raw| {
            let classified = classify_inbound_message(raw);
            let is_receipt = matches!(classified.event, EmailEvent::SubmissionReceipt { .. })
                && !classified.is_automated_bulk;
            is_receipt.then(|| {
                let summary = ReceiptSummary {
                    message_id: raw.message_id.trim().to_owned(),
                    received_at: raw.received_at.clone(),
                    sender: raw.from_address.clone(),
                    subject: raw.subject.clone(),
                    company_hint: classified.company_hint.clone(),
                };
                let found = match_opportunity(&records, &classified, raw);
                (raw, summary, found)
            })
        })
        .collect();

    let mut unique_claims: BTreeMap<&OpportunityId, Vec<usize>> = BTreeMap::new();
    for (idx, (_, _, found)) in receipts.iter().enumerate() {
        if let OpportunityMatch::Unique { opportunity, .. } = found {
            unique_claims.entry(&opportunity.id).or_default().push(idx);
        }
    }

    let mut matched = Vec::new();
    let mut orphan_receipts = Vec::new();
    let mut matched_ids: BTreeSet<&OpportunityId> = BTreeSet::new();
    // Receipts with no unique owner, grouped by the exact set of tied candidates.
    let mut unsettled: BTreeMap<BTreeSet<&OpportunityId>, Vec<&ReceiptSummary>> = BTreeMap::new();
    for (idx, (_, summary, found)) in receipts.iter().enumerate() {
        match found {
            OpportunityMatch::Unique { opportunity, basis }
                if unique_claims
                    .get(&opportunity.id)
                    .is_some_and(|c| c == &[idx]) =>
            {
                matched_ids.insert(&opportunity.id);
                matched.push(MatchedReceipt {
                    record: ReceiptLedgerRecord::from_opportunity(opportunity),
                    receipt: summary.clone(),
                    basis: *basis,
                });
            }
            OpportunityMatch::Unique { .. } | OpportunityMatch::Ambiguous { .. } => {
                let candidates = found.best_candidates().into_iter().map(|o| &o.id).collect();
                unsettled.entry(candidates).or_default().push(summary);
            }
            OpportunityMatch::NoMatch => orphan_receipts.push(summary.clone()),
        }
    }

    // A group settles by count when its k receipts tie across exactly k applications that no
    // other receipt could belong to.
    let record_by_id: BTreeMap<&OpportunityId, &Opportunity> =
        records.iter().map(|opp| (&opp.id, opp)).collect();
    let mut matched_by_count = Vec::new();
    let mut ambiguous = Vec::new();
    let mut counted_ids: BTreeSet<&OpportunityId> = BTreeSet::new();
    let mut ambiguous_ids: BTreeSet<&OpportunityId> = BTreeSet::new();
    for (candidates, group) in &unsettled {
        let disjoint = candidates.iter().all(|id| !matched_ids.contains(id))
            && unsettled
                .keys()
                .filter(|other| *other != candidates)
                .all(|other| other.is_disjoint(candidates));
        if disjoint && candidates.len() == group.len() {
            counted_ids.extend(candidates.iter().copied());
            matched_by_count.push(CountMatchedGroup {
                records: candidates
                    .iter()
                    .filter_map(|id| record_by_id.get(id))
                    .map(|opp| ReceiptLedgerRecord::from_opportunity(opp))
                    .collect(),
                receipts: group.iter().map(|r| (*r).clone()).collect(),
            });
        } else {
            ambiguous_ids.extend(candidates.iter().filter(|id| !matched_ids.contains(*id)));
            ambiguous.extend(group.iter().map(|r| AmbiguousReceipt {
                receipt: (*r).clone(),
                candidate_ids: candidates.iter().map(|id| (*id).clone()).collect(),
            }));
        }
    }

    let mut ambiguous_records = Vec::new();
    let mut missing_receipt = Vec::new();
    for opp in &records {
        if matched_ids.contains(&opp.id) || counted_ids.contains(&opp.id) {
            continue;
        }
        let row = ReceiptLedgerRecord::from_opportunity(opp);
        if ambiguous_ids.contains(&opp.id) {
            ambiguous_records.push(row);
        } else {
            missing_receipt.push(row);
        }
    }

    ReceiptReport {
        campaign_day: day.clone(),
        time_zone: zone.iana_name(),
        counts: ReceiptReportCounts {
            records: records.len(),
            receipts: receipts.len(),
            matched: matched.len(),
            matched_by_count: counted_ids.len(),
            ambiguous_receipts: ambiguous.len(),
            ambiguous_records: ambiguous_records.len(),
            missing_receipt: missing_receipt.len(),
            orphan_receipts: orphan_receipts.len(),
        },
        matched,
        matched_by_count,
        ambiguous,
        ambiguous_records,
        missing_receipt,
        orphan_receipts,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hunt_domain::{slugify_company, AtsPlatform, OpportunityKind, RoleTrack, SubmittedVia};

    use super::*;

    fn opp(
        id: &str,
        company: &str,
        role: &str,
        date: &str,
        status: ApplicationStatus,
    ) -> Opportunity {
        Opportunity {
            id: OpportunityId::parse(id).expect("id"),
            company_slug: slugify_company(company).expect("slug"),
            company_name: company.to_owned(),
            role: role.to_owned(),
            req_id: String::new(),
            ats: AtsPlatform::Greenhouse,
            track: RoleTrack::RustAndSystems,
            kind: OpportunityKind::FullTime {
                level: None,
                compensation_range: None,
            },
            location: "Remote".to_owned(),
            remote_eligible: true,
            resume: String::new(),
            url: String::new(),
            wave: String::new(),
            status,
            applied_date: Some(date.to_owned()),
            submitted_via: SubmittedVia::User1Click,
            notes: String::new(),
        }
    }

    fn receipt(id: &str, epoch: u64, subject: &str, body: &str) -> RawInboundMessage {
        RawInboundMessage {
            message_id: format!("gmail:candidate@example.test:{id}"),
            from_address: "no-reply@example.org".to_owned(),
            reply_to: None,
            subject: subject.to_owned(),
            snippet: String::new(),
            body_text: body.to_owned(),
            received_at: crate::gmail::format_utc_timestamp(epoch),
            received_at_epoch: epoch,
            headers: BTreeMap::new(),
        }
    }

    // 2026-12-15T07:00:00Z, the start of the 2026-12-15 America/Phoenix campaign day.
    const DAY_START: u64 = 1_797_318_000;

    fn ids(rows: &[ReceiptLedgerRecord]) -> Vec<&str> {
        rows.iter().map(|r| r.opportunity_id.as_str()).collect()
    }

    #[test]
    fn report_buckets_records_and_receipts_by_phoenix_campaign_day() {
        use ApplicationStatus::{Interview, Queued, Submitted};
        let opps = [
            opp(
                "acme-1",
                "Acme Robotics",
                "Senior Backend Engineer",
                "2026-12-15",
                Submitted,
            ),
            opp(
                "acme-2",
                "Acme Robotics",
                "Senior Security Engineer",
                "2026-12-15",
                Submitted,
            ),
            opp(
                "beta-1",
                "Beta Labs",
                "Platform Engineer",
                "2026-12-15",
                Interview,
            ),
            opp(
                "gamma-1",
                "Gamma Data",
                "Data Engineer",
                "2026-12-15",
                Submitted,
            ),
            opp(
                "delta-1",
                "Delta Grid",
                "Backend Engineer",
                "2026-12-15",
                Submitted,
            ),
            opp(
                "delta-2",
                "Delta Grid",
                "Frontend Engineer",
                "2026-12-15",
                Submitted,
            ),
            opp("queued-1", "Queued Co", "Engineer", "2026-12-15", Queued),
            opp("old-1", "Old Corp", "Engineer", "2026-12-14", Submitted),
        ];
        let day = CalendarDate::parse("2026-12-15").expect("day");
        let messages = [
            receipt(
                "m1",
                DAY_START + 60,
                "Thank you for applying to Acme Robotics",
                "We received your application for Senior Security Engineer.",
            ),
            receipt(
                "m2",
                DAY_START + 120,
                "Thank you for applying to Beta Labs",
                "Application received.",
            ),
            // Same Gmail message seen twice (two MCP pages) counts once.
            receipt(
                "m2",
                DAY_START + 120,
                "Thank you for applying to Beta Labs",
                "Application received.",
            ),
            // Second receipt that names no role at a two-application company.
            receipt(
                "m3",
                DAY_START + 180,
                "Thank you for applying to Delta Grid",
                "Application received.",
            ),
            receipt(
                "m4",
                DAY_START + 240,
                "Thank you for applying to Initech",
                "Application received.",
            ),
            // 06:59:59Z belongs to the previous Phoenix day; 07:00Z next day to the next.
            receipt(
                "m5",
                DAY_START - 1,
                "Thank you for applying to Gamma Data",
                "Application received.",
            ),
            receipt(
                "m6",
                DAY_START + 86_400,
                "Thank you for applying to Gamma Data",
                "Application received.",
            ),
            receipt(
                "m7",
                DAY_START + 300,
                "Your weekly digest",
                "Nothing to see here.",
            ),
        ];

        let report = reconcile_receipts(&opps, &messages, &day, CampaignTimeZone::AmericaPhoenix);
        assert_eq!(report.time_zone, "America/Phoenix");
        assert_eq!(
            report.counts,
            ReceiptReportCounts {
                records: 6,
                receipts: 4,
                matched: 2,
                matched_by_count: 0,
                ambiguous_receipts: 1,
                ambiguous_records: 2,
                missing_receipt: 2,
                orphan_receipts: 1,
            }
        );
        let matched: Vec<(&str, MatchBasis)> = report
            .matched
            .iter()
            .map(|m| (m.record.opportunity_id.as_str(), m.basis))
            .collect();
        assert_eq!(
            matched,
            vec![
                ("acme-2", MatchBasis::CompanyAndRole),
                ("beta-1", MatchBasis::Company)
            ]
        );
        assert_eq!(ids(&report.ambiguous_records), vec!["delta-1", "delta-2"]);
        assert_eq!(ids(&report.missing_receipt), vec!["acme-1", "gamma-1"]);
        assert_eq!(
            report.orphan_receipts[0].message_id,
            "gmail:candidate@example.test:m4"
        );
    }

    #[test]
    fn two_receipts_claiming_one_application_are_both_ambiguous() {
        let opps = [opp(
            "acme-1",
            "Acme Robotics",
            "Senior Backend Engineer",
            "2026-12-15",
            ApplicationStatus::Submitted,
        )];
        let day = CalendarDate::parse("2026-12-15").expect("day");
        let messages = [
            receipt(
                "a",
                DAY_START + 10,
                "Thank you for applying to Acme Robotics",
                "",
            ),
            receipt(
                "b",
                DAY_START + 20,
                "Thank you for applying to Acme Robotics",
                "",
            ),
        ];
        let report = reconcile_receipts(&opps, &messages, &day, CampaignTimeZone::AmericaPhoenix);
        assert_eq!(report.counts.matched, 0);
        assert_eq!(report.counts.matched_by_count, 0);
        assert_eq!(report.counts.ambiguous_receipts, 2);
        assert_eq!(ids(&report.ambiguous_records), vec!["acme-1"]);
        assert!(report.missing_receipt.is_empty());
    }

    #[test]
    fn identical_receipts_cover_an_equal_number_of_tied_applications_by_count() {
        use ApplicationStatus::Submitted;
        let opps = [
            opp(
                "delta-1",
                "Delta Grid",
                "Backend Engineer",
                "2026-12-15",
                Submitted,
            ),
            opp(
                "delta-2",
                "Delta Grid",
                "Frontend Engineer",
                "2026-12-15",
                Submitted,
            ),
        ];
        let day = CalendarDate::parse("2026-12-15").expect("day");
        let messages = [
            receipt(
                "a",
                DAY_START + 10,
                "Thank you for applying to Delta Grid",
                "",
            ),
            receipt(
                "b",
                DAY_START + 20,
                "Thank you for applying to Delta Grid",
                "",
            ),
        ];
        let report = reconcile_receipts(&opps, &messages, &day, CampaignTimeZone::AmericaPhoenix);
        assert_eq!(report.counts.matched, 0);
        assert_eq!(report.counts.matched_by_count, 2);
        assert_eq!(report.counts.ambiguous_receipts, 0);
        assert_eq!(report.matched_by_count[0].receipts.len(), 2);
        assert_eq!(
            ids(&report.matched_by_count[0].records),
            vec!["delta-1", "delta-2"]
        );
        assert!(report.missing_receipt.is_empty());
    }
}

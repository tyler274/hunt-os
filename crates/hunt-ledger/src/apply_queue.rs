#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use hunt_domain::{AtsPlatform, CalendarDate, Opportunity, OpportunityId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::Ledger;

/// The shared pre-flight gate's verdict on one role.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "GateRoleWire")]
pub enum GateVerdict {
    /// Passed with a tailored 1-page PDF that cleared the ATS resume gate.
    Verified,
    /// Passed, but no resume PDF was available to verify.
    Unchecked,
    Blocked {
        reason: String,
        next_action: String,
    },
}

/// One role from `GET /api/apply/queue`; other fields in the payload are ignored.
#[derive(Deserialize)]
struct GateRoleWire {
    eligible: bool,
    resume_verified: bool,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    next_action: Option<String>,
}

/// Why a gate verdict from the server cannot be trusted.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum GateVerdictError {
    #[error("a blocked role cannot have a verified resume")]
    BlockedButVerified,
    #[error("a blocked role must carry a non-empty reason")]
    MissingReason,
}

impl TryFrom<GateRoleWire> for GateVerdict {
    type Error = GateVerdictError;

    fn try_from(wire: GateRoleWire) -> Result<Self, Self::Error> {
        match (wire.eligible, wire.resume_verified) {
            (true, true) => Ok(Self::Verified),
            (true, false) => Ok(Self::Unchecked),
            (false, true) => Err(GateVerdictError::BlockedButVerified),
            (false, false) => Ok(Self::Blocked {
                reason: wire
                    .reason
                    .filter(|r| !r.trim().is_empty())
                    .ok_or(GateVerdictError::MissingReason)?,
                next_action: wire.next_action.unwrap_or_default(),
            }),
        }
    }
}

/// How ready a role that the gate has not blocked is. Variant order is display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    Verified,
    Unchecked,
    /// The gate has not judged this role yet.
    Pending,
}

/// A role that can join a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadyCandidate {
    pub row: usize,
    pub readiness: Readiness,
    pub selected: bool,
}

/// A role the gate blocked, with what the operator must fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockedCandidate {
    pub row: usize,
    pub selected: bool,
    pub reason: String,
    pub next_action: String,
}

/// The next safe batch the dashboard offers to stage. Staging never launches anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum BatchSuggestion {
    /// Today's submissions already meet the daily goal.
    GoalReached,
    /// No gate-passing role matches the filters.
    NoEligibleRoles,
    /// Gate-passing roles from one ATS origin, verified PDFs first, capped by `remaining`.
    Batch {
        ats: AtsPlatform,
        rows: Vec<usize>,
        verified: usize,
        remaining: usize,
    },
}

/// Apply Queue filters, the operator's selection and the gate's verdicts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyQueueQuery {
    /// Case-insensitive substring over company, role, req ID, ATS, location, resume and track.
    #[serde(default)]
    pub search: String,
    #[serde(default)]
    pub ats: Option<AtsPlatform>,
    #[serde(default)]
    pub selected: BTreeSet<OpportunityId>,
    #[serde(default, deserialize_with = "verdicts_by_id")]
    pub verdicts: BTreeMap<OpportunityId, GateVerdict>,
}

fn verdicts_by_id<'de, D>(deserializer: D) -> Result<BTreeMap<OpportunityId, GateVerdict>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    struct Role {
        opportunity_id: OpportunityId,
        #[serde(flatten)]
        verdict: GateVerdict,
    }
    let roles = Vec::<Role>::deserialize(deserializer)?;
    let mut verdicts = BTreeMap::new();
    for role in roles {
        if verdicts
            .insert(role.opportunity_id.clone(), role.verdict)
            .is_some()
        {
            return Err(serde::de::Error::custom(format!(
                "duplicate verdict for opportunity '{}'",
                role.opportunity_id
            )));
        }
    }
    Ok(verdicts)
}

impl ApplyQueueQuery {
    fn matches(&self, opp: &Opportunity, needle: &str) -> bool {
        opp.status.is_pre_submission()
            && self.ats.is_none_or(|ats| opp.ats == ats)
            && (needle.is_empty() || search_blob(opp).contains(needle))
    }
}

/// The Apply Queue: gate-passing roles ranked for review, blocked roles, and the suggested batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyQueueView {
    /// Pre-submission roles matching the filters.
    pub matching: usize,
    /// Selected roles first, then verified, unchecked and pending, each in ledger order.
    pub ready: Vec<ReadyCandidate>,
    pub blocked: Vec<BlockedCandidate>,
    pub suggestion: BatchSuggestion,
}

impl Ledger {
    /// Ranks the Apply Queue for campaign day `today`. Selected roles stay listed even when the
    /// filters would hide them, so the operator can always see and drop them.
    pub fn apply_queue(&self, query: &ApplyQueueQuery, today: &CalendarDate) -> ApplyQueueView {
        let opportunities = self.opportunities();
        let needle = query.search.trim().to_lowercase();
        let matching: Vec<usize> = (0..opportunities.len())
            .filter(|&row| query.matches(&opportunities[row], &needle))
            .collect();
        let is_selected = |row: usize| query.selected.contains(&opportunities[row].id);
        let hidden_selected =
            (0..opportunities.len()).filter(|row| is_selected(*row) && !matching.contains(row));

        let mut ready = Vec::new();
        let mut blocked = Vec::new();
        for row in hidden_selected.chain(matching.iter().copied()) {
            let selected = is_selected(row);
            match query.verdicts.get(&opportunities[row].id) {
                Some(GateVerdict::Blocked {
                    reason,
                    next_action,
                }) => blocked.push(BlockedCandidate {
                    row,
                    selected,
                    reason: reason.clone(),
                    next_action: next_action.clone(),
                }),
                verdict => ready.push(ReadyCandidate {
                    row,
                    readiness: readiness(verdict),
                    selected,
                }),
            }
        }
        ready.sort_by_key(|c| (!c.selected, c.readiness));

        let remaining = self.stats(today).totals.goal_remaining();
        ApplyQueueView {
            suggestion: self.suggest_batch(query, &matching, remaining),
            matching: matching.len(),
            ready,
            blocked,
        }
    }

    fn suggest_batch(
        &self,
        query: &ApplyQueueQuery,
        matching: &[usize],
        remaining: usize,
    ) -> BatchSuggestion {
        if remaining == 0 {
            return BatchSuggestion::GoalReached;
        }
        let opportunities = self.opportunities();
        let mut passing: Vec<(usize, Readiness)> = matching
            .iter()
            .filter_map(|&row| match query.verdicts.get(&opportunities[row].id) {
                Some(verdict @ (GateVerdict::Verified | GateVerdict::Unchecked)) => {
                    Some((row, readiness(Some(verdict))))
                }
                _ => None,
            })
            .collect();
        let Some(ats) = query
            .ats
            .or_else(|| busiest_origin(opportunities, &passing))
        else {
            return BatchSuggestion::NoEligibleRoles;
        };
        passing.retain(|&(row, _)| opportunities[row].ats == ats);
        passing.sort_by_key(|&(_, readiness)| readiness);
        passing.truncate(remaining);
        if passing.is_empty() {
            return BatchSuggestion::NoEligibleRoles;
        }
        BatchSuggestion::Batch {
            ats,
            verified: passing
                .iter()
                .filter(|(_, r)| *r == Readiness::Verified)
                .count(),
            rows: passing.into_iter().map(|(row, _)| row).collect(),
            remaining,
        }
    }
}

fn readiness(verdict: Option<&GateVerdict>) -> Readiness {
    match verdict {
        Some(GateVerdict::Verified) => Readiness::Verified,
        Some(GateVerdict::Unchecked) => Readiness::Unchecked,
        Some(GateVerdict::Blocked { .. }) | None => Readiness::Pending,
    }
}

/// The ATS with the most verified gate-passing roles, then the most in total. Ties go to the
/// origin that appears first in the ledger.
fn busiest_origin(
    opportunities: &[Opportunity],
    passing: &[(usize, Readiness)],
) -> Option<AtsPlatform> {
    let mut counts: Vec<(AtsPlatform, usize, usize)> = Vec::new();
    for &(row, readiness) in passing {
        let ats = opportunities[row].ats;
        let index = match counts.iter().position(|(a, _, _)| *a == ats) {
            Some(index) => index,
            None => {
                counts.push((ats, 0, 0));
                counts.len() - 1
            }
        };
        counts[index].1 += usize::from(readiness == Readiness::Verified);
        counts[index].2 += 1;
    }
    counts
        .into_iter()
        .rev()
        .max_by_key(|&(_, verified, total)| (verified, total))
        .map(|(ats, _, _)| ats)
}

fn search_blob(opp: &Opportunity) -> String {
    [
        opp.company_name.as_str(),
        &opp.role,
        &opp.req_id,
        opp.ats.as_str(),
        &opp.location,
        &opp.resume,
        opp.track.as_str(),
    ]
    .join(" ")
    .to_lowercase()
}

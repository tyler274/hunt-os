#![forbid(unsafe_code)]

//! End-of-session report and per-answer training feedback. Both the UI (via `hunt-wasm`) and
//! the MCP tools render these structures; neither recomputes scores.

use serde::{Deserialize, Serialize};

use super::audit::{audit_consistency, reversal_between, ConsistencyAudit, ConsistencyFinding};
use super::corpus::{ForcedChoiceItem, ItemId, PairKind, Polarity};
use super::profile::{RoleFit, RolePreset};
use super::scoring::{
    contribution, score_principles, score_traits, ChoiceStrength, LpScore, ResponseSet, Side,
    TraitScore,
};
use super::traits::{LeadershipPrinciple, WorkTrait};
use super::{
    PercentScore, LEADERSHIP_PRINCIPLES_URL, PROVENANCE_STATEMENT, THURSTONIAN_IRT_CITATION,
};

/// One side of an item as shown in a breakdown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideBreakdown {
    pub text: String,
    pub trait_id: WorkTrait,
    pub trait_label: String,
    pub polarity: Polarity,
    pub polarity_label: String,
    pub chosen: bool,
    /// Half-point movement this answer gave the side's trait.
    pub delta: i32,
}

/// An earlier answer on the same trait pair that the current answer contradicts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictNote {
    pub earlier_item: ItemId,
    pub earlier_position: usize,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrincipleNote {
    pub principle: LeadershipPrinciple,
    pub label: String,
    pub summary: String,
}

/// Per-answer breakdown for Training mode and the post-test debrief.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemFeedback {
    pub item_id: ItemId,
    pub position: usize,
    pub choice: ChoiceStrength,
    pub choice_label: String,
    pub pair_kind: PairKind,
    pub pair_kind_label: String,
    pub pair_kind_explanation: String,
    pub strength_note: String,
    pub left: SideBreakdown,
    pub right: SideBreakdown,
    pub conflicts: Vec<ConflictNote>,
    pub negative_most_warning: Option<String>,
    pub rationale: String,
    pub coaching_tip: String,
    pub principles: Vec<PrincipleNote>,
}

fn side_breakdown(
    item: &ForcedChoiceItem,
    side: Side,
    choice: ChoiceStrength,
    delta: i32,
) -> SideBreakdown {
    let s = side.statement(item);
    SideBreakdown {
        text: s.text.clone(),
        trait_id: s.trait_id,
        trait_label: s.trait_id.label().to_owned(),
        polarity: s.polarity,
        polarity_label: s.polarity.label().to_owned(),
        chosen: choice.side() == side,
        delta,
    }
}

/// Feedback for the answer at `position` in `responses`, comparing only against answers given
/// before it (what a candidate would have seen at that moment).
pub fn item_feedback(responses: &ResponseSet<'_>, position: usize) -> Option<ItemFeedback> {
    let entries = responses.entries();
    let &(item, choice) = entries.get(position)?;
    let c = contribution(item, choice);
    let conflicts = entries[..position]
        .iter()
        .enumerate()
        .filter_map(|(i, &(prev, prev_choice))| {
            reversal_between((i, prev, prev_choice), (position, item, choice)).map(|f| {
                ConflictNote {
                    earlier_item: prev.id().clone(),
                    earlier_position: i + 1,
                    explanation: f.explanation().to_owned(),
                }
            })
        })
        .collect();
    let negative_most_warning =
        super::audit::negative_most(position, item, choice).map(|f| f.explanation().to_owned());
    let mut principles: Vec<LeadershipPrinciple> = item
        .left()
        .trait_id
        .principles()
        .iter()
        .chain(item.right().trait_id.principles())
        .copied()
        .collect();
    principles.sort();
    principles.dedup();
    Some(ItemFeedback {
        item_id: item.id().clone(),
        position: position + 1,
        choice,
        choice_label: choice.label().to_owned(),
        pair_kind: item.pair_kind(),
        pair_kind_label: item.pair_kind().label().to_owned(),
        pair_kind_explanation: item.pair_kind().explanation().to_owned(),
        strength_note: item.pair_kind().strength_note(choice).to_owned(),
        left: side_breakdown(item, Side::Left, choice, c.left_delta),
        right: side_breakdown(item, Side::Right, choice, c.right_delta),
        conflicts,
        negative_most_warning,
        rationale: item.rationale().to_owned(),
        coaching_tip: item.coaching_tip().to_owned(),
        principles: principles
            .into_iter()
            .map(|p| PrincipleNote {
                principle: p,
                label: p.label().to_owned(),
                summary: p.summary().to_owned(),
            })
            .collect(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub statement: String,
    pub leadership_principles_url: String,
    pub methodology_citation: String,
}

impl Default for Provenance {
    fn default() -> Self {
        Self {
            statement: PROVENANCE_STATEMENT.to_owned(),
            leadership_principles_url: LEADERSHIP_PRINCIPLES_URL.to_owned(),
            methodology_citation: THURSTONIAN_IRT_CITATION.to_owned(),
        }
    }
}

/// Complete end-of-session report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssessmentReport {
    pub answered: usize,
    pub traits: Vec<TraitScore>,
    pub principles: Vec<LpScore>,
    pub consistency: ConsistencyAudit,
    pub role_fit: RoleFit,
    pub debrief: Vec<ItemFeedback>,
    pub provenance: Provenance,
}

impl AssessmentReport {
    pub fn consistency_score(&self) -> PercentScore {
        self.consistency.score
    }

    pub fn trait_score(&self, t: WorkTrait) -> Option<PercentScore> {
        self.traits
            .iter()
            .find(|s| s.trait_id == t)
            .map(|s| s.score)
    }

    /// Findings that cite a given item, for the clickable debrief.
    pub fn findings_for(&self, id: &ItemId) -> Vec<&ConsistencyFinding> {
        self.consistency
            .findings
            .iter()
            .filter(|f| match f {
                ConsistencyFinding::DirectReversal { earlier, later, .. } => {
                    &earlier.item_id == id || &later.item_id == id
                }
                ConsistencyFinding::TransitivityCycle { edges, .. } => {
                    edges.iter().any(|e| e.items.contains(id))
                }
                ConsistencyFinding::NegativeMostLikeMe { citation, .. } => &citation.item_id == id,
            })
            .collect()
    }
}

pub fn build_report(responses: &ResponseSet<'_>, role: RolePreset) -> AssessmentReport {
    let traits = score_traits(responses);
    let principles = score_principles(&traits);
    let consistency = audit_consistency(responses);
    let role_fit = RoleFit::evaluate(role, &traits, consistency.score);
    let debrief = (0..responses.len())
        .filter_map(|i| item_feedback(responses, i))
        .collect();
    AssessmentReport {
        answered: responses.len(),
        traits,
        principles,
        consistency,
        role_fit,
        debrief,
        provenance: Provenance::default(),
    }
}

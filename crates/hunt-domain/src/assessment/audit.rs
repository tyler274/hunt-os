#![forbid(unsafe_code)]

//! Consistency and transitivity auditor.
//!
//! * **Direct reversals:** two answered items on the same trait pair whose answers favor
//!   opposite traits (for example choosing Ownership over Planning, then Planning over Ownership
//!   in a reworded, flipped item).
//! * **Transitivity cycles:** the net preference between each trait pair forms a directed
//!   graph; every circular triad (A > B > C > A) is reported with the items behind each edge.
//! * **Negative "Most like me":** the strongest endorsement given to an admitted weakness.
//!
//! The 0..=100 consistency score subtracts the reversal rate (up to 50 points), the circular
//! triad rate (up to 30) and the negative-Most rate (up to 20).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::corpus::{ForcedChoiceItem, ItemId, Polarity, TraitPair};
use super::scoring::{contribution, ChoiceStrength, ResponseSet};
use super::traits::WorkTrait;
use super::PercentScore;

/// Item-level evidence quoted in a finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemCitation {
    pub item_id: ItemId,
    /// 1-based position in answer order.
    pub position: usize,
    pub choice: ChoiceStrength,
    pub left_text: String,
    pub right_text: String,
    pub chosen_text: String,
    /// Trait the answer favored over the other side, when the item has a direction.
    pub favored: Option<WorkTrait>,
}

impl ItemCitation {
    fn new(position: usize, item: &ForcedChoiceItem, choice: ChoiceStrength) -> Self {
        let adv = contribution(item, choice).left_advantage();
        let favored = match adv.signum() {
            1 => Some(item.left().trait_id),
            -1 => Some(item.right().trait_id),
            _ => None,
        };
        Self {
            item_id: item.id().clone(),
            position: position + 1,
            choice,
            left_text: item.left().text.clone(),
            right_text: item.right().text.clone(),
            chosen_text: choice.side().statement(item).text.clone(),
            favored,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    Minor,
    Major,
}

/// One directed edge of a circular triad: `winner` was net-preferred over `loser`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CycleEdge {
    pub winner: WorkTrait,
    pub loser: WorkTrait,
    pub net_advantage: i32,
    pub items: Vec<ItemId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConsistencyFinding {
    DirectReversal {
        pair: TraitPair,
        severity: FindingSeverity,
        earlier: ItemCitation,
        later: ItemCitation,
        explanation: String,
    },
    TransitivityCycle {
        edges: Vec<CycleEdge>,
        explanation: String,
    },
    NegativeMostLikeMe {
        citation: ItemCitation,
        trait_id: WorkTrait,
        explanation: String,
    },
}

impl ConsistencyFinding {
    pub fn explanation(&self) -> &str {
        match self {
            Self::DirectReversal { explanation, .. }
            | Self::TransitivityCycle { explanation, .. }
            | Self::NegativeMostLikeMe { explanation, .. } => explanation,
        }
    }
}

/// How much evidence the audit had; short sessions produce few comparisons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCoverage {
    pub answered: usize,
    pub comparable_repeats: usize,
    pub reversals: usize,
    pub triads_examined: usize,
    pub cycles: usize,
    pub negative_most: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsistencyAudit {
    pub score: PercentScore,
    pub coverage: AuditCoverage,
    pub findings: Vec<ConsistencyFinding>,
    pub summary: String,
}

/// Signed preference for `pair.first()` over `pair.second()` from one answer.
fn advantage_for_first(item: &ForcedChoiceItem, choice: ChoiceStrength) -> i32 {
    let c = contribution(item, choice);
    let pair = item.trait_pair();
    c.delta_for(pair.first()) - c.delta_for(pair.second())
}

/// Detects a reversal between `prior` answers and a new answer on the same trait pair.
/// Training mode calls this per answer; the full audit calls it pairwise.
pub(crate) fn reversal_between(
    earlier: (usize, &ForcedChoiceItem, ChoiceStrength),
    later: (usize, &ForcedChoiceItem, ChoiceStrength),
) -> Option<ConsistencyFinding> {
    let pair = earlier.1.trait_pair();
    if pair != later.1.trait_pair() {
        return None;
    }
    let a = advantage_for_first(earlier.1, earlier.2);
    let b = advantage_for_first(later.1, later.2);
    if a == 0 || b == 0 || a.signum() == b.signum() {
        return None;
    }
    let severity = if earlier.2.is_most() && later.2.is_most() {
        FindingSeverity::Major
    } else {
        FindingSeverity::Minor
    };
    let first_winner = if a > 0 { pair.first() } else { pair.second() };
    let second_winner = if b > 0 { pair.first() } else { pair.second() };
    let flipped = earlier.1.left().trait_id != later.1.left().trait_id;
    let explanation = format!(
        "Q{} favored {} over {}, but Q{} favored {} over {}{}. {}",
        earlier.0 + 1,
        first_winner,
        second_winner,
        later.0 + 1,
        second_winner,
        first_winner,
        if flipped {
            " after the sides were swapped and reworded"
        } else {
            " in a reworded item"
        },
        match severity {
            FindingSeverity::Major =>
                "Both answers used 'Most like me', so the contradiction is strong.",
            FindingSeverity::Minor =>
                "At least one answer used 'More like me', so this may be a genuinely close call.",
        }
    );
    Some(ConsistencyFinding::DirectReversal {
        pair,
        severity,
        earlier: ItemCitation::new(earlier.0, earlier.1, earlier.2),
        later: ItemCitation::new(later.0, later.1, later.2),
        explanation,
    })
}

pub(crate) fn negative_most(
    position: usize,
    item: &ForcedChoiceItem,
    choice: ChoiceStrength,
) -> Option<ConsistencyFinding> {
    let chosen = choice.side().statement(item);
    if !(choice.is_most() && chosen.polarity == Polarity::Negative) {
        return None;
    }
    Some(ConsistencyFinding::NegativeMostLikeMe {
        citation: ItemCitation::new(position, item, choice),
        trait_id: chosen.trait_id,
        explanation: format!(
            "Q{} chose 'Most like me' for a negative {} statement: \"{}\". That is the strongest possible admission of a weakness; make sure it reflects a real, persistent pattern.",
            position + 1,
            chosen.trait_id,
            chosen.text
        ),
    })
}

pub fn audit_consistency(responses: &ResponseSet<'_>) -> ConsistencyAudit {
    let entries = responses.entries();
    let mut findings = Vec::new();
    let mut comparable = 0usize;

    let mut by_pair: BTreeMap<TraitPair, Vec<usize>> = BTreeMap::new();
    for (i, (item, _)) in entries.iter().enumerate() {
        by_pair.entry(item.trait_pair()).or_default().push(i);
    }
    let mut reversals = 0usize;
    let mut reversal_weight = 0usize;
    for idxs in by_pair.values() {
        for (n, &i) in idxs.iter().enumerate() {
            for &j in &idxs[n + 1..] {
                let (ii, ci) = entries[i];
                let (ij, cj) = entries[j];
                if advantage_for_first(ii, ci) != 0 && advantage_for_first(ij, cj) != 0 {
                    comparable += 1;
                }
                if let Some(f) = reversal_between((i, ii, ci), (j, ij, cj)) {
                    reversals += 1;
                    if let ConsistencyFinding::DirectReversal { severity, .. } = &f {
                        reversal_weight += match severity {
                            FindingSeverity::Major => 2,
                            FindingSeverity::Minor => 1,
                        };
                    }
                    findings.push(f);
                }
            }
        }
    }

    // Net preference graph: edge first -> second when the pair's summed advantage is positive.
    let mut net: BTreeMap<TraitPair, (i32, Vec<ItemId>)> = BTreeMap::new();
    for (item, choice) in entries {
        let adv = advantage_for_first(item, *choice);
        if adv != 0 {
            let slot = net.entry(item.trait_pair()).or_default();
            slot.0 += adv;
            slot.1.push(item.id().clone());
        }
    }
    let beats = |a: WorkTrait, b: WorkTrait| -> Option<CycleEdge> {
        let pair = TraitPair::new(a, b)?;
        let (sum, items) = net.get(&pair)?;
        let a_wins = if pair.first() == a { *sum } else { -*sum };
        (a_wins > 0).then(|| CycleEdge {
            winner: a,
            loser: b,
            net_advantage: a_wins,
            items: items.clone(),
        })
    };
    let mut triads = 0usize;
    let mut cycles = 0usize;
    let all = WorkTrait::ALL;
    for (i, &a) in all.iter().enumerate() {
        for (j, &b) in all.iter().enumerate().skip(i + 1) {
            for &c in all.iter().skip(j + 1) {
                let decided = [(a, b), (b, c), (a, c)]
                    .iter()
                    .all(|&(x, y)| beats(x, y).is_some() || beats(y, x).is_some());
                if !decided {
                    continue;
                }
                triads += 1;
                for (x, y, z) in [(a, b, c), (a, c, b)] {
                    if let (Some(e1), Some(e2), Some(e3)) = (beats(x, y), beats(y, z), beats(z, x))
                    {
                        cycles += 1;
                        let explanation = format!(
                            "Your answers rank {x} above {y}, {y} above {z}, and {z} above {x}. A consistent priority order cannot loop; revisit items {}, {} and {}.",
                            join_ids(&e1.items),
                            join_ids(&e2.items),
                            join_ids(&e3.items)
                        );
                        findings.push(ConsistencyFinding::TransitivityCycle {
                            edges: vec![e1, e2, e3],
                            explanation,
                        });
                    }
                }
            }
        }
    }

    let mut neg = 0usize;
    for (i, (item, choice)) in entries.iter().enumerate() {
        if let Some(f) = negative_most(i, item, *choice) {
            neg += 1;
            findings.push(f);
        }
    }

    let rate = |num: usize, den: usize, max: usize| -> i64 {
        (num.min(den) * max + den / 2)
            .checked_div(den)
            .and_then(|v| i64::try_from(v).ok())
            .unwrap_or(0)
    };
    let penalty = rate(reversal_weight, 2 * comparable, 50)
        + rate(cycles, triads, 30)
        + rate(neg, entries.len(), 20);
    let score = PercentScore::saturating(100 - penalty);
    let coverage = AuditCoverage {
        answered: entries.len(),
        comparable_repeats: comparable,
        reversals,
        triads_examined: triads,
        cycles,
        negative_most: neg,
    };
    let summary = if entries.is_empty() {
        "No answers yet.".to_owned()
    } else if findings.is_empty() {
        format!(
            "No contradictions across {} repeated matchups and {} decided triads.",
            comparable, triads
        )
    } else {
        format!(
            "{reversals} direct reversal(s) across {comparable} repeated matchups, {cycles} circular triad(s) across {triads} decided triads, and {neg} 'Most like me' answer(s) on negative statements."
        )
    };
    ConsistencyAudit {
        score,
        coverage,
        findings,
        summary,
    }
}

fn join_ids(ids: &[ItemId]) -> String {
    ids.iter().map(ItemId::as_str).collect::<Vec<_>>().join("/")
}

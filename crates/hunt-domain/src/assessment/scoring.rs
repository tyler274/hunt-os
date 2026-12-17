#![forbid(unsafe_code)]

//! Polarity-aware ipsative scoring.
//!
//! Each answer endorses one side with weight 2 ("Most like me") or 1 ("More like me") and
//! rejects the other side with the same weight. A side's trait moves by
//! `sign × weight × key(polarity)` half-points, where `sign` is +1 when chosen and -1 when
//! rejected and `key` is +2 for positive, +1 for hedged and -2 for negative statements. A
//! "Most like me" on a positive statement is therefore +2 points and rejecting it is -2;
//! hedges move half as far; endorsing a negative statement lowers its trait and rejecting one
//! raises it. Trait totals are normalized against the largest swing the answered items allow.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::corpus::{Corpus, ForcedChoiceItem, ItemId, Statement};
use super::traits::{LeadershipPrinciple, WorkTrait};
use super::{AssessmentError, PercentScore};

/// Which statement of a pair an answer favors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    pub fn statement(self, item: &ForcedChoiceItem) -> &Statement {
        match self {
            Self::Left => item.left(),
            Self::Right => item.right(),
        }
    }
}

/// The four-point forced-choice answer scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceStrength {
    MostLikeLeft,
    MoreLikeLeft,
    MoreLikeRight,
    MostLikeRight,
}

impl ChoiceStrength {
    pub const ALL: [Self; 4] = [
        Self::MostLikeLeft,
        Self::MoreLikeLeft,
        Self::MoreLikeRight,
        Self::MostLikeRight,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MostLikeLeft => "most_like_left",
            Self::MoreLikeLeft => "more_like_left",
            Self::MoreLikeRight => "more_like_right",
            Self::MostLikeRight => "most_like_right",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, AssessmentError> {
        Self::ALL
            .into_iter()
            .find(|c| c.as_str() == raw.trim())
            .ok_or_else(|| AssessmentError::UnknownValue {
                kind: "choice strength",
                value: raw.to_owned(),
            })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MostLikeLeft => "Most like me (left)",
            Self::MoreLikeLeft => "More like me (left)",
            Self::MoreLikeRight => "More like me (right)",
            Self::MostLikeRight => "Most like me (right)",
        }
    }

    pub fn side(self) -> Side {
        match self {
            Self::MostLikeLeft | Self::MoreLikeLeft => Side::Left,
            Self::MoreLikeRight | Self::MostLikeRight => Side::Right,
        }
    }

    /// 2 for "Most like me", 1 for "More like me".
    pub fn weight(self) -> i32 {
        match self {
            Self::MostLikeLeft | Self::MostLikeRight => 2,
            Self::MoreLikeLeft | Self::MoreLikeRight => 1,
        }
    }

    pub fn is_most(self) -> bool {
        self.weight() == 2
    }

    pub fn preference(self) -> Preference {
        Preference {
            side: self.side(),
            weight: self.weight(),
        }
    }
}

/// Decomposed view of a [`ChoiceStrength`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preference {
    pub side: Side,
    pub weight: i32,
}

/// One answered item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemResponse {
    pub item_id: ItemId,
    pub choice: ChoiceStrength,
}

/// Answers in the order they were given. Construction guarantees every item exists in the
/// corpus and is answered once, so scoring and auditing never re-validate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseSet<'c> {
    corpus: &'c Corpus,
    entries: Vec<(&'c ForcedChoiceItem, ChoiceStrength)>,
}

impl<'c> ResponseSet<'c> {
    pub fn new(corpus: &'c Corpus, responses: &[ItemResponse]) -> Result<Self, AssessmentError> {
        let mut seen = BTreeSet::new();
        let mut entries = Vec::with_capacity(responses.len());
        for r in responses {
            if !seen.insert(&r.item_id) {
                return Err(AssessmentError::DuplicateResponse(r.item_id.to_string()));
            }
            entries.push((corpus.get(&r.item_id)?, r.choice));
        }
        Ok(Self { corpus, entries })
    }

    pub fn corpus(&self) -> &'c Corpus {
        self.corpus
    }

    pub fn entries(&self) -> &[(&'c ForcedChoiceItem, ChoiceStrength)] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Position of an item in answer order.
    pub fn position(&self, id: &ItemId) -> Option<usize> {
        self.entries.iter().position(|(item, _)| item.id() == id)
    }
}

/// Per-side trait movement for one answer, in half-points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemContribution {
    pub left_trait: WorkTrait,
    pub left_delta: i32,
    pub right_trait: WorkTrait,
    pub right_delta: i32,
}

impl ItemContribution {
    /// Half-points by which the answer favored the left trait over the right one. Zero for
    /// positive-vs-negative items, which move both traits the same way.
    pub fn left_advantage(&self) -> i32 {
        self.left_delta - self.right_delta
    }

    pub fn delta_for(&self, t: WorkTrait) -> i32 {
        if self.left_trait == t {
            self.left_delta
        } else if self.right_trait == t {
            self.right_delta
        } else {
            0
        }
    }
}

/// The one scoring rule: chosen side `+weight × key`, rejected side `-weight × key`.
pub fn contribution(item: &ForcedChoiceItem, choice: ChoiceStrength) -> ItemContribution {
    let Preference { side, weight } = choice.preference();
    let signed = |s: Side| {
        let sign = if s == side { 1 } else { -1 };
        sign * weight * s.statement(item).polarity.key()
    };
    ItemContribution {
        left_trait: item.left().trait_id,
        left_delta: signed(Side::Left),
        right_trait: item.right().trait_id,
        right_delta: signed(Side::Right),
    }
}

/// Normalized score for one trait.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraitScore {
    pub trait_id: WorkTrait,
    pub label: String,
    pub score: PercentScore,
    /// Net half-points earned.
    pub raw: i32,
    /// Largest possible absolute half-points from the answered items.
    pub max_swing: i32,
    pub appearances: usize,
}

/// Leadership Principle cluster score: the mean of its mapped trait scores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LpScore {
    pub principle: LeadershipPrinciple,
    pub label: String,
    pub summary: String,
    pub score: PercentScore,
    pub traits: Vec<WorkTrait>,
}

/// Scores every trait. Traits that never appeared sit at the 50 midpoint with zero swing.
pub fn score_traits(responses: &ResponseSet<'_>) -> Vec<TraitScore> {
    let mut raw: BTreeMap<WorkTrait, (i32, i32, usize)> = BTreeMap::new();
    for (item, choice) in responses.entries() {
        let c = contribution(item, *choice);
        for (s, delta) in [(item.left(), c.left_delta), (item.right(), c.right_delta)] {
            let entry = raw.entry(s.trait_id).or_default();
            entry.0 += delta;
            entry.1 += 2 * s.polarity.key().abs();
            entry.2 += 1;
        }
    }
    WorkTrait::ALL
        .into_iter()
        .map(|t| {
            let (net, max, n) = raw.get(&t).copied().unwrap_or_default();
            TraitScore {
                trait_id: t,
                label: t.label().to_owned(),
                score: PercentScore::from_ratio(i64::from(net + max), i64::from(2 * max)),
                raw: net,
                max_swing: max,
                appearances: n,
            }
        })
        .collect()
}

/// Aggregates trait scores into Leadership Principle clusters.
pub fn score_principles(traits: &[TraitScore]) -> Vec<LpScore> {
    LeadershipPrinciple::ALL
        .into_iter()
        .filter_map(|lp| {
            let members = lp.traits();
            let scored: Vec<i64> = traits
                .iter()
                .filter(|s| members.contains(&s.trait_id) && s.appearances > 0)
                .map(|s| i64::from(s.score.value()))
                .collect();
            if scored.is_empty() {
                return None;
            }
            let n = i64::try_from(scored.len()).unwrap_or(1);
            let sum: i64 = scored.iter().sum();
            Some(LpScore {
                principle: lp,
                label: lp.label().to_owned(),
                summary: lp.summary().to_owned(),
                score: PercentScore::saturating((sum + n / 2) / n),
                traits: members,
            })
        })
        .collect()
}

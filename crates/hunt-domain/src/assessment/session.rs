#![forbid(unsafe_code)]

//! Deterministic session generation from a caller-supplied seed (no OS entropy, WASM-safe).
//!
//! Items are drawn by trait pair: the generator repeatedly takes the trait pair whose two
//! traits have appeared least so far (ties broken by the seeded shuffle) and adds every
//! matching item for that pair. Repeated, flipped matchups therefore land in the same session,
//! which is what lets the auditor detect reversals even in a short drill.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::corpus::{Corpus, ForcedChoiceItem, ItemId, TraitPair};
use super::scoring::TraitScore;
use super::traits::WorkTrait;
use super::AssessmentError;

token_newtype!(
    /// Validated practice-session identifier (`[A-Za-z0-9_-]+`).
    SessionId,
    "session id"
);

/// Whether coaching is shown while answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    /// No hints until the end-of-test dashboard, like the real assessment.
    ExamSimulation,
    /// Per-answer breakdown and conflict warnings.
    Training,
}

impl SessionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExamSimulation => "exam_simulation",
            Self::Training => "training",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, AssessmentError> {
        match raw.trim() {
            "exam_simulation" | "exam" => Ok(Self::ExamSimulation),
            "training" | "coach" => Ok(Self::Training),
            other => Err(AssessmentError::UnknownValue {
                kind: "session mode",
                value: other.to_owned(),
            }),
        }
    }
}

/// Session archetypes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "preset", rename_all = "snake_case")]
pub enum SessionPreset {
    QuickDrill,
    FullSimulation,
    /// Concentrates on the listed traits (typically the lowest prior scores).
    WeakTraitFocus {
        traits: Vec<WorkTrait>,
    },
    /// Positive-vs-positive and negative-vs-negative items only.
    TrickyPairsOnly,
}

impl SessionPreset {
    pub const QUICK_DRILL_ITEMS: usize = 15;
    pub const FULL_SIMULATION_ITEMS: usize = 50;
    pub const WEAK_TRAIT_FOCUS_ITEMS: usize = 20;
    pub const TRICKY_PAIRS_ITEMS: usize = 20;

    pub fn name(&self) -> &'static str {
        match self {
            Self::QuickDrill => "quick_drill",
            Self::FullSimulation => "full_simulation",
            Self::WeakTraitFocus { .. } => "weak_trait_focus",
            Self::TrickyPairsOnly => "tricky_pairs_only",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::QuickDrill => "Quick Drill",
            Self::FullSimulation => "Full Simulation",
            Self::WeakTraitFocus { .. } => "Weak-Trait Focus",
            Self::TrickyPairsOnly => "Tricky Pairs Only",
        }
    }

    pub fn item_count(&self) -> usize {
        match self {
            Self::QuickDrill => Self::QUICK_DRILL_ITEMS,
            Self::FullSimulation => Self::FULL_SIMULATION_ITEMS,
            Self::WeakTraitFocus { .. } => Self::WEAK_TRAIT_FOCUS_ITEMS,
            Self::TrickyPairsOnly => Self::TRICKY_PAIRS_ITEMS,
        }
    }

    /// Parses a preset name. Weak-trait focus takes explicit traits, or derives the three
    /// weakest from `prior` scores.
    pub fn parse(
        raw: &str,
        focus: &[WorkTrait],
        prior: Option<&[TraitScore]>,
    ) -> Result<Self, AssessmentError> {
        match raw.trim() {
            "quick_drill" => Ok(Self::QuickDrill),
            "full_simulation" => Ok(Self::FullSimulation),
            "tricky_pairs_only" => Ok(Self::TrickyPairsOnly),
            "weak_trait_focus" => {
                let traits = if focus.is_empty() {
                    prior.map(|s| weakest_traits(s, 3)).unwrap_or_default()
                } else {
                    focus.to_vec()
                };
                if traits.is_empty() {
                    return Err(AssessmentError::MissingFocusTraits);
                }
                Ok(Self::WeakTraitFocus { traits })
            }
            other => Err(AssessmentError::UnknownValue {
                kind: "session preset",
                value: other.to_owned(),
            }),
        }
    }

    fn admits(&self, item: &ForcedChoiceItem) -> bool {
        match self {
            Self::QuickDrill | Self::FullSimulation => true,
            Self::TrickyPairsOnly => item.pair_kind().is_tricky(),
            Self::WeakTraitFocus { traits } => traits.iter().any(|t| item.involves(*t)),
        }
    }
}

impl fmt::Display for SessionPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Lowest-scoring traits that were actually measured, weakest first.
pub fn weakest_traits(scores: &[TraitScore], n: usize) -> Vec<WorkTrait> {
    let mut measured: Vec<&TraitScore> = scores.iter().filter(|s| s.appearances > 0).collect();
    measured.sort_by_key(|s| (s.score, s.trait_id));
    measured.into_iter().take(n).map(|s| s.trait_id).collect()
}

/// A generated session: which items, in which order, under which preset and mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPlan {
    pub preset: SessionPreset,
    pub mode: SessionMode,
    pub seed: u64,
    pub item_ids: Vec<ItemId>,
}

/// SplitMix64: tiny, deterministic and identical on every target.
#[derive(Debug, Clone)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        let n64 = u64::try_from(n).unwrap_or(u64::MAX).max(1);
        usize::try_from(self.next() % n64).unwrap_or(0)
    }

    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i + 1);
            v.swap(i, j);
        }
    }
}

pub fn generate_session(
    corpus: &Corpus,
    preset: SessionPreset,
    mode: SessionMode,
    seed: u64,
) -> Result<SessionPlan, AssessmentError> {
    let needed = preset.item_count();
    let mut groups: BTreeMap<TraitPair, Vec<&ForcedChoiceItem>> = BTreeMap::new();
    for item in corpus.items().iter().filter(|i| preset.admits(i)) {
        groups.entry(item.trait_pair()).or_default().push(item);
    }
    let available: usize = groups.values().map(Vec::len).sum();
    if available < needed {
        return Err(AssessmentError::NotEnoughItems {
            preset: preset.name(),
            needed,
            available,
        });
    }

    let mut rng = SplitMix64(seed);
    let mut pairs: Vec<(TraitPair, Vec<&ForcedChoiceItem>)> = groups.into_iter().collect();
    rng.shuffle(&mut pairs);
    for (_, items) in &mut pairs {
        rng.shuffle(items);
    }
    let focus: &[WorkTrait] = match &preset {
        SessionPreset::WeakTraitFocus { traits } => traits,
        _ => &[],
    };

    let mut usage: BTreeMap<WorkTrait, usize> = BTreeMap::new();
    let mut chosen: Vec<&ForcedChoiceItem> = Vec::with_capacity(needed);
    while chosen.len() < needed && !pairs.is_empty() {
        let cost = |p: &TraitPair| {
            let u = usage.get(&p.first()).copied().unwrap_or(0)
                + usage.get(&p.second()).copied().unwrap_or(0);
            // Pairs touching two focus traits are preferred; spread usage otherwise.
            let focus_bonus = focus.iter().filter(|t| p.contains(**t)).count();
            (u, std::cmp::Reverse(focus_bonus))
        };
        let best = pairs
            .iter()
            .enumerate()
            .min_by_key(|(i, (p, _))| (cost(p), *i))
            .map_or(0, |(i, _)| i);
        let (pair, items) = pairs.remove(best);
        for item in items {
            if chosen.len() == needed {
                break;
            }
            *usage.entry(pair.first()).or_default() += 1;
            *usage.entry(pair.second()).or_default() += 1;
            chosen.push(item);
        }
    }
    rng.shuffle(&mut chosen);

    Ok(SessionPlan {
        preset,
        mode,
        seed,
        item_ids: spread_repeats(chosen)
            .into_iter()
            .map(|i| i.id().clone())
            .collect(),
    })
}

/// Reorders so a repeated matchup is never answered back to back when avoidable: each step
/// takes the first remaining item whose trait pair differs from the previous one.
fn spread_repeats(mut pending: Vec<&ForcedChoiceItem>) -> Vec<&ForcedChoiceItem> {
    let mut out: Vec<&ForcedChoiceItem> = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let last = out.last().map(|i| i.trait_pair());
        let pick = pending
            .iter()
            .position(|i| Some(i.trait_pair()) != last)
            .unwrap_or(0);
        out.push(pending.remove(pick));
    }
    out
}

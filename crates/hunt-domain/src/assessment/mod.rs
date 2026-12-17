#![forbid(unsafe_code)]

//! Work Style Assessment (WSA) practice engine: an original forced-choice corpus, deterministic
//! session generation, polarity-aware ipsative scoring, a consistency and transitivity auditor,
//! and role-fit coaching.
//!
//! The format follows public descriptions of Amazon's Work Style Assessment (pairs of
//! statements answered on a four-point "Most like me / More like me" scale) and forced-choice
//! psychometrics. Every statement is original practice content, not official test material.
//! The module is pure and WASM-safe: no I/O, no clock, no OS entropy.

/// Declares a validated lowercase identifier newtype backed by [`validate_token`].
macro_rules! token_newtype {
    ($(#[$meta:meta])* $name:ident, $kind:literal) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash,
            serde::Serialize, serde::Deserialize,
        )]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn parse(raw: &str) -> Result<Self, $crate::assessment::AssessmentError> {
                $crate::assessment::validate_token($kind, raw).map(Self)
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = $crate::assessment::AssessmentError;
            fn try_from(raw: String) -> Result<Self, Self::Error> {
                Self::parse(&raw)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

pub mod audit;
pub mod corpus;
mod corpus_data;
pub mod profile;
pub mod report;
pub mod scoring;
pub mod session;
pub mod traits;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use audit::{
    audit_consistency, AuditCoverage, ConsistencyAudit, ConsistencyFinding, CycleEdge,
    FindingSeverity, ItemCitation,
};
pub use corpus::{
    Corpus, CorpusStats, ForcedChoiceItem, ItemId, PairKind, Polarity, Statement, StatementId,
    TraitPair,
};
pub use profile::{
    CoachingRecommendation, GapStatus, RecommendationPriority, RoleFit, RolePreset, TargetBand,
    TraitGap,
};
pub use report::{
    build_report, item_feedback, AssessmentReport, ConflictNote, ItemFeedback, PrincipleNote,
    Provenance, SideBreakdown,
};
pub use scoring::{
    contribution, score_principles, score_traits, ChoiceStrength, ItemContribution, ItemResponse,
    LpScore, Preference, ResponseSet, Side, TraitScore,
};
pub use session::{
    generate_session, weakest_traits, SessionId, SessionMode, SessionPlan, SessionPreset,
};
pub use traits::{LeadershipPrinciple, WorkTrait};

/// Public page listing Amazon's Leadership Principles, cited for every trait mapping.
pub const LEADERSHIP_PRINCIPLES_URL: &str =
    "https://www.amazon.jobs/content/en/our-workplace/leadership-principles";

/// Methodology reference for forced-choice (ipsative) item design and its scoring trade-offs.
pub const THURSTONIAN_IRT_CITATION: &str = "Brown, A., & Maydeu-Olivares, A. (2011). Item response modeling of forced-choice questionnaires. Educational and Psychological Measurement, 71(3), 460-502.";

/// Provenance statement shown with every report and in the candidate guide.
pub const PROVENANCE_STATEMENT: &str = "Practice simulator modeled on the public format of Amazon's Work Style Assessment and on forced-choice (ipsative) psychometrics. All statements are original practice items written for HuntOS; they are not official Amazon test content, and scores here do not predict any employer's decision.";

/// Typed failures for corpus construction, sessions, scoring and role targets.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AssessmentError {
    #[error("{kind} must not be empty")]
    Empty { kind: &'static str },
    #[error("{kind} contains invalid characters: {value:?}")]
    InvalidIdentifier { kind: &'static str, value: String },
    #[error("unknown {kind}: {value:?}")]
    UnknownValue { kind: &'static str, value: String },
    #[error("item {item} pairs two statements of the same trait ({trait_id})")]
    SameTraitOnBothSides { item: String, trait_id: WorkTrait },
    #[error("item {item} pairs {left:?} with {right:?}; only positive-vs-negative, positive-vs-neutral, positive-vs-positive and negative-vs-negative are valid")]
    InvalidPolarityPairing {
        item: String,
        left: Polarity,
        right: Polarity,
    },
    #[error("duplicate {kind} id: {id}")]
    DuplicateId { kind: &'static str, id: String },
    #[error("unknown item id: {0}")]
    UnknownItem(String),
    #[error("item {0} is not part of this session")]
    ItemNotInSession(String),
    #[error("item {0} was answered more than once; keep one response per item")]
    DuplicateResponse(String),
    #[error("score {0} is outside 0..=100")]
    ScoreOutOfRange(i64),
    #[error("target band min {min} exceeds max {max}")]
    InvalidBand { min: u8, max: u8 },
    #[error("weak-trait focus needs prior trait scores or an explicit trait list")]
    MissingFocusTraits,
    #[error("preset {preset} needs {needed} items but only {available} match its filter")]
    NotEnoughItems {
        preset: &'static str,
        needed: usize,
        available: usize,
    },
}

/// A normalized 0..=100 score. Construction validates the range, including on deserialize.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "u8")]
pub struct PercentScore(u8);

impl PercentScore {
    pub const MIN: Self = Self(0);
    pub const MAX: Self = Self(100);

    pub fn new(value: i64) -> Result<Self, AssessmentError> {
        u8::try_from(value)
            .ok()
            .filter(|v| *v <= 100)
            .map(Self)
            .ok_or(AssessmentError::ScoreOutOfRange(value))
    }

    /// Rounds `numerator / denominator * 100` into range; a zero denominator yields the midpoint.
    pub(crate) fn from_ratio(numerator: i64, denominator: i64) -> Self {
        if denominator <= 0 {
            return Self(50);
        }
        let scaled = (numerator.clamp(0, denominator) * 200 + denominator) / (2 * denominator);
        Self(u8::try_from(scaled).unwrap_or(100).min(100))
    }

    /// Clamps any integer into 0..=100.
    pub(crate) fn saturating(value: i64) -> Self {
        Self(u8::try_from(value.clamp(0, 100)).unwrap_or(100))
    }

    pub fn value(self) -> u8 {
        self.0
    }
}

impl TryFrom<i64> for PercentScore {
    type Error = AssessmentError;
    fn try_from(value: i64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<PercentScore> for u8 {
    fn from(score: PercentScore) -> Self {
        score.0
    }
}

impl std::fmt::Display for PercentScore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

pub(crate) fn validate_token(kind: &'static str, raw: &str) -> Result<String, AssessmentError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AssessmentError::Empty { kind });
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(AssessmentError::InvalidIdentifier {
            kind,
            value: trimmed.to_owned(),
        });
    }
    Ok(trimmed.to_ascii_lowercase())
}

#[cfg(test)]
mod tests;

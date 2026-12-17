#![forbid(unsafe_code)]

//! Forced-choice corpus schema and the built-in original practice corpus.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::corpus_data::{ITEMS, STATEMENTS};
use super::scoring::ChoiceStrength;
use super::traits::WorkTrait;
use super::AssessmentError;

/// How a statement keys its trait. Hedged statements are true for almost everyone and carry
/// half the weight of a confident statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Polarity {
    Positive,
    NeutralHedged,
    Negative,
}

impl Polarity {
    pub const ALL: [Self; 3] = [Self::Positive, Self::NeutralHedged, Self::Negative];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Positive => "positive",
            Self::NeutralHedged => "neutral_hedged",
            Self::Negative => "negative",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Positive => "Positive",
            Self::NeutralHedged => "Neutral / hedged",
            Self::Negative => "Negative",
        }
    }

    /// Points per unit of endorsement, in half-steps: positive +2, hedged +1, negative -2.
    pub fn key(self) -> i32 {
        match self {
            Self::Positive => 2,
            Self::NeutralHedged => 1,
            Self::Negative => -2,
        }
    }
}

token_newtype!(
    /// Validated statement identifier (`[a-z0-9_-]+`).
    StatementId,
    "statement id"
);
token_newtype!(
    /// Validated forced-choice item identifier (`[a-z0-9_-]+`).
    ItemId,
    "item id"
);

/// One self-description shown on either side of a forced-choice item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Statement {
    pub id: StatementId,
    pub text: String,
    pub trait_id: WorkTrait,
    pub polarity: Polarity,
}

/// The four valid item archetypes. Hedged-vs-hedged and anything-vs-negative other than a
/// positive or a second negative are not part of the format and cannot be constructed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairKind {
    PositiveVsNegative,
    PositiveVsNeutral,
    PositiveVsPositive,
    NegativeVsNegative,
}

impl PairKind {
    pub const ALL: [Self; 4] = [
        Self::PositiveVsNegative,
        Self::PositiveVsNeutral,
        Self::PositiveVsPositive,
        Self::NegativeVsNegative,
    ];

    /// Derives the archetype from side polarities; order does not matter.
    pub fn classify(left: Polarity, right: Polarity) -> Option<Self> {
        use Polarity::{Negative as N, NeutralHedged as H, Positive as P};
        match (left, right) {
            (P, N) | (N, P) => Some(Self::PositiveVsNegative),
            (P, H) | (H, P) => Some(Self::PositiveVsNeutral),
            (P, P) => Some(Self::PositiveVsPositive),
            (N, N) => Some(Self::NegativeVsNegative),
            (H, H) | (H, N) | (N, H) => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PositiveVsNegative => "positive_vs_negative",
            Self::PositiveVsNeutral => "positive_vs_neutral",
            Self::PositiveVsPositive => "positive_vs_positive",
            Self::NegativeVsNegative => "negative_vs_negative",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PositiveVsNegative => "Positive vs negative",
            Self::PositiveVsNeutral => "Positive vs hedged",
            Self::PositiveVsPositive => "Positive vs positive (tricky)",
            Self::NegativeVsNegative => "Negative vs negative (tricky)",
        }
    }

    /// Tricky archetypes force a trade-off between two equally (un)desirable statements.
    pub fn is_tricky(self) -> bool {
        matches!(self, Self::PositiveVsPositive | Self::NegativeVsNegative)
    }

    /// Plain-English explanation of what the archetype measures.
    pub fn explanation(self) -> &'static str {
        match self {
            Self::PositiveVsNegative => "One side is a strength and the other admits a weakness. Choosing the weakness lowers both traits, so this archetype mainly checks that you do not over-endorse negative statements.",
            Self::PositiveVsNeutral => "A confident strength faces a hedged statement that is true for almost everyone. The hedge earns only half credit, while rejecting the confident side costs it full credit.",
            Self::PositiveVsPositive => "Both sides are desirable, so any answer is a trade-off: the chosen trait rises and the other falls. Across the test these choices define your priority order.",
            Self::NegativeVsNegative => "Both sides admit a weakness. The one you call more like you lowers its trait and the one you reject is credited, revealing which weakness you consider smaller.",
        }
    }

    /// Why "Most" versus "More" matters for this archetype and the chosen strength.
    pub fn strength_note(self, choice: ChoiceStrength) -> &'static str {
        match (self, choice.weight()) {
            (Self::PositiveVsPositive, 2) => "'Most like me' on a positive-vs-positive pair moves both traits two steps apart. Use it only when the priority is clear and you would answer the same way next time.",
            (Self::PositiveVsPositive, _) => "'More like me' marks a close call: each trait moves one step, which keeps the trade-off small and is easier to answer consistently.",
            (Self::NegativeVsNegative, 2) => "'Most like me' on a negative statement is a strong admission. It costs that trait two steps and is flagged by the auditor; reserve it for weaknesses you would name in an interview.",
            (Self::NegativeVsNegative, _) => "'More like me' admits the weakness mildly. When both negatives feel distant, the softer answer limits the cost to either trait.",
            (Self::PositiveVsNeutral, 2) => "'Most like me' widens the gap between a confident statement and a hedge. Choose it for the confident side only when it is consistently true of you.",
            (Self::PositiveVsNeutral, _) => "'More like me' keeps the difference modest. Hedges score half credit, so a mild preference for them still trims the confident trait.",
            (Self::PositiveVsNegative, 2) => "'Most like me' on the strength is expected when it is true. 'Most like me' on the weakness is a strong, flagged admission.",
            (Self::PositiveVsNegative, _) => "'More like me' signals that both statements are somewhat true of you. It is a moderate signal either way.",
        }
    }
}

impl fmt::Display for PairKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// An unordered pair of two distinct traits, stored in canonical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TraitPair {
    first: WorkTrait,
    second: WorkTrait,
}

impl TraitPair {
    pub fn new(a: WorkTrait, b: WorkTrait) -> Option<Self> {
        match a.cmp(&b) {
            std::cmp::Ordering::Less => Some(Self {
                first: a,
                second: b,
            }),
            std::cmp::Ordering::Greater => Some(Self {
                first: b,
                second: a,
            }),
            std::cmp::Ordering::Equal => None,
        }
    }

    pub fn first(self) -> WorkTrait {
        self.first
    }

    pub fn second(self) -> WorkTrait {
        self.second
    }

    pub fn contains(self, t: WorkTrait) -> bool {
        self.first == t || self.second == t
    }

    pub fn all() -> Vec<Self> {
        let mut out = Vec::with_capacity(45);
        for (i, a) in WorkTrait::ALL.into_iter().enumerate() {
            for b in WorkTrait::ALL.into_iter().skip(i + 1) {
                out.extend(Self::new(a, b));
            }
        }
        out
    }
}

/// A validated forced-choice item: two statements of different traits whose polarities form
/// one of the four [`PairKind`] archetypes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawItem")]
pub struct ForcedChoiceItem {
    id: ItemId,
    left: Statement,
    right: Statement,
    pair_kind: PairKind,
    rationale: String,
    coaching_tip: String,
}

#[derive(Deserialize)]
struct RawItem {
    id: ItemId,
    left: Statement,
    right: Statement,
    pair_kind: Option<PairKind>,
    rationale: String,
    coaching_tip: String,
}

impl TryFrom<RawItem> for ForcedChoiceItem {
    type Error = AssessmentError;
    fn try_from(raw: RawItem) -> Result<Self, Self::Error> {
        let item = Self::new(raw.id, raw.left, raw.right, raw.rationale, raw.coaching_tip)?;
        match raw.pair_kind {
            Some(kind) if kind != item.pair_kind => Err(AssessmentError::InvalidPolarityPairing {
                item: item.id.to_string(),
                left: item.left.polarity,
                right: item.right.polarity,
            }),
            _ => Ok(item),
        }
    }
}

impl ForcedChoiceItem {
    /// Validates trait distinctness and derives the pair kind from the two polarities.
    pub fn new(
        id: ItemId,
        left: Statement,
        right: Statement,
        rationale: String,
        coaching_tip: String,
    ) -> Result<Self, AssessmentError> {
        if left.trait_id == right.trait_id {
            return Err(AssessmentError::SameTraitOnBothSides {
                item: id.to_string(),
                trait_id: left.trait_id,
            });
        }
        let pair_kind = PairKind::classify(left.polarity, right.polarity).ok_or_else(|| {
            AssessmentError::InvalidPolarityPairing {
                item: id.to_string(),
                left: left.polarity,
                right: right.polarity,
            }
        })?;
        for (kind, text) in [
            ("left statement text", &left.text),
            ("right statement text", &right.text),
            ("rationale", &rationale),
            ("coaching tip", &coaching_tip),
        ] {
            if text.trim().is_empty() {
                return Err(AssessmentError::Empty { kind });
            }
        }
        Ok(Self {
            id,
            left,
            right,
            pair_kind,
            rationale,
            coaching_tip,
        })
    }

    pub fn id(&self) -> &ItemId {
        &self.id
    }

    pub fn left(&self) -> &Statement {
        &self.left
    }

    pub fn right(&self) -> &Statement {
        &self.right
    }

    pub fn pair_kind(&self) -> PairKind {
        self.pair_kind
    }

    pub fn rationale(&self) -> &str {
        &self.rationale
    }

    pub fn coaching_tip(&self) -> &str {
        &self.coaching_tip
    }

    pub fn trait_pair(&self) -> TraitPair {
        TraitPair::new(self.left.trait_id, self.right.trait_id)
            .unwrap_or_else(|| unreachable!("constructor rejects same-trait items"))
    }

    pub fn involves(&self, t: WorkTrait) -> bool {
        self.left.trait_id == t || self.right.trait_id == t
    }
}

/// Coverage statistics reported by [`Corpus::stats`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorpusStats {
    pub items: usize,
    pub statements: usize,
    pub appearances_per_trait: BTreeMap<WorkTrait, usize>,
    pub statements_per_trait: BTreeMap<WorkTrait, usize>,
    pub pair_kinds: BTreeMap<PairKind, usize>,
    pub trait_pairs_covered: usize,
    pub trait_pairs_repeated: usize,
    pub trait_pairs_flipped: usize,
}

/// A validated item bank with unique item and statement identifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Corpus {
    items: Vec<ForcedChoiceItem>,
    index: BTreeMap<ItemId, usize>,
}

impl Corpus {
    /// Validates identifier uniqueness and that a statement id always names the same statement.
    pub fn from_items(items: Vec<ForcedChoiceItem>) -> Result<Self, AssessmentError> {
        let mut index = BTreeMap::new();
        let mut statements: BTreeMap<&StatementId, &Statement> = BTreeMap::new();
        for (i, item) in items.iter().enumerate() {
            if index.insert(item.id.clone(), i).is_some() {
                return Err(AssessmentError::DuplicateId {
                    kind: "item",
                    id: item.id.to_string(),
                });
            }
            for s in [&item.left, &item.right] {
                if let Some(prev) = statements.insert(&s.id, s) {
                    if prev != s {
                        return Err(AssessmentError::DuplicateId {
                            kind: "statement",
                            id: s.id.to_string(),
                        });
                    }
                }
            }
        }
        Ok(Self { items, index })
    }

    /// The built-in original practice corpus, validated once per process.
    pub fn builtin() -> &'static Corpus {
        static CORPUS: OnceLock<Corpus> = OnceLock::new();
        CORPUS.get_or_init(|| {
            build_builtin().unwrap_or_else(|err| panic!("built-in WSA corpus is invalid: {err}"))
        })
    }

    pub fn items(&self) -> &[ForcedChoiceItem] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, id: &ItemId) -> Result<&ForcedChoiceItem, AssessmentError> {
        self.index
            .get(id)
            .map(|&i| &self.items[i])
            .ok_or_else(|| AssessmentError::UnknownItem(id.to_string()))
    }

    /// All distinct statements, ordered by id.
    pub fn statements(&self) -> Vec<&Statement> {
        let mut map: BTreeMap<&StatementId, &Statement> = BTreeMap::new();
        for item in &self.items {
            map.insert(&item.left.id, &item.left);
            map.insert(&item.right.id, &item.right);
        }
        map.into_values().collect()
    }

    pub fn stats(&self) -> CorpusStats {
        let mut appearances: BTreeMap<WorkTrait, usize> =
            WorkTrait::ALL.into_iter().map(|t| (t, 0)).collect();
        let mut pair_kinds: BTreeMap<PairKind, usize> =
            PairKind::ALL.into_iter().map(|k| (k, 0)).collect();
        let mut orientations: BTreeMap<TraitPair, BTreeSet<WorkTrait>> = BTreeMap::new();
        let mut per_pair: BTreeMap<TraitPair, usize> = BTreeMap::new();
        for item in &self.items {
            for s in [&item.left, &item.right] {
                *appearances.entry(s.trait_id).or_default() += 1;
            }
            *pair_kinds.entry(item.pair_kind).or_default() += 1;
            let pair = item.trait_pair();
            *per_pair.entry(pair).or_default() += 1;
            orientations
                .entry(pair)
                .or_default()
                .insert(item.left.trait_id);
        }
        let statements = self.statements();
        let mut statements_per_trait: BTreeMap<WorkTrait, usize> =
            WorkTrait::ALL.into_iter().map(|t| (t, 0)).collect();
        for s in &statements {
            *statements_per_trait.entry(s.trait_id).or_default() += 1;
        }
        CorpusStats {
            items: self.items.len(),
            statements: statements.len(),
            appearances_per_trait: appearances,
            statements_per_trait,
            pair_kinds,
            trait_pairs_covered: per_pair.len(),
            trait_pairs_repeated: per_pair.values().filter(|&&n| n >= 2).count(),
            trait_pairs_flipped: orientations.values().filter(|s| s.len() == 2).count(),
        }
    }
}

fn rationale_for(kind: PairKind, left: WorkTrait, right: WorkTrait) -> String {
    let (l, r) = (left.label(), right.label());
    match kind {
        PairKind::PositiveVsNegative => format!(
            "A strength faces an admitted weakness ({l} on the left, {r} on the right). Endorsing the weakness lowers both traits; the item mainly checks that negative statements are not over-endorsed."
        ),
        PairKind::PositiveVsNeutral => format!(
            "A confident statement faces a hedge ({l} on the left, {r} on the right). The hedge earns half credit, while rejecting the confident statement costs its trait full credit."
        ),
        PairKind::PositiveVsPositive => format!(
            "A true trade-off between two strengths: {l} versus {r}. Whichever you choose, the other trait loses ground; repeated matchups check that the priority is stable."
        ),
        PairKind::NegativeVsNegative => format!(
            "Two admitted weaknesses: {l} versus {r}. The one you call more like you lowers its trait and the rejected one is credited."
        ),
    }
}

fn coaching_tip_for(kind: PairKind) -> &'static str {
    match kind {
        PairKind::PositiveVsNegative => "Pick the strength when it is genuinely true of you. If the weakness really fits better, say so with 'More like me' and plan how you would discuss it honestly.",
        PairKind::PositiveVsNeutral => "Hedges are true for almost everyone. Prefer them only when the confident statement would overstate how you actually behave.",
        PairKind::PositiveVsPositive => "Ask which behavior you fall back on under time pressure. Use 'Most like me' only for a clear, stable priority.",
        PairKind::NegativeVsNegative => "Choose the weakness that is closer to the truth. 'More like me' limits the cost when both feel equally distant.",
    }
}

fn build_builtin() -> Result<Corpus, AssessmentError> {
    let mut statements: BTreeMap<&'static str, Statement> = BTreeMap::new();
    for &(id, trait_id, polarity, text) in STATEMENTS {
        let stmt = Statement {
            id: StatementId::parse(id)?,
            text: text.to_owned(),
            trait_id,
            polarity,
        };
        if statements.insert(id, stmt).is_some() {
            return Err(AssessmentError::DuplicateId {
                kind: "statement",
                id: id.to_owned(),
            });
        }
    }
    let lookup = |id: &str| {
        statements
            .get(id)
            .cloned()
            .ok_or_else(|| AssessmentError::UnknownValue {
                kind: "statement id",
                value: id.to_owned(),
            })
    };
    let items = ITEMS
        .iter()
        .map(|&(id, left, right)| {
            let left = lookup(left)?;
            let right = lookup(right)?;
            let kind = PairKind::classify(left.polarity, right.polarity).ok_or_else(|| {
                AssessmentError::InvalidPolarityPairing {
                    item: id.to_owned(),
                    left: left.polarity,
                    right: right.polarity,
                }
            })?;
            let rationale = rationale_for(kind, left.trait_id, right.trait_id);
            ForcedChoiceItem::new(
                ItemId::parse(id)?,
                left,
                right,
                rationale,
                coaching_tip_for(kind).to_owned(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Corpus::from_items(items)
}

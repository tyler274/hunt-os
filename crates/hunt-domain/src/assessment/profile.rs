#![forbid(unsafe_code)]

//! Role target profiles, gap analysis and coaching recommendations.
//!
//! Target bands are HuntOS practice heuristics derived from the public Leadership Principles
//! and typical role expectations; they are not published by any employer.

use serde::{Deserialize, Serialize};

use super::scoring::TraitScore;
use super::traits::WorkTrait;
use super::{AssessmentError, PercentScore};

/// Inclusive acceptable score range for a trait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawBand")]
pub struct TargetBand {
    min: PercentScore,
    max: PercentScore,
}

#[derive(Deserialize)]
struct RawBand {
    min: PercentScore,
    max: PercentScore,
}

impl TryFrom<RawBand> for TargetBand {
    type Error = AssessmentError;
    fn try_from(raw: RawBand) -> Result<Self, Self::Error> {
        Self::new(raw.min.value(), raw.max.value())
    }
}

impl TargetBand {
    pub fn new(min: u8, max: u8) -> Result<Self, AssessmentError> {
        if min > max {
            return Err(AssessmentError::InvalidBand { min, max });
        }
        Ok(Self {
            min: PercentScore::new(i64::from(min))?,
            max: PercentScore::new(i64::from(max))?,
        })
    }

    pub fn min(self) -> PercentScore {
        self.min
    }

    pub fn max(self) -> PercentScore {
        self.max
    }

    pub fn status(self, score: PercentScore) -> GapStatus {
        if score < self.min {
            GapStatus::Below
        } else if score > self.max {
            GapStatus::Above
        } else {
            GapStatus::Within
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RolePreset {
    AmazonSde,
    SeniorSystemsEngineer,
    TechLead,
}

impl RolePreset {
    pub const ALL: [Self; 3] = [Self::AmazonSde, Self::SeniorSystemsEngineer, Self::TechLead];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AmazonSde => "amazon_sde",
            Self::SeniorSystemsEngineer => "senior_systems_engineer",
            Self::TechLead => "tech_lead",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, AssessmentError> {
        Self::ALL
            .into_iter()
            .find(|r| r.as_str() == raw.trim())
            .ok_or_else(|| AssessmentError::UnknownValue {
                kind: "role preset",
                value: raw.to_owned(),
            })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AmazonSde => "Amazon SDE",
            Self::SeniorSystemsEngineer => "Senior Systems Engineer",
            Self::TechLead => "Tech Lead",
        }
    }

    /// `(min, max)` target per trait, in [`WorkTrait::ALL`] order.
    fn bands(self) -> [(u8, u8); 10] {
        // DR, AD, LC, AP, SP, HT, RS, CO, DC, OB
        match self {
            Self::AmazonSde => [
                (65, 95),
                (55, 90),
                (55, 90),
                (50, 85),
                (45, 85),
                (55, 90),
                (55, 90),
                (70, 100),
                (55, 90),
                (65, 100),
            ],
            Self::SeniorSystemsEngineer => [
                (60, 95),
                (70, 100),
                (55, 90),
                (45, 85),
                (65, 95),
                (55, 90),
                (60, 95),
                (50, 85),
                (55, 90),
                (60, 95),
            ],
            Self::TechLead => [
                (60, 95),
                (50, 90),
                (55, 90),
                (60, 90),
                (65, 95),
                (65, 100),
                (60, 95),
                (60, 95),
                (65, 95),
                (65, 95),
            ],
        }
    }

    pub fn band(self, t: WorkTrait) -> TargetBand {
        let (min, max) = self.bands()[t.index()];
        TargetBand::new(min, max)
            .unwrap_or_else(|err| unreachable!("static role band is valid: {err}"))
    }

    pub fn targets(self) -> Vec<(WorkTrait, TargetBand)> {
        WorkTrait::ALL
            .into_iter()
            .map(|t| (t, self.band(t)))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapStatus {
    Below,
    Within,
    Above,
    /// The trait never appeared in this session.
    Unmeasured,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraitGap {
    pub trait_id: WorkTrait,
    pub score: PercentScore,
    pub band: TargetBand,
    pub status: GapStatus,
    /// Points below `min` (negative) or above `max` (positive); 0 within the band.
    pub delta: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecommendationPriority {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoachingRecommendation {
    pub priority: RecommendationPriority,
    pub trait_id: Option<WorkTrait>,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleFit {
    pub role: RolePreset,
    pub label: String,
    pub fit: PercentScore,
    pub within: usize,
    pub measured: usize,
    pub gaps: Vec<TraitGap>,
    pub recommendations: Vec<CoachingRecommendation>,
}

impl RoleFit {
    /// Fit is 100 minus the mean distance outside the band over measured traits.
    pub fn evaluate(role: RolePreset, scores: &[TraitScore], consistency: PercentScore) -> Self {
        let gaps: Vec<TraitGap> = scores
            .iter()
            .map(|s| {
                let band = role.band(s.trait_id);
                let (status, delta) = if s.appearances == 0 {
                    (GapStatus::Unmeasured, 0)
                } else {
                    let st = band.status(s.score);
                    let v = i32::from(s.score.value());
                    let d = match st {
                        GapStatus::Below => v - i32::from(band.min().value()),
                        GapStatus::Above => v - i32::from(band.max().value()),
                        _ => 0,
                    };
                    (st, d)
                };
                TraitGap {
                    trait_id: s.trait_id,
                    score: s.score,
                    band,
                    status,
                    delta,
                }
            })
            .collect();
        let measured: Vec<&TraitGap> = gaps
            .iter()
            .filter(|g| g.status != GapStatus::Unmeasured)
            .collect();
        let within = measured
            .iter()
            .filter(|g| g.status == GapStatus::Within)
            .count();
        let fit = if measured.is_empty() {
            PercentScore::MIN
        } else {
            let total: i64 = measured.iter().map(|g| i64::from(g.delta.abs())).sum();
            let n = i64::try_from(measured.len()).unwrap_or(1);
            PercentScore::saturating(100 - (2 * total + n / 2) / n)
        };
        let recommendations = recommend(role, &gaps, consistency);
        Self {
            role,
            label: role.label().to_owned(),
            fit,
            within,
            measured: measured.len(),
            gaps,
            recommendations,
        }
    }
}

fn recommend(
    role: RolePreset,
    gaps: &[TraitGap],
    consistency: PercentScore,
) -> Vec<CoachingRecommendation> {
    let mut out = Vec::new();
    if consistency.value() < 70 {
        out.push(CoachingRecommendation {
            priority: RecommendationPriority::High,
            trait_id: None,
            title: "Stabilize your priorities before polishing scores".to_owned(),
            detail: format!(
                "Consistency is {consistency}/100. Forced-choice tests compare repeated matchups, so contradictions weigh more than any single trait. Review the flagged items, write down your honest order of priorities, and retake a Quick Drill answering from that order."
            ),
        });
    }
    let mut below: Vec<&TraitGap> = gaps
        .iter()
        .filter(|g| g.status == GapStatus::Below)
        .collect();
    below.sort_by_key(|g| (g.delta, g.trait_id));
    for g in below {
        let priority = if g.delta <= -15 {
            RecommendationPriority::High
        } else {
            RecommendationPriority::Medium
        };
        let lps: Vec<&str> = g.trait_id.principles().iter().map(|p| p.label()).collect();
        out.push(CoachingRecommendation {
            priority,
            trait_id: Some(g.trait_id),
            title: format!(
                "{} is {} points under the {} band",
                g.trait_id,
                -g.delta,
                role.label()
            ),
            detail: format!(
                "{} Relevant principles: {}. If the low score is accurate, gather a concrete story that shows growth here; if it understates you, check whether you rejected this trait in tricky positive-vs-positive pairs out of habit rather than conviction.",
                g.trait_id.coaching_anchor(),
                lps.join(", ")
            ),
        });
    }
    for g in gaps.iter().filter(|g| g.status == GapStatus::Above) {
        out.push(CoachingRecommendation {
            priority: RecommendationPriority::Low,
            trait_id: Some(g.trait_id),
            title: format!("{} is above the {} band", g.trait_id, role.label()),
            detail: "Very high scores on one trait come at the expense of others in an ipsative test. Make sure each 'Most like me' here reflects a real priority, not a guess about what the employer wants.".to_owned(),
        });
    }
    if gaps.iter().any(|g| g.status == GapStatus::Unmeasured) {
        out.push(CoachingRecommendation {
            priority: RecommendationPriority::Low,
            trait_id: None,
            title: "Some traits were not measured".to_owned(),
            detail: "Run a Full Simulation to cover every trait and repeated matchup before relying on the role-fit number.".to_owned(),
        });
    }
    out
}

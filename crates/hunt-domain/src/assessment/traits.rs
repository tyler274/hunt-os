#![forbid(unsafe_code)]

//! Work-style traits measured by the simulator and their mapping onto Amazon's public
//! Leadership Principles (see [`super::LEADERSHIP_PRINCIPLES_URL`]).

use std::fmt;

use serde::{Deserialize, Serialize};

use super::AssessmentError;

/// One of the ten work-style dimensions the practice corpus measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkTrait {
    DeliverResults,
    AttentionToDetail,
    LearnAndBeCurious,
    Adaptability,
    StructuredPlanning,
    HumilityAndTrust,
    Resilience,
    CustomerObsession,
    DisagreeAndCommit,
    OwnershipAndBiasForAction,
}

impl WorkTrait {
    pub const ALL: [Self; 10] = [
        Self::DeliverResults,
        Self::AttentionToDetail,
        Self::LearnAndBeCurious,
        Self::Adaptability,
        Self::StructuredPlanning,
        Self::HumilityAndTrust,
        Self::Resilience,
        Self::CustomerObsession,
        Self::DisagreeAndCommit,
        Self::OwnershipAndBiasForAction,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::DeliverResults => "deliver_results",
            Self::AttentionToDetail => "attention_to_detail",
            Self::LearnAndBeCurious => "learn_and_be_curious",
            Self::Adaptability => "adaptability",
            Self::StructuredPlanning => "structured_planning",
            Self::HumilityAndTrust => "humility_and_trust",
            Self::Resilience => "resilience",
            Self::CustomerObsession => "customer_obsession",
            Self::DisagreeAndCommit => "disagree_and_commit",
            Self::OwnershipAndBiasForAction => "ownership_and_bias_for_action",
        }
    }

    /// Two-letter code used in statement and item identifiers.
    pub fn code(self) -> &'static str {
        match self {
            Self::DeliverResults => "dr",
            Self::AttentionToDetail => "ad",
            Self::LearnAndBeCurious => "lc",
            Self::Adaptability => "ap",
            Self::StructuredPlanning => "sp",
            Self::HumilityAndTrust => "ht",
            Self::Resilience => "rs",
            Self::CustomerObsession => "co",
            Self::DisagreeAndCommit => "dc",
            Self::OwnershipAndBiasForAction => "ob",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, AssessmentError> {
        let needle = raw.trim();
        Self::ALL
            .into_iter()
            .find(|t| t.as_str() == needle || t.code() == needle)
            .ok_or_else(|| AssessmentError::UnknownValue {
                kind: "work trait",
                value: raw.to_owned(),
            })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DeliverResults => "Deliver Results",
            Self::AttentionToDetail => "Attention to Detail",
            Self::LearnAndBeCurious => "Learn and Be Curious",
            Self::Adaptability => "Adaptability",
            Self::StructuredPlanning => "Structured Planning",
            Self::HumilityAndTrust => "Humility and Trust",
            Self::Resilience => "Resilience",
            Self::CustomerObsession => "Customer Obsession",
            Self::DisagreeAndCommit => "Disagree and Commit",
            Self::OwnershipAndBiasForAction => "Ownership and Bias for Action",
        }
    }

    /// Plain-English description of the behavior the trait captures.
    pub fn description(self) -> &'static str {
        match self {
            Self::DeliverResults => "Finishing what matters on time, at a quality bar, even when obstacles appear.",
            Self::AttentionToDetail => "Checking facts, data and edge cases yourself instead of trusting the summary.",
            Self::LearnAndBeCurious => "Seeking out new skills and asking why, beyond what the current task requires.",
            Self::Adaptability => "Changing course comfortably when priorities, information or constraints change.",
            Self::StructuredPlanning => "Breaking work into milestones, sequencing dependencies and planning for scale.",
            Self::HumilityAndTrust => "Admitting mistakes, crediting others and treating colleagues with candor and respect.",
            Self::Resilience => "Staying steady and productive after setbacks, criticism or repeated failure.",
            Self::CustomerObsession => "Starting from the customer's problem and working backwards to the solution.",
            Self::DisagreeAndCommit => "Challenging decisions respectfully with data, then committing fully once decided.",
            Self::OwnershipAndBiasForAction => "Acting on behalf of the whole team and moving quickly on reversible decisions.",
        }
    }

    /// Leadership Principles this trait draws on, strongest first.
    pub fn principles(self) -> &'static [LeadershipPrinciple] {
        use LeadershipPrinciple as Lp;
        match self {
            Self::DeliverResults => &[Lp::DeliverResults, Lp::InsistOnTheHighestStandards],
            Self::AttentionToDetail => &[Lp::DiveDeep, Lp::InsistOnTheHighestStandards],
            Self::LearnAndBeCurious => &[Lp::LearnAndBeCurious, Lp::InventAndSimplify],
            Self::Adaptability => &[Lp::AreRightALot, Lp::InventAndSimplify],
            Self::StructuredPlanning => &[Lp::ThinkBig, Lp::Frugality],
            Self::HumilityAndTrust => &[
                Lp::EarnTrust,
                Lp::HireAndDevelopTheBest,
                Lp::StriveToBeEarthsBestEmployer,
            ],
            Self::Resilience => &[Lp::DeliverResults, Lp::Ownership],
            Self::CustomerObsession => &[
                Lp::CustomerObsession,
                Lp::SuccessAndScaleBringBroadResponsibility,
            ],
            Self::DisagreeAndCommit => &[Lp::HaveBackboneDisagreeAndCommit, Lp::AreRightALot],
            Self::OwnershipAndBiasForAction => &[Lp::Ownership, Lp::BiasForAction],
        }
    }

    /// Reflection prompt used when coaching a gap on this trait.
    pub fn coaching_anchor(self) -> &'static str {
        match self {
            Self::DeliverResults => "Recall a deadline you met despite a blocker. Which statements describe what you actually did, not what you wished you did?",
            Self::AttentionToDetail => "Think of the last time you caught an error others missed. Endorse detail statements to the degree that habit is real and repeatable.",
            Self::LearnAndBeCurious => "List what you learned in the last quarter that no task required. Let that evidence, not aspiration, set your answers.",
            Self::Adaptability => "Recall a plan that changed mid-flight. Did you re-plan quickly or hold on? Answer from that memory.",
            Self::StructuredPlanning => "Picture your last multi-week project. Did you write milestones first, or discover them as you went?",
            Self::HumilityAndTrust => "Remember the last mistake you raised yourself. Consistent answers here come from how often you do that unprompted.",
            Self::Resilience => "Recall a setback and how long it took you to return to full speed. That recovery time is your honest anchor.",
            Self::CustomerObsession => "Name the customer of your current work and their biggest pain. If that takes effort, weigh customer statements accordingly.",
            Self::DisagreeAndCommit => "Recall a decision you argued against. Did you voice it with data, and did you then commit fully? Both halves matter.",
            Self::OwnershipAndBiasForAction => "Think of a problem outside your remit you fixed anyway. How often does that happen without being asked?",
        }
    }
}

impl fmt::Display for WorkTrait {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Amazon's sixteen public Leadership Principles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeadershipPrinciple {
    CustomerObsession,
    Ownership,
    InventAndSimplify,
    AreRightALot,
    LearnAndBeCurious,
    HireAndDevelopTheBest,
    InsistOnTheHighestStandards,
    ThinkBig,
    BiasForAction,
    Frugality,
    EarnTrust,
    DiveDeep,
    HaveBackboneDisagreeAndCommit,
    DeliverResults,
    StriveToBeEarthsBestEmployer,
    SuccessAndScaleBringBroadResponsibility,
}

impl LeadershipPrinciple {
    pub const ALL: [Self; 16] = [
        Self::CustomerObsession,
        Self::Ownership,
        Self::InventAndSimplify,
        Self::AreRightALot,
        Self::LearnAndBeCurious,
        Self::HireAndDevelopTheBest,
        Self::InsistOnTheHighestStandards,
        Self::ThinkBig,
        Self::BiasForAction,
        Self::Frugality,
        Self::EarnTrust,
        Self::DiveDeep,
        Self::HaveBackboneDisagreeAndCommit,
        Self::DeliverResults,
        Self::StriveToBeEarthsBestEmployer,
        Self::SuccessAndScaleBringBroadResponsibility,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CustomerObsession => "Customer Obsession",
            Self::Ownership => "Ownership",
            Self::InventAndSimplify => "Invent and Simplify",
            Self::AreRightALot => "Are Right, A Lot",
            Self::LearnAndBeCurious => "Learn and Be Curious",
            Self::HireAndDevelopTheBest => "Hire and Develop the Best",
            Self::InsistOnTheHighestStandards => "Insist on the Highest Standards",
            Self::ThinkBig => "Think Big",
            Self::BiasForAction => "Bias for Action",
            Self::Frugality => "Frugality",
            Self::EarnTrust => "Earn Trust",
            Self::DiveDeep => "Dive Deep",
            Self::HaveBackboneDisagreeAndCommit => "Have Backbone; Disagree and Commit",
            Self::DeliverResults => "Deliver Results",
            Self::StriveToBeEarthsBestEmployer => "Strive to be Earth's Best Employer",
            Self::SuccessAndScaleBringBroadResponsibility => {
                "Success and Scale Bring Broad Responsibility"
            }
        }
    }

    /// Short paraphrase in our own words; the cited page holds the authoritative wording.
    pub fn summary(self) -> &'static str {
        match self {
            Self::CustomerObsession => {
                "Start with the customer and work backwards; earn and keep their trust."
            }
            Self::Ownership => {
                "Think long term and act for the whole company, not just your own team."
            }
            Self::InventAndSimplify => "Look for new ideas everywhere and keep solutions simple.",
            Self::AreRightALot => {
                "Exercise good judgment, seek diverse views and work to disprove your beliefs."
            }
            Self::LearnAndBeCurious => {
                "Keep learning and improving; stay curious about new possibilities."
            }
            Self::HireAndDevelopTheBest => {
                "Raise the bar on talent and take developing others seriously."
            }
            Self::InsistOnTheHighestStandards => {
                "Keep raising the bar so defects do not travel downstream."
            }
            Self::ThinkBig => {
                "Create a bold direction and look around corners for ways to serve customers."
            }
            Self::BiasForAction => {
                "Speed matters; many decisions are reversible and do not need extensive study."
            }
            Self::Frugality => "Accomplish more with less; constraints breed resourcefulness.",
            Self::EarnTrust => "Listen attentively, speak candidly, and treat others respectfully.",
            Self::DiveDeep => {
                "Operate at all levels, stay connected to details and audit frequently."
            }
            Self::HaveBackboneDisagreeAndCommit => {
                "Challenge decisions respectfully, then commit wholly once made."
            }
            Self::DeliverResults => {
                "Focus on key inputs and deliver them with quality and on time."
            }
            Self::StriveToBeEarthsBestEmployer => {
                "Build a safer, more productive and more empathetic workplace."
            }
            Self::SuccessAndScaleBringBroadResponsibility => {
                "Consider the secondary effects of your actions at scale."
            }
        }
    }

    /// Traits whose scores feed this principle's cluster score.
    pub fn traits(self) -> Vec<WorkTrait> {
        WorkTrait::ALL
            .into_iter()
            .filter(|t| t.principles().contains(&self))
            .collect()
    }
}

impl fmt::Display for LeadershipPrinciple {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

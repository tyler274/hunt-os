#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Grounded employer record in the candidate's verified FactGraph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmployerFact {
    pub organization: String,
    pub title: String,
    pub date_range: String,
    pub verified_claims: Vec<String>,
}

/// Grounded project record in the candidate's verified FactGraph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFact {
    pub name: String,
    pub repo_url: Option<String>,
    pub verified_claims: Vec<String>,
}

/// Ground-truth graph of candidate skills, employers, projects, and verified claims.
/// Used to enforce zero-fabrication resume tailoring.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactGraph {
    pub skills: Vec<String>,
    pub employers: Vec<EmployerFact>,
    pub projects: Vec<ProjectFact>,
    pub verified_claims: Vec<String>,
}

impl FactGraph {
    fn normalized_claim_set(&self) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        for skill in &self.skills {
            set.insert(normalize_claim(skill));
        }
        for claim in &self.verified_claims {
            set.insert(normalize_claim(claim));
        }
        for emp in &self.employers {
            set.insert(normalize_claim(&emp.organization));
            set.insert(normalize_claim(&emp.title));
            for claim in &emp.verified_claims {
                set.insert(normalize_claim(claim));
            }
        }
        for proj in &self.projects {
            set.insert(normalize_claim(&proj.name));
            for claim in &proj.verified_claims {
                set.insert(normalize_claim(claim));
            }
        }
        set
    }

    /// Verifies that every claim in `claims` exists in the grounded `FactGraph`
    /// (case-insensitive, trimmed). Returns `Err(ungrounded_claims)` in deterministic sorted order.
    pub fn verify_claims_subset(&self, claims: &[String]) -> Result<(), Vec<String>> {
        let grounded = self.normalized_claim_set();
        let mut missing = BTreeSet::new();
        for claim in claims {
            let norm = normalize_claim(claim);
            if norm.is_empty() || !grounded.contains(&norm) {
                missing.insert(claim.trim().to_owned());
            }
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(missing.into_iter().collect())
        }
    }
}

fn normalize_claim(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

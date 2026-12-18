//! Swarm overview ordering. Storage owns the rows; this module orders them.

use crate::{Artifact, Overview, OverviewGroup};

/// Groups by ascending position, then id. Artifacts stay in the order given,
/// which the store fills oldest-first.
pub fn assemble(
    goal: Option<String>,
    mut groups: Vec<OverviewGroup>,
    artifacts: Vec<Artifact>,
) -> Overview {
    groups.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.id.as_str().cmp(right.id.as_str()))
    });
    Overview {
        goal,
        groups,
        artifacts,
    }
}

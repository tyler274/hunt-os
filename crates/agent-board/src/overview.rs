//! Swarm overview ordering and the narrator view projection.
//! Storage owns the rows; this module orders them and projects the narrator subset.

use crate::{
    AgentId, BoardClaim, GroupStatus, NarratorAttention, NarratorAttentionKind, NarratorPhase,
    NarratorRef, NarratorSeverity, NarratorView, NarratorWorkstream, NarratorWorkstreamState,
    Overview, OverviewGroup, Seq, Task, TaskStatus,
};

/// Groups by ascending position, then id. Artifacts stay in the order given,
/// which the store fills oldest-first.
pub fn assemble(
    goal: Option<String>,
    mut groups: Vec<OverviewGroup>,
    artifacts: Vec<crate::Artifact>,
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

/// Project the sourced narrator `view.json` subset from an overview export.
/// The projection does not read or write the board.
pub fn project_narrator_view(
    overview: &Overview,
    tasks: &[Task],
    stale_claims: &[BoardClaim],
    as_of_seq: Option<Seq>,
    updated_at_secs: i64,
) -> NarratorView {
    let goal = overview
        .goal
        .as_deref()
        .map(str::trim)
        .filter(|goal| !goal.is_empty());
    let Some(goal) = goal else {
        return NarratorView {
            version: 1,
            as_of_seq,
            updated_at: format_iso8601_utc(updated_at_secs),
            headline: "No goal set.".to_owned(),
            phase: None,
            attention: Vec::new(),
            workstreams: Vec::new(),
        };
    };

    let phase = current_phase(&overview.groups);
    let headline = match &phase {
        Some(phase) => format!("{goal}; phase: {}", phase.label),
        None => goal.to_owned(),
    };
    NarratorView {
        version: 1,
        as_of_seq,
        updated_at: format_iso8601_utc(updated_at_secs),
        headline,
        phase,
        attention: attention_items(tasks, stale_claims),
        workstreams: workstreams(&overview.groups),
    }
}

/// UTC timestamp `YYYY-MM-DDTHH:MM:SSZ` from Unix seconds, without a date crate.
pub fn format_iso8601_utc(secs: i64) -> String {
    let secs = secs.max(0);
    let days = secs / 86_400;
    let tod = secs % 86_400;
    let hour = tod / 3_600;
    let min = (tod % 3_600) / 60;
    let sec = tod % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Howard Hinnant's civil-from-days, with day 0 at 1970-01-01.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = i64::from(yoe) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year as i32, month, day)
}

fn current_phase(groups: &[OverviewGroup]) -> Option<NarratorPhase> {
    if groups.is_empty() {
        return None;
    }
    let index = groups
        .iter()
        .position(|group| group.status == GroupStatus::Active)
        .or_else(|| {
            groups.iter().position(|group| {
                matches!(group.status, GroupStatus::Blocked | GroupStatus::Pending)
            })
        })
        .unwrap_or(groups.len() - 1);
    let group = &groups[index];
    Some(NarratorPhase {
        label: group.title.clone(),
        index: (index as u32) + 1,
        total: groups.len() as u32,
    })
}

fn workstreams(groups: &[OverviewGroup]) -> Vec<NarratorWorkstream> {
    let mut used = Vec::new();
    let mut items = Vec::new();
    for group in groups {
        let Some(owner) = group.owner.as_ref() else {
            continue;
        };
        let Some(id) = stable_id("ws-", group.id.as_str(), &mut used) else {
            continue;
        };
        items.push(NarratorWorkstream {
            id,
            title: group.title.clone(),
            owners: vec![owner.clone()],
            state: workstream_state(group.status),
            note: group.summary.clone(),
            refs: vec![member_ref(owner)],
        });
    }
    items
}

fn workstream_state(status: GroupStatus) -> NarratorWorkstreamState {
    match status {
        GroupStatus::Pending => NarratorWorkstreamState::Queued,
        GroupStatus::Active => NarratorWorkstreamState::Active,
        GroupStatus::Blocked => NarratorWorkstreamState::Blocked,
        GroupStatus::Done => NarratorWorkstreamState::Done,
    }
}

fn attention_items(tasks: &[Task], stale_claims: &[BoardClaim]) -> Vec<NarratorAttention> {
    let mut used = Vec::new();
    let mut failures = Vec::new();
    let mut stuck = Vec::new();
    for task in tasks {
        let Some(owner) = task.owner.as_ref() else {
            continue;
        };
        match task.status {
            TaskStatus::Failed => {
                if let Some(item) = task_attention(
                    task,
                    owner,
                    NarratorAttentionKind::Failure,
                    NarratorSeverity::High,
                    "failed task",
                    &mut used,
                ) {
                    failures.push(item);
                }
            }
            TaskStatus::Blocked => {
                if let Some(item) = task_attention(
                    task,
                    owner,
                    NarratorAttentionKind::Stuck,
                    NarratorSeverity::Med,
                    "blocked task",
                    &mut used,
                ) {
                    stuck.push(item);
                }
            }
            TaskStatus::Pending
            | TaskStatus::InProgress
            | TaskStatus::Done
            | TaskStatus::Canceled => {}
        }
    }
    for claim in stale_claims {
        let Some(id) = stable_id("att-claim-", claim.resource.as_str(), &mut used) else {
            continue;
        };
        stuck.push(NarratorAttention {
            id,
            kind: NarratorAttentionKind::Stuck,
            severity: NarratorSeverity::Med,
            title: claim.resource.as_str().to_owned(),
            why: "stale claim".to_owned(),
            refs: vec![member_ref(&claim.agent)],
        });
    }
    failures.extend(stuck);
    failures
}

fn task_attention(
    task: &Task,
    owner: &AgentId,
    kind: NarratorAttentionKind,
    severity: NarratorSeverity,
    why: &str,
    used: &mut Vec<String>,
) -> Option<NarratorAttention> {
    let id = stable_id("att-task-", task.id.as_str(), used)?;
    Some(NarratorAttention {
        id,
        kind,
        severity,
        title: task.title.clone(),
        why: why.to_owned(),
        refs: vec![member_ref(owner)],
    })
}

fn member_ref(member: &AgentId) -> NarratorRef {
    NarratorRef {
        seq: None,
        member: Some(member.clone()),
    }
}

/// Stable id in `^[a-z0-9-]{1,40}$`. Returns `None` when the source cannot form one.
fn stable_id(prefix: &str, raw: &str, used: &mut Vec<String>) -> Option<String> {
    let mut slug = String::new();
    for ch in raw.chars() {
        let mapped = if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '-'
        };
        if mapped == '-' && (slug.is_empty() || slug.ends_with('-')) {
            continue;
        }
        slug.push(mapped);
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        return None;
    }
    let budget = 40usize.saturating_sub(prefix.len());
    if slug.len() > budget {
        slug.truncate(budget);
        while slug.ends_with('-') {
            slug.pop();
        }
    }
    if slug.is_empty() {
        return None;
    }
    let base = format!("{prefix}{slug}");
    if !used.iter().any(|id| id == &base) && narrator_id_ok(&base) {
        used.push(base.clone());
        return Some(base);
    }
    for n in 2..100 {
        let suffix = format!("-{n}");
        let keep = 40usize.saturating_sub(suffix.len());
        let mut candidate = base.clone();
        if candidate.len() > keep {
            candidate.truncate(keep);
            while candidate.ends_with('-') {
                candidate.pop();
            }
        }
        candidate.push_str(&suffix);
        if narrator_id_ok(&candidate) && !used.iter().any(|id| id == &candidate) {
            used.push(candidate.clone());
            return Some(candidate);
        }
    }
    None
}

fn narrator_id_ok(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 40
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

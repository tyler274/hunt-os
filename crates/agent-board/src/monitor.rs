//! Stall watchdog. Picks one member who can unstick the swarm.
//! Priority: expired leases, then unacknowledged mentions, then a ready task
//! nobody has started, then whole-swarm silence.

use crate::{
    AgentId, BoardClaim, BoardMessage, MonitorReport, StallKind, StallRecommendation, Task,
    TaskStatus,
};

/// One mention still waiting on a member's cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnackedMention {
    pub message: BoardMessage,
    /// Registered agent that has not acknowledged the mention.
    pub member: AgentId,
}

/// Inputs the store has already loaded. Times are Unix seconds.
#[derive(Debug)]
pub struct StallInput<'a> {
    pub now: i64,
    pub silence_secs: u32,
    pub mention_secs: u32,
    /// Latest post time on the board, if anyone has posted.
    pub last_post_at: Option<i64>,
    /// Newest registered agent that is not killed, used when silence has no poster.
    pub fallback_member: Option<&'a AgentId>,
    pub stale_claims: &'a [BoardClaim],
    /// Visible, unacknowledged mention posts, oldest first, each with the member
    /// whose cursor is still behind that post.
    pub unacked_mentions: &'a [UnackedMention],
    /// Tasks whose prerequisites are `Done` but that are still `Blocked` or ownerless `Pending`.
    pub ready_blocked: &'a [Task],
}

pub fn report(input: StallInput<'_>) -> MonitorReport {
    let silent = match input.last_post_at {
        Some(at) => input.now.saturating_sub(at) >= i64::from(input.silence_secs),
        None => true,
    };
    let recommendation = recommend(&input, silent);
    MonitorReport {
        now: input.now,
        silence_secs: input.silence_secs,
        mention_secs: input.mention_secs,
        silent,
        stale_claims: input.stale_claims.to_vec(),
        unacked_mentions: input
            .unacked_mentions
            .iter()
            .map(|pending| pending.message.clone())
            .collect(),
        ready_blocked: input.ready_blocked.to_vec(),
        recommendation,
    }
}

fn recommend(input: &StallInput<'_>, silent: bool) -> Option<StallRecommendation> {
    if let Some(claim) = input.stale_claims.first() {
        return Some(StallRecommendation {
            kind: StallKind::StaleClaim,
            member: claim.agent.clone(),
            summary: format!(
                "release or renew the expired lease on {}",
                claim.resource.as_str()
            ),
            task: None,
            resource: Some(claim.resource.clone()),
            mention_seq: None,
        });
    }
    if let Some(pending) = input.unacked_mentions.iter().find(|pending| {
        input.now.saturating_sub(pending.message.created_at) >= i64::from(input.mention_secs)
    }) {
        return Some(StallRecommendation {
            kind: StallKind::UnackedMention,
            member: pending.member.clone(),
            summary: format!(
                "acknowledge the mention in message {}",
                pending.message.seq.get()
            ),
            task: None,
            resource: None,
            mention_seq: Some(pending.message.seq),
        });
    }
    if let Some(task) = input.ready_blocked.first() {
        let member = task
            .owner
            .clone()
            .or_else(|| input.fallback_member.cloned());
        if let Some(member) = member {
            let why = if task.status == TaskStatus::Blocked {
                "prerequisites are done but the task is still blocked"
            } else {
                "the task is ready and has no owner"
            };
            return Some(StallRecommendation {
                kind: StallKind::ReadyBlocked,
                member,
                summary: format!("{}: {why}", task.id.as_str()),
                task: Some(task.id.clone()),
                resource: None,
                mention_seq: None,
            });
        }
    }
    if silent {
        if let Some(member) = input.fallback_member {
            return Some(StallRecommendation {
                kind: StallKind::Silence,
                member: member.clone(),
                summary: format!("no post in the last {}s", input.silence_secs),
                task: None,
                resource: None,
                mention_seq: None,
            });
        }
    }
    None
}

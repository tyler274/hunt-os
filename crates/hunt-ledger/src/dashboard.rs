#![forbid(unsafe_code)]

use hunt_domain::ApplicationStatus;
use serde::Serialize;

use crate::tracker_io::{DateCount, KindSplitStats, PipelineStats, TotalsStats, TrackCount};

/// The stats view the static dashboard renders, derived from [`PipelineStats`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardStats {
    pub totals: DashboardTotals,
    pub by_kind: KindSplitStats,
    pub by_date: Vec<DateCount>,
    pub by_company: Vec<DashboardCompany>,
    pub by_track: Vec<TrackCount>,
    pub by_ats: Vec<DashboardAts>,
    pub status_counts: StatusCounts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardTotals {
    #[serde(flatten)]
    pub pipeline: TotalsStats,
    /// The domain has no offer status yet, so this is always zero.
    pub offers: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardCompany {
    pub company: String,
    pub interview: usize,
    pub submitted: usize,
    pub prior: usize,
    pub ready_action: usize,
    pub queued: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardAts {
    pub ats: String,
    pub auto_submitted: usize,
    pub one_click_user: usize,
    pub manual_queued: usize,
    pub total: usize,
}

/// Ledger pill counts keyed by tracker status string.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct StatusCounts {
    pub interview: usize,
    pub submitted: usize,
    pub ready_to_submit: usize,
    pub action_needed: usize,
    pub already_applied_prior: usize,
    pub queued: usize,
    pub declined: usize,
    pub closed: usize,
}

impl From<PipelineStats> for DashboardStats {
    fn from(stats: PipelineStats) -> Self {
        let mut status_counts = StatusCounts::default();
        for entry in &stats.by_status {
            let Ok(status) = ApplicationStatus::parse_tracker_str(&entry.status) else {
                continue;
            };
            let slot = match status {
                ApplicationStatus::Interview => &mut status_counts.interview,
                ApplicationStatus::Submitted => &mut status_counts.submitted,
                ApplicationStatus::ReadyToSubmit => &mut status_counts.ready_to_submit,
                ApplicationStatus::ActionNeeded => &mut status_counts.action_needed,
                ApplicationStatus::PriorActive => &mut status_counts.already_applied_prior,
                ApplicationStatus::Queued => &mut status_counts.queued,
                ApplicationStatus::Declined => &mut status_counts.declined,
                ApplicationStatus::Closed => &mut status_counts.closed,
            };
            *slot = entry.count;
        }

        let by_company = stats
            .by_company
            .into_iter()
            .map(|c| DashboardCompany {
                interview: c.interviews,
                submitted: c.submitted - c.interviews,
                prior: c.prior,
                ready_action: c.ready_to_submit + c.action_needed,
                queued: c.queued,
                total: c.total,
                company: c.company,
            })
            .collect();

        let by_ats = stats
            .by_ats
            .into_iter()
            .map(|a| {
                let one_click_user = a.user_submitted + a.ready_to_submit;
                DashboardAts {
                    auto_submitted: a.agent_auto,
                    one_click_user,
                    manual_queued: a.total - a.agent_auto - one_click_user,
                    total: a.total,
                    ats: a.ats,
                }
            })
            .collect();

        Self {
            totals: DashboardTotals {
                pipeline: stats.totals,
                offers: 0,
            },
            by_kind: stats.by_kind,
            by_date: stats.by_date,
            by_company,
            by_track: stats.by_track,
            by_ats,
            status_counts,
        }
    }
}

#![forbid(unsafe_code)]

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
}

impl From<PipelineStats> for DashboardStats {
    fn from(stats: PipelineStats) -> Self {
        let mut status_counts = StatusCounts::default();
        for entry in &stats.by_status {
            let slot = match entry.status.as_str() {
                "interview" => &mut status_counts.interview,
                "submitted" => &mut status_counts.submitted,
                "ready_to_submit" => &mut status_counts.ready_to_submit,
                "action_needed" => &mut status_counts.action_needed,
                "already_applied_prior" => &mut status_counts.already_applied_prior,
                "queued" => &mut status_counts.queued,
                "declined" => &mut status_counts.declined,
                _ => continue,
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

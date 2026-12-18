#![forbid(unsafe_code)]

//! KPI and chart math for the dashboard overview. Values are counts, whole percentages and
//! `0.0..=1.0` scale fractions; colors, labels and pixel layout belong to the renderer.

use serde::Serialize;

use crate::dashboard::DashboardStats;

/// The company chart shows the busiest companies only.
pub const TOP_COMPANY_ROWS: usize = 15;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardCharts {
    pub kpis: KpiSummary,
    pub velocity: VelocityChart,
    pub funnel: Vec<FunnelStage>,
    /// Segments: submitted, remaining.
    pub tracks: Vec<StackedRow>,
    /// Segments: auto-submitted, one-click/user, manual/queued.
    pub ats: Vec<StackedRow>,
    /// Segments: interview, submitted, prior, ready/action, queued.
    pub companies: Vec<StackedRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KpiSummary {
    pub submitted: usize,
    /// Campaign submissions as a whole percentage of the pipeline that is neither declined nor
    /// closed.
    pub pipeline_pct: usize,
    pub unique_companies_submitted: usize,
    pub unique_companies_total: usize,
    pub interviews: usize,
    pub today_date: String,
    pub submitted_today: usize,
    /// At least one, so progress never divides by zero.
    pub daily_goal: usize,
    /// Today's submissions as a whole percentage of the goal, capped at 100.
    pub goal_pct: usize,
    /// Submissions still needed today to reach the goal.
    pub goal_remaining: usize,
    pub ready_to_submit: usize,
    pub action_needed: usize,
    pub full_time: usize,
    pub contract_b2b: usize,
    pub queued: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VelocityChart {
    /// Height of the goal line on the daily-bar scale.
    pub goal_fraction: f64,
    pub days: Vec<VelocityDay>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VelocityDay {
    pub date: String,
    pub submitted: usize,
    pub cumulative: usize,
    /// Daily bar height on the scale shared with the goal line.
    pub bar_fraction: f64,
    /// Cumulative line height on its own scale.
    pub cumulative_fraction: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FunnelStageKind {
    Queued,
    Ready,
    Submitted,
    Interview,
    Offer,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FunnelStage {
    pub stage: FunnelStageKind,
    pub value: usize,
    pub fraction: f64,
}

/// One labeled horizontal bar split into segments on a scale shared by all rows of a chart.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StackedRow {
    pub label: String,
    pub total: usize,
    pub segments: Vec<BarSegment>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BarSegment {
    pub value: usize,
    pub fraction: f64,
}

impl DashboardCharts {
    pub fn from_stats(stats: &DashboardStats) -> Self {
        let totals = &stats.totals.pipeline;
        let daily_goal = usize::from(totals.daily_goal).max(1);
        let ready_action = totals.ready_to_submit + totals.action_needed;

        let kpis = KpiSummary {
            submitted: totals.submitted_campaign,
            pipeline_pct: whole_percent(
                totals.submitted_campaign,
                totals.all.saturating_sub(totals.declined + totals.closed),
            ),
            unique_companies_submitted: totals.unique_companies_submitted,
            unique_companies_total: totals.unique_companies_total,
            interviews: totals.interviews,
            today_date: totals.today_date.clone(),
            submitted_today: totals.submitted_today,
            daily_goal,
            goal_pct: whole_percent(totals.submitted_today, daily_goal).min(100),
            goal_remaining: daily_goal.saturating_sub(totals.submitted_today),
            ready_to_submit: totals.ready_to_submit,
            action_needed: totals.action_needed,
            full_time: stats.by_kind.full_time_total,
            contract_b2b: stats.by_kind.contract_b2b_total,
            queued: totals.queued,
        };

        let max_daily = stats
            .by_date
            .iter()
            .map(|d| d.submitted)
            .fold(daily_goal, usize::max);
        let max_cumulative = stats
            .by_date
            .iter()
            .map(|d| d.cumulative)
            .fold(1, usize::max);
        let velocity = VelocityChart {
            goal_fraction: fraction(daily_goal, max_daily),
            days: stats
                .by_date
                .iter()
                .map(|d| VelocityDay {
                    date: d.date.clone(),
                    submitted: d.submitted,
                    cumulative: d.cumulative,
                    bar_fraction: fraction(d.submitted, max_daily),
                    cumulative_fraction: fraction(d.cumulative, max_cumulative),
                })
                .collect(),
        };

        let stages = [
            (FunnelStageKind::Queued, totals.queued),
            (FunnelStageKind::Ready, ready_action),
            (FunnelStageKind::Submitted, totals.submitted),
            (FunnelStageKind::Interview, totals.interviews),
            (FunnelStageKind::Offer, stats.totals.offers),
        ];
        let funnel_max = stages.iter().map(|&(_, v)| v).fold(1, usize::max);
        let funnel = stages
            .into_iter()
            .map(|(stage, value)| FunnelStage {
                stage,
                value,
                fraction: fraction(value, funnel_max),
            })
            .collect();

        Self {
            kpis,
            velocity,
            funnel,
            tracks: stacked_rows(stats.by_track.iter().map(|t| {
                (
                    t.track.as_str(),
                    t.total,
                    vec![t.submitted, t.total.saturating_sub(t.submitted)],
                )
            })),
            ats: stacked_rows(stats.by_ats.iter().map(|a| {
                (
                    a.ats.as_str(),
                    a.total,
                    vec![a.auto_submitted, a.one_click_user, a.manual_queued],
                )
            })),
            companies: stacked_rows(stats.by_company.iter().take(TOP_COMPANY_ROWS).map(|c| {
                (
                    c.company.as_str(),
                    c.total,
                    vec![c.interview, c.submitted, c.prior, c.ready_action, c.queued],
                )
            })),
        }
    }
}

/// `part / whole` as a percentage rounded half up, with an empty whole treated as one.
fn whole_percent(part: usize, whole: usize) -> usize {
    let whole = whole.max(1);
    (part * 200 + whole) / (2 * whole)
}

fn fraction(value: usize, max: usize) -> f64 {
    value as f64 / max as f64
}

fn stacked_rows<'a>(rows: impl Iterator<Item = (&'a str, usize, Vec<usize>)>) -> Vec<StackedRow> {
    let rows: Vec<_> = rows.collect();
    let scale = rows.iter().map(|&(_, total, _)| total).fold(1, usize::max);
    rows.into_iter()
        .map(|(label, total, values)| StackedRow {
            label: label.to_owned(),
            total,
            segments: values
                .into_iter()
                .map(|value| BarSegment {
                    value,
                    fraction: fraction(value, scale),
                })
                .collect(),
        })
        .collect()
}

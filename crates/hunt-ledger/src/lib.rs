#![forbid(unsafe_code)]

//! Pure, I/O-free ledger logic shared by the native `hunt` server, the SQLite store, and the
//! browser `hunt-wasm` module: the tracker wire format, pipeline stats aggregation, and the
//! opportunity search index. Each rule lives here once so the dashboard and the server cannot
//! disagree.

mod apply_queue;
mod charts;
mod dashboard;
mod search;
mod tracker_io;
mod view;

use hunt_domain::{CalendarDate, DomainError, Opportunity};
use hunt_search::{HybridIndex, SearchError, SearchPage, SearchQuery};
use thiserror::Error;

pub use apply_queue::{
    ApplyQueueQuery, ApplyQueueView, BatchSuggestion, BlockedCandidate, GateVerdict,
    GateVerdictError, Readiness, ReadyCandidate,
};
pub use charts::{
    BarSegment, DashboardCharts, FunnelStage, FunnelStageKind, KpiSummary, StackedRow,
    VelocityChart, VelocityDay, TOP_COMPANY_ROWS,
};
pub use dashboard::{
    DashboardAts, DashboardCompany, DashboardStats, DashboardTotals, StatusCounts,
};
pub use search::opportunity_search_document;
pub use tracker_io::{
    compute_pipeline_stats, AtsCount, CompanyCount, DateCount, KindSplitStats, PipelineStats,
    ResumeCount, StatusCount, TotalsStats, TrackCount, TrackerApplicationRow, TrackerLedgerFile,
    WaveCount, CAMPAIGN_START_DATE,
};
pub use view::{
    FilterOptions, LedgerQuery, LedgerSort, LedgerView, SortDir, SortKey, StatusFilter,
    DEFAULT_PAGE_SIZE,
};

/// Why a tracker ledger could not be loaded.
#[derive(Debug, Error)]
pub enum LedgerError {
    #[error("ledger JSON does not match the tracker schema: {0}")]
    Json(#[from] serde_json::Error),
    #[error("application row {index} ('{id}') is invalid: {source}")]
    InvalidRow {
        index: usize,
        id: String,
        #[source]
        source: DomainError,
    },
    #[error("search index build failed: {0}")]
    Search(#[from] SearchError),
}

/// A validated tracker ledger with its opportunity search index.
#[derive(Debug, Clone)]
pub struct Ledger {
    daily_goal: u16,
    campaign_name: String,
    updated_at: String,
    opportunities: Vec<Opportunity>,
    index: HybridIndex,
}

impl Ledger {
    /// Parses `applications.json` text, failing on the first row that violates the domain.
    pub fn from_tracker_json(raw: &str) -> Result<Self, LedgerError> {
        Self::from_tracker_file(serde_json::from_str(raw)?)
    }

    pub fn from_tracker_file(file: TrackerLedgerFile) -> Result<Self, LedgerError> {
        let opportunities = file
            .applications
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let id = row.id.clone();
                row.into_opportunity()
                    .map_err(|source| LedgerError::InvalidRow { index, id, source })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let index = HybridIndex::from_documents(
            opportunities
                .iter()
                .map(opportunity_search_document)
                .collect(),
        )?;
        Ok(Self {
            daily_goal: file.daily_goal,
            campaign_name: file.campaign_name,
            updated_at: file.updated_at,
            opportunities,
            index,
        })
    }

    pub fn opportunities(&self) -> &[Opportunity] {
        &self.opportunities
    }

    /// Pipeline stats with `today` as the campaign day for daily counts.
    pub fn stats(&self, today: &CalendarDate) -> PipelineStats {
        compute_pipeline_stats(
            &self.opportunities,
            self.daily_goal,
            &self.campaign_name,
            &self.updated_at,
            today,
        )
    }

    /// The dashboard view of [`Ledger::stats`].
    pub fn dashboard_stats(&self, today: &CalendarDate) -> DashboardStats {
        self.stats(today).into()
    }

    /// KPI and chart values for the dashboard overview on campaign day `today`.
    pub fn dashboard_charts(&self, today: &CalendarDate) -> DashboardCharts {
        DashboardCharts::from_stats(&self.dashboard_stats(today))
    }

    /// Ranks opportunities with the same BM25 + vector RRF-60 engine as `GET /api/search`.
    pub fn search(&self, query: &str, limit: usize) -> Result<SearchPage, SearchError> {
        self.index
            .search(&SearchQuery::new(query).with_limit(limit))
    }
}

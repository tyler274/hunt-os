#![forbid(unsafe_code)]

//! Browser bindings for the HuntOS dashboard. Every export is a thin JSON adapter over a pure
//! Rust function in `hunt-ledger` or `hunt-domain` (including the Work Style Assessment engine);
//! no logic lives here. The typed Rust APIs are the product: the Leptos UI calls them directly,
//! and this adapter goes away with `app.js`.
//!
//! This module never touches secrets, Gmail, SQLite, browser automation, or network ATS calls.
//! It receives data the page already fetched and returns derived views.

pub mod assessment;

use hunt_domain::CalendarDate;
use hunt_ledger::{ApplyQueueQuery, Ledger, LedgerQuery};
use wasm_bindgen::prelude::*;

/// Capabilities this build exports, so the dashboard can feature-detect new ones.
pub const CAPABILITIES: [&str; 6] = [
    "pipeline_stats",
    "opportunity_search",
    "ledger_view",
    "dashboard_charts",
    "work_style_assessment",
    "apply_queue_ranking",
];

/// Reports the crate version and exported capabilities as JSON.
#[wasm_bindgen(js_name = engineInfo)]
pub fn engine_info() -> String {
    serde_json::json!({
        "engine": "hunt-wasm",
        "version": env!("CARGO_PKG_VERSION"),
        "capabilities": CAPABILITIES,
    })
    .to_string()
}

/// A validated ledger loaded into WASM memory.
#[wasm_bindgen]
#[derive(Debug)]
pub struct LedgerEngine {
    ledger: Ledger,
}

#[wasm_bindgen]
impl LedgerEngine {
    /// Parses `applications.json` text. Throws with the first invalid row instead of guessing.
    #[wasm_bindgen(constructor)]
    pub fn new(ledger_json: &str) -> Result<LedgerEngine, JsError> {
        Ok(Self {
            ledger: Ledger::from_tracker_json(ledger_json)?,
        })
    }

    #[wasm_bindgen(getter)]
    pub fn len(&self) -> usize {
        self.ledger.opportunities().len()
    }

    #[wasm_bindgen(js_name = isEmpty)]
    pub fn is_empty(&self) -> bool {
        self.ledger.opportunities().is_empty()
    }

    /// Pipeline stats in the `stats.json` / `GET /api/stats` shape for campaign day `today`
    /// (`YYYY-MM-DD`).
    #[wasm_bindgen(js_name = statsJson)]
    pub fn stats_json(&self, today: &str) -> Result<String, JsError> {
        let today = CalendarDate::parse(today)?;
        Ok(serde_json::to_string(&self.ledger.stats(&today))?)
    }

    /// Dashboard stats view (totals, splits, and status pill counts) derived from `statsJson`.
    #[wasm_bindgen(js_name = dashboardStatsJson)]
    pub fn dashboard_stats_json(&self, today: &str) -> Result<String, JsError> {
        let today = CalendarDate::parse(today)?;
        Ok(serde_json::to_string(&self.ledger.dashboard_stats(&today))?)
    }

    /// Ranked opportunity hits in the `hunt-search` `SearchPage` shape.
    #[wasm_bindgen(js_name = searchJson)]
    pub fn search_json(&self, query: &str, limit: usize) -> Result<String, JsError> {
        Ok(serde_json::to_string(&self.ledger.search(query, limit)?)?)
    }

    /// KPI and chart values (`DashboardCharts`) for the overview tab on campaign day `today`.
    #[wasm_bindgen(js_name = chartsJson)]
    pub fn charts_json(&self, today: &str) -> Result<String, JsError> {
        let today = CalendarDate::parse(today)?;
        Ok(serde_json::to_string(
            &self.ledger.dashboard_charts(&today),
        )?)
    }

    /// Filters, sorts and paginates the ledger table. Takes a `LedgerQuery` and returns a
    /// `LedgerView` whose `rows` index the application array this engine was built from.
    /// Throws on an unknown status, track, ATS or sort key instead of ignoring it.
    #[wasm_bindgen(js_name = viewJson)]
    pub fn view_json(&self, query_json: &str) -> Result<String, JsError> {
        let query: LedgerQuery = serde_json::from_str(query_json)?;
        Ok(serde_json::to_string(&self.ledger.view(&query))?)
    }

    /// Ranks the Apply Queue and suggests the next safe batch on campaign day `today`. Takes an
    /// `ApplyQueueQuery` whose `verdicts` are the `GET /api/apply/queue` roles; returns an
    /// `ApplyQueueView` whose rows index this engine's application array.
    #[wasm_bindgen(js_name = applyQueueJson)]
    pub fn apply_queue_json(&self, query_json: &str, today: &str) -> Result<String, JsError> {
        let query: ApplyQueueQuery = serde_json::from_str(query_json)?;
        let today = CalendarDate::parse(today)?;
        Ok(serde_json::to_string(
            &self.ledger.apply_queue(&query, &today),
        )?)
    }
}

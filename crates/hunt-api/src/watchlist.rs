//! Company watchlist wire types.
//!
//! The shapes match the JSON `hunt serve` returns for `/api/watchlist`, which
//! serializes the store records directly. This module does not store a
//! watchlist and does not scan boards; it only names the records the dashboard
//! reads and writes. Enums stay strings here so the crate does not depend on
//! the store.

use serde::{Deserialize, Serialize};

/// `GET /api/watchlist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchlistResponse {
    pub companies: Vec<WatchedCompany>,
    pub postings: Vec<DiscoveredPosting>,
    pub summary: WatchlistSummary,
    #[serde(default)]
    pub auto_synced: Option<WatchlistSyncReport>,
    #[serde(default)]
    pub mode: String,
}

/// Counts on the watchlist summary strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WatchlistSummary {
    #[serde(default)]
    pub total_companies: usize,
    #[serde(default)]
    pub enabled_companies: usize,
    #[serde(default)]
    pub high_priority: usize,
    #[serde(default)]
    pub total_applied: usize,
    #[serde(default)]
    pub total_open: usize,
    #[serde(default)]
    pub total_new: usize,
    #[serde(default)]
    pub companies_with_new: usize,
}

/// One employer the operator is watching.
///
/// `ats` is a snake_case platform name (`greenhouse`, `ashby`, `workday`, …)
/// and `priority` is `high`, `normal`, or `low`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedCompany {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub ats: String,
    #[serde(default)]
    pub board_token: String,
    #[serde(default)]
    pub careers_url: String,
    #[serde(default = "normal_priority")]
    pub priority: String,
    #[serde(default = "default_true")]
    pub watch_enabled: bool,
    #[serde(default)]
    pub keyword_filter: String,
    /// Operator notes. A published snapshot must not carry these.
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub applied_count: usize,
    #[serde(default)]
    pub open_count: usize,
    #[serde(default)]
    pub new_count: usize,
    #[serde(default)]
    pub last_scanned_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

/// A posting found by scanning a watched company.
///
/// `status` is `new`, `queued`, `applied`, or `dismissed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPosting {
    pub id: String,
    #[serde(default)]
    pub company_id: String,
    #[serde(default)]
    pub company_name: String,
    #[serde(default)]
    pub company_slug: String,
    #[serde(default)]
    pub req_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub remote_eligible: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub ats: String,
    #[serde(default = "new_status")]
    pub status: String,
    #[serde(default)]
    pub first_seen_at: String,
    #[serde(default)]
    pub last_seen_at: String,
}

/// How a sync from tracked applications changed the watchlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WatchlistSyncReport {
    #[serde(default)]
    pub companies_synced: usize,
    #[serde(default)]
    pub companies_created: usize,
    #[serde(default)]
    pub companies_updated: usize,
    #[serde(default)]
    pub postings_marked_applied: usize,
}

/// What one company scan changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchlistIngestReport {
    #[serde(default)]
    pub company_id: String,
    #[serde(default)]
    pub company_name: String,
    #[serde(default)]
    pub fetched_count: usize,
    #[serde(default)]
    pub new_count: usize,
    #[serde(default)]
    pub already_applied_count: usize,
    #[serde(default)]
    pub existing_count: usize,
    #[serde(default)]
    pub open_count: usize,
    #[serde(default)]
    pub total_new_for_company: usize,
}

/// `POST /api/watchlist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewWatchedCompany {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ats: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub careers_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyword_filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// `PATCH /api/watchlist/{id}`. Absent fields are left unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WatchedCompanyPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyword_filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// `{"company": ..., "summary": ...}` returned by create and update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedCompanyResponse {
    pub company: WatchedCompany,
    #[serde(default)]
    pub summary: Option<WatchlistSummary>,
}

/// `DELETE /api/watchlist/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteWatchedCompanyResponse {
    pub deleted: bool,
    pub id: String,
    #[serde(default)]
    pub summary: Option<WatchlistSummary>,
}

/// `POST /api/watchlist/sync-from-apps`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchlistSyncResponse {
    #[serde(default)]
    pub report: WatchlistSyncReport,
    #[serde(default)]
    pub companies: Vec<WatchedCompany>,
    #[serde(default)]
    pub postings: Vec<DiscoveredPosting>,
    #[serde(default)]
    pub summary: WatchlistSummary,
    #[serde(default)]
    pub mode: String,
}

/// One company inside a `POST /api/watchlist/scan` result list.
///
/// A skipped company carries `reason`; a failed one carries `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanResultItem {
    #[serde(default)]
    pub company_id: String,
    #[serde(default)]
    pub company_name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub report: Option<WatchlistIngestReport>,
}

/// `POST /api/watchlist/{id}/scan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanCompanyResponse {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub skipped_reason: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub report: Option<WatchlistIngestReport>,
    #[serde(default)]
    pub company: Option<WatchedCompany>,
    #[serde(default)]
    pub postings: Vec<DiscoveredPosting>,
    #[serde(default)]
    pub summary: Option<WatchlistSummary>,
    #[serde(default)]
    pub mode: String,
}

/// `POST /api/watchlist/scan`. An empty body scans the server default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanWatchlistRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `POST /api/watchlist/scan` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanWatchlistResponse {
    #[serde(default)]
    pub targeted: usize,
    #[serde(default)]
    pub scanned: usize,
    #[serde(default)]
    pub skipped: usize,
    #[serde(default)]
    pub failed: usize,
    #[serde(default)]
    pub newly_discovered: usize,
    #[serde(default)]
    pub results: Vec<ScanResultItem>,
    #[serde(default)]
    pub companies: Vec<WatchedCompany>,
    #[serde(default)]
    pub postings: Vec<DiscoveredPosting>,
    #[serde(default)]
    pub summary: Option<WatchlistSummary>,
    #[serde(default)]
    pub mode: String,
}

/// `POST /api/watchlist/postings/{id}/queue` and `.../dismiss`.
///
/// Queue also returns the created opportunity; the view only needs the posting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostingActionResponse {
    pub posting: DiscoveredPosting,
    #[serde(default)]
    pub summary: Option<WatchlistSummary>,
}

fn default_true() -> bool {
    true
}

fn normal_priority() -> String {
    "normal".to_owned()
}

fn new_status() -> String {
    "new".to_owned()
}

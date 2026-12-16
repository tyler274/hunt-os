#![forbid(unsafe_code)]

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Outcome of a single `upsert_opportunity` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertOutcome {
    Inserted,
    Updated,
}

/// Summary returned by `SqliteStore::import_tracker_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub total_in_file: usize,
    pub inserted: usize,
    pub updated: usize,
    pub skipped_duplicates: usize,
    pub daily_goal: u16,
    pub campaign_name: String,
}

/// Summary returned by `SqliteStore::export_public_snapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub records_exported: usize,
    pub applications_path: PathBuf,
    pub stats_path: PathBuf,
}

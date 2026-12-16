#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;

use hunt_store::SqliteStore;

#[test]
fn optional_live_tracker_json_imports_losslessly_and_exports_zero_pii() {
    let Ok(path) = std::env::var("HUNT_LIVE_TRACKER_JSON") else {
        return;
    };
    let raw = fs::read_to_string(Path::new(&path)).expect("read tracker json");
    let mut store = SqliteStore::open_in_memory().expect("open sqlite");
    let report = store
        .import_tracker_json(&raw)
        .expect("lossless live tracker import");
    assert_eq!(report.skipped_duplicates, 0);
    assert_eq!(report.inserted, report.total_in_file);

    let reimport = store
        .import_tracker_json(&raw)
        .expect("idempotent re-import");
    assert_eq!(reimport.inserted, 0);
    assert_eq!(reimport.updated, report.total_in_file);

    let stats = store
        .compute_stats(
            report.daily_goal,
            &report.campaign_name,
            "2026-12-15T00:00:00Z",
            &hunt_store::campaign_today(),
        )
        .expect("compute stats");
    assert_eq!(stats.totals.all, report.total_in_file);

    let tmp_dir = std::env::temp_dir().join(format!("hunt-live-export-{}", std::process::id()));
    let export = store
        .export_public_snapshot(
            &tmp_dir,
            report.daily_goal,
            &report.campaign_name,
            "2026-12-15T00:00:00Z",
        )
        .expect("zero-pii public export of live dataset");
    assert_eq!(export.records_exported, report.total_in_file);
    let _ = fs::remove_dir_all(&tmp_dir);
}

#![forbid(unsafe_code)]

//! Pins native `hunt-ledger` output on the demo fixture. `scripts/check-wasm-parity.mjs` runs
//! the compiled `hunt-wasm` module on the same fixture and compares it against the same golden
//! file, so native and browser results cannot drift apart.
//!
//! Regenerate the golden file with `HUNT_BLESS=1 cargo test -p hunt-ledger --test parity`.

use std::fs;
use std::path::PathBuf;

use hunt_domain::CalendarDate;
use hunt_ledger::Ledger;
use serde_json::{json, Map, Value};

/// Queries exercised by both the native test and the WASM parity script.
const PARITY_QUERIES: [&str; 8] = [
    "",
    "rust",
    "nimbus",
    "kubernets",
    "gpu compiler",
    "fpga cuda",
    "interview",
    "zzzz-nomatch",
];
const PARITY_LIMIT: usize = 20;
/// Campaign day the fixture is evaluated on: the America/Phoenix date of its `updatedAt`.
const PARITY_TODAY: &str = "2026-12-15";

fn parity_today() -> CalendarDate {
    CalendarDate::parse(PARITY_TODAY).expect("valid parity day")
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn native_output() -> Value {
    let raw = fs::read_to_string(fixture_dir().join("demo-ledger.json")).expect("read fixture");
    let ledger = Ledger::from_tracker_json(&raw).expect("fixture is a valid ledger");
    let mut search = Map::new();
    for query in PARITY_QUERIES {
        let page = ledger.search(query, PARITY_LIMIT).expect("search");
        search.insert(query.to_owned(), serde_json::to_value(page).expect("page"));
    }
    json!({
        "queries": PARITY_QUERIES,
        "limit": PARITY_LIMIT,
        "today": PARITY_TODAY,
        "stats": ledger.stats(&parity_today()),
        "dashboardStats": ledger.dashboard_stats(&parity_today()),
        "search": search,
    })
}

#[test]
fn native_ledger_output_matches_golden() {
    let golden_path = fixture_dir().join("demo-expected.json");
    let mut actual = serde_json::to_string_pretty(&native_output()).expect("serialize");
    actual.push('\n');
    if std::env::var_os("HUNT_BLESS").is_some() {
        fs::write(&golden_path, &actual).expect("write golden");
        return;
    }
    let golden =
        fs::read_to_string(&golden_path).expect("read golden (run with HUNT_BLESS=1 to create)");
    assert!(
        actual == golden,
        "native output drifted from {golden_path:?}; rerun with HUNT_BLESS=1 and review the diff"
    );
}

#[test]
fn dashboard_stats_agree_with_pipeline_stats() {
    let raw = fs::read_to_string(fixture_dir().join("demo-ledger.json")).expect("read fixture");
    let ledger = Ledger::from_tracker_json(&raw).expect("fixture is a valid ledger");
    let stats = ledger.stats(&parity_today());
    let dash = ledger.dashboard_stats(&parity_today());

    assert_eq!(dash.totals.pipeline, stats.totals);
    let pills = &dash.status_counts;
    let pill_sum = pills.interview
        + pills.submitted
        + pills.ready_to_submit
        + pills.action_needed
        + pills.already_applied_prior
        + pills.queued
        + pills.declined;
    assert_eq!(pill_sum, stats.totals.all);
    assert_eq!(pills.interview, stats.totals.interviews);

    for company in &dash.by_company {
        let parts = company.interview
            + company.submitted
            + company.prior
            + company.ready_action
            + company.queued;
        assert!(parts <= company.total, "{company:?}");
    }
    for ats in &dash.by_ats {
        assert_eq!(
            ats.auto_submitted + ats.one_click_user + ats.manual_queued,
            ats.total,
            "{ats:?}"
        );
    }
}

#[test]
fn invalid_row_fails_loudly_with_its_index() {
    let raw = fs::read_to_string(fixture_dir().join("demo-ledger.json")).expect("read fixture");
    let mut doc: Value = serde_json::from_str(&raw).expect("json");
    doc["applications"][3]["status"] = json!("offer");
    let err = Ledger::from_tracker_json(&doc.to_string()).expect_err("unknown status rejected");
    let message = err.to_string();
    assert!(message.contains("row 3"), "{message}");
    assert!(message.contains("offer"), "{message}");
}

#[test]
fn search_ranks_opportunities_and_honors_typos() {
    let raw = fs::read_to_string(fixture_dir().join("demo-ledger.json")).expect("read fixture");
    let ledger = Ledger::from_tracker_json(&raw).expect("fixture is a valid ledger");

    let nimbus = ledger.search("nimbus", 20).expect("search");
    assert_eq!(nimbus.total, 3);
    assert!(nimbus
        .hits
        .iter()
        .all(|h| h.title.starts_with("Nimbus Cloud")));

    let typo = ledger.search("kubernets", 20).expect("search");
    assert!(
        typo.hits[0].title.contains("Kubernetes"),
        "{:?}",
        typo.hits[0]
    );

    assert_eq!(ledger.search("zzzz-nomatch", 20).expect("search").total, 0);
}

#![forbid(unsafe_code)]

//! Pins native `hunt-ledger` output on the demo fixture. `hunt check-wasm-parity` runs the
//! same fixture through the JSON exports `hunt-wasm` compiles into the browser bundle and
//! compares it against the same golden file, so native and browser results cannot drift apart.
//!
//! Regenerate the golden file with `HUNT_BLESS=1 cargo test -p hunt-ledger --test parity`.

use std::fs;
use std::path::PathBuf;

use hunt_domain::CalendarDate;
use hunt_ledger::{ApplyQueueQuery, BatchSuggestion, Ledger, LedgerQuery, Readiness};
use serde::de::DeserializeOwned;
use serde::Serialize;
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

fn demo_ledger() -> Ledger {
    let raw = fs::read_to_string(fixture_dir().join("demo-ledger.json")).expect("read fixture");
    Ledger::from_tracker_json(&raw).expect("fixture is a valid ledger")
}

/// A named query shared with the WASM parity script. Each one goes through the same JSON parsing
/// as the browser, so invalid ones must fail natively exactly as they do in WASM.
#[derive(Clone)]
struct Case {
    name: String,
    raw: String,
    valid: bool,
}

/// Loads `{ "valid": [{name, query}], "invalid": [{name, raw}] }` from a fixture file.
fn cases_from(file: &str) -> Vec<Case> {
    let raw = fs::read_to_string(fixture_dir().join(file)).expect("read cases");
    let doc: Value = serde_json::from_str(&raw).expect("cases json");
    let cases = |group: &str, valid: bool| -> Vec<Case> {
        doc[group]
            .as_array()
            .expect("case group")
            .iter()
            .map(|case| Case {
                name: case["name"].as_str().expect("name").to_owned(),
                raw: if valid {
                    case["query"].to_string()
                } else {
                    case["raw"].as_str().expect("raw").to_owned()
                },
                valid,
            })
            .collect()
    };
    let mut all = cases("valid", true);
    all.extend(cases("invalid", false));
    all
}

fn view_cases() -> Vec<Case> {
    cases_from("view-queries.json")
}

fn apply_queue_cases() -> Vec<Case> {
    cases_from("apply-queue-cases.json")
}

/// `{ "ok": output }` or `{ "error": message }`, the shape the WASM script records for a throw.
fn outcome<Q: DeserializeOwned, T: Serialize>(raw: &str, run: impl FnOnce(Q) -> T) -> Value {
    match serde_json::from_str::<Q>(raw) {
        Ok(query) => json!({ "ok": run(query) }),
        Err(err) => json!({ "error": err.to_string() }),
    }
}

fn view_result(ledger: &Ledger, raw: &str) -> Value {
    outcome(raw, |query: LedgerQuery| ledger.view(&query))
}

fn apply_queue_result(ledger: &Ledger, raw: &str) -> Value {
    outcome(raw, |query: ApplyQueueQuery| {
        ledger.apply_queue(&query, &parity_today())
    })
}

fn run_in_order(cases: &[Case], run: impl Fn(&str) -> Value) -> Map<String, Value> {
    cases
        .iter()
        .map(|case| (case.name.clone(), run(&case.raw)))
        .collect()
}

fn views_in_order(ledger: &Ledger, cases: &[Case]) -> Map<String, Value> {
    run_in_order(cases, |raw| view_result(ledger, raw))
}

fn apply_queues_in_order(ledger: &Ledger, cases: &[Case]) -> Map<String, Value> {
    run_in_order(cases, |raw| apply_queue_result(ledger, raw))
}

fn native_output() -> Value {
    let ledger = demo_ledger();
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
        "charts": ledger.dashboard_charts(&parity_today()),
        "views": views_in_order(&ledger, &view_cases()),
        "applyQueue": apply_queues_in_order(&ledger, &apply_queue_cases()),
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
        + pills.declined
        + pills.closed;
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
fn closed_postings_are_counted_apart_from_declines_and_submissions() {
    let raw = fs::read_to_string(fixture_dir().join("demo-ledger.json")).expect("read fixture");
    let base = Ledger::from_tracker_json(&raw).expect("fixture is a valid ledger");
    let before = base.stats(&parity_today()).totals;

    let mut doc: Value = serde_json::from_str(&raw).expect("json");
    let template = doc["applications"][0].clone();
    let closed_row = |id: &str, submitted_via: &str| {
        let mut row = template.clone();
        row["id"] = json!(id);
        row["status"] = json!("closed");
        row["appliedDate"] = json!(PARITY_TODAY);
        row["submittedVia"] = json!(submitted_via);
        row["notes"] = json!("This position has been filled");
        row
    };
    let apps = doc["applications"].as_array_mut().expect("applications");
    apps.push(closed_row("closed-before-submit", "pending"));
    apps.push(closed_row("closed-after-submit", "user_submitted"));
    let ledger = Ledger::from_tracker_json(&doc.to_string()).expect("closed rows import");
    let after = ledger.stats(&parity_today()).totals;

    assert_eq!(after.all, before.all + 2);
    assert_eq!(after.closed, before.closed + 2);
    assert_eq!(after.declined, before.declined);
    // Only the posting that closed after submission keeps its campaign submission.
    assert_eq!(after.submitted_campaign, before.submitted_campaign + 1);
    assert_eq!(after.submitted_today, before.submitted_today + 1);

    let charts = ledger.dashboard_charts(&parity_today());
    let reachable = after.all - after.declined - after.closed;
    assert_eq!(
        charts.kpis.pipeline_pct,
        (after.submitted_campaign * 200 + reachable) / (2 * reachable)
    );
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

#[test]
fn view_output_does_not_depend_on_query_order() {
    let ledger = demo_ledger();
    let cases = view_cases();
    let forward = views_in_order(&ledger, &cases);
    let reversed: Vec<_> = cases.iter().rev().cloned().collect();
    assert_eq!(forward, views_in_order(&ledger, &reversed));
    assert_eq!(
        ledger.dashboard_charts(&parity_today()),
        demo_ledger().dashboard_charts(&parity_today())
    );
}

#[test]
fn invalid_queries_are_rejected_whole() {
    let ledger = demo_ledger();
    let results = view_cases()
        .into_iter()
        .map(|case| (view_result(&ledger, &case.raw), case))
        .chain(
            apply_queue_cases()
                .into_iter()
                .map(|case| (apply_queue_result(&ledger, &case.raw), case)),
        );
    for (result, case) in results {
        let keys: Vec<_> = result.as_object().expect("object").keys().collect();
        let expected = if case.valid { "ok" } else { "error" };
        assert_eq!(keys, [expected], "{}: {result}", case.name);
    }
}

#[test]
fn apply_queue_output_does_not_depend_on_case_order() {
    let ledger = demo_ledger();
    let cases = apply_queue_cases();
    let reversed: Vec<_> = cases.iter().rev().cloned().collect();
    assert_eq!(
        apply_queues_in_order(&ledger, &cases),
        apply_queues_in_order(&ledger, &reversed)
    );
}

#[test]
fn apply_queue_ranks_selected_then_verified_and_caps_the_batch() {
    let ledger = demo_ledger();
    let opps = ledger.opportunities();
    let query = |raw: &str| serde_json::from_str::<ApplyQueueQuery>(raw).expect("query");
    let id = |row: usize| opps[row].id.as_str();

    let pending = ledger.apply_queue(&ApplyQueueQuery::default(), &parity_today());
    assert!(pending.blocked.is_empty());
    assert!(pending
        .ready
        .iter()
        .all(|c| c.readiness == Readiness::Pending && opps[c.row].status.is_pre_submission()));
    assert_eq!(pending.matching, pending.ready.len());
    assert_eq!(pending.suggestion, BatchSuggestion::NoEligibleRoles);

    let mixed = ledger.apply_queue(
        &query(
            r#"{"selected":["lumen-health-b2b-04"],"verdicts":[
                {"opportunity_id":"aurora-photonics-fpga-01","eligible":true,"resume_verified":true},
                {"opportunity_id":"forge-infra-b2b-05","eligible":true,"resume_verified":false},
                {"opportunity_id":"civic-mesh-web-01","eligible":false,"resume_verified":false,"reason":"cap"}]}"#,
        ),
        &parity_today(),
    );
    let order: Vec<_> = mixed.ready.iter().map(|c| id(c.row)).collect();
    assert_eq!(
        order,
        [
            "lumen-health-b2b-04",
            "aurora-photonics-fpga-01",
            "forge-infra-b2b-05"
        ]
    );
    assert_eq!(mixed.blocked.len(), 1);
    assert_eq!(id(mixed.blocked[0].row), "civic-mesh-web-01");
    let BatchSuggestion::Batch {
        rows,
        verified,
        remaining,
        ..
    } = &mixed.suggestion
    else {
        panic!("expected a batch: {:?}", mixed.suggestion);
    };
    assert_eq!(
        *remaining,
        ledger.stats(&parity_today()).totals.goal_remaining()
    );
    assert_eq!(*verified, 1);
    assert_eq!(
        rows.iter().map(|&r| id(r)).collect::<Vec<_>>(),
        ["aurora-photonics-fpga-01"]
    );
}

#[test]
fn ledger_view_filters_sorts_and_pages() {
    let ledger = demo_ledger();
    let opps = ledger.opportunities();
    let parse = |raw: &str| serde_json::from_str::<LedgerQuery>(raw).expect("query");

    let all = ledger.view(&LedgerQuery::default());
    assert_eq!(all.rows.len(), opps.len());
    assert!(!all.has_filters);
    let dates: Vec<_> = all
        .rows
        .iter()
        .filter_map(|&i| opps[i].applied_date.as_deref())
        .collect();
    assert!(
        dates.windows(2).all(|w| w[0] >= w[1]),
        "newest first: {dates:?}"
    );
    assert!(
        all.rows
            .iter()
            .skip_while(|&&i| opps[i].applied_date.is_some())
            .all(|&i| opps[i].applied_date.is_none()),
        "undated rows sort last"
    );

    let paged = ledger.view(&parse(
        r#"{"status":"all","sort":{"key":"company","dir":"asc"},"page":99,"pageSize":5,"showAll":false}"#,
    ));
    assert_eq!(paged.total_pages, opps.len().div_ceil(5));
    assert_eq!(paged.page, paged.total_pages);
    assert_eq!(paged.end, opps.len());

    let action = ledger.view(&parse(
        r#"{"status":"action_group","sort":{"key":"role","dir":"desc"},"page":1,"pageSize":30,"showAll":false}"#,
    ));
    assert!(action.has_filters);
    assert!(!action.rows.is_empty());
    assert!(action.rows.iter().all(|&i| matches!(
        opps[i].status.as_tracker_str(),
        "ready_to_submit" | "action_needed"
    )));

    let nimbus = ledger.view(&parse(
        r#"{"search":"nimbus","status":"all","sort":{"key":"track","dir":"asc"},"page":1,"pageSize":30,"showAll":false}"#,
    ));
    assert_eq!(nimbus.rows.len(), 3);
    assert_eq!(nimbus.options.companies.len(), all.options.companies.len());
}

#[test]
fn chart_math_is_consistent_with_stats() {
    let ledger = demo_ledger();
    let stats = ledger.dashboard_stats(&parity_today());
    let charts = ledger.dashboard_charts(&parity_today());

    assert_eq!(
        charts.kpis.submitted,
        stats.totals.pipeline.submitted_campaign
    );
    assert!(charts.kpis.goal_pct <= 100);
    assert_eq!(charts.velocity.days.len(), stats.by_date.len());
    for chart in [&charts.tracks, &charts.ats, &charts.companies] {
        assert!(chart
            .iter()
            .any(|row| row.segments.iter().map(|s| s.fraction).sum::<f64>() > 0.0));
        for row in chart {
            let total: usize = row.segments.iter().map(|s| s.value).sum();
            assert!(total <= row.total, "{row:?}");
            assert!(row
                .segments
                .iter()
                .all(|s| (0.0..=1.0).contains(&s.fraction)));
        }
    }
    assert!(charts.companies.len() <= hunt_ledger::TOP_COMPANY_ROWS);
    assert!(charts
        .funnel
        .iter()
        .all(|stage| (0.0..=1.0).contains(&stage.fraction)));
    assert!(charts.funnel.iter().any(|stage| stage.fraction == 1.0));
}

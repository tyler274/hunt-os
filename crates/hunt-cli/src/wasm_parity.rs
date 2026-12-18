//! Native/WASM parity gate for the demo ledger fixture.
//!
//! Loads the committed `apps/ui/static/assets/wasm/hunt_wasm_bg.wasm` and runs the
//! same JSON exports the browser calls. Their parsed output is compared with
//! `demo-expected.json`, the golden `cargo test -p hunt-ledger --test parity` pins.
//! Executing the committed bytes means a stale bundle fails here; CI also rebuilds
//! the bundle in the same job and fails on any diff.
//!
//! An export that throws is recorded as `{ "error": message }` and never as a
//! partial JSON result.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Map, Value};

use crate::wasm_host::{WasmBundle, WasmEngine, WasmOutcome};

/// Capabilities the dashboard and the old Node gate both require from `engineInfo()`.
const REQUIRED_CAPABILITIES: [&str; 5] = [
    "pipeline_stats",
    "opportunity_search",
    "ledger_view",
    "dashboard_charts",
    "apply_queue_ranking",
];

const LEDGER_FILE: &str = "demo-ledger.json";
const GOLDEN_FILE: &str = "demo-expected.json";
const VIEW_CASES_FILE: &str = "view-queries.json";
const APPLY_QUEUE_CASES_FILE: &str = "apply-queue-cases.json";

/// How many times `--bench` repeats each call after one warmup.
const BENCH_ITERATIONS: u32 = 200;

/// Options for `hunt check-wasm-parity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmParityOptions {
    /// Checkout root. The command reads `apps/ui/static/assets/wasm` and
    /// `crates/hunt-ledger/tests/fixtures` underneath it.
    pub root: PathBuf,
    /// Prints per-operation timings after the comparison. Timings never change
    /// the pass/fail result.
    pub bench: bool,
}

/// One named query from a fixture file, already in the JSON text the browser sends.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Case {
    name: String,
    raw: String,
}

/// Why [`run_check_wasm_parity`] failed. A mismatch is already written to stderr.
#[derive(Debug)]
pub(crate) enum WasmParityError {
    Read {
        path: PathBuf,
        source: io::Error,
    },
    Fixture {
        path: PathBuf,
        detail: String,
    },
    Engine {
        detail: String,
    },
    /// `lines` is what stderr received, so a test can name the drifted case.
    Mismatch {
        lines: Vec<String>,
    },
}

impl std::fmt::Display for WasmParityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { path, source } => write!(
                f,
                "check-wasm-parity: failed to read {}: {source}",
                path.display()
            ),
            Self::Fixture { path, detail } => {
                write!(f, "check-wasm-parity: {}: {detail}", path.display())
            }
            Self::Engine { detail } => write!(f, "check-wasm-parity: {detail}"),
            Self::Mismatch { lines } => write!(f, "{}", lines.join("\n")),
        }
    }
}

/// Lines the command prints. `failures` already went to stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WasmParityReport {
    pub lines: Vec<String>,
}

impl WasmParityReport {
    pub(crate) fn format(&self) -> String {
        self.lines.join("\n")
    }
}

/// Compares the demo ledger against the native golden and returns the same lines
/// the Node gate printed. A mismatch is written to stderr first.
pub(crate) fn run_check_wasm_parity(
    opts: &WasmParityOptions,
) -> Result<WasmParityReport, WasmParityError> {
    let wasm_dir = opts.root.join("apps/ui/static/assets/wasm");
    let fixture_dir = opts.root.join("crates/hunt-ledger/tests/fixtures");
    // The committed module is what the browser loads. A missing or unloadable
    // module fails the gate; CI also rebuilds the bundle and requires a clean diff.
    require_bundle(&wasm_dir)?;
    let bundle = WasmBundle::open(&wasm_dir.join("hunt_wasm_bg.wasm"))
        .map_err(|detail| WasmParityError::Engine { detail })?;

    let ledger_json = read_text(&fixture_dir.join(LEDGER_FILE))?;
    let golden: Value = read_json(&fixture_dir.join(GOLDEN_FILE))?;
    let view_cases = read_cases(&fixture_dir.join(VIEW_CASES_FILE))?;
    let apply_queue_cases = read_cases(&fixture_dir.join(APPLY_QUEUE_CASES_FILE))?;

    let mut engine = bundle
        .ledger(&ledger_json)
        .map_err(|detail| WasmParityError::Engine { detail })?;
    let actual = engine.actual(&golden, &view_cases, &apply_queue_cases)?;
    let info = engine_info(&bundle)?;

    let mut failures = Vec::new();
    let missing = missing_capabilities(&info);
    if !missing.is_empty() {
        failures.push(format!(
            "FAIL: engineInfo() is missing capabilities: {}",
            missing.join(", ")
        ));
    }
    // Name the case before the line diff. A caller can see which query drifted
    // without reading the canonical JSON.
    failures.extend(named_differences(&actual, &golden));
    if let Some(diff) = first_difference(&canonical_text(&actual), &canonical_text(&golden)) {
        failures.push(diff);
    }

    let mut lines = vec![format!(
        "hunt-wasm {} capabilities={}",
        info.version,
        info.capabilities.join(",")
    )];
    if opts.bench {
        lines.extend(benchmarks(
            &bundle,
            &mut engine,
            &ledger_json,
            &view_cases,
            &apply_queue_cases,
            &golden,
        )?);
    }
    if !failures.is_empty() {
        let mut stderr = io::stderr().lock();
        for failure in &failures {
            let _ = writeln!(stderr, "{failure}");
        }
        return Err(WasmParityError::Mismatch { lines: failures });
    }
    let views = object_len(actual.get("views"));
    let queues = object_len(actual.get("applyQueue"));
    let queries = array_len(golden.get("queries"));
    lines.push(format!(
        "OK: WASM stats, dashboard stats, charts, {views} ledger views, {queues} apply queues, and {queries} search queries match the native golden exactly"
    ));
    Ok(WasmParityReport { lines })
}

/// `engineInfo()`: the version and capability list the committed bundle exports.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EngineInfo {
    version: String,
    capabilities: Vec<String>,
}

/// Parses `engineInfo()` from the committed module.
fn engine_info(bundle: &WasmBundle) -> Result<EngineInfo, WasmParityError> {
    let json = bundle
        .engine_info()
        .map_err(|detail| WasmParityError::Engine { detail })?;
    let doc: Value = serde_json::from_str(&json).map_err(|err| WasmParityError::Engine {
        detail: format!("engineInfo() returned JSON the gate cannot read: {err}"),
    })?;
    let version =
        doc.get("version")
            .and_then(Value::as_str)
            .ok_or_else(|| WasmParityError::Engine {
                detail: "engineInfo() has no version string".to_owned(),
            })?;
    let capabilities = doc
        .get("capabilities")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|items| !items.is_empty())
        .ok_or_else(|| WasmParityError::Engine {
            detail: "engineInfo() has no capabilities".to_owned(),
        })?;
    Ok(EngineInfo {
        version: version.to_owned(),
        capabilities,
    })
}

fn missing_capabilities(info: &EngineInfo) -> Vec<&'static str> {
    REQUIRED_CAPABILITIES
        .into_iter()
        .filter(|cap| !info.capabilities.iter().any(|have| have == cap))
        .collect()
}

impl WasmEngine {
    /// The document the Node gate built: golden queries, both case groups, and
    /// every JSON export, with thrown queries recorded as `{ "error": message }`.
    fn actual(
        &mut self,
        golden: &Value,
        view_cases: &(Vec<Case>, Vec<Case>),
        apply_queue_cases: &(Vec<Case>, Vec<Case>),
    ) -> Result<Value, WasmParityError> {
        let queries = string_array(golden, "queries")?;
        let limit = golden
            .get("limit")
            .and_then(Value::as_u64)
            .ok_or_else(|| fixture_error(GOLDEN_FILE, "limit is not a number"))?;
        let today = golden
            .get("today")
            .and_then(Value::as_str)
            .ok_or_else(|| fixture_error(GOLDEN_FILE, "today is not a string"))?;
        let search = self.search_map(&queries, limit)?;
        let views = self.case_map(view_cases, |engine, raw| engine.view_json(raw))?;
        let apply_queue = self.case_map(apply_queue_cases, |engine, raw| {
            engine.apply_queue_json(raw, today)
        })?;
        let stats_outcome = self.stats_json(today);
        let stats = self.parsed_ok("statsJson", stats_outcome)?;
        let dashboard_outcome = self.dashboard_stats_json(today);
        let dashboard_stats = self.parsed_ok("dashboardStatsJson", dashboard_outcome)?;
        let charts_outcome = self.charts_json(today);
        let charts = self.parsed_ok("chartsJson", charts_outcome)?;
        Ok(serde_json::json!({
            "queries": queries,
            "limit": limit,
            "today": today,
            "stats": stats,
            "dashboardStats": dashboard_stats,
            "charts": charts,
            "views": views,
            "applyQueue": apply_queue,
            "search": search,
        }))
    }

    fn search_map(
        &mut self,
        queries: &[String],
        limit: u64,
    ) -> Result<Map<String, Value>, WasmParityError> {
        let limit = u32::try_from(limit).map_err(|err| WasmParityError::Engine {
            detail: format!("searchJson limit {limit} does not fit the WASM export: {err}"),
        })?;
        let mut search = Map::new();
        for query in queries {
            let outcome = self.search_json(query, limit);
            search.insert(query.clone(), self.parsed_ok("searchJson", outcome)?);
        }
        Ok(search)
    }

    /// One `{ "ok" }` or `{ "error" }` per case, in fixture order. A thrown export
    /// keeps only its message; its string result is never parsed.
    fn case_map(
        &mut self,
        cases: &(Vec<Case>, Vec<Case>),
        mut run: impl FnMut(&mut Self, &str) -> Result<WasmOutcome, String>,
    ) -> Result<Map<String, Value>, WasmParityError> {
        let mut out = Map::new();
        for case in cases.0.iter().chain(cases.1.iter()) {
            let outcome = run(self, &case.raw).map_err(host_error)?;
            out.insert(case.name.clone(), outcome_value(outcome)?);
        }
        Ok(out)
    }

    /// JSON exports the Node gate parses with `JSON.parse`. A throw is a failure,
    /// not a case outcome: stats, charts, and search never throw on this fixture.
    fn parsed_ok(
        &self,
        name: &str,
        outcome: Result<WasmOutcome, String>,
    ) -> Result<Value, WasmParityError> {
        match outcome.map_err(host_error)? {
            WasmOutcome::Ok(json) => parse_export(name, &json),
            WasmOutcome::Err(message) => Err(WasmParityError::Engine {
                detail: format!("{name} threw: {message}"),
            }),
        }
    }
}

/// `{ "ok": parsed }` or `{ "error": message }`, matching a thrown WASM export.
fn outcome_value(outcome: WasmOutcome) -> Result<Value, WasmParityError> {
    match outcome {
        WasmOutcome::Ok(json) => match serde_json::from_str::<Value>(&json) {
            Ok(value) => Ok(serde_json::json!({ "ok": value })),
            Err(err) => Err(WasmParityError::Engine {
                detail: format!("an export returned JSON the golden cannot store: {err}"),
            }),
        },
        WasmOutcome::Err(message) => Ok(serde_json::json!({ "error": message })),
    }
}

/// Names each drifted search query, ledger view, or apply-queue case.
///
/// The line diff still follows. A caller can see which case moved without
/// reading the canonical JSON, and a success line is never printed alongside.
fn named_differences(actual: &Value, golden: &Value) -> Vec<String> {
    let mut failures = Vec::new();
    if let (Some(actual_search), Some(golden_search)) = (
        actual.get("search").and_then(Value::as_object),
        golden.get("search").and_then(Value::as_object),
    ) {
        let mut queries: Vec<&String> = golden_search.keys().collect();
        queries.sort();
        for query in queries {
            if actual_search.get(query) != golden_search.get(query) {
                failures.push(format!(
                    "FAIL: search query '{query}' differs from native golden"
                ));
            }
        }
    }
    name_case_group(
        &mut failures,
        actual.get("views"),
        golden.get("views"),
        "ledger view",
    );
    name_case_group(
        &mut failures,
        actual.get("applyQueue"),
        golden.get("applyQueue"),
        "apply queue",
    );
    failures
}

fn name_case_group(
    failures: &mut Vec<String>,
    actual: Option<&Value>,
    golden: Option<&Value>,
    kind: &str,
) {
    let (Some(actual), Some(golden)) = (
        actual.and_then(Value::as_object),
        golden.and_then(Value::as_object),
    ) else {
        return;
    };
    let mut names: Vec<&String> = golden.keys().collect();
    names.sort();
    for name in names {
        if actual.get(name) != golden.get(name) {
            failures.push(format!(
                "FAIL: {kind} case '{name}' differs from native golden"
            ));
        }
    }
}

/// Recursively sorts object keys, matching `JSON.stringify` of the Node canonical form.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut sorted = Map::new();
            for key in keys {
                sorted.insert(key.clone(), canonical(&map[key]));
            }
            Value::Object(sorted)
        }
        other => other.clone(),
    }
}

fn canonical_text(value: &Value) -> String {
    serde_json::to_string_pretty(&canonical(value)).unwrap_or_default()
}

/// The first line the Node gate would print, or `None` when the texts match.
///
/// Both texts come from `serde_json::to_string_pretty`, whose trailing newline
/// matches `JSON.stringify(value, null, 2)`.
fn first_difference(actual: &str, golden: &str) -> Option<String> {
    if actual == golden {
        return None;
    }
    let actual_lines: Vec<&str> = actual.split('\n').collect();
    let golden_lines: Vec<&str> = golden.split('\n').collect();
    let idx = actual_lines
        .iter()
        .zip(golden_lines.iter())
        .position(|(left, right)| left != right)
        .unwrap_or_else(|| actual_lines.len().min(golden_lines.len()));
    let native = golden_lines.get(idx).copied().unwrap_or("");
    let wasm = actual_lines.get(idx).copied().unwrap_or("");
    Some(format!(
        "FAIL: WASM output differs from native golden at line {}\n  native: {native}\n  wasm:   {wasm}",
        idx + 1
    ))
}

fn benchmarks(
    bundle: &WasmBundle,
    engine: &mut WasmEngine,
    ledger_json: &str,
    view_cases: &(Vec<Case>, Vec<Case>),
    apply_queue_cases: &(Vec<Case>, Vec<Case>),
    golden: &Value,
) -> Result<Vec<String>, WasmParityError> {
    let today = golden
        .get("today")
        .and_then(Value::as_str)
        .ok_or_else(|| fixture_error(GOLDEN_FILE, "today is not a string"))?;
    let default_view = view_cases
        .0
        .first()
        .map(|case| case.raw.clone())
        .unwrap_or_else(|| "{}".to_owned());
    let mixed_queue = apply_queue_cases
        .0
        .get(1)
        .map(|case| case.raw.clone())
        .unwrap_or_else(|| "{}".to_owned());
    Ok(vec![
        bench("LedgerEngine::new (parse + index)", || {
            let _ = bundle.ledger(ledger_json);
        }),
        bench("statsJson", || {
            let _ = engine.stats_json(today);
        }),
        bench("dashboardStatsJson", || {
            let _ = engine.dashboard_stats_json(today);
        }),
        bench("searchJson('gpu compiler')", || {
            let _ = engine.search_json("gpu compiler", 20);
        }),
        bench("chartsJson", || {
            let _ = engine.charts_json(today);
        }),
        bench("viewJson(default)", || {
            let _ = engine.view_json(&default_view);
        }),
        bench("applyQueueJson(mixed)", || {
            let _ = engine.apply_queue_json(&mixed_queue, today);
        }),
    ])
}

fn bench(label: &str, mut call: impl FnMut()) -> String {
    call();
    let started = Instant::now();
    for _ in 0..BENCH_ITERATIONS {
        call();
    }
    let per_op = started.elapsed().as_secs_f64() * 1_000.0 / f64::from(BENCH_ITERATIONS);
    format!("bench {label}: {per_op:.3} ms/op")
}

fn require_bundle(wasm_dir: &Path) -> Result<(), WasmParityError> {
    for file in ["hunt_wasm.js", "hunt_wasm_bg.wasm"] {
        let path = wasm_dir.join(file);
        if !path.is_file() {
            return Err(WasmParityError::Read {
                path,
                source: io::Error::new(io::ErrorKind::NotFound, "committed WASM bundle is missing"),
            });
        }
    }
    Ok(())
}

fn read_text(path: &Path) -> Result<String, WasmParityError> {
    std::fs::read_to_string(path).map_err(|source| WasmParityError::Read {
        path: path.to_path_buf(),
        source,
    })
}

fn read_json(path: &Path) -> Result<Value, WasmParityError> {
    let text = read_text(path)?;
    serde_json::from_str(&text).map_err(|err| WasmParityError::Fixture {
        path: path.to_path_buf(),
        detail: err.to_string(),
    })
}

/// `{ "valid": [{name, query}], "invalid": [{name, raw}] }`, in file order.
fn read_cases(path: &Path) -> Result<(Vec<Case>, Vec<Case>), WasmParityError> {
    let doc = read_json(path)?;
    let group = |name: &str, valid: bool| -> Result<Vec<Case>, WasmParityError> {
        let Some(entries) = doc.get(name).and_then(Value::as_array) else {
            return Err(WasmParityError::Fixture {
                path: path.to_path_buf(),
                detail: format!("{name} is not an array"),
            });
        };
        entries
            .iter()
            .map(|entry| case_from(path, entry, valid))
            .collect()
    };
    Ok((group("valid", true)?, group("invalid", false)?))
}

fn case_from(path: &Path, entry: &Value, valid: bool) -> Result<Case, WasmParityError> {
    let name =
        entry
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| WasmParityError::Fixture {
                path: path.to_path_buf(),
                detail: "a case is missing its name".to_owned(),
            })?;
    let raw = if valid {
        entry.get("query").map(Value::to_string)
    } else {
        entry.get("raw").and_then(Value::as_str).map(str::to_owned)
    };
    let Some(raw) = raw else {
        return Err(WasmParityError::Fixture {
            path: path.to_path_buf(),
            detail: format!("case {name} is missing its query"),
        });
    };
    Ok(Case {
        name: name.to_owned(),
        raw,
    })
}

fn string_array(doc: &Value, field: &str) -> Result<Vec<String>, WasmParityError> {
    doc.get(field)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .filter(|items: &Vec<String>| !items.is_empty())
        .ok_or_else(|| fixture_error(GOLDEN_FILE, &format!("{field} is not a string array")))
}

fn parse_export(name: &str, json: &str) -> Result<Value, WasmParityError> {
    serde_json::from_str(json).map_err(|err| WasmParityError::Engine {
        detail: format!("{name} returned JSON the golden cannot store: {err}"),
    })
}

fn host_error(detail: String) -> WasmParityError {
    WasmParityError::Engine { detail }
}

fn fixture_error(file: &str, detail: &str) -> WasmParityError {
    WasmParityError::Fixture {
        path: PathBuf::from(file),
        detail: detail.to_owned(),
    }
}

fn object_len(value: Option<&Value>) -> usize {
    value.and_then(Value::as_object).map(Map::len).unwrap_or(0)
}

fn array_len(value: Option<&Value>) -> usize {
    value.and_then(Value::as_array).map(Vec::len).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root")
    }

    #[test]
    fn demo_ledger_matches_the_native_golden() {
        let report = run_check_wasm_parity(&WasmParityOptions {
            root: repo_root(),
            bench: false,
        })
        .expect("demo ledger matches");
        let text = report.format();
        assert!(text.contains("capabilities="));
        assert!(text.contains("pipeline_stats"));
        assert!(text.contains("apply_queue_ranking"));
        assert!(text.contains("match the native golden exactly"));
    }

    /// Copies the committed bundle and the fixtures, then rewrites one search
    /// result so the gate has to name that query instead of succeeding.
    #[test]
    fn a_drifted_search_query_fails_without_a_success_line() {
        let root = repo_root();
        let dir = std::env::temp_dir().join(format!(
            "hunt-wasm-parity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos())
        ));
        let fixture_dir = dir.join("crates/hunt-ledger/tests/fixtures");
        let wasm_dir = dir.join("apps/ui/static/assets/wasm");
        std::fs::create_dir_all(&fixture_dir).expect("fixtures");
        std::fs::create_dir_all(&wasm_dir).expect("wasm dir");
        for file in [
            LEDGER_FILE,
            GOLDEN_FILE,
            VIEW_CASES_FILE,
            APPLY_QUEUE_CASES_FILE,
        ] {
            std::fs::copy(
                root.join("crates/hunt-ledger/tests/fixtures").join(file),
                fixture_dir.join(file),
            )
            .expect("copy fixture");
        }
        for file in ["hunt_wasm.js", "hunt_wasm_bg.wasm"] {
            std::fs::copy(
                root.join("apps/ui/static/assets/wasm").join(file),
                wasm_dir.join(file),
            )
            .expect("copy bundle");
        }

        let golden_path = fixture_dir.join(GOLDEN_FILE);
        let mut golden: Value =
            serde_json::from_str(&std::fs::read_to_string(&golden_path).expect("golden"))
                .expect("json");
        let query = golden
            .get("search")
            .and_then(Value::as_object)
            .and_then(|search| search.keys().find(|key| !key.is_empty()).cloned())
            .expect("a named search query");
        golden["search"][&query] = Value::from("drifted");
        std::fs::write(
            &golden_path,
            serde_json::to_string_pretty(&golden).expect("pretty"),
        )
        .expect("rewrite golden");

        let err = run_check_wasm_parity(&WasmParityOptions {
            root: dir.clone(),
            bench: false,
        })
        .expect_err("a patched golden must not match the bundle");
        let WasmParityError::Mismatch { lines } = err else {
            panic!("the drifted query must be a mismatch, not a load failure: {err}");
        };
        let named = format!("FAIL: search query '{query}' differs from native golden");
        assert!(lines.iter().any(|line| line == &named), "{lines:?}");
        assert!(
            !lines
                .iter()
                .any(|line| line.contains("match the native golden exactly")),
            "{lines:?}"
        );

        let missing = wasm_dir.join("hunt_wasm_bg.wasm");
        std::fs::remove_file(&missing).expect("remove wasm");
        let err = run_check_wasm_parity(&WasmParityOptions {
            root: dir.clone(),
            bench: false,
        })
        .expect_err("missing bundle fails");
        let WasmParityError::Read { path, .. } = err else {
            panic!("expected a read error, got {err}");
        };
        assert_eq!(path, missing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_invalid_query_is_an_error_not_a_partial_result() {
        let root = repo_root();
        let bundle = WasmBundle::open(&root.join("apps/ui/static/assets/wasm/hunt_wasm_bg.wasm"))
            .expect("committed bundle");
        let ledger = std::fs::read_to_string(
            root.join("crates/hunt-ledger/tests/fixtures")
                .join(LEDGER_FILE),
        )
        .expect("ledger");
        let mut engine = bundle.ledger(&ledger).expect("engine");
        let malformed = r#"{"status": "all","#;
        let outcome = engine.view_json(malformed).expect("export returns");
        let value = outcome_value(outcome).expect("error object");
        assert!(value.get("ok").is_none(), "{value}");
        let message = value["error"].as_str().expect("error string");
        assert!(!message.is_empty(), "{value}");
        assert!(
            !message.contains('{'),
            "a thrown query must not leak partial JSON: {message}"
        );
    }

    #[test]
    fn a_drifted_search_query_is_named() {
        let actual = serde_json::json!({
            "search": { "rust": { "hits": [] }, "nimbus": { "hits": [1] } },
            "views": { "default": { "ok": {} }, "broken": { "error": "bad status" } },
            "applyQueue": { "mixed": { "ok": { "rows": [] } } }
        });
        let golden = serde_json::json!({
            "search": { "nimbus": { "hits": [] }, "rust": { "hits": [] } },
            "views": { "broken": { "error": "bad status" }, "default": { "ok": { "rows": [] } } },
            "applyQueue": { "mixed": { "ok": { "rows": [1] } } }
        });
        let names = named_differences(&actual, &golden);
        assert_eq!(
            names,
            vec![
                "FAIL: search query 'nimbus' differs from native golden".to_owned(),
                "FAIL: ledger view case 'default' differs from native golden".to_owned(),
                "FAIL: apply queue case 'mixed' differs from native golden".to_owned(),
            ]
        );
        assert!(!names.iter().any(|line| line.starts_with("OK:")));
    }

    #[test]
    fn canonical_text_sorts_object_keys() {
        let value = serde_json::json!({"b": 1, "a": {"d": 2, "c": [3]}});
        assert_eq!(
            canonical_text(&value),
            "{\n  \"a\": {\n    \"c\": [\n      3\n    ],\n    \"d\": 2\n  },\n  \"b\": 1\n}"
        );
    }
}

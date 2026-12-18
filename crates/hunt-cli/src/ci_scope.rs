//! Selects HuntOS CI DAG jobs from the git change and verifies selected job results.
//!
//! `hunt ci-scope select` classifies a pull request diff into scope flags and
//! writes GitHub Actions outputs. `hunt ci-scope result` reads `CI_NEEDS` and
//! fails when a selected job did not succeed or an unselected job was not skipped.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::Command;

use serde_json::{Map, Value};

/// Scope flag names, in the order written to `$GITHUB_OUTPUT` and summaries.
pub const SCOPE_NAMES: &[&str] = &[
    "rust", "wasm", "ui", "python", "deps", "nix", "docs", "full",
];

/// Each CI DAG job and the scope flag that decides whether it runs.
/// `None` means the job runs on every workflow invocation.
pub const JOB_SCOPE_MAP: &[(&str, Option<&str>)] = &[
    ("fast-gates", None),
    ("python-orchestrator", Some("python")),
    ("ui-static", Some("ui")),
    ("cargo-deny", Some("deps")),
    ("rust-clippy-host", Some("rust")),
    ("rust-clippy-wasm", Some("wasm")),
    ("wasm-bundle", Some("wasm")),
    ("rust-test-core", Some("rust")),
    ("rust-test-cli-desktop", Some("rust")),
    ("nix-devshell", Some("nix")),
];

const WASM_CRATE_PREFIXES: &[&str] = &[
    "crates/hunt-domain/",
    "crates/hunt-search/",
    "crates/hunt-ledger/",
    "crates/hunt-wasm/",
];

/// The committed browser bundle must be rebuilt whenever it changes.
const WASM_BUNDLE_PREFIX: &str = "apps/ui/static/assets/wasm/";

/// Files whose change forces every DAG job. The classifier itself is one of them.
const SHARED_FULL_TRIGGER_FILES: &[&str] = &[
    "rust-toolchain.toml",
    "ci.Dockerfile",
    "crates/hunt-cli/src/ci_scope.rs",
    "scripts/dev-check.sh",
];

const RECOGNIZED_METADATA: &[&str] = &[
    ".gitignore",
    ".actrc",
    ".editorconfig",
    "LICENSE",
    "CHANGELOG.md",
];

/// Which `hunt ci-scope` action to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiScopeAction {
    /// Classify the current GitHub event into DAG flags.
    Select,
    /// Verify `CI_NEEDS` against the flags the scope job published.
    Result,
}

/// Boolean DAG selection plus the reason printed in the step summary.
///
/// Eight independent flags are the GitHub Actions outputs. A set would hide
/// the wire format this struct exists to publish.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiScope {
    pub rust: bool,
    pub wasm: bool,
    pub ui: bool,
    pub python: bool,
    pub deps: bool,
    pub nix: bool,
    pub docs: bool,
    pub full: bool,
    pub reason: String,
}

impl CiScope {
    fn all_enabled(reason: impl Into<String>) -> Self {
        Self {
            rust: true,
            wasm: true,
            ui: true,
            python: true,
            deps: true,
            nix: true,
            docs: true,
            full: true,
            reason: reason.into(),
        }
    }

    fn flags(&self) -> [(&'static str, bool); 8] {
        [
            ("rust", self.rust),
            ("wasm", self.wasm),
            ("ui", self.ui),
            ("python", self.python),
            ("deps", self.deps),
            ("nix", self.nix),
            ("docs", self.docs),
            ("full", self.full),
        ]
    }
}

/// One row of the CI result Markdown table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultRow {
    pub job: String,
    pub scope_flag: String,
    pub expected: String,
    pub actual: String,
}

/// Runs `select` or `result` against the process environment.
///
/// Success text is the returned string. A failed result check is an error
/// whose display text is the exact stderr line, with no extra prefix.
pub fn run(action: CiScopeAction) -> Result<String, String> {
    match action {
        CiScopeAction::Select => run_select(),
        CiScopeAction::Result => run_result(),
    }
}

fn run_select() -> Result<String, String> {
    let event = read_event_payload();
    let scope = select_scope(
        env::var("GITHUB_EVENT_NAME").unwrap_or_default().as_str(),
        event.as_ref(),
        git_output,
    );
    let flags = scope.flags();
    let output_lines: String = flags
        .iter()
        .map(|(name, value)| format!("{name}={}\n", bool_word(*value)))
        .collect();
    let banner = format!(
        "HuntOS CI scope ({}): {}",
        scope.reason,
        flags
            .iter()
            .map(|(name, value)| format!("{name}={}", bool_word(*value)))
            .collect::<Vec<_>>()
            .join(" ")
    );

    let github_output = env::var("GITHUB_OUTPUT").unwrap_or_default();
    let github_output = github_output.trim();
    if github_output.is_empty() {
        // Callers that do not set GITHUB_OUTPUT still receive the key lines on stdout.
        print!("{output_lines}");
        let _ = std::io::stdout().flush();
    } else {
        append_text(Path::new(github_output), &output_lines)?;
    }

    let enabled: Vec<&str> = flags
        .iter()
        .filter_map(|(name, value)| value.then_some(*name))
        .collect();
    let selected = if enabled.is_empty() {
        "fast-gates-only".to_owned()
    } else {
        enabled.join(", ")
    };
    write_summary(&format!(
        "### CI Scope Selection\n\n- **Reason:** {}\n- **Selected flags:** `{selected}`\n\n",
        scope.reason
    ))?;
    Ok(banner)
}

fn run_result() -> Result<String, String> {
    let raw_needs = env::var("CI_NEEDS").unwrap_or_default();
    let needs: Value = serde_json::from_str(&raw_needs)
        .map_err(|err| format!("CI result failed: invalid CI_NEEDS JSON ({err})"))?;
    let is_act = env::var("ACT")
        .ok()
        .is_some_and(|value| !value.trim().is_empty());
    match check_results(&needs, is_act) {
        Ok(rows) => {
            let outputs = scope_outputs(&needs).cloned().unwrap_or_default();
            write_summary(&render_result_markdown(&rows, &outputs))?;
            Ok("All selected HuntOS CI DAG jobs passed.".to_owned())
        }
        Err(err) => {
            write_summary(&format!("## HuntOS CI DAG Summary\n\n**FAILED:** {err}\n"))?;
            Err(format!("CI result failed: {err}"))
        }
    }
}

fn read_event_payload() -> Option<Value> {
    let path = env::var("GITHUB_EVENT_PATH").unwrap_or_default();
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let parsed: Value = serde_json::from_str(&text).ok()?;
    parsed.is_object().then_some(parsed)
}

fn append_text(path: &Path, text: &str) -> Result<(), String> {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    Ok(())
}

fn write_summary(markdown: &str) -> Result<(), String> {
    let path = env::var("GITHUB_STEP_SUMMARY").unwrap_or_default();
    let path = path.trim();
    if path.is_empty() {
        return Ok(());
    }
    append_text(Path::new(path), markdown)
}

fn bool_word(value: bool) -> &'static str {
    if value {
        "true"
    } else {
        "false"
    }
}

fn git_output(args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .args(args)
        .output()
        .map_err(|err| format!("git {err}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let detail = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or("command"),
            detail.trim()
        ))
    }
}

fn is_full_trigger_path(path: &str) -> bool {
    SHARED_FULL_TRIGGER_FILES.contains(&path) || path.starts_with(".github/workflows/")
}

fn is_ui_static_path(path: &str) -> bool {
    path.starts_with("apps/ui/static/")
}

fn is_wasm_rust_path(path: &str) -> bool {
    WASM_CRATE_PREFIXES
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || path.starts_with(WASM_BUNDLE_PREFIX)
        || (path.starts_with("apps/ui/") && !is_ui_static_path(path))
        || matches!(path, "Cargo.toml" | "Cargo.lock" | "rust-toolchain.toml")
}

fn is_rust_path(path: &str) -> bool {
    if is_ui_static_path(path) {
        return false;
    }
    path.starts_with("crates/")
        || path.starts_with("apps/tauri/")
        || path.starts_with("apps/ui/")
        || matches!(
            path,
            "Cargo.toml" | "Cargo.lock" | "rust-toolchain.toml" | "flake.nix" | "flake.lock"
        )
        || path.starts_with("scripts/")
}

fn is_deps_path(path: &str) -> bool {
    matches!(path, "Cargo.toml" | "Cargo.lock" | "deny.toml") || path.ends_with("/Cargo.toml")
}

fn is_python_path(path: &str) -> bool {
    path.starts_with("orchestrator/") || path.starts_with("scripts/")
}

fn is_ui_path(path: &str) -> bool {
    is_ui_static_path(path) || path.starts_with("scripts/")
}

fn is_nix_path(path: &str) -> bool {
    matches!(path, "flake.nix" | "flake.lock" | "ci.Dockerfile")
}

fn is_docs_path(path: &str) -> bool {
    path.starts_with("docs/") || path == "README.md" || path.ends_with(".md")
}

fn is_recognized(path: &str) -> bool {
    is_rust_path(path)
        || is_wasm_rust_path(path)
        || is_ui_path(path)
        || is_python_path(path)
        || is_deps_path(path)
        || is_nix_path(path)
        || is_docs_path(path)
        || RECOGNIZED_METADATA.contains(&path)
}

/// Classifies repository-relative changed paths into CI scope flags.
pub fn classify_paths(paths: &[&str]) -> CiScope {
    let cleaned: Vec<String> = paths
        .iter()
        .map(|path| path.trim().trim_start_matches("./").to_owned())
        .filter(|path| !path.is_empty())
        .collect();
    if cleaned.is_empty() {
        return CiScope::all_enabled("empty change set (fail-closed to full scope)");
    }
    if cleaned.iter().any(|path| is_full_trigger_path(path)) {
        return CiScope::all_enabled("workflow, toolchain, or shared CI script changed");
    }

    let rust = cleaned.iter().any(|path| is_rust_path(path));
    let wasm = cleaned
        .iter()
        .any(|path| is_wasm_rust_path(path) || path.starts_with("scripts/"));
    let ui = cleaned.iter().any(|path| is_ui_path(path));
    let python = cleaned.iter().any(|path| is_python_path(path));
    let deps = cleaned.iter().any(|path| is_deps_path(path));
    let nix = cleaned.iter().any(|path| is_nix_path(path));
    let docs = cleaned.iter().any(|path| is_docs_path(path));

    if cleaned.iter().any(|path| !is_recognized(path)) {
        return CiScope::all_enabled("unclassified root or build file changed (fail-closed)");
    }

    let selected: Vec<&str> = [
        ("rust", rust),
        ("wasm", wasm),
        ("ui", ui),
        ("python", python),
        ("deps", deps),
        ("nix", nix),
        ("docs", docs),
    ]
    .into_iter()
    .filter_map(|(name, enabled)| enabled.then_some(name))
    .collect();
    let reason = if selected.is_empty() {
        "metadata-only change (fast-gates only)".to_owned()
    } else {
        format!("scoped PR selection: {}", selected.join(", "))
    };
    CiScope {
        rust,
        wasm,
        ui,
        python,
        deps,
        nix,
        docs,
        full: false,
        reason,
    }
}

fn split_nul_paths(raw: &[u8]) -> Vec<String> {
    raw.split(|byte| *byte == 0)
        .filter(|item| !item.is_empty())
        .map(|item| String::from_utf8_lossy(item).into_owned())
        .collect()
}

fn is_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        && value != "0".repeat(40)
}

fn collect_pr_changed_paths(
    event: Option<&Value>,
    git_fn: fn(&[&str]) -> Result<Vec<u8>, String>,
) -> Result<Vec<String>, String> {
    if let Some(pr) = event.and_then(|value| value.get("pull_request")) {
        let base_sha = pr
            .get("base")
            .and_then(|base| base.get("sha"))
            .and_then(Value::as_str);
        let head_sha = pr
            .get("head")
            .and_then(|head| head.get("sha"))
            .and_then(Value::as_str);
        let base_ref = pr
            .get("base")
            .and_then(|base| base.get("ref"))
            .and_then(Value::as_str);

        if let (Some(base_sha), Some(head_sha)) = (base_sha, head_sha) {
            if is_sha(base_sha) && is_sha(head_sha) {
                if let Ok(paths) = diff_between_shas(base_sha, head_sha, git_fn) {
                    return Ok(paths);
                }
            }
        }
        if let Some(base_ref) = base_ref.map(str::trim).filter(|value| !value.is_empty()) {
            return diff_against_ref(base_ref, git_fn);
        }
    }

    let base_ref = env::var("GITHUB_BASE_REF").unwrap_or_default();
    let base_ref = base_ref.trim();
    if !base_ref.is_empty() {
        return diff_against_ref(base_ref, git_fn);
    }
    Err("pull_request base reference unavailable".to_owned())
}

fn diff_between_shas(
    base_sha: &str,
    head_sha: &str,
    git_fn: fn(&[&str]) -> Result<Vec<u8>, String>,
) -> Result<Vec<String>, String> {
    let merge_base = git_fn(&["merge-base", base_sha, head_sha])?;
    let merge_base = String::from_utf8_lossy(&merge_base);
    let merge_base = merge_base.trim();
    if merge_base.is_empty() {
        return Err("git merge-base returned empty".to_owned());
    }
    // Owned because the merge-base string must outlive the git argument slice.
    let merge_base = merge_base.to_owned();
    let raw = git_fn(&[
        "diff",
        "--name-only",
        "--no-renames",
        "-z",
        &merge_base,
        head_sha,
        "--",
    ])?;
    Ok(split_nul_paths(&raw))
}

fn diff_against_ref(
    base_ref: &str,
    git_fn: fn(&[&str]) -> Result<Vec<u8>, String>,
) -> Result<Vec<String>, String> {
    let spec = format!("origin/{base_ref}...HEAD");
    let raw = git_fn(&["diff", "--name-only", "--no-renames", "-z", &spec, "--"])?;
    Ok(split_nul_paths(&raw))
}

/// Determines CI scope for a GitHub Actions event, failing closed to full scope.
pub fn select_scope(
    event_name: &str,
    event: Option<&Value>,
    git_fn: fn(&[&str]) -> Result<Vec<u8>, String>,
) -> CiScope {
    let event_name = event_name.trim();
    match event_name {
        "push" => return CiScope::all_enabled("push to main runs full verification"),
        "merge_group" => {
            return CiScope::all_enabled("merge queue candidate runs full verification")
        }
        "workflow_dispatch" => {
            return CiScope::all_enabled("manual workflow dispatch runs full verification")
        }
        "schedule" => {
            return CiScope::all_enabled("scheduled weekly cache warm runs full verification")
        }
        "pull_request" => {}
        other => {
            let label = if other.is_empty() { "unknown" } else { other };
            return CiScope::all_enabled(format!("unsupported event '{label}' (fail-closed)"));
        }
    }

    match collect_pr_changed_paths(event, git_fn) {
        Ok(paths) => {
            let borrowed: Vec<&str> = paths.iter().map(String::as_str).collect();
            classify_paths(&borrowed)
        }
        Err(err) => CiScope::all_enabled(format!(
            "git diff unavailable ({err}); fail-closed to full scope"
        )),
    }
}

fn scope_outputs(needs: &Value) -> Option<&Map<String, Value>> {
    needs.get("scope")?.get("outputs")?.as_object()
}

/// Verifies every selected DAG job succeeded and every unselected job was skipped.
pub fn check_results(needs: &Value, is_act: bool) -> Result<Vec<ResultRow>, String> {
    let Some(needs_obj) = needs.as_object() else {
        return Err("CI_NEEDS payload must be a JSON object".to_owned());
    };
    let Some(scope_node) = needs_obj.get("scope").and_then(Value::as_object) else {
        return Err("scope job did not complete successfully".to_owned());
    };
    if scope_node.get("result").and_then(Value::as_str) != Some("success") {
        return Err("scope job did not complete successfully".to_owned());
    }
    let Some(outputs) = scope_node.get("outputs").and_then(Value::as_object) else {
        return Err("scope job outputs are missing".to_owned());
    };
    for flag in SCOPE_NAMES {
        match outputs.get(*flag).and_then(Value::as_str) {
            Some("true" | "false") => {}
            other => {
                return Err(format!(
                    "scope output '{flag}' missing or invalid ({})",
                    debug_json_str(other)
                ));
            }
        }
    }

    let mut rows = vec![ResultRow {
        job: "scope".to_owned(),
        scope_flag: "always".to_owned(),
        expected: "success".to_owned(),
        actual: scope_node
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("missing")
            .to_owned(),
    }];
    let mut failures = Vec::new();

    for (job_name, scope_flag) in JOB_SCOPE_MAP {
        let (selected, mut flag_label) = match scope_flag {
            None => (true, "always".to_owned()),
            Some(flag) => {
                let value = outputs.get(*flag).and_then(Value::as_str).unwrap_or("");
                (value == "true", format!("{flag}={value}"))
            }
        };
        // Local nektos/act skips nix-devshell even when the nix flag is selected.
        let expected = if *job_name == "nix-devshell" && is_act {
            flag_label = format!("{flag_label} (act: skip)");
            "skipped"
        } else if selected {
            "success"
        } else {
            "skipped"
        };
        let actual = needs_obj
            .get(*job_name)
            .and_then(Value::as_object)
            .and_then(|job| job.get("result"))
            .and_then(Value::as_str)
            .unwrap_or("missing");
        if actual != expected {
            failures.push(format!("{job_name}: expected {expected}, got {actual}"));
        }
        rows.push(ResultRow {
            job: (*job_name).to_owned(),
            scope_flag: flag_label,
            expected: expected.to_owned(),
            actual: actual.to_owned(),
        });
    }

    if failures.is_empty() {
        Ok(rows)
    } else {
        Err(failures.join("; "))
    }
}

fn debug_json_str(value: Option<&str>) -> String {
    match value {
        Some(text) => format!("{text:?}"),
        None => "None".to_owned(),
    }
}

/// Formats the CI result table written to `$GITHUB_STEP_SUMMARY`.
pub fn render_result_markdown(rows: &[ResultRow], outputs: &Map<String, Value>) -> String {
    let active: Vec<&str> = SCOPE_NAMES
        .iter()
        .copied()
        .filter(|name| outputs.get(*name).and_then(Value::as_str) == Some("true"))
        .collect();
    let selected = if active.is_empty() {
        "fast-gates-only".to_owned()
    } else {
        active.join(", ")
    };
    let mut lines = vec![
        "## HuntOS CI DAG Summary".to_owned(),
        String::new(),
        format!("**Selected scopes:** `{selected}`"),
        String::new(),
        "| Job | Scope Gate | Expected | Actual |".to_owned(),
        "| :--- | :--- | :--- | :--- |".to_owned(),
    ];
    for row in rows {
        let icon = if row.actual == row.expected {
            "PASS"
        } else {
            "FAIL"
        };
        lines.push(format!(
            "| `{}` | `{}` | `{}` | `{}` ({icon}) |",
            row.job, row.scope_flag, row.expected, row.actual
        ));
    }
    lines.push(String::new());
    lines.join("\n")
}

/// Stable job order used by tests that rebuild a `CI_NEEDS` payload.
pub fn job_scope_pairs() -> BTreeMap<&'static str, Option<&'static str>> {
    JOB_SCOPE_MAP.iter().copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn scope_flags_all(scope: &CiScope) -> bool {
        scope.flags().iter().all(|(_, enabled)| *enabled)
    }

    #[test]
    fn ui_only_pr_selects_only_ui() {
        let scope = classify_paths(&[
            "apps/ui/static/app.js",
            "apps/ui/static/styles.css",
            "apps/ui/static/index.html",
        ]);
        assert!(scope.ui);
        assert!(!scope.rust);
        assert!(!scope.wasm);
        assert!(!scope.python);
        assert!(!scope.deps);
        assert!(!scope.nix);
        assert!(!scope.docs);
        assert!(!scope.full);
    }

    #[test]
    fn python_only_pr_selects_only_python() {
        let scope = classify_paths(&[
            "orchestrator/hunt_orchestrator/swarm_chat.py",
            "orchestrator/tests/test_swarm_chat.py",
        ]);
        assert!(scope.python);
        assert!(!scope.rust);
        assert!(!scope.wasm);
        assert!(!scope.ui);
        assert!(!scope.deps);
        assert!(!scope.nix);
        assert!(!scope.full);
    }

    #[test]
    fn hunt_domain_and_hunt_search_select_rust_and_wasm() {
        for path in [
            "crates/hunt-domain/src/lib.rs",
            "crates/hunt-search/src/bm25.rs",
            "apps/ui/src/lib.rs",
        ] {
            let scope = classify_paths(&[path]);
            assert!(scope.rust, "{path}");
            assert!(scope.wasm, "{path}");
            assert!(!scope.ui, "{path}");
            assert!(!scope.python, "{path}");
            assert!(!scope.deps, "{path}");
            assert!(!scope.nix, "{path}");
            assert!(!scope.full, "{path}");
        }
    }

    #[test]
    fn host_only_crate_selects_rust_without_wasm() {
        let scope = classify_paths(&["crates/hunt-cli/src/server.rs"]);
        assert!(scope.rust);
        assert!(!scope.wasm);
        assert!(!scope.ui);
        assert!(!scope.python);
        assert!(!scope.deps);
        assert!(!scope.nix);
    }

    #[test]
    fn cargo_lock_and_deny_toml_select_rust_wasm_and_deps() {
        let lock_scope = classify_paths(&["Cargo.lock"]);
        assert!(lock_scope.rust);
        assert!(lock_scope.wasm);
        assert!(lock_scope.deps);
        assert!(!lock_scope.ui);
        assert!(!lock_scope.python);

        let deny_scope = classify_paths(&["deny.toml"]);
        assert!(deny_scope.deps);
        assert!(!deny_scope.rust);
        assert!(!deny_scope.ui);

        let combined = classify_paths(&["Cargo.lock", "deny.toml"]);
        assert!(combined.rust);
        assert!(combined.wasm);
        assert!(combined.deps);
    }

    #[test]
    fn flake_change_selects_nix_and_rust() {
        let scope = classify_paths(&["flake.nix", "flake.lock"]);
        assert!(scope.nix);
        assert!(scope.rust);
        assert!(!scope.ui);
        assert!(!scope.python);
    }

    #[test]
    fn docs_only_pr_selects_only_docs() {
        let scope = classify_paths(&["docs/ci-graph.md", "README.md"]);
        assert!(scope.docs);
        assert!(!scope.rust);
        assert!(!scope.wasm);
        assert!(!scope.ui);
        assert!(!scope.python);
        assert!(!scope.deps);
        assert!(!scope.nix);
        assert!(!scope.full);
    }

    #[test]
    fn workflow_or_toolchain_forces_full_scope() {
        for path in [
            ".github/workflows/ci.yml",
            "rust-toolchain.toml",
            "ci.Dockerfile",
        ] {
            let scope = classify_paths(&[path]);
            assert!(scope.full, "{path}");
            assert!(scope_flags_all(&scope), "{path}");
        }
    }

    #[test]
    fn classifier_and_dev_check_force_full_scope() {
        for path in ["crates/hunt-cli/src/ci_scope.rs", "scripts/dev-check.sh"] {
            let scope = classify_paths(&[path]);
            assert!(scope.full, "{path}");
            assert!(scope_flags_all(&scope), "{path}");
            assert_eq!(
                scope.reason,
                "workflow, toolchain, or shared CI script changed"
            );
        }
    }

    #[test]
    fn empty_and_unclassified_paths_fail_closed() {
        let empty = classify_paths(&["  ", "./"]);
        assert!(empty.full);
        assert!(empty.reason.contains("empty change set"));

        let unknown = classify_paths(&["Makefile"]);
        assert!(unknown.full);
        assert!(unknown.reason.contains("unclassified"));
    }

    #[test]
    fn metadata_only_change_keeps_fast_gates() {
        let scope = classify_paths(&[".gitignore", "LICENSE"]);
        assert!(!scope.full);
        assert!(!scope.rust);
        assert!(scope.reason.contains("metadata-only"));
    }

    #[test]
    fn push_merge_group_dispatch_and_schedule_force_full() {
        for event_name in ["push", "merge_group", "workflow_dispatch", "schedule"] {
            let scope = select_scope(event_name, None, git_unused);
            assert!(scope.full, "{event_name}");
            assert!(scope_flags_all(&scope), "{event_name}");
        }
        let unknown = select_scope("", None, git_unused);
        assert!(unknown.reason.contains("unsupported event 'unknown'"));
    }

    fn git_unused(_args: &[&str]) -> Result<Vec<u8>, String> {
        Err("git should not be called".to_owned())
    }

    fn git_ui_diff(args: &[&str]) -> Result<Vec<u8>, String> {
        match args.first().copied() {
            Some("merge-base") => Ok(b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n".to_vec()),
            Some("diff") => Ok(b"apps/ui/static/app.js\0".to_vec()),
            other => Err(format!("unexpected git call: {other:?}")),
        }
    }

    fn git_broken(_args: &[&str]) -> Result<Vec<u8>, String> {
        Err("git failed".to_owned())
    }

    #[test]
    fn pull_request_uses_git_diff_and_fails_closed_on_git_error() {
        let pr_event = json!({
            "pull_request": {
                "base": {"sha": "1".repeat(40), "ref": "main"},
                "head": {"sha": "2".repeat(40)},
            }
        });
        let scope = select_scope("pull_request", Some(&pr_event), git_ui_diff);
        assert!(scope.ui);
        assert!(!scope.rust);

        let fail_closed = select_scope("pull_request", Some(&pr_event), git_broken);
        assert!(fail_closed.full);
        assert!(scope_flags_all(&fail_closed));
        assert!(fail_closed.reason.contains("git diff unavailable"));
    }

    fn scope_outputs(active: &[&str]) -> Map<String, Value> {
        SCOPE_NAMES
            .iter()
            .map(|name| {
                let value = if active.contains(name) {
                    "true"
                } else {
                    "false"
                };
                ((*name).to_owned(), Value::String(value.to_owned()))
            })
            .collect()
    }

    fn build_needs(
        outputs: &Map<String, Value>,
        overrides: &[(&str, &str)],
        is_act: bool,
    ) -> Value {
        let mut needs = Map::new();
        needs.insert(
            "scope".to_owned(),
            json!({"result": "success", "outputs": outputs}),
        );
        for (job_name, flag) in JOB_SCOPE_MAP {
            let result = if flag.is_none() {
                "success"
            } else if *job_name == "nix-devshell" && is_act {
                "skipped"
            } else if flag
                .and_then(|name| outputs.get(name))
                .and_then(Value::as_str)
                == Some("true")
            {
                "success"
            } else {
                "skipped"
            };
            needs.insert((*job_name).to_owned(), json!({"result": result}));
        }
        for (job, result) in overrides {
            if *result == "__DELETE__" {
                needs.remove(*job);
            } else {
                needs.insert((*job).to_owned(), json!({"result": result}));
            }
        }
        Value::Object(needs)
    }

    #[test]
    fn result_gate_passes_for_scoped_ui_pr_with_skipped_jobs() {
        let outputs = scope_outputs(&["ui"]);
        let needs = build_needs(&outputs, &[], false);
        let rows = check_results(&needs, false).expect("ui scope passes");
        assert_eq!(rows.len(), JOB_SCOPE_MAP.len() + 1);
        let markdown = render_result_markdown(&rows, &outputs);
        assert!(markdown.contains("`ui-static`"));
        assert!(markdown.contains("`rust-clippy-host`"));
    }

    #[test]
    fn result_gate_allows_nix_devshell_skipped_under_act() {
        let outputs = scope_outputs(SCOPE_NAMES);
        let needs = build_needs(&outputs, &[], true);
        let rows = check_results(&needs, true).expect("act skips nix");
        let nix_row = rows
            .iter()
            .find(|row| row.job == "nix-devshell")
            .expect("nix row");
        assert_eq!(nix_row.expected, "skipped");
        assert_eq!(nix_row.actual, "skipped");

        let err = check_results(&needs, false).expect_err("nix selected outside act");
        assert!(err.contains("nix-devshell: expected success, got skipped"));
    }

    #[test]
    fn result_gate_fails_on_failure_cancelled_or_unexpected_skipped_or_missing() {
        let outputs = scope_outputs(&["rust", "wasm"]);
        let cases = [
            (
                &[("rust-test-core", "failure")][..],
                "rust-test-core: expected success, got failure",
            ),
            (
                &[("rust-clippy-wasm", "cancelled")],
                "rust-clippy-wasm: expected success, got cancelled",
            ),
            (
                &[("rust-clippy-host", "skipped")],
                "rust-clippy-host: expected success, got skipped",
            ),
            (
                &[("rust-test-cli-desktop", "__DELETE__")],
                "rust-test-cli-desktop: expected success, got missing",
            ),
            (
                &[("fast-gates", "skipped")],
                "fast-gates: expected success, got skipped",
            ),
        ];
        for (overrides, expected) in cases {
            let needs = build_needs(&outputs, overrides, false);
            let err = check_results(&needs, false).expect_err(expected);
            assert!(err.contains(expected), "{err}");
        }
    }

    #[test]
    fn invalid_scope_outputs_fail_closed() {
        let needs = json!({"scope": {"result": "failure"}});
        let err = check_results(&needs, false).expect_err("scope result");
        assert!(err.contains("scope job did not complete successfully"));

        let needs = json!("[]");
        let err = check_results(&needs, false).expect_err("not an object");
        assert!(err.contains("JSON object"));
    }

    #[test]
    fn cli_result_writes_github_step_summary() {
        let outputs = scope_outputs(&["python"]);
        let needs = build_needs(&outputs, &[], false);
        let dir = tempfile::tempdir().expect("tempdir");
        let summary = dir.path().join("summary.md");
        let _guard = env_lock()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = EnvSnapshot::capture();
        env::set_var("CI_NEEDS", needs.to_string());
        env::set_var("GITHUB_STEP_SUMMARY", &summary);
        env::remove_var("ACT");
        let message = run(CiScopeAction::Result).expect("result passes");
        let text = fs::read_to_string(&summary).expect("summary");
        previous.restore();
        assert_eq!(message, "All selected HuntOS CI DAG jobs passed.");
        assert!(text.contains("HuntOS CI DAG Summary"));
        assert!(text.contains("`python-orchestrator`"));
    }

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: Mutex<()> = Mutex::new(());
        &LOCK
    }

    struct EnvSnapshot {
        ci_needs: Option<String>,
        summary: Option<String>,
        act: Option<String>,
        event_name: Option<String>,
        event_path: Option<String>,
        output: Option<String>,
        base_ref: Option<String>,
    }

    impl EnvSnapshot {
        fn capture() -> Self {
            Self {
                ci_needs: env::var("CI_NEEDS").ok(),
                summary: env::var("GITHUB_STEP_SUMMARY").ok(),
                act: env::var("ACT").ok(),
                event_name: env::var("GITHUB_EVENT_NAME").ok(),
                event_path: env::var("GITHUB_EVENT_PATH").ok(),
                output: env::var("GITHUB_OUTPUT").ok(),
                base_ref: env::var("GITHUB_BASE_REF").ok(),
            }
        }

        fn restore(self) {
            restore_var("CI_NEEDS", self.ci_needs);
            restore_var("GITHUB_STEP_SUMMARY", self.summary);
            restore_var("ACT", self.act);
            restore_var("GITHUB_EVENT_NAME", self.event_name);
            restore_var("GITHUB_EVENT_PATH", self.event_path);
            restore_var("GITHUB_OUTPUT", self.output);
            restore_var("GITHUB_BASE_REF", self.base_ref);
        }
    }

    fn restore_var(key: &str, value: Option<String>) {
        match value {
            Some(value) => env::set_var(key, value),
            None => env::remove_var(key),
        }
    }
}

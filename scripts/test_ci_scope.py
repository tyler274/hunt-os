"""Offline unit tests for HuntOS CI DAG scope selection and result gating."""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from typing import Any

import ci_scope


def _build_needs(
    scope_outputs: dict[str, str],
    overrides: dict[str, str] | None = None,
    *,
    scope_result: str = "success",
    is_act: bool = False,
) -> dict[str, Any]:
    needs: dict[str, Any] = {
        "scope": {
            "result": scope_result,
            "outputs": scope_outputs,
        }
    }
    for job_name, flag in ci_scope.JOB_SCOPE_MAP.items():
        if flag is None:
            result = "success"
        elif job_name == "nix-devshell" and is_act:
            result = "skipped"
        else:
            result = "success" if scope_outputs.get(flag) == "true" else "skipped"
        needs[job_name] = {"result": result}
    if overrides:
        for job, res in overrides.items():
            if res == "__DELETE__":
                needs.pop(job, None)
            else:
                needs[job] = {"result": res}
    return needs


class ClassifyPathsTests(unittest.TestCase):
    def test_ui_only_pr_selects_only_ui(self) -> None:
        scope = ci_scope.classify_paths(
            ["apps/ui/static/app.js", "apps/ui/static/styles.css", "apps/ui/static/index.html"]
        )
        self.assertTrue(scope.ui)
        self.assertFalse(scope.rust)
        self.assertFalse(scope.wasm)
        self.assertFalse(scope.python)
        self.assertFalse(scope.deps)
        self.assertFalse(scope.nix)
        self.assertFalse(scope.docs)
        self.assertFalse(scope.full)

    def test_python_only_pr_selects_only_python(self) -> None:
        scope = ci_scope.classify_paths(
            ["orchestrator/hunt_orchestrator/swarm_chat.py", "orchestrator/tests/test_swarm_chat.py"]
        )
        self.assertTrue(scope.python)
        self.assertFalse(scope.rust)
        self.assertFalse(scope.wasm)
        self.assertFalse(scope.ui)
        self.assertFalse(scope.deps)
        self.assertFalse(scope.nix)
        self.assertFalse(scope.full)

    def test_hunt_domain_and_hunt_search_select_rust_and_wasm(self) -> None:
        for path in ("crates/hunt-domain/src/lib.rs", "crates/hunt-search/src/bm25.rs", "apps/ui/src/lib.rs"):
            with self.subTest(path=path):
                scope = ci_scope.classify_paths([path])
                self.assertTrue(scope.rust)
                self.assertTrue(scope.wasm)
                self.assertFalse(scope.ui)
                self.assertFalse(scope.python)
                self.assertFalse(scope.deps)
                self.assertFalse(scope.nix)
                self.assertFalse(scope.full)

    def test_host_only_crate_selects_rust_without_wasm(self) -> None:
        scope = ci_scope.classify_paths(["crates/hunt-cli/src/server.rs"])
        self.assertTrue(scope.rust)
        self.assertFalse(scope.wasm)
        self.assertFalse(scope.ui)
        self.assertFalse(scope.python)
        self.assertFalse(scope.deps)
        self.assertFalse(scope.nix)

    def test_cargo_lock_and_deny_toml_select_rust_wasm_and_deps(self) -> None:
        lock_scope = ci_scope.classify_paths(["Cargo.lock"])
        self.assertTrue(lock_scope.rust)
        self.assertTrue(lock_scope.wasm)
        self.assertTrue(lock_scope.deps)
        self.assertFalse(lock_scope.ui)
        self.assertFalse(lock_scope.python)

        deny_scope = ci_scope.classify_paths(["deny.toml"])
        self.assertTrue(deny_scope.deps)
        self.assertFalse(deny_scope.rust)
        self.assertFalse(deny_scope.ui)

        combined = ci_scope.classify_paths(["Cargo.lock", "deny.toml"])
        self.assertTrue(combined.rust)
        self.assertTrue(combined.wasm)
        self.assertTrue(combined.deps)

    def test_flake_change_selects_nix_and_rust(self) -> None:
        scope = ci_scope.classify_paths(["flake.nix", "flake.lock"])
        self.assertTrue(scope.nix)
        self.assertTrue(scope.rust)
        self.assertFalse(scope.ui)
        self.assertFalse(scope.python)

    def test_docs_only_pr_selects_only_docs(self) -> None:
        scope = ci_scope.classify_paths(["docs/ci-graph.md", "README.md"])
        self.assertTrue(scope.docs)
        self.assertFalse(scope.rust)
        self.assertFalse(scope.wasm)
        self.assertFalse(scope.ui)
        self.assertFalse(scope.python)
        self.assertFalse(scope.deps)
        self.assertFalse(scope.nix)
        self.assertFalse(scope.full)

    def test_workflow_or_toolchain_forces_full_scope(self) -> None:
        for path in (".github/workflows/ci.yml", "rust-toolchain.toml", "ci.Dockerfile"):
            with self.subTest(path=path):
                scope = ci_scope.classify_paths([path])
                self.assertTrue(scope.full)
                self.assertTrue(all(scope.as_flags().values()))


class SelectScopeEventsTests(unittest.TestCase):
    def test_push_merge_group_dispatch_and_schedule_force_full(self) -> None:
        for event_name in ("push", "merge_group", "workflow_dispatch", "schedule"):
            with self.subTest(event_name=event_name):
                scope = ci_scope.select_scope(event_name, {})
                self.assertTrue(scope.full)
                self.assertTrue(all(scope.as_flags().values()))

    def test_pull_request_uses_git_diff_and_fails_closed_on_git_error(self) -> None:
        def fake_git(*args: str) -> bytes:
            if args[0] == "merge-base":
                return b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n"
            if args[0] == "diff":
                return b"apps/ui/static/app.js\0"
            raise AssertionError(f"unexpected git call: {args}")

        pr_event = {
            "pull_request": {
                "base": {"sha": "1" * 40, "ref": "main"},
                "head": {"sha": "2" * 40},
            }
        }
        scope = ci_scope.select_scope("pull_request", pr_event, git_fn=fake_git)
        self.assertTrue(scope.ui)
        self.assertFalse(scope.rust)

        def broken_git(*_args: str) -> bytes:
            raise subprocess.CalledProcessError(128, ["git"])

        fail_closed = ci_scope.select_scope("pull_request", pr_event, git_fn=broken_git)
        self.assertTrue(fail_closed.full)
        self.assertTrue(all(fail_closed.as_flags().values()))


class ResultGateTests(unittest.TestCase):
    def test_result_gate_passes_for_scoped_ui_pr_with_skipped_jobs(self) -> None:
        outputs = {k: ("true" if k == "ui" else "false") for k in ci_scope.SCOPE_NAMES}
        needs = _build_needs(outputs)
        rows = ci_scope.check_results(needs)
        self.assertEqual(len(rows), len(ci_scope.JOB_SCOPE_MAP) + 1)
        md = ci_scope.render_result_markdown(rows, outputs)
        self.assertIn("`ui-static`", md)
        self.assertIn("`rust-clippy-host`", md)

    def test_result_gate_allows_nix_devshell_skipped_under_act(self) -> None:
        outputs = {k: "true" for k in ci_scope.SCOPE_NAMES}
        needs = _build_needs(outputs, is_act=True)
        rows = ci_scope.check_results(needs, is_act=True)
        nix_row = next(r for r in rows if r["job"] == "nix-devshell")
        self.assertEqual(nix_row["expected"], "skipped")
        self.assertEqual(nix_row["actual"], "skipped")

        # Without ACT=true, skipped nix-devshell when nix=true MUST fail!
        with self.assertRaisesRegex(ValueError, "nix-devshell: expected success, got skipped"):
            ci_scope.check_results(needs, is_act=False)

    def test_result_gate_fails_on_failure_cancelled_or_unexpected_skipped_or_missing(self) -> None:
        outputs = {
            "rust": "true",
            "wasm": "true",
            "ui": "false",
            "python": "false",
            "deps": "false",
            "nix": "false",
            "docs": "false",
            "full": "false",
        }
        cases = [
            ({"rust-test-core": "failure"}, "rust-test-core: expected success, got failure"),
            ({"rust-clippy-wasm": "cancelled"}, "rust-clippy-wasm: expected success, got cancelled"),
            ({"rust-clippy-host": "skipped"}, "rust-clippy-host: expected success, got skipped"),
            ({"rust-test-cli-desktop": "__DELETE__"}, "rust-test-cli-desktop: expected success, got missing"),
            ({"fast-gates": "skipped"}, "fast-gates: expected success, got skipped"),
        ]
        for override, expected_err in cases:
            with self.subTest(override=override):
                needs = _build_needs(outputs, override)
                with self.assertRaisesRegex(ValueError, expected_err):
                    ci_scope.check_results(needs)

    def test_cli_result_writes_github_step_summary(self) -> None:
        outputs = {k: ("true" if k == "python" else "false") for k in ci_scope.SCOPE_NAMES}
        needs = _build_needs(outputs)
        with tempfile.TemporaryDirectory() as tmp:
            summary_file = Path(tmp) / "summary.md"
            old_env = dict(os.environ)
            try:
                os.environ["CI_NEEDS"] = json.dumps(needs)
                os.environ["GITHUB_STEP_SUMMARY"] = str(summary_file)
                os.environ.pop("ACT", None)
                rc = ci_scope.main(["result"])
                self.assertEqual(rc, 0)
                text = summary_file.read_text(encoding="utf-8")
                self.assertIn("HuntOS CI DAG Summary", text)
                self.assertIn("`python-orchestrator`", text)
            finally:
                os.environ.clear()
                os.environ.update(old_env)


if __name__ == "__main__":
    unittest.main()

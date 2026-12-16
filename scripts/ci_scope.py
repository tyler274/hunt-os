#!/usr/bin/env python3
"""Select HuntOS CI DAG jobs from the Git change and verify all selected job results.

Usage:
    python3 scripts/ci_scope.py select
    python3 scripts/ci_scope.py result
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

SCOPE_NAMES: tuple[str, ...] = (
    "rust",
    "wasm",
    "ui",
    "python",
    "deps",
    "nix",
    "docs",
    "full",
)

# Maps each CI DAG job to the scope flag that controls whether it runs.
# `None` means the job always runs on every workflow invocation.
JOB_SCOPE_MAP: Mapping[str, str | None] = {
    "fast-gates": None,
    "python-orchestrator": "python",
    "ui-static": "ui",
    "cargo-deny": "deps",
    "rust-clippy-host": "rust",
    "rust-clippy-wasm": "wasm",
    "wasm-bundle": "wasm",
    "rust-test-core": "rust",
    "rust-test-cli-desktop": "rust",
    "nix-devshell": "nix",
}

WASM_CRATE_PREFIXES: tuple[str, ...] = (
    "crates/hunt-domain/",
    "crates/hunt-search/",
    "crates/hunt-ledger/",
    "crates/hunt-wasm/",
)

# The committed browser bundle must be rebuilt and parity-checked whenever it changes.
WASM_BUNDLE_PREFIX = "apps/ui/static/assets/wasm/"

SHARED_FULL_TRIGGER_FILES: frozenset[str] = frozenset(
    {
        "rust-toolchain.toml",
        "ci.Dockerfile",
        "scripts/ci_scope.py",
        "scripts/dev-check.sh",
    }
)


@dataclass(frozen=True)
class CiScope:
    """Boolean DAG job selection plus human-readable explanation."""

    rust: bool
    wasm: bool
    ui: bool
    python: bool
    deps: bool
    nix: bool
    docs: bool
    full: bool
    reason: str

    def as_flags(self) -> dict[str, bool]:
        return {
            "rust": self.rust,
            "wasm": self.wasm,
            "ui": self.ui,
            "python": self.python,
            "deps": self.deps,
            "nix": self.nix,
            "docs": self.docs,
            "full": self.full,
        }

    @classmethod
    def all_enabled(cls, reason: str) -> CiScope:
        return cls(
            rust=True,
            wasm=True,
            ui=True,
            python=True,
            deps=True,
            nix=True,
            docs=True,
            full=True,
            reason=reason,
        )


def _git(*args: str) -> bytes:
    return subprocess.check_output(["git", *args], stderr=subprocess.PIPE)


def _is_full_trigger_path(path: str) -> bool:
    return path in SHARED_FULL_TRIGGER_FILES or path.startswith(".github/workflows/")


def _is_ui_static_path(path: str) -> bool:
    return path.startswith("apps/ui/static/")


def _is_wasm_rust_path(path: str) -> bool:
    if path.startswith(WASM_CRATE_PREFIXES) or path.startswith(WASM_BUNDLE_PREFIX):
        return True
    if path.startswith("apps/ui/") and not _is_ui_static_path(path):
        return True
    return path in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml"}


def _is_rust_path(path: str) -> bool:
    if _is_ui_static_path(path):
        return False
    return (
        path.startswith(("crates/", "apps/tauri/", "apps/ui/"))
        or path in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "flake.nix", "flake.lock"}
        or path.startswith("scripts/")
    )


def _is_deps_path(path: str) -> bool:
    return (
        path in {"Cargo.toml", "Cargo.lock", "deny.toml"}
        or path.endswith("/Cargo.toml")
    )


def _is_python_path(path: str) -> bool:
    return path.startswith(("orchestrator/", "scripts/"))


def _is_ui_path(path: str) -> bool:
    return _is_ui_static_path(path) or path.startswith("scripts/")


def _is_nix_path(path: str) -> bool:
    return path in {"flake.nix", "flake.lock", "ci.Dockerfile"}


def _is_docs_path(path: str) -> bool:
    return path.startswith("docs/") or path == "README.md" or path.endswith(".md")


def classify_paths(paths: Sequence[str]) -> CiScope:
    """Classifies a list of repository-relative changed paths into CI scope flags."""
    cleaned = [p.strip().lstrip("./") for p in paths if p and p.strip()]
    if not cleaned:
        return CiScope.all_enabled("empty change set (fail-closed to full scope)")

    if any(_is_full_trigger_path(p) for p in cleaned):
        return CiScope.all_enabled("workflow, toolchain, or shared CI script changed")

    rust = any(_is_rust_path(p) for p in cleaned)
    wasm = any(_is_wasm_rust_path(p) or p.startswith("scripts/") for p in cleaned)
    ui = any(_is_ui_path(p) for p in cleaned)
    python = any(_is_python_path(p) for p in cleaned)
    deps = any(_is_deps_path(p) for p in cleaned)
    nix = any(_is_nix_path(p) for p in cleaned)
    docs = any(_is_docs_path(p) for p in cleaned)

    # Unknown top-level or unrecognized paths fail closed to full scope.
    recognized = (
        lambda p: _is_rust_path(p)
        or _is_wasm_rust_path(p)
        or _is_ui_path(p)
        or _is_python_path(p)
        or _is_deps_path(p)
        or _is_nix_path(p)
        or _is_docs_path(p)
        or p in {".gitignore", ".actrc", ".editorconfig", "LICENSE", "CHANGELOG.md"}
    )
    if any(not recognized(p) for p in cleaned):
        return CiScope.all_enabled("unclassified root or build file changed (fail-closed)")

    selected = [
        name
        for name, enabled in (
            ("rust", rust),
            ("wasm", wasm),
            ("ui", ui),
            ("python", python),
            ("deps", deps),
            ("nix", nix),
            ("docs", docs),
        )
        if enabled
    ]
    reason = (
        f"scoped PR selection: {', '.join(selected)}"
        if selected
        else "metadata-only change (fast-gates only)"
    )
    return CiScope(
        rust=rust,
        wasm=wasm,
        ui=ui,
        python=python,
        deps=deps,
        nix=nix,
        docs=docs,
        full=False,
        reason=reason,
    )


def _collect_pr_changed_paths(event: Mapping[str, Any], git_fn=_git) -> list[str]:
    pr = event.get("pull_request") if isinstance(event, Mapping) else None
    if isinstance(pr, Mapping):
        base_obj = pr.get("base")
        head_obj = pr.get("head")
        base_sha = base_obj.get("sha") if isinstance(base_obj, Mapping) else None
        head_sha = head_obj.get("sha") if isinstance(head_obj, Mapping) else None
        base_ref = base_obj.get("ref") if isinstance(base_obj, Mapping) else None

        if (
            isinstance(base_sha, str)
            and isinstance(head_sha, str)
            and re.fullmatch(r"[0-9a-f]{40}", base_sha)
            and re.fullmatch(r"[0-9a-f]{40}", head_sha)
            and base_sha != "0" * 40
            and head_sha != "0" * 40
        ):
            try:
                merge_base = git_fn("merge-base", base_sha, head_sha).decode().strip()
                raw = git_fn("diff", "--name-only", "--no-renames", "-z", merge_base, head_sha, "--")
                return [os.fsdecode(item) for item in raw.split(b"\0") if item]
            except subprocess.CalledProcessError:
                pass

        if isinstance(base_ref, str) and base_ref.strip():
            raw = git_fn(
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                f"origin/{base_ref.strip()}...HEAD",
                "--",
            )
            return [os.fsdecode(item) for item in raw.split(b"\0") if item]

    base_ref_env = os.environ.get("GITHUB_BASE_REF", "").strip()
    if base_ref_env:
        raw = git_fn(
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            f"origin/{base_ref_env}...HEAD",
            "--",
        )
        return [os.fsdecode(item) for item in raw.split(b"\0") if item]

    raise RuntimeError("pull_request base reference unavailable")


def select_scope(
    event_name: str,
    event: Mapping[str, Any] | None = None,
    *,
    git_fn=_git,
) -> CiScope:
    """Determines CI scope for a GitHub Actions event, failing closed to full scope."""
    ev = (event_name or "").strip()
    if ev == "push":
        return CiScope.all_enabled("push to main runs full verification")
    if ev == "merge_group":
        return CiScope.all_enabled("merge queue candidate runs full verification")
    if ev == "workflow_dispatch":
        return CiScope.all_enabled("manual workflow dispatch runs full verification")
    if ev == "schedule":
        return CiScope.all_enabled("scheduled weekly cache warm runs full verification")
    if ev != "pull_request":
        return CiScope.all_enabled(f"unsupported event '{ev or 'unknown'}' (fail-closed)")

    try:
        paths = _collect_pr_changed_paths(event or {}, git_fn=git_fn)
    except (KeyError, TypeError, RuntimeError, subprocess.CalledProcessError) as exc:
        return CiScope.all_enabled(f"git diff unavailable ({exc}); fail-closed to full scope")

    return classify_paths(paths)


def check_results(
    needs: Mapping[str, Any],
    *,
    is_act: bool = False,
) -> list[dict[str, str]]:
    """Verifies every selected DAG job succeeded and no job failed, cancelled, or skipped unexpectedly.

    Returns rows suitable for rendering the Markdown summary table.
    Raises `ValueError` on any violation.
    """
    if not isinstance(needs, Mapping):
        raise ValueError("CI_NEEDS payload must be a JSON object")

    scope_node = needs.get("scope")
    if not isinstance(scope_node, Mapping) or scope_node.get("result") != "success":
        raise ValueError("scope job did not complete successfully")

    outputs = scope_node.get("outputs")
    if not isinstance(outputs, Mapping):
        raise ValueError("scope job outputs are missing")

    for flag in SCOPE_NAMES:
        val = outputs.get(flag)
        if val not in {"true", "false"}:
            raise ValueError(f"scope output '{flag}' missing or invalid ({val!r})")

    rows: list[dict[str, str]] = [
        {
            "job": "scope",
            "scope_flag": "always",
            "expected": "success",
            "actual": str(scope_node.get("result", "missing")),
        }
    ]
    failures: list[str] = []

    for job_name, scope_flag in JOB_SCOPE_MAP.items():
        if scope_flag is None:
            selected = True
            flag_label = "always"
        else:
            selected = outputs.get(scope_flag) == "true"
            flag_label = f"{scope_flag}={outputs.get(scope_flag)}"

        # Under local nektos/act, `nix-devshell` is intentionally skipped via `!env.ACT`.
        if job_name == "nix-devshell" and is_act:
            expected = "skipped"
            flag_label = f"{flag_label} (act: skip)"
        else:
            expected = "success" if selected else "skipped"

        job_node = needs.get(job_name)
        actual = (
            str(job_node.get("result", "missing"))
            if isinstance(job_node, Mapping)
            else "missing"
        )
        rows.append(
            {
                "job": job_name,
                "scope_flag": flag_label,
                "expected": expected,
                "actual": actual,
            }
        )
        if actual != expected:
            failures.append(f"{job_name}: expected {expected}, got {actual}")

    if failures:
        raise ValueError("; ".join(failures))
    return rows


def render_result_markdown(rows: Sequence[Mapping[str, str]], outputs: Mapping[str, Any]) -> str:
    """Formats a concise Markdown summary table for `$GITHUB_STEP_SUMMARY`."""
    active_scopes = [k for k in SCOPE_NAMES if outputs.get(k) == "true"]
    lines = [
        "## HuntOS CI DAG Summary",
        "",
        f"**Selected scopes:** `{', '.join(active_scopes) if active_scopes else 'fast-gates-only'}`",
        "",
        "| Job | Scope Gate | Expected | Actual |",
        "| :--- | :--- | :--- | :--- |",
    ]
    for row in rows:
        icon = "PASS" if row["actual"] == row["expected"] else "FAIL"
        lines.append(
            f"| `{row['job']}` | `{row['scope_flag']}` | `{row['expected']}` | `{row['actual']}` ({icon}) |"
        )
    lines.append("")
    return "\n".join(lines)


def _write_summary(markdown: str) -> None:
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY", "").strip()
    if summary_path:
        with open(summary_path, "a", encoding="utf-8") as stream:
            stream.write(markdown)


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("select", "result"))
    args = parser.parse_args(list(argv) if argv is not None else None)

    if args.command == "result":
        raw_needs = os.environ.get("CI_NEEDS", "")
        try:
            needs = json.loads(raw_needs)
        except json.JSONDecodeError as exc:
            sys.stderr.write(f"CI result failed: invalid CI_NEEDS JSON ({exc})\n")
            return 1
        is_act = bool(os.environ.get("ACT", "").strip())
        try:
            rows = check_results(needs, is_act=is_act)
        except ValueError as exc:
            scope_outputs = (
                needs.get("scope", {}).get("outputs", {})
                if isinstance(needs, Mapping) and isinstance(needs.get("scope"), Mapping)
                else {}
            )
            _write_summary(f"## HuntOS CI DAG Summary\n\n**FAILED:** {exc}\n")
            sys.stderr.write(f"CI result failed: {exc}\n")
            return 1

        scope_outputs = needs.get("scope", {}).get("outputs", {})
        md = render_result_markdown(rows, scope_outputs)
        _write_summary(md)
        print("All selected HuntOS CI DAG jobs passed.")
        return 0

    event: dict[str, Any] = {}
    event_path = os.environ.get("GITHUB_EVENT_PATH", "").strip()
    if event_path:
        try:
            parsed = json.loads(Path(event_path).read_text(encoding="utf-8"))
            if isinstance(parsed, dict):
                event = parsed
        except (OSError, ValueError):
            event = {}

    scope = select_scope(os.environ.get("GITHUB_EVENT_NAME", ""), event)
    flags = scope.as_flags()
    output_lines = "".join(f"{name}={str(val).lower()}\n" for name, val in flags.items())

    print(f"HuntOS CI scope ({scope.reason}): " + " ".join(f"{k}={str(v).lower()}" for k, v in flags.items()))

    gh_output = os.environ.get("GITHUB_OUTPUT", "").strip()
    if gh_output:
        with open(gh_output, "a", encoding="utf-8") as stream:
            stream.write(output_lines)
    else:
        sys.stdout.write(output_lines)

    enabled = [k for k, v in flags.items() if v]
    _write_summary(
        f"### CI Scope Selection\n\n- **Reason:** {scope.reason}\n"
        f"- **Selected flags:** `{', '.join(enabled) if enabled else 'fast-gates-only'}`\n\n"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

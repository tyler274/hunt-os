#!/usr/bin/env bash
# Single local verification command matching HuntOS CI.
#
# Usage:
#   scripts/dev-check.sh [--tier touched|pre-commit|full]
#
# Tiers:
#   touched     (default) Format check, Clippy & tests for changed crates, static UI gate when apps/ui/static changed, board swarm scenario when a board client changed, Python & zero-PII checks.
#   pre-commit  Staged format check, Clippy for staged crates (skips cargo test), static UI gate when apps/ui/static is staged, Python & zero-PII checks.
#   full        Full workspace fmt, static UI gate, host + wasm32 Clippy, cargo test --workspace, WASM parity, Leptos UI build + CSP gate, board swarm scenario, Python & zero-PII checks.
#
# Run inside the dev shell (`nix develop .#agent --command scripts/dev-check.sh ...`) so every tool CI uses is on PATH.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

tier="touched"
while [ "$#" -gt 0 ]; do
  case "$1" in
    --tier)
      shift
      tier="${1:?--tier requires one of: touched, pre-commit, full}"
      ;;
    --tier=*)
      tier="${1#--tier=}"
      ;;
    -h|--help)
      sed -n '2,12p' "$0"
      exit 0
      ;;
    *)
      echo "dev-check.sh: unknown argument '$1'" >&2
      exit 2
      ;;
  esac
  shift
done

case "$tier" in
  touched|pre-commit|full) ;;
  *)
    echo "dev-check.sh: invalid tier '$tier' (expected touched, pre-commit, or full)" >&2
    exit 2
    ;;
esac

stage_names=()
stage_statuses=()
stage_durations=()
overall_rc=0
total_start_secs="$SECONDS"

format_duration() {
  local secs="$1"
  if [ "$secs" -ge 60 ]; then
    printf '%dm%02ds' $((secs / 60)) $((secs % 60))
  else
    printf '%ds' "$secs"
  fi
}

print_summary() {
  local exit_rc=$?
  if [ "${#stage_names[@]}" -gt 0 ]; then
    local total_elapsed=$((SECONDS - total_start_secs))
    printf '\n%-26s %-8s %s\n' 'Stage' 'Result' 'Duration'
    printf '%-26s %-8s %s\n' '--------------------------' '------' '--------'
    local i
    for ((i = 0; i < ${#stage_names[@]}; i++)); do
      printf '%-26s %-8s %s\n' \
        "${stage_names[$i]}" \
        "${stage_statuses[$i]}" \
        "$(format_duration "${stage_durations[$i]}")"
    done
    printf '%-26s %-8s %s\n' '--------------------------' '------' '--------'
    local overall_label="PASS"
    if [ "$overall_rc" -ne 0 ] || [ "$exit_rc" -ne 0 ]; then
      overall_label="FAIL"
    fi
    printf '%-26s %-8s %s\n' 'TOTAL' "$overall_label" "$(format_duration "$total_elapsed")"
  fi
}
trap print_summary EXIT

run_stage() {
  local name="$1"
  shift
  printf '\n==> [dev-check:%s] %s\n' "$tier" "$name"
  local start_secs="$SECONDS"
  local rc=0
  set +e
  "$@"
  rc=$?
  set -e
  local elapsed=$((SECONDS - start_secs))
  stage_names+=("$name")
  stage_durations+=("$elapsed")
  if [ "$rc" -eq 0 ]; then
    stage_statuses+=("PASS")
    return 0
  fi
  stage_statuses+=("FAIL($rc)")
  overall_rc="$rc"
  return "$rc"
}

run_python() {
  if command -v python3 >/dev/null 2>&1; then
    PYTHONDONTWRITEBYTECODE=1 python3 -B "$@"
  elif command -v nix >/dev/null 2>&1; then
    PYTHONDONTWRITEBYTECODE=1 nix shell nixpkgs#python3 -c python3 -B "$@"
  else
    echo "dev-check.sh: python3 not found on PATH and nix is unavailable" >&2
    return 1
  fi
}

has_wasm_target() {
  if command -v rustc >/dev/null 2>&1; then
    local libdir
    libdir=$(rustc --print target-libdir --target wasm32-unknown-unknown 2>/dev/null || true)
    if [ -n "$libdir" ] && [ -d "$libdir" ]; then
      return 0
    fi
  fi
  if command -v rustup >/dev/null 2>&1; then
    rustup target list --installed 2>/dev/null | grep -qx 'wasm32-unknown-unknown' && return 0
  fi
  return 1
}

run_wasm_clippy() {
  if has_wasm_target; then
    cargo clippy -p hunt-domain -p hunt-search -p hunt-ledger -p hunt-wasm -p hunt-api -p hunt-ui --target wasm32-unknown-unknown -- -D warnings
    cargo clippy -p hunt-comms --no-default-features --target wasm32-unknown-unknown -- -D warnings
  else
    echo "dev-check.sh: wasm32-unknown-unknown target not installed" >&2
    if [ "${HUNT_REQUIRE_WASM:-1}" = "1" ]; then
      return 1
    fi
  fi
}

run_node() {
  if ! command -v node >/dev/null 2>&1; then
    echo "dev-check.sh: node not on PATH (run inside nix develop .#agent --command scripts/dev-check.sh)" >&2
    return 1
  fi
  node "$@"
}

# Runs the committed browser WASM bundle on the demo ledger fixture against the native golden.
# CI additionally rebuilds the bundle and requires a clean diff (`wasm-bundle` job).
run_wasm_parity() {
  run_node scripts/check-wasm-parity.mjs
}

# Same gate as the CI `ui-static` job: app.js syntax, strict CSP, DOM IDs, innerHTML guard, zero-PII.
run_ui_static() {
  run_node scripts/check-ui-static.mjs
}

run_orchestrator_checks() {
  if [ ! -d orchestrator ]; then
    echo "orchestrator/ not present; skipping Python syntax check."
    return 0
  fi
  run_python - <<'PY'
import pathlib, py_compile, sys

root = pathlib.Path("orchestrator")
py_files = sorted(p for p in root.rglob("*.py") if "__pycache__" not in p.parts and ".venv" not in p.parts)
if not py_files:
    print("No Python files found under orchestrator/.")
    sys.exit(0)
for path in py_files:
    py_compile.compile(str(path), doraise=True)
print(f"Python syntax check OK ({len(py_files)} file(s) under orchestrator/).")
PY
  if [ -d orchestrator/tests ]; then
    PYTHONPATH="$root/orchestrator" run_python -m unittest discover -s orchestrator/tests -v
  fi
}

run_zero_pii_check() {
  run_python - <<'PY'
import pathlib, re, subprocess, sys

patterns = [
    ("email address", re.compile(r"\b[A-Za-z0-9._%+-]+@(?!example\.(?:com|org|net|test)\b|(?:2x|3x)\.(?:png|jpg|jpeg|webp)\b)[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b")),
    ("US phone number", re.compile(r"(?:\+?1[-.\s])?\((?!555\))\d{3}\)[-.\s]?\d{3}[-.\s]\d{4}|\b(?:\+1[-.\s])?(?!555[-.\s])\d{3}[-.\s]\d{3}[-.\s]\d{4}\b")),
    ("street address", re.compile(r"\b\d{2,5}\s+(?:[NSEW]\.?\s+)?[A-Za-z0-9.\s]{2,32}\s+(?:Street|St\.?|Avenue|Ave\.?|Boulevard|Blvd\.?|Road|Rd\.?|Drive|Dr\.?|Lane|Ln\.?|Way|Court|Ct\.?|Parkway|Pkwy\.?)\b", re.IGNORECASE)),
    ("secret/token prefix", re.compile(r"\b(?:ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|sk-[A-Za-z0-9]{20,}|AIza[A-Za-z0-9_-]{20,})\b")),
]

raw = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"])
files = [pathlib.Path(item.decode("utf-8", errors="replace")) for item in raw.split(b"\0") if item]
violations = []
scanned = 0
for path in files:
    if not path.is_file():
        continue
    if path.suffix.lower() in {".png", ".jpg", ".jpeg", ".pdf", ".wasm", ".ico", ".lock"}:
        continue
    try:
        text = path.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        continue
    scanned += 1
    for lineno, line in enumerate(text.splitlines(), 1):
        for label, pat in patterns:
            m = pat.search(line)
            if m:
                violations.append(f"{path}:{lineno}: {label} ({m.group(0)!r})")

if violations:
    print("Zero-PII check FAILED:", file=sys.stderr)
    for v in violations:
        print(f"  - {v}", file=sys.stderr)
    sys.exit(1)
print(f"Zero-PII check OK ({scanned} text file(s) scanned, 0 findings).")
PY
}

run_stage "cargo-fmt" cargo fmt --all --check
run_stage "orchestrator-python" run_orchestrator_checks
run_stage "zero-pii" run_zero_pii_check

if [ "$tier" = "full" ]; then
  run_stage "ui-static" run_ui_static
  run_stage "clippy-host" cargo clippy --workspace --all-targets -- -D warnings
  run_stage "clippy-wasm" run_wasm_clippy
  run_stage "cargo-test" cargo test --workspace
  run_stage "wasm-parity" run_wasm_parity
  run_stage "leptos-ui" scripts/build-ui.sh
  run_stage "board-swarm" scripts/board-swarm-scenario.sh
  exit "$overall_rc"
fi

# Collect changed files for touched / pre-commit tiers.
if [ "$tier" = "pre-commit" ]; then
  changed_files=$(git diff --cached --name-only --diff-filter=ACMR)
else
  changed_files=$(git status --porcelain=v1 | awk '{print $NF}')
  if [ -z "$changed_files" ]; then
    changed_files=$(git diff --name-only --diff-filter=ACMR HEAD~1..HEAD 2>/dev/null || true)
  fi
fi

if grep -qE '^(apps/ui/static/|scripts/check-ui-static\.mjs$)' <<<"$changed_files"; then
  run_stage "ui-static" run_ui_static
fi

if [ "$tier" = "touched" ] && grep -qE '^(crates/(agent-board|agent-board-cli|hunt-mcp|hunt-cli)/|scripts/board-swarm-scenario\.sh$)' <<<"$changed_files"; then
  run_stage "board-swarm" scripts/board-swarm-scenario.sh
fi

needs_workspace=0
pkg_list=""

crate_package_name() {
  local manifest="$1/Cargo.toml"
  [ -f "$manifest" ] || return 1
  awk -F'"' '/^name[[:space:]]*=/{print $2; exit}' "$manifest"
}

while IFS= read -r path; do
  [ -n "$path" ] || continue
  case "$path" in
    Cargo.toml|Cargo.lock|rust-toolchain.toml|deny.toml|flake.nix|flake.lock)
      needs_workspace=1
      ;;
    crates/*|apps/*)
      top="${path%%/*}"
      rest="${path#*/}"
      crate_dir="${top}/${rest%%/*}"
      if pkg=$(crate_package_name "$crate_dir"); then
        case " $pkg_list " in
          *" $pkg "*) ;;
          *) pkg_list="$pkg_list $pkg" ;;
        esac
      else
        needs_workspace=1
      fi
      ;;
  esac
done <<<"$changed_files"

if [ "$needs_workspace" = 1 ]; then
  run_stage "clippy-host" cargo clippy --workspace --all-targets -- -D warnings
  run_stage "clippy-wasm" run_wasm_clippy
  if [ "$tier" != "pre-commit" ]; then
    run_stage "cargo-test" cargo test --workspace
  fi
  exit "$overall_rc"
fi

pkg_count=$(wc -w <<<"$pkg_list")
if [ "$pkg_count" -eq 0 ]; then
  exit "$overall_rc"
fi

pkg_args=()
for pkg in $pkg_list; do
  pkg_args+=(-p "$pkg")
done

run_stage "clippy-host" cargo clippy "${pkg_args[@]}" --all-targets -- -D warnings
run_stage "clippy-wasm" run_wasm_clippy
if [ "$tier" != "pre-commit" ]; then
  run_stage "cargo-test" cargo test "${pkg_args[@]}"
fi
exit "$overall_rc"

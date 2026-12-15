#!/usr/bin/env bash
# Launch the interactive HuntOS zero-PII product demo or export a static demo bundle.
#
# Usage:
#   ./scripts/run-demo.sh [--port 8787] [--export <dir>]
set -euo pipefail

root=$(git rev-parse --show-toplevel 2>/dev/null || (cd "$(dirname "$0")/.." && pwd))
cd "$root"

port="8787"
export_dir=""

usage() {
  cat <<'EOF'
Usage: ./scripts/run-demo.sh [--port 8787] [--export <dir>]

Options:
  --port <PORT>    Local loopback port for `hunt demo` (default: 8787, bound strictly to 127.0.0.1)
  --export <DIR>   Export a static zero-PII + WebCrypto encrypted demo site instead of starting the server
  -h, --help       Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --port)
      shift
      port="${1:?--port requires a numeric port}"
      ;;
    --port=*)
      port="${1#--port=}"
      ;;
    --export)
      shift
      export_dir="${1:?--export requires an output directory}"
      ;;
    --export=*)
      export_dir="${1#--export=}"
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "run-demo.sh: unknown argument '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

run_cargo() {
  if command -v cargo >/dev/null 2>&1; then
    cargo "$@"
  elif command -v nix >/dev/null 2>&1; then
    nix develop "$root" --command cargo "$@"
  else
    echo "run-demo.sh: neither 'cargo' nor 'nix' was found on PATH." >&2
    exit 1
  fi
}

ui_dir="$root/apps/ui/static"
pitch_deck="$root/docs/vc-pitch/index.html"

if [ -n "$export_dir" ]; then
  printf '==> Exporting HuntOS static product demo bundle to %s\n' "$export_dir"
  run_cargo run -p hunt-cli -- demo --ui-dir "$ui_dir" --export-only "$export_dir"
  printf '\nStatic demo exported. Preview locally with:\n'
  printf '  python3 -m http.server -d %q %s\n' "$export_dir" "$port"
  printf '  Open: http://127.0.0.1:%s/?demo=1\n' "$port"
  printf '  VC Pitch Deck: file://%s\n' "$pitch_deck"
  exit 0
fi

printf '=================================================================\n'
printf ' HuntOS Live Product Demo (100%% synthetic, zero-PII dataset)\n'
printf '=================================================================\n'
printf ' Live Product Demo : http://127.0.0.1:%s\n' "$port"
printf ' VC Pitch Deck     : file://%s\n' "$pitch_deck"
printf ' Demo Vault Key    : huntos-demo-2026\n'
printf '=================================================================\n\n'

exec_args=(run -p hunt-cli -- demo --port "$port" --ui-dir "$ui_dir")
if command -v cargo >/dev/null 2>&1; then
  exec cargo "${exec_args[@]}"
elif command -v nix >/dev/null 2>&1; then
  exec nix develop "$root" --command cargo "${exec_args[@]}"
else
  echo "run-demo.sh: neither 'cargo' nor 'nix' was found on PATH." >&2
  exit 1
fi

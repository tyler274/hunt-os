#!/usr/bin/env bash
# Builds the Leptos CSR dashboard (apps/ui) into one static dist directory:
# index.html, boot.js, pkg/hunt_ui.{js,wasm,css} and brand assets.
# Run inside `nix develop` so cargo-leptos, wasm-bindgen and wasm-opt match the pins.
#
# Usage: scripts/build-ui.sh [--out <dir>] [--offline]
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/target/hunt-ui-dist"
cargo_net=()
while [ $# -gt 0 ]; do
  case "$1" in
    --out) out=$2; shift 2 ;;
    --out=*) out=${1#--out=}; shift ;;
    --offline) cargo_net=(--cargo-frozen); shift ;;
    *) echo "build-ui.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done

for tool in cargo cargo-leptos wasm-bindgen wasm-opt gzip; do
  command -v "$tool" >/dev/null || { echo "build-ui.sh: $tool not on PATH (run inside nix develop)" >&2; exit 1; }
done

cd "$root"
target_dir=${CARGO_TARGET_DIR:-$root/target}
site="$target_dir/hunt-ui-web"
rm -rf "$site"
LEPTOS_SITE_ROOT="$site" cargo leptos build --frontend-only --release -p hunt-ui "${cargo_net[@]}"

rm -rf "$out"
mkdir -p "$out"
cp -R "$site/." "$out/"
rm -f "$out"/pkg/*.d.ts
cp "$root/apps/ui/index.html" "$out/index.html"
# The shared stylesheet is written for the site root; cargo-leptos serves it from pkg/.
sed -i -E "s@url\((\"?)\./assets/@url(\1../assets/@g" "$out/pkg/hunt_ui.css"

wasm="$out/pkg/hunt_ui.wasm"
for f in index.html boot.js pkg/hunt_ui.js pkg/hunt_ui.css "pkg/hunt_ui.wasm"; do
  [ -s "$out/$f" ] || { echo "build-ui.sh: missing $f in $out" >&2; exit 1; }
done

# Prefer a built `hunt` so the CSP gate does not rebuild the CLI on every UI build.
if [ -x "$target_dir/debug/hunt" ]; then
  "$target_dir/debug/hunt" check-ui-csp "$out/index.html"
elif command -v hunt >/dev/null 2>&1; then
  hunt check-ui-csp "$out/index.html"
else
  cargo run -q -p hunt-cli -- check-ui-csp "$out/index.html"
fi

raw=$(wc -c <"$wasm")
gz=$(gzip -9 -c "$wasm" | wc -c)
echo "hunt-ui wasm: ${raw} bytes raw, ${gz} bytes gzip -9 ($wasm)"

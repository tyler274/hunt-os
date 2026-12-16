#!/usr/bin/env bash
# Builds crates/hunt-wasm for the static dashboard into apps/ui/static/assets/wasm/.
# Run inside `nix develop` so rustc, wasm-bindgen, and wasm-opt match the pinned toolchain.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/apps/ui/static/assets/wasm"
cd "$root"

for tool in cargo wasm-bindgen wasm-opt; do
  command -v "$tool" >/dev/null || { echo "build-wasm.sh: $tool not on PATH (run inside nix develop)" >&2; exit 1; }
done

CARGO_PROFILE_RELEASE_STRIP=false CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_PROFILE_RELEASE_LTO=fat \
  CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_PANIC=abort \
  RUSTFLAGS="--remap-path-prefix=$root=/hunt-os --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
  cargo build -p hunt-wasm --release --target wasm32-unknown-unknown --locked

rm -rf "$out"
wasm-bindgen --target web --no-typescript --out-dir "$out" \
  "$root/target/wasm32-unknown-unknown/release/hunt_wasm.wasm"
wasm-opt -Oz --strip-debug --strip-producers --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
  --enable-mutable-globals --enable-reference-types --enable-multivalue \
  "$out/hunt_wasm_bg.wasm" -o "$out/hunt_wasm_bg.wasm"

ls -l "$out"

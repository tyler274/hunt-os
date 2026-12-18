#!/usr/bin/env bash
# Fails unless the dashboard's Content-Security-Policy keeps script-src and
# style-src strict: no 'unsafe-inline' or 'unsafe-eval' ('wasm-unsafe-eval' is allowed),
# and the page carries no inline <script> bodies, <style> blocks, style="" or on*="" attributes.
set -euo pipefail

html=${1:?usage: check-ui-csp.sh <index.html>}
csp=$(grep -o 'http-equiv="Content-Security-Policy" content="[^"]*"' "$html" | sed 's/.*content="//; s/"$//')
[ -n "$csp" ] || { echo "check-ui-csp: $html has no Content-Security-Policy meta tag" >&2; exit 1; }

fail=0
for directive in script-src style-src; do
  value=$(printf '%s' "$csp" | tr ';' '\n' | sed 's/^ *//' | grep "^$directive " || true)
  if [ -z "$value" ]; then
    echo "check-ui-csp: missing $directive" >&2; fail=1; continue
  fi
  if printf '%s' "$value" | grep -Eq "'unsafe-inline'|'unsafe-eval'"; then
    echo "check-ui-csp: $directive allows unsafe sources: $value" >&2; fail=1
  fi
done
if grep -Eq '<script[^>]*>[^<[:space:]]' "$html"; then
  echo "check-ui-csp: inline <script> body in $html" >&2; fail=1
fi
if grep -Eqi '<style[ >]| style="| on[a-z]+="' "$html"; then
  echo "check-ui-csp: inline style or event handler in $html" >&2; fail=1
fi
[ "$fail" -eq 0 ] || exit 1
echo "check-ui-csp: OK ($csp)"

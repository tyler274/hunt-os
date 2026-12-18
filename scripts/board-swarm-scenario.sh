#!/usr/bin/env bash
# Two clients share one board file: the hunt CLI and a fresh hunt-mcp process.
# Neither client is an editor plugin. A denied claim exits 2 and must not take the key.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

if ! command -v jq >/dev/null 2>&1; then
  echo "board-swarm-scenario: jq is required" >&2
  exit 1
fi

cargo build -p hunt-cli -p hunt-mcp
hunt="$root/target/debug/hunt"
mcp="$root/target/debug/hunt-mcp"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
board="$work/board.db"
ledger="$work/ledger.db"

board_cli() {
  "$hunt" board "$@" --board-db "$board"
}

mcp_call() {
  local id="$1" name="$2" arguments="$3"
  local request response
  request=$(jq -cn --argjson id "$id" --arg name "$name" --argjson arguments "$arguments" \
    '{jsonrpc:"2.0", id:$id, method:"tools/call", params:{name:$name, arguments:$arguments}}')
  response=$(printf '%s\n' "$request" | "$mcp" --stdio --db "$ledger" --board-db "$board")
  jq -e --argjson id "$id" 'select(.id == $id) | .result | select(.isError == false) | .content[0].text | fromjson' <<<"$response"
}

joined=$(board_cli join --agent cli-a --harness shell --role worker)
jq -e '.status == "joined"' <<<"$joined" >/dev/null
held=$(board_cli claim --agent cli-a --resource apply:example --ttl-secs 60)
jq -e '.status == "claimed" and (.claims | length) == 1' <<<"$held" >/dev/null

mcp_call 1 board_join '{"agent":"mcp-b","harness":"mcp","role":"worker"}' >/dev/null
if board_cli claim --agent mcp-b --resource apply:example --ttl-secs 60 >/dev/null; then
  echo "board-swarm-scenario: mcp-b took a held claim" >&2
  exit 1
fi

posted=$(board_cli post --from cli-a --topic work --to mcp-b --body '@mcp-b check apply:example')
seq=$(jq -er '.seq' <<<"$posted")
inbox=$(mcp_call 2 board_read '{"agent":"mcp-b"}')
jq -e --argjson seq "$seq" '.messages[0].seq == $seq and (.messages[0].body | contains("@mcp-b"))' <<<"$inbox" >/dev/null
reply=$(jq -cn --argjson seq "$seq" '{from:"mcp-b", topic:"work", to:"cli-a", kind:{reply:{to:$seq}}, body:"checked"}')
mcp_call 3 board_post "$reply" >/dev/null

released=$(board_cli release --agent cli-a --resource apply:example)
jq -e '.status == "released" and .count == 1' <<<"$released" >/dev/null
taken=$(mcp_call 4 board_claim '{"agent":"mcp-b","resources":["apply:example"],"ttl_secs":60}')
jq -e '.status == "claimed"' <<<"$taken" >/dev/null

graph=$(mcp_call 5 board_graph '{}')
jq -e '.status == "graph" and (.edges | length) == 1 and .edges[0].from == "cli-a" and .edges[0].to == "mcp-b" and .edges[0].count == 1' <<<"$graph" >/dev/null
status=$(mcp_call 6 board_status '{}')
jq -e '(.claims | length) == 1 and .claims[0].agent == "mcp-b" and .claims[0].resource == "apply:example"' <<<"$status" >/dev/null

echo "board-swarm-scenario: cli and mcp shared one board"

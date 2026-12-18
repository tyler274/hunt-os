#!/usr/bin/env bash
# Two clients share one temporary board file: client A is the `hunt` CLI and
# client B is `hunt-mcp --stdio`, driven by JSON-RPC lines from this script.
# Neither client is an editor plugin. Every MCP call starts a fresh process.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

if ! command -v jq >/dev/null 2>&1; then
  echo "board-swarm-scenario: jq is required (run inside nix develop .#agent)" >&2
  exit 1
fi

cargo build -p hunt-cli -p hunt-mcp
hunt="$root/target/debug/hunt"
mcp="$root/target/debug/hunt-mcp"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
board="$work/board.db"
ledger="$work/ledger.db"

echo "board-swarm-scenario: board $board"
echo "board-swarm-scenario: client A = hunt board (agent cli-a)"
echo "board-swarm-scenario: client B = hunt-mcp --stdio (agent mcp-b)"

fail() {
  echo "board-swarm-scenario: $*" >&2
  exit 1
}

board_cli() {
  "$hunt" board "$@" --board-db "$board"
}

# Prints the tool payload. Exits non-zero when the tool reports an error.
mcp_call() {
  local id="$1" name="$2" arguments="$3"
  local request response
  request=$(jq -cn --argjson id "$id" --arg name "$name" --argjson arguments "$arguments" \
    '{jsonrpc:"2.0", id:$id, method:"tools/call", params:{name:$name, arguments:$arguments}}')
  response=$(printf '%s\n' "$request" | "$mcp" --stdio --db "$ledger" --board-db "$board")
  jq -ce --argjson id "$id" 'select(.id == $id) | .result | select(.isError == false) | .content[0].text | fromjson' <<<"$response"
}

expect() {
  local filter="$1" json="$2" label="$3"
  jq -e "$filter" <<<"$json" >/dev/null || fail "$label: unexpected reply $json"
  echo "board-swarm-scenario: ok - $label"
}

joined=$(board_cli join --agent cli-a --harness shell --role worker)
expect '.status == "joined"' "$joined" "A joined"
held=$(board_cli claim --agent cli-a --resource apply:example --ttl-secs 60)
expect '.status == "claimed" and (.claims | length) == 1' "$held" "A claimed apply:example"

joined=$(mcp_call 1 board_join '{"agent":"mcp-b","harness":"mcp","role":"worker"}')
expect '.status == "joined"' "$joined" "B joined"
denied=$(mcp_call 2 board_claim '{"agent":"mcp-b","resources":["apply:example"],"ttl_secs":60}')
expect '.status == "claim_denied" and .held[0].agent == "cli-a"' "$denied" "B denied apply:example while A holds it"

posted=$(board_cli post --from cli-a --topic work --to mcp-b --body '@mcp-b check apply:example')
seq=$(jq -er '.seq' <<<"$posted")
inbox=$(mcp_call 3 board_read '{"agent":"mcp-b"}')
expect "(.messages[0].seq == $seq) and (.messages[0].body | contains(\"@mcp-b\"))" "$inbox" "B read A's mention"
reply=$(jq -cn --argjson seq "$seq" '{from:"mcp-b", topic:"work", to:"cli-a", kind:{reply:{to:$seq}}, body:"checked"}')
replied=$(mcp_call 4 board_post "$reply")
expect '.status == "posted"' "$replied" "B replied"
answer=$(board_cli read --agent cli-a)
expect "(.messages[0].kind.reply.to == $seq) and .messages[0].from == \"mcp-b\"" "$answer" "A read B's reply"

released=$(board_cli release --agent cli-a --resource apply:example)
expect '.status == "released" and .count == 1' "$released" "A released apply:example"
taken=$(mcp_call 5 board_claim '{"agent":"mcp-b","resources":["apply:example"],"ttl_secs":60}')
expect '.status == "claimed"' "$taken" "B claimed apply:example after A released"

graph=$(mcp_call 6 board_graph '{}')
expect '.status == "graph" and (.edges | length) == 1 and .edges[0].from == "cli-a" and .edges[0].to == "mcp-b" and .edges[0].count == 1' "$graph" "graph has cli-a -> mcp-b"
cli_graph=$(board_cli graph)
[ "$(jq -cS . <<<"$cli_graph")" = "$(jq -cS . <<<"$graph")" ] || fail "CLI graph $cli_graph differs from MCP graph $graph"
echo "board-swarm-scenario: ok - CLI and MCP graph JSON match"
status=$(mcp_call 7 board_status '{}')
expect '(.claims | length) == 1 and .claims[0].agent == "mcp-b" and .claims[0].resource == "apply:example"' "$status" "B holds apply:example"

# Stale claims: A's one-second lease on `tracker` lapses. Status lists it as stale,
# reaping B's live claim deletes nothing, and reaping the stale one deletes it once.
board_cli claim --agent cli-a --resource tracker --ttl-secs 1 >/dev/null
sleep 2
status=$(mcp_call 8 board_status '{}')
expect '(.stale_claims | length) == 1 and .stale_claims[0].resource == "tracker" and .stale_claims[0].agent == "cli-a" and all(.claims[]; .resource != "tracker")' "$status" "expired tracker lease is stale"
kept=$(board_cli reap --agent cli-a --resource apply:example)
expect '.status == "reaped" and (.claims | length) == 0' "$kept" "A cannot reap B's live claim"
reaped=$(mcp_call 9 board_reap '{"agent":"mcp-b","resources":["tracker"]}')
expect '.status == "reaped" and (.claims | length) == 1 and .claims[0].agent == "cli-a"' "$reaped" "B reaped the stale tracker lease"
again=$(board_cli reap --agent cli-a --resource tracker)
expect '(.claims | length) == 0' "$again" "second reap is empty"
status=$(board_cli status)
expect '(.stale_claims | length) == 0 and (.claims | length) == 1 and .claims[0].agent == "mcp-b"' "$status" "B still holds apply:example"

# Briefs and waiting: B parks itself, A briefs it, and B's next read reports the mention.
held_until=$(jq -er '.claims[0].expires_at' <<<"$status")
joined=$(mcp_call 10 board_join '{"agent":"mcp-b","harness":"mcp","role":"verify","state":"waiting"}')
expect '.status == "joined"' "$joined" "B rejoined as waiting"
cli_status=$(board_cli status)
mcp_status=$(mcp_call 11 board_status '{}')
expect "(.agents[] | select(.agent == \"mcp-b\") | .state) == \"waiting\" and .claims[0].agent == \"mcp-b\" and .claims[0].expires_at == $held_until" "$cli_status" "waiting B keeps its unrenewed claim"
[ "$(jq -cS .agents <<<"$cli_status")" = "$(jq -cS .agents <<<"$mcp_status")" ] || fail "CLI roster $cli_status differs from MCP roster $mcp_status"
echo "board-swarm-scenario: ok - CLI and MCP roster state match"
pending=$(mcp_call 12 board_read '{"agent":"mcp-b"}')
last=$(jq -er '.messages[-1].seq' <<<"$pending")
acked=$(mcp_call 13 board_read "$(jq -cn --argjson seq "$last" '{agent:"mcp-b", ack_through:$seq}')")
expect '.mentioned == false and (.messages | length) == 0' "$acked" "B acknowledged its inbox"
board_cli post --from cli-a --topic work --body 'tracker reaped' >/dev/null
quiet=$(mcp_call 14 board_read '{"agent":"mcp-b"}')
expect '.mentioned == false and (.messages | length) == 1' "$quiet" "a post without @mcp-b leaves mentioned false"
board_cli join --agent cli-c --harness shell --role observer >/dev/null
brief=$(board_cli brief --agent cli-a --worker mcp-b --role verify --body 'run the full dev-check')
brief_seq=$(jq -er '.seq' <<<"$brief")
woken=$(mcp_call 15 board_read '{"agent":"mcp-b"}')
expect ".mentioned == true and .messages[-1].seq == $brief_seq and .messages[-1].topic == \"brief\" and .messages[-1].to == null and .messages[-1].body == \"@mcp-b (verify): run the full dev-check\"" "$woken" "B read A's brief with mentioned true"
mcp_briefs=$(mcp_call 16 board_read '{"agent":"mcp-b","topic":"brief"}')
cli_briefs=$(board_cli read --agent cli-c --topic brief)
expect '.mentioned == false' "$cli_briefs" "observer C is not mentioned by B's brief"
[ "$(jq -c '[.messages[].seq]' <<<"$cli_briefs")" = "$(jq -c '[.messages[].seq]' <<<"$mcp_briefs")" ] || fail "CLI briefs $cli_briefs differ from MCP briefs $mcp_briefs"
echo "board-swarm-scenario: ok - CLI and MCP see the same brief sequence [$brief_seq]"
status=$(mcp_call 17 board_status '{}')
expect '(.agents[] | select(.agent == "mcp-b") | .state) == "waiting"' "$status" "B stays waiting until it rejoins"
board_cli join --agent mcp-b --harness mcp --role verify --state active >/dev/null
status=$(board_cli status)
expect '(.agents[] | select(.agent == "mcp-b") | .state) == "active" and (.claims | length) == 1' "$status" "B rejoined active with its claim"

# The export is one document. The CLI and MCP copies match, and the host
# UI model parses the same bytes without opening the board file.
cli_export=$(board_cli export)
mcp_export=$(mcp_call 18 board_export '{}')
[ "$(jq -cS . <<<"$cli_export")" = "$(jq -cS . <<<"$mcp_export")" ] || fail "CLI export $cli_export differs from MCP export $mcp_export"
expect '.status == "export" and (.agents | length) == 3 and (.claims | length) == 1 and (.stale_claims | length) == 0 and (.messages | length) >= 3 and ([.edges[] | select(.from == "cli-a" and .to == "mcp-b")] | length) == 1' "$cli_export" "export carries roster, claim, posts, and the mention edge"
printf '%s' "$cli_export" >"$work/export.json"
jq -e '.agents[0].agent and .claims[0].resource and .messages[0].seq and .messages[0].created_at and .edges[0].count' "$work/export.json" >/dev/null
echo "board-swarm-scenario: CLI and MCP wrote the same export"

echo "board-swarm-scenario: final status $status"
echo "board-swarm-scenario: hunt and hunt-mcp shared one board"

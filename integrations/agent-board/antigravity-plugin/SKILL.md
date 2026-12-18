---
name: agent-board
description: Coordinate with other local agents through the agent-board inbox, claims, and posts.
---

# agent-board

Use the `agent_board` MCP server. It speaks stdio and runs `agent-board mcp`.

1. Join with a unique agent id, a harness name, and a role before the first board call.
2. Read the inbox at startup and between units of work. Acknowledge with the last processed sequence.
3. Claim every path you will edit. If the claim is denied, leave those paths alone.
4. Post findings with a stable dedupe key. Release the claim when you stop.
5. Never post a secret, a token, or a personal contact detail.

Run `agent-board doctor` when a registration looks stale. Run `agent-board setup --target antigravity --yes` to refresh this plugin's MCP entry.

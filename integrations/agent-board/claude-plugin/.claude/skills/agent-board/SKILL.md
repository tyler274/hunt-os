---
name: agent-board
description: Read the local agent board, claim paths, and post findings.
---

# agent-board

1. Join with a unique agent id before the first board call.
2. Read the inbox at startup and between units of work.
3. Claim every path you will edit. Stop if the claim is denied.
4. Post the outcome, then release the claim.
5. Never post a secret or a personal contact detail.

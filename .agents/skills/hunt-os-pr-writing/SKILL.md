---
name: hunt-os-pr-writing
description: Drafts, opens or updates HuntOS pull requests from the actual branch diff. Use for PR writing, titles, descriptions, verification evidence and explicitly requested publication or merge.
---

# Write a HuntOS pull request

## Gather evidence

1. Read `AGENTS.md` and the target branch's `.github/PULL_REQUEST_TEMPLATE.md`. Check `git status -sb`, the intended base and head, `git log --oneline <base>..HEAD` and `git diff <base>...HEAD`. Review all commits, not just the last one. Do not describe uncommitted changes as shipped.
2. Match scope to the request and any confirmed Linear issue. Use the actual issue link when appropriate; do not invent IDs, use closing keywords or expose private ticket content. Separate unrelated changes rather than hiding them in the summary.
3. Collect test results for this revision. Follow [hunt-os-dev](../hunt-os-dev/SKILL.md) before pushing. Distinguish local checks, remote CI, skipped jobs and manual tests. A check that did not run stays unchecked.

## Write the draft

Use an imperative, outcome-focused title, e.g. `Pause browser actions when verification appears during form fill`. Follow the current template, removing instructional comments:

- **Intent:** What user problem does this fix? State the behavior the reviewer should be able to observe.
- **Summary of Changes:** Group the diff by behavior and owning component. Call out API, migration, permission and compatibility changes where relevant.
- **Verification & Proof:** Give reproducible commands, expected vs observed results and untested cases. Show synthetic evidence only. Never paste private URLs, credentials, local profiles or raw application payloads.
- **Risks & Follow-ups:** Explain remaining limitations, rollout requirements and how to recover from a failure. Be explicit when a change needs a restart or migration.

## Publish only when requested

- For “write a PR”, return a copy-ready title and body. Opening, updating and merging are separate actions. Before any write, check `git remote -v`, the push URL and `gh api user -q .login`. Write only as `tyler274` to `tyler274/hunt-os`, never upstream.
- Check for an existing PR on the branch with `gh pr list --repo tyler274/hunt-os --head <branch> --state all`. Preserve reviewer notes on updates. For a new PR, push only the intended branch and use `gh pr create --repo tyler274/hunt-os --base <base> --head <branch>` with the approved title and body. Read back the URL and head SHA.
- For an authorized merge, use [hunt-os-code-review](../hunt-os-code-review/SKILL.md), verify required checks, review decisions and unresolved threads, and confirm the base still matches the tested integration. Recheck changed revisions. Wait for every requested independent review, including those running outside GitHub. A missing verdict is not a pass. Stop on blockers or pending checks. Squash with `gh pr merge <number> --repo tyler274/hunt-os --squash --match-head-commit <verified-sha>`; never bypass protections. Confirm the merged state and report the merge commit separately from deployment.

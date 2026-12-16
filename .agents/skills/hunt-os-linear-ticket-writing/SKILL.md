---
name: hunt-os-linear-ticket-writing
description: Turns HuntOS bugs, feature requests and roadmap items into scoped Linear tickets. Use to draft, refine, split, create or update an issue and its acceptance criteria, not to implement it.
---

# Write a Linear ticket

Start with the operator's problem and the smallest independently testable outcome. Read `AGENTS.md` and the relevant implementation before claiming current behavior. Distinguish reported symptoms, reproduced facts and proposed solutions.

## Find the right home

- Resolve the HuntOS project and its owning team in Linear. Search `list_issues` by project and distinctive terms, including synonyms and completed work. Follow pagination. For a potential match, read `get_issue` and `list_comments` before deciding to extend or split it.
- Check the team's available statuses, labels and milestones before specifying them. Do not assume an assignee, priority, estimate, deadline or dependency. Link related work by verified URL.
- If Linear is unavailable, produce a draft marked **duplicate check pending**. If issue creation is blocked by quota, keep the draft and report the blocker. A project update is not an issue or a substitute for permission to post.

## Draft for the person doing the work

Use a verb and observable result for the title. Keep the description short:

- **Problem:** Who encounters what behavior, under what conditions? For bugs add minimal synthetic reproduction steps, actual result and expected result.
- **Scope / non-goals:** Name one deliverable and explicitly exclude adjacent work. Split independently releasable changes; identify real blockers between them.
- **Acceptance criteria:** Use checkboxes with a starting condition, action and observable result. Include the normal path and an applicable failure or retry path. State what must remain unchanged on failure.
- **Verification:** Specify the test boundary, synthetic fixture and expected evidence. Put optional implementation hints and candidate paths in a collapsible Linear `Agent notes` block, not in the acceptance criteria.

Example: **Keep a draft queued when verification appears.** Given a synthetic form that displays a challenge after the first field, attempting the next action pauses the item, records no confirmation and leaves the submit count at zero. With no challenge, draft mode still stops before submit.

## Hand off

Return a draft unless creation or editing was requested. Strip personal data, credentials and private logs. On an authorized write, recheck duplicates, then use `save_issue` with the resolved team and project for creation, or the existing ID and only intended fields for an edit. Preserve unrelated labels and human edits. Read back the issue and return its link. After an ambiguous failure, look up the issue before retrying to avoid duplicates.

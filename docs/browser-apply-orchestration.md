# HuntOS Native Browser Apply Orchestration

HuntOS executes local-first ATS application runs directly from the operator's machine through a typed SQLite ledger (`crates/hunt-store` via SeaORM) paired with a fail-closed Python orchestrator (`orchestrator/hunt_orchestrator/apply_runner.py`). All personal identity data, tailored resumes, verified candidate answers, and run checkpoints remain strictly local.

## Architecture & Lifecycle

```mermaid
flowchart LR
    UI["HuntOS UI / CLI\nStart Run · Verify Answer · Supply Code"]
    STORE["Local SQLite (SeaORM)\napply_runs · apply_run_items\nopportunities · candidate_answers"]
    PROFILE["Local Profile JSON\n~/.hunt-os/profile.local.json"]
    RUNNER["hunt_orchestrator.apply_runner\nGreenhouse · Ashby · Lever Adapters"]
    PW["Local Playwright Chromium\n(optional lazy dependency)"]
    ATS["Employer ATS Portal\n(HTTPS)"]

    UI -->|"Create Run / Resume"| STORE
    UI -->|"Spawn & Stream NDJSON"| RUNNER
    RUNNER -->|"Read Verified Answers &\nPersist Checkpoints"| STORE
    RUNNER -->|"Read Identity Only"| PROFILE
    RUNNER -->|"Fill / Attach 1-Page PDF"| PW
    PW --> ATS
```

## SeaORM Persistence Schema

Two relational tables track every apply batch and per-application checkpoint alongside existing `opportunities` and `candidate_answers`:

### `apply_runs`

| Column | Type | Purpose |
| :--- | :--- | :--- |
| `id` | `TEXT PRIMARY KEY` | Unique run identifier |
| `mode` | `TEXT NOT NULL` | `dry_run`, `draft_only`, or `submit_verified` |
| `status` | `TEXT NOT NULL` | `queued`, `running`, `paused`, `completed`, or `failed` |
| `total_items` | `INTEGER NOT NULL` | Total items queued in the batch |
| `confirmed_count` | `INTEGER NOT NULL` | Items confirmed at ATS confirmation page |
| `paused_count` | `INTEGER NOT NULL` | Items paused on `needs_input`, `bot_check`, `code_required`, or `draft_ready` |
| `failed_count` | `INTEGER NOT NULL` | Items that failed preflight or post-submit verification |
| `created_at` | `TEXT NOT NULL` | UTC ISO-8601 creation timestamp |
| `updated_at` | `TEXT NOT NULL` | UTC ISO-8601 last update timestamp |

### `apply_run_items`

| Column | Type | Purpose |
| :--- | :--- | :--- |
| `id` | `TEXT PRIMARY KEY` | Unique item identifier |
| `run_id` | `TEXT NOT NULL` | Foreign key to `apply_runs(id)` (`ON DELETE CASCADE`) |
| `opportunity_id` | `TEXT NOT NULL` | Foreign key to `opportunities(id)` |
| `ats` | `TEXT NOT NULL` | Target ATS adapter (`greenhouse`, `ashby`, `lever`) |
| `apply_url` | `TEXT NOT NULL` | Validated `http(s)://` direct application URL |
| `resume_path` | `TEXT NOT NULL` | Tailored 1-page PDF artifact path |
| `status` | `TEXT NOT NULL` | `queued`, `in_progress`, `dry_run_ready`, `draft_ready`, `needs_input`, `bot_check`, `code_required`, `confirmed`, or `failed` |
| `missing_questions_json` | `TEXT NOT NULL` | JSON array of unmatched required form questions (`field_id`, `label`, `field_type`, `options`, `ats`) |
| `provided_code` | `TEXT` | Optional human-supplied email verification code cleared upon resume |
| `confirmation_url` | `TEXT` | Verified confirmation page URL recorded on `confirmed` |
| `last_message` | `TEXT NOT NULL` | Zero-PII diagnostic status message |
| `updated_at` | `TEXT NOT NULL` | UTC ISO-8601 last update timestamp |

## Pluggable ATS Adapter Lifecycle

`apply_runner.py` resolves an adapter from `ADAPTER_REGISTRY` (`GreenhouseAdapter`, `AshbyAdapter`, `LeverAdapter`) by `ats` identifier or URL hostname and runs a deterministic state machine per item:

1. **Preflight & 1-Page PDF Gate**: Validates `http(s)://` URL, adapter support, and 1-page PDF integrity before launching Playwright. In `dry_run` mode without a live browser driver, items conclude cleanly at `dry_run_ready` with zero external dependencies.
2. **Anti-Bot Gate Inspection**: Inspects page DOM, iframes, and text before touching any input field.
3. **Structured Field Resolution & Resume Attachment**:
   - Attaches the verified 1-page resume PDF to `<input type="file">`.
   - Maps standard identity fields strictly from `~/.hunt-os/profile.local.json` (never committed to Git).
   - Resolves custom screening questions strictly from `candidate_answers` rows with `status = 'verified'` and non-empty `answer_text` (incrementing `hit_count` on each verified reuse).
   - For fixed-option `<select>` and radio fields, requires an exact or unambiguous option match; otherwise treats the field as unmatched.
4. **Mode-Gated Completion**:
   - `draft_only`: Stops before Submit and marks `draft_ready`.
   - `submit_verified`: Submits only when zero required questions are missing and zero bot checks are present, inspects the post-submit page for email verification prompts or bot gates, verifies the confirmation page (`/confirmation`, `/thanks`, or confirmation heading), marks `apply_run_items.status = 'confirmed'`, and transitions `opportunities.status = 'submitted'` while preserving any existing `applied_date`.

## Run the browser locally

On Linux, start `hunt serve` inside `nix develop .#apply`. This shell provides the Python Playwright client and its Chromium browser. It does not sign in, unlock a vault, or authorize submission. The default shell still supports `dry_run` without a browser.

The driver checks the rendered page again before filling a field, attaching a file, entering a code, or clicking submit. If verification appears, the item pauses for the operator.

## Answer Vault Closed-Loop Learning

```mermaid
flowchart TD
    A["Adapter finds unmatched required question"] --> B["Item pauses as needs_input\nmissing_questions_json persisted"]
    B --> C["HuntOS UI surfaces exact question\n'Verify in Answer Vault & Retry'"]
    C --> D["Candidate saves verified answer\ncandidate_answers.status = 'verified'"]
    D --> E["Re-run batch reuses verified answer\nacross all future ATS forms"]
```

Any required question without a verified match pauses only that item without blocking independent items in the batch. Once the candidate records a canonical answer in the local Answer Vault, subsequent retries and future ATS runs resolve the question automatically.

## Fail-Closed Safety Invariants

- **Bot-Check / CAPTCHA Hard Stop (`bot_check`)**: Detection of reCAPTCHA, hCaptcha, Cloudflare Turnstile, or Greenhouse human verification immediately halts the item with `"Human verification required — never bypassed"`. The runner never solves, clicks through, waits out, or circumvents anti-bot challenges.
- **No-Guessing `NEEDS_INPUT` Boundary (`needs_input`)**: Unverified (`status = 'needs_input'` or `'skip_always'`) answers are never read, and missing required questions are never fabricated.
- **Human-Supplied Email Security Code (`code_required`)**: When Greenhouse or another ATS prompts for an email verification code, the runner pauses as `code_required`. The operator supplies the code through HuntOS UI or `--provide-code <item_id> <code>`; the runner enters the code, verifies confirmation, and clears `provided_code` from SQLite.
- **Zero-PII Telemetry**: All newline-delimited JSON progress events (`preflight`, `item_started`, `item_paused`, `item_confirmed`, `run_completed`) and persisted `last_message` fields pass through `redact_pii`, stripping personal emails, phone numbers, and street addresses.

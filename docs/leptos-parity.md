# Leptos dashboard parity checklist

The Leptos CSR dashboard (`apps/ui`, built by `scripts/build-ui.sh` into
`target/hunt-ui-dist/`) replaces the static dashboard (`apps/ui/static/app.js`).
`app.js` and its `hunt-wasm` bundle are deleted only when every row below is
checked ([architecture decision 5](leptos-m6-architecture.md#decisions)).
Until then `hunt serve --ui-dir apps/ui/static` serves the legacy dashboard and
`hunt serve --ui-dir target/hunt-ui-dist` serves the Leptos one.

Each row names the legacy behaviour, the `hunt serve` routes it uses, and the
ticket that owns the port. A row is checked when the Leptos view does the same
thing against the same routes and has been checked in a browser.

## Shell and cross-cutting behaviour

| Done | Behaviour | Routes | Ticket |
| --- | --- | --- | --- |
| [x] | Grouped sidebar, 16 views, `#tab=<slug>` deep links, Back/Forward | — | TYL-178 |
| [x] | Theme toggle, display mode (Auto/Compact/TV) with Shift+T, sidebar collapse, mobile drawer, saved preferences | — | TYL-178 |
| [x] | Strict CSP: no `unsafe-inline`/`unsafe-eval`, no inline styles or scripts | — | TYL-178 |
| [ ] | Live Sync on/off toggle (15s background refresh of the active data, saved preference) | `/api/health`, per view | TYL-181 |
| [ ] | Mode detection: `local_live` vs public snapshot (`data/*.json`), read-only UI in public mode | `/api/health`, `data/*.json` | TYL-181 |
| [ ] | Demo bar and demo actions (`?demo`, policy-check and vault-unlock demos) | `/api/demo/info`, `/api/policy-check` | TYL-181 |
| [ ] | Global search overlay (Rust opportunity search, kind filter, jump to hit) | `/api/search` | TYL-181 |
| [ ] | Saved drafts and scroll position per view across reloads | — | TYL-181 |
| [ ] | TV spatial focus navigation (arrow keys between focusables) | — | TYL-181 |
| [ ] | Career Guide drawer (tool list and chat) | `/api/guide/tools`, `/api/guide/chat` | TYL-181 |
| [ ] | Encrypted vault unlock: WebCrypto AES-256-GCM decrypt of the published envelope | `data/encrypted-vault.json` | TYL-181 |
| [ ] | Browser bundle holds no secrets, mail, SQLite, browser-automation or ATS network code, proven by a CI check | — | TYL-180 |

## Views

| Done | View (`#tab=`) | Legacy features | Routes | Ticket |
| --- | --- | --- | --- | --- |
| [~] | Overview (`overview`) | **Today panels ported:** daily cap with per-channel split, queue by status, `action_needed` inbox with inline answers, 7-day deadlines, apply runs. **Not ported:** KPI header, velocity/funnel/track/ATS charts, click-to-filter from charts | `/api/stats`, `/api/applications`, `/api/answers`, `/api/assessments`, `/api/apply/runs` | TYL-273, TYL-181 |
| [ ] | Swarm & Chat (`swarm`) | Swarm status strip, chat log, conversations, proposals, self-improve | `/api/swarm/status`, `/api/swarm/chat`, `/api/swarm/self-improve` | TYL-181 |
| [x] | Ledger (`ledger`) | Filterable table (status/track/ATS/search), application editor, CSV and JSON export | `/api/applications`, `PATCH /api/applications/{id}` | DAB-186 |
| [x] | Discover (`discover`) | ATS discovery run, results, queue a role | `/api/discover`, `/api/opportunities/queue` | DAB-244 |
| [x] | Watchlist (`watchlist`) | Watched companies CRUD, sync from applications, scan one/all, queue or dismiss postings | `/api/watchlist*` | DAB-140 |
| [x] | Apply Queue (`apply`) | Candidates, safe batch suggestion, review, create/start/cancel runs, verification codes, apply profile, vault status, capabilities strip | `/api/apply/*` | DAB-176 |
| [x] | Threads (`threads`) | Recruiter threads, draft reply, approve draft | `/api/threads*` | DAB-135 |
| [x] | Contracts & B2B (`contracts`) | Contracts table, deadlines and assessments CRUD, B2B lead CRM (stages, pitch draft, copy, edit, delete) | `/api/contracts`, `/api/assessments*`, `/api/b2b-leads*` | DAB-132 |
| [x] | Answer Vault (`answers`) | Answer CRUD, filters, inline edit, two-click delete, copy verified answers for the swarm | `/api/answers*` | DAB-167 |
| [x] | Resumes (`resumes`) | Resume list, tailor, compile, 1-page gate verification | `/api/resumes*` | DAB-126 |
| [x] | Interview Prep (`prep`) | Prep packs per opportunity, generate, Markdown download, prep studio modules, quiz progress, glossary, cited tooltips | `/api/prep*` | DAB-117 |
| [x] | Practice Lab (`practice`) | Problems, timer, run solution, attempts, custom problems, screenshot solve | `/api/practice/*` | TYL-181 |
| [x] | Work Style (`workstyle`) | WSA trainer: setup, questions, coach feedback, results radar and trait bars, debrief, history | `/api/work-style/*` | DAB-129 |
| [x] | Fundraising (`fundraising`) | Firm list, import file, patch firm, follow-up due, drafts | `/api/fundraising*` | DAB-223 |
| [ ] | Browser (`browser`) | Open URL, user agent, viewport, saved scripts CRUD (desktop IPC or HTTP) | `/api/browser/*` | TYL-181 |
| [x] | Vault & Sync (`vault`) | Vault availability, unlock, decrypted view | `data/encrypted-vault.json` | DAB-171 |

## Retirement

| Done | Step | Ticket |
| --- | --- | --- |
| [ ] | Every row above checked, with a browser screenshot per view | TYL-182 |
| [ ] | `hunt serve` and Tauri `frontendDist` serve `target/hunt-ui-dist` by default | TYL-182 |
| [ ] | `apps/ui/static/app.js`, `crates/hunt-wasm` and the committed wasm bundle deleted, with no fallback switch | TYL-182 |

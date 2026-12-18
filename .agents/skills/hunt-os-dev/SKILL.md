---
name: hunt-os-dev
description: Engineering contract, architecture map, SeaORM 2.0/CI verification workflow, and active feature roadmap for HuntOS (tyler274/hunt-os). Use whenever developing, reviewing, verifying, or deploying HuntOS changes.
---

# HuntOS Engineering & Handoff Playbook

HuntOS (**Lan, the Reignbow Arbiter · Path of the Hunt**) is a local-first, cross-platform Rust + Antigravity SDK job-hunt and B2B consulting operating system.

## Workspace & Crate Map

- `crates/hunt-domain` — Canonical state machines, `RecruiterLock` & rolling `CompanyPolicy` cap enforcement, W-2 / `ContractB2B` SOW domain types.
- `crates/hunt-store` — Typed **SeaORM 2.0.4** persistence (`src/entities/*.rs`) and official **`sea-orm-migration`** schemas (`src/migration/`). **Zero raw SQL, zero `rusqlite`.**
- `crates/hunt-ats` — Multi-ATS discovery & public board scanning (Greenhouse, Ashby, Lever, Workday CXS), `WatchlistScanner`, and 1-page ATS gate helpers.
- `crates/hunt-comms` — Closed-loop email + LinkedIn comms classifier (LinkedIn reply/InMail senders, no-reply receipt filtering, and approval-gated reply staging).
- `crates/hunt-search` — Standalone `#![forbid(unsafe_code)]`, `wasm32`-compatible Hybrid BM25 + L2-validated `DenseVector` + `RRF-60` search crate powering `GET /api/search` and the Global `⌘K` palette.
- `crates/hunt-credentials` — Native-only career-site credential provider: the `CredentialProvider` trait, a Bitwarden backend driving the `bw` CLI, and `AuditedCredentials`, which writes a secret-free `credential_audit` row for every lookup, reveal and create. Its I/O-free vocabulary (`SiteDomain`, `AgentId`, `CredentialAction`, `CredentialOutcome`) lives in `hunt-domain`.
- `crates/hunt-mcp` — Typed MCP tool server integrating HuntOS state into the Google Antigravity SDK and external agent harnesses.
- `crates/hunt-cli` — Binary entrypoint (`hunt`), Axum HTTP server (`src/server.rs`), `--demo` synthetic seed (`src/demo.rs`), Prep Studio / Career Guide harness (`src/prep_guide.rs`), and end-to-end integration tests (`tests/cli_e2e.rs`).
- `crates/hunt-cli/src/studio.rs` — Resume Studio keyword ranking and sandboxed Tectonic compilation. Verify the one-page gate, private output directory and same-origin preview together.
- `apps/tauri/src-tauri/` — Native cross-platform desktop/mobile IPC host and supervised sidecar launcher.
- `apps/ui/static/` — Responsive web/PWA/TV UI (`index.html`, `styles.css`, `app.js`, `manifest.webmanifest`) verified by `scripts/check-ui-static.mjs`.
- `orchestrator/` — Python orchestration modules (`apply_runner.py`, `bitwarden.py`, `career_guide.py`, `swarm_chat.py`, `comms_bridge.py`) and offline unit tests (`orchestrator/tests/`).

## Non-Negotiable Engineering Standards

1. **Type-Driven Rust:** Every workspace crate opts into `[lints] workspace = true` and `#![forbid(unsafe_code)]`.
2. **SeaORM Only:** Add all new tables/columns via numbered `sea-orm-migration` files (`m20261215_00000N_<slug>.rs`) and typed SeaORM entities. Never introduce raw SQL strings or `rusqlite`.
3. **Static UI & Security Contract (`apps/ui/static/`):**
   - Pure DOM APIs (`document.createElement`, `textContent`) ONLY — zero new `innerHTML`.
   - Strict CSP (`script-src 'self'`), zero inline scripts/handlers, zero external CDNs.
   - Multi-form-factor responsiveness required across **Phone browser + mobile app** (`viewport-fit=cover`, `env(safe-area-inset-*)`, `>= 44px` touch targets, mobile bottom quick-bar), **Tablet / Laptop / Ultrawide / 4K** (`@container`, `clamp()`), and **TV / Big Picture 10-foot mode** (`Shift+T`, high-contrast `:focus-visible`, 2D arrow-key spatial navigation).
   - Verify all UI edits with `nix develop .#agent --command node scripts/check-ui-static.mjs` (also run by every `scripts/dev-check.sh` tier that sees `apps/ui/static/` changes).
4. **Secret & Zero-PII Hygiene:**
   - NEVER store plaintext passwords, master passwords, API keys, OAuth access/refresh tokens, or `BW_SESSION` tokens in SQLite (`hunt.db`), `profile.local.json`, HTTP API responses, logs, or git.
   - Credential vaults (`bw`, `op`) and external email/calendar sends remain approval-gated and fail-closed on CAPTCHA, bot checks, and verification codes.
   - Public GitHub Pages exports and repository fixtures/tests must remain strictly **zero-PII**.
   - Never stage or commit local IDE directories such as `.vscode/`.

## Career-Site Credentials (Bitwarden)

Agents sign in to career-site accounts with logins stored in the operator's Bitwarden vault. Only the operator unlocks the vault; HuntOS never prompts for, accepts or stores the master password.

- **Operator unlock:** run `umask 077; bw unlock --raw > ~/.config/bw-session` (or export `BW_SESSION` in the agent's environment). HuntOS reads the session from `BW_SESSION`, else from the session file (`HUNT_BW_SESSION_FILE`, default `~/.config/bw-session`). It refuses a session file that grants group or other access, is not a regular file, or is owned by another user. Lock again with `bw lock` and delete the file.
- **Agent use (CLI):**
  ```sh
  hunt cred status                                  # locked / unlocked, session source; never a secret
  hunt cred get --site nvidia.wd5.myworkdayjobs.com # username + whether a password exists
  hunt cred get --site nvidia.wd5.myworkdayjobs.com --reveal  # password alone on stdout
  hunt cred create --site <domain> --username <email> --operator-approved
  hunt cred audit [--site <domain>] [--limit 50]
  ```
  Every action accepts `--db <path>` (default `~/.hunt-os/hunt.db`) and `--agent <id>` (default `HUNT_AGENT_ID`, else `hunt-cli`). `--site` takes a host or URL; a login matches when one of its URIs is that host or a subdomain of it, and more than one match is an `Ambiguous` error listing item ids only.
- **Agent use (MCP):** `credential_status` is read-only. `credential_get` is sensitive: it returns the password only with `reveal=true`, and the orchestrator asks the operator before every call. `credential_create` pauses until `human_approved=true`. No default orchestrator role enables `credential_get` or `credential_create`.
- **Account creation** needs explicit operator approval for that site (`--operator-approved` / `human_approved=true`). The provider refuses a site that already has a login, generates the password with `bw generate` (32 characters, all classes; at least 24 enforced), creates the item via `bw encode | bw create item` over stdin, and reads it back from the vault before reporting success. The password is never printed on create.
- **Safety rules:** the session token reaches `bw` only through the child's `BW_SESSION` environment, never argv; passwords travel over stdin, never argv. Passwords and session tokens are never logged, written to `hunt.db`, exported or included in errors (`bw` stderr is scrubbed and truncated). `--reveal` writes to stdout only. The `credential_audit` table records site, action, agent, outcome and UTC timestamp, never usernames or secrets, and no public snapshot or encrypted vault export reads it. Typing credentials into a login page from a native browser session is not part of this provider.

## CI, Local Verification & Server Sync

- **11-Node Path-Aware DAG CI:** Defined in `.github/workflows/ci.yml` with cached GHCR runner image (`ghcr.io/tyler274/hunt-os-ci:latest` via `ci-image.yml`), Nix Magic Cache, and local `act` runner (`scripts/run-act-ci.sh`). Note: never reference `env.ACT` inside a job-level `if:` condition (step-level only).
- **Mandatory Local Checks Before Pushing:**
  ```sh
  nix develop .#agent --command scripts/dev-check.sh --tier full
  nix develop .#agent --command cargo deny --all-features check advisories bans licenses sources
  ```
  The full tier runs every gate CI runs, including the static UI gate (`scripts/check-ui-static.mjs`), WASM parity and the Leptos UI build.
- **Run tools through the dev shell.** The Nix dev shells (`default`, `agent`) provide every tool `scripts/dev-check.sh` and CI use: the pinned Rust toolchain, `node`, `python3`, `cargo-deny`, `wasm-bindgen-cli`, `binaryen`, `cargo-leptos`, `tectonic` and `poppler-utils`. When a tool is missing on the host, run the command as `nix develop .#agent --command <cmd>` (for example `nix develop .#agent --command node scripts/check-ui-static.mjs`). Never skip a check because the host lacks a tool; a skipped check is a failed check until it has run in the dev shell. If the dev shell itself lacks a tool, add it to `basePackages` in `flake.nix`.
- **Schema Migration, Tracker Import & Live Server Swap:**
  ```sh
  nix develop --command cargo build -p hunt-cli
  ./target/debug/hunt migrate up --db ~/.hunt-os/hunt.db
  ./target/debug/hunt import /path/to/job-search-tracker/data/applications.json --db ~/.hunt-os/hunt.db
  ./target/debug/hunt watchlist sync --db ~/.hunt-os/hunt.db
  nix develop --command env HUNT_RESUME_DIR=/path/to/Resume/tailored \
    ./target/debug/hunt serve --db ~/.hunt-os/hunt.db --ui-dir ./apps/ui/static --port 8789
  ```
  Use port `8789` if another IDE/proxy service holds `8787`.
- **Restart `hunt serve` after every rebuild or migration of the live DB.** Every store open compares `seaql_migrations` with the binary's compiled migrations (`hunt_store::check_schema_compatibility`). A ledger migrated by a newer build is refused with `SchemaNewerThanBinary`: `hunt serve` exits non-zero at startup, data routes return 500, and `GET /api/health` returns `503` with `{"ok": false, "schema": {"status": "newer_than_binary", "unknown": [...]}}`. A healthy server answers `200` with `schema.status` of `current` or `pending_migrations`. Check `curl -s localhost:8789/api/health` after a swap.

## Active Roadmap & Linear Tracking

- The HuntOS Linear project tracks milestones **`M1`–`M5`**. Publish status updates or create issues only with operator authorization for that action. If the issue quota blocks creation, retain a draft and report the blocker. Permission to create a ticket does not authorize a project update.
- Next queued feature milestones (develop in isolated git worktrees/branches off `main` and merge via green PRs):
  1. **Multi-Provider LLM Hub + Orca & Hermes Orchestration (`Migration 000005`)** — Antigravity SDK / Gemini + BYOK/OAuth/CLI for DeepSeek, GLM, OpenRouter, GPT/Codex, Claude/Claude Code, Local, plus `hunt integrate orca|hermes` MCP/skill manifests (zero plaintext secrets in SQLite).
  2. **1Password (`op`) Vault & Direct Email/Calendar Control Plane** — a `OnePasswordVault` backend for `CredentialProvider`, `calendar_event` conflict detection, RFC 5545 `GET /api/calendar/export.ics`, approval-gated `gcalendar`/`gmail` sync.
  3. **Indeed Integration** — URL/RSS/JSON/email-alert parser, search URL builder, `POST /api/integrations/indeed/import`, and fail-closed `IndeedAdapter` (never bypasses Cloudflare/CAPTCHA).

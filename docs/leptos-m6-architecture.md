# Leptos dashboard architecture

The HuntOS dashboard is a Leptos client-side-rendered (CSR) application compiled to
`wasm32-unknown-unknown`. This document records the decisions the port follows and the typed
boundary every view talks through.

## Decisions

1. **CSR only.** `cargo-leptos` builds the `hunt-ui` crate into static assets (`index.html`,
   one `.wasm`, one wasm-bindgen glue module, `styles.css`). `apps/ui` enables only Leptos's `csr`
   feature through `[package.metadata.leptos] lib-features`, enables no `ssr` or `hydrate` feature
   and declares no server binary. There is no SSR or hydration server.
   `hunt serve --ui-dir <dir>` serves those assets unchanged, the Tauri webview loads the same
   directory, and GitHub Pages publishes the same build with a `data/` snapshot beside it.
2. **Shared wire types live in `crates/hunt-api`.** Request bodies, response envelopes, query
   filters and wire enums are defined once there. `hunt-store`, `hunt-cli`'s HTTP server and the
   Tauri IPC layer re-export them, so the server and the UI cannot drift. `hunt-api` is
   `#![forbid(unsafe_code)]`, performs no I/O and is checked by the wasm32 Clippy tier.
3. **Strict Content-Security-Policy.** `script-src 'self' 'wasm-unsafe-eval'` and
   `style-src 'self'`. Neither directive carries `'unsafe-inline'` or `'unsafe-eval'`. Leptos views
   style through classes in `styles.css`; dynamic values (chart bar widths, progress fills) are set
   through the CSSOM (`element.style().set_property`), which CSP does not restrict, never through
   inline `style="..."` attributes or injected `<style>` blocks.
4. **Mobile CI is optional.** iOS and Android shells build the same static assets when their
   SDKs are present; their jobs skip when the SDK is missing and do not gate merges.
5. **The static JS dashboard is retired at parity.** While the port is in flight the legacy UI
   stays reachable. Once every row of the parity checklist is met, `apps/ui/static/app.js` and its
   helpers are deleted with no fallback switch.

## Pinned versions

The CSR shell build pins these versions; `wasm-bindgen` and the CLI must always match.

| Component | Version | Pinned in |
| --- | --- | --- |
| `leptos` (feature `csr`) | `0.8.x` | `[workspace.dependencies]` in `Cargo.toml` |
| `cargo-leptos` | nixpkgs build | `flake.nix` dev shells |
| `wasm-bindgen` / `wasm-bindgen-cli` | `=0.2.130` | `Cargo.toml` and `flake.nix` (must match) |
| Rust toolchain | `rust-toolchain.toml` | shared by Nix, CI and local builds |

## Building and serving

`scripts/build-ui.sh` (inside `nix develop`) runs
`cargo leptos build --frontend-only --release -p hunt-ui` with the `wasm-release` profile and
writes one static directory, `target/hunt-ui-dist/`:

```text
index.html            strict CSP <meta>, no inline script or style
boot.js               external ES module that instantiates the wasm bundle
pkg/hunt_ui.js        wasm-bindgen glue
pkg/hunt_ui.wasm      the Leptos application
pkg/hunt_ui.css       apps/ui/static/styles.css
assets/brand/...      logo and hero image
```

The script then runs `hunt check-ui-csp` on the built `index.html`. The command fails when
`script-src` or `style-src` allows `'unsafe-inline'` or `'unsafe-eval'`, or when `index.html`
carries an inline script body, a `<style>` block, a `style=` attribute or an `on*=` handler.
`'wasm-unsafe-eval'` is allowed. The script then prints the raw and gzipped wasm size.
`scripts/dev-check.sh --tier full` and the CI `wasm-bundle` job both run it. The same rules are
unit-tested in `hunt-cli`.

Serve the build with `hunt serve --ui-dir target/hunt-ui-dist`. Views are addressed by the same
`#tab=<slug>` fragments as the static dashboard, and theme, display mode and sidebar state persist
under the same `localStorage` keys.

## Crate layout

```text
hunt-domain ──┐
hunt-ledger ──┼─> hunt-api (DTOs, Endpoint, HuntClient, codecs; zero I/O)
              │        │
              │        ├─> hunt-store / hunt-cli server / hunt-desktop IPC  (native)
              │        └─> hunt-ui (Leptos CSR views + UiClient<W: Wire>)   (wasm32)
```

`apps/ui` depends on `hunt-domain` and `hunt-api` only. It never depends on `hunt-store`, SQLite,
Gmail, browser automation, ATS connectors or secret providers; those stay behind the server or the
desktop shell. The wasm32 Clippy tier compiles `hunt-api` and `hunt-ui` for the browser target, so
a native-only dependency fails the check.

## The client boundary

Every operation is a type implementing `hunt_api::Endpoint`:

- `type Response` is the typed body the view receives.
- `OPERATION` is a stable name used in errors and logs.
- `MUTATES` marks writes. Writes against a static snapshot fail with
  `HuntApiError::ReadOnlySnapshot` before any request is made.
- `http_request()` builds the loopback request for `hunt serve`.
- `ipc_request()` returns the desktop command when the Tauri shell implements one.
- `snapshot_file()` names the published file (`applications.json`, `stats.json`,
  `encrypted-vault.json`) when the read is available in Public Mode.
- `typed_error_status()` lists non-2xx statuses whose body is still the typed response
  (`/api/health` answers `503` with `SchemaHealth::NewerThanBinary`).

`hunt_api::HuntClient` executes an endpoint over one `TransportKind`:

| Transport | Used by | Reads | Writes |
| --- | --- | --- | --- |
| `LoopbackHttp` | browser against `hunt serve` (Live Sync) | `/api/*` | `/api/*` |
| `DesktopIpc` | Tauri webview | IPC command when defined, otherwise loopback `/api/*` | same |
| `StaticSnapshot` | GitHub Pages (Public Mode) | `./data/*.json` | refused |

`hunt_ui::UiClient<W: Wire>` is the single implementation. `Wire` moves raw bytes (browser `fetch`,
Tauri `invoke`, static file fetch); decoding always happens in `hunt-api` through `decode_http`,
`decode_ipc` and `decode_snapshot`. A body that does not match its type is
`HuntApiError::Decode`, never a default value, so a broken server renders as an error state rather
than an empty dashboard.

## Route map

Each endpoint type is one `HuntClient` method: the view calls `client.call(&ListAnswers(filter))`
and receives `AnswerListResponse`. All routes are served by `crates/hunt-cli/src/server.rs`. IPC commands are implemented by
`apps/tauri/src-tauri/src/ipc.rs`.

| Area | Endpoint types | HTTP | IPC | Snapshot |
| --- | --- | --- | --- | --- |
| Health | `GetHealth`, `GetDemoInfo` | `GET /api/health`, `GET /api/demo/info` | — | — |
| Ledger | `ListApplications`, `UpdateApplicationStatus` | `GET /api/applications`, `PATCH /api/applications/{id}` | `update_application_status` | `applications.json` |
| Stats | `GetStats` | `GET /api/stats` | `get_stats` | `stats.json` |
| Contracts | `ListContracts`, `ListOpportunities` | `GET /api/contracts` | `list_contracts`, `list_opportunities` | — |
| Threads | `ListThreads`, `DraftThreadReply`, `ApproveThreadReply` | `GET /api/threads`, `POST /api/threads/{id}/draft-reply`, `POST /api/threads/{id}/approve` | `list_threads`, `draft_thread_reply`, `approve_reply` | — |
| Policy | `PolicyCheck` | `GET /api/policy-check` | `check_policy` | — |
| Search | `Search` | `GET /api/search` | — | — |
| Answers | `ListAnswers`, `CreateAnswer`, `UpdateAnswer`, `DeleteAnswer` | `/api/answers[/{id}]` | — | — |
| Assessments | `ListAssessments`, `CreateAssessment`, `UpdateAssessment`, `DeleteAssessment` | `/api/assessments[/{id}]` | — | — |
| B2B leads | `ListB2bLeads`, `CreateB2bLead`, `UpdateB2bLead`, `DeleteB2bLead`, `DraftB2bPitch` | `/api/b2b-leads[/{id}[/draft-pitch]]` | — | — |
| Apply queue | `ListApplyRuns`, `CreateApplyRun`, `GetApplyQueue`, `ReviewApplyBatch`, `StartApplyRun`, `CancelApplyRun`, `ProvideApplyCode`, `GetApplyProfile`, `PutApplyProfile`, `GetApplyVaultStatus` | `/api/apply/*` | — | — |
| Interview prep | `ListPrepPacks`, `GetPrepPack`, `GeneratePrepPack`, `ListPrepModules`, `CreatePrepModule`, `RecordPrepProgress`, `ListPrepCitations` | `/api/prep/*` | `get_interview_pack`, `generate_interview_pack` | — |
| Career guide | `ListGuideTools`, `GuideChat` | `/api/guide/*` | — | — |
| Work style | `ListWorkStyleSessions`, `SaveWorkStyleSession`, `GetWorkStyleReport` | `/api/work-style/sessions[/{id}/report]` | — | — |
| Discover | `Discover`, `QueueOpportunity` | `POST /api/discover`, `POST /api/opportunities/queue` | — | — |
| Resumes | `ListResumes`, `TailorResume`, `CompileResume`, `VerifyResume` | `/api/resumes[/*]` | `verify_resume_gate` | — |
| Practice lab | `ListPracticeProblems`, `CreatePracticeProblem`, `RunPracticeSolution`, `ListPracticeAttempts`, `SolvePracticeScreenshot` | `/api/practice/*` | — | — |
| Swarm | `GetSwarmStatus`, `SwarmChat`, `SwarmSelfImprove` | `/api/swarm/*` | `sidecar_status`, `start_sidecar`, `stop_sidecar` | — |
| Fundraising | `ListFundraising`, `ImportFundraising`, `UpdateFundraisingFirm`, `SaveFundraisingDraft` | `/api/fundraising[/*]` | — | — |
| Watchlist | `GetWatchlist`, `CreateWatchedCompany`, `UpdateWatchedCompany`, `DeleteWatchedCompany`, `ScanWatchedCompany`, `ScanWatchlist`, `SyncWatchlistFromApps`, `QueueDiscoveredPosting`, `DismissDiscoveredPosting` | `/api/watchlist[/*]` | — | — |
| Browser | `ListBrowserScripts`, `UpsertBrowserScript`, `DeleteBrowserScript`, `NavigateBrowser` | `/api/browser/*` | `list_browser_scripts`, `upsert_browser_script`, `delete_browser_script`, `navigate_browser` | — |
| Vault | encrypted snapshot read | — | `publish_pages` | `encrypted-vault.json` |

Routes whose server handlers still return untyped JSON (prep, guide, practice, swarm, fundraising,
watchlist, resumes, discover) carry `serde_json::Value` responses in `hunt-api`. Each is replaced by
a named DTO when its view is ported, and the server handler switches to the same type in that
change.

## State

The dashboard holds one reactive application state in `hunt-ui`: Leptos signals and resources keyed
by endpoint, plus view-local UI state (selected tab, filters, open detail pane, form drafts). It is a
cache of server responses, not a store. Every write goes through an endpoint and is followed by a
refetch of the affected resources, so `hunt-store` (SQLite behind `hunt serve` or the desktop shell)
remains the only authoritative store. Public Mode reads the published snapshot and exposes no write
controls.

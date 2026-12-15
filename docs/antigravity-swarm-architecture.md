# Antigravity Swarm Hub & Co-Pilot Architecture

HuntOS pairs a local-first Rust job-search ledger with an **Antigravity Swarm Hub** so an engineer can inspect live pipeline metrics, converse with a grounded Gemini Co-Pilot, spawn or track local Antigravity conversations, and queue PR-gated HuntOS improvements—without surrendering local data ownership or bypassing human approval gates.

## System Topology

```mermaid
flowchart LR
    UI["HuntOS Web / Desktop UI\n(#panel-swarm, stateful hash nav)"]
    CLI["crates/hunt-cli (hunt serve / hunt demo)\n/api/swarm/* · /api/sync · /api/practice/*"]
    STORE["crates/hunt-store (Local SQLite)\nswarm_messages · self_improvement_proposals\nopportunities · threads · practice"]
    AGLS["Local Antigravity Language Server\nproduct.v1.ConversationService (Connect)"]
    ORCH["orchestrator/ (Python 3.11+ stdlib)\nhunt_orchestrator.swarm_chat\nhunt_orchestrator.practice_solver"]
    GEMINI["Gemini API\ngenerateContent (x-goog-api-key)"]
    MCP["crates/hunt-mcp (stdio MCP)\nTyped Domain & Policy Guards"]

    UI -->|"Same-origin HTTP JSON\n(strict CSP, zero secrets)"| CLI
    CLI --> STORE
    CLI -->|"POST ListConversations /\nCreateConversation"| AGLS
    CLI -->|"stdin/stdout JSON\n(live SQLite context)"| ORCH
    ORCH -->|"HTTPS JSON\n(optional GEMINI_API_KEY)"| GEMINI
    AGLS -->|"Swarm Agents over stdio"| MCP
    MCP --> STORE
```

## Antigravity `ConversationService` Connect Bridge

When `hunt serve` runs inside a local Antigravity environment, the backend discovers the Language Server from process environment variables without storing or exposing credentials in the browser or repository:

- **Runtime Environment Variables**:
  - `ANTIGRAVITY_LS_ADDRESS`: Local host and port of the running Antigravity Language Server.
  - `ANTIGRAVITY_CSRF_TOKEN`: Per-session CSRF header token required by the local Connect endpoint.
  - `ANTIGRAVITY_CONVERSATION_ID` (optional): Active conversation attached to the current session.
  - `ANTIGRAVITY_PROJECT_ID` (optional): Workspace project identifier forwarded when spawning new swarm sessions.
- **Strict Secret Boundary**: `GET /api/swarm/status` inspects environment availability and returns only boolean readiness flags (`antigravity_ls_connected`, `gemini_api_configured`), operational mode (`demo`, `live_connected`, or `live_local_only`), non-secret conversation metadata, and live SQLite counts. CSRF tokens and API keys never appear in HTTP responses, SQLite rows, or static bundles.
- **Local Connect RPCs** (`Content-Type: application/json`, `Connect-Protocol-Version: 1`, `x-antigravity-csrf-token: <token>`):
  - `POST /product.v1.ConversationService/ListConversations`: Fetches active local conversations (with a bounded timeout) so the Swarm Hub renders each session's `runState` badge (`RUNNING` / `IDLE`) and clickable `conversation://<id>` deep link. If the Language Server is unreachable, the bridge degrades cleanly to an empty list.
  - `POST /product.v1.ConversationService/CreateConversation`: Dispatches a new Antigravity conversation tagged `["huntos", "swarm"]` from a user prompt (`action: "spawn_antigravity"`) or an approved PR-gated self-improvement proposal, returning the created `conversation_id` and `run_state`.
- **Standalone Resilience**: Outside an Antigravity session, HuntOS runs in `live_local_only` mode. Co-Pilot chat persists in local SQLite (`swarm_messages`) and uses either live Gemini synthesis (`GEMINI_API_KEY` via `orchestrator/hunt_orchestrator/swarm_chat.py`) or deterministic local SQLite-grounded fallback responses (`local_context_fallback`). In `--demo` mode, all endpoints serve zero-PII synthetic data with zero outbound network calls.

## HuntOS MCP Server (`crates/hunt-mcp`)

Antigravity swarm agents never write directly to SQLite files or skip domain invariants. Every agent tool call passes through `crates/hunt-mcp` over stdio, backed by `crates/hunt-domain`, `crates/hunt-store`, and `crates/hunt-ats`:

- **Read-Only Discovery & Inspection Tools**: Query live pipeline statistics, list opportunities and recruiter threads, inspect rolling employer submission caps (`CompanyPolicy`), and evaluate `RecruiterLock` constraints before drafting.
- **Fail-Closed Verification Gates**:
  - **1-Page Resume PDF Gate**: Every tailored PDF passes `pdftotext` and physical page-count/dimension checks before submission readiness.
  - **Zero-PII Export Gate (`validate_no_pii`)**: Public snapshots, status notes, and self-improvement proposals are rejected fail-closed if personal contact information or credentials appear.
  - **Human-Approval Boundary (`ReplyApprovalState`)**: Outbound recruiter email and LinkedIn replies remain in `Draft` until explicitly approved by the user; automated agents never auto-submit applications or bypass login/CAPTCHA gates.

## Safe PR-Gated Self-Improvement Loop

HuntOS treats self-improvement as an auditable software engineering workflow, never self-modifying code on the default branch:

1. **Proposal Capture (`POST /api/swarm/self-improve`)**: The user submits a scoped `title`, `target_area` (`ui`, `ats`, `comms`, `practice`, `desktop`, or `swarm`), and `rationale`. The backend validates non-empty fields and enforces `validate_no_pii` before persisting the record in SQLite (`self_improvement_proposals`) with status `queued_for_pr`.
2. **Optional Swarm Dispatch**: When `dispatch_to_antigravity` is enabled and the local Antigravity Language Server is connected, HuntOS dispatches a scoped conversation prompt instructing the agent to work on an isolated feature branch.
3. **Mandatory Verification & Human Merge Gate**:
   - **Never mutates `main` directly**: Every change lands on a dedicated feature branch.
   - **Automated Gates**: Rust changes must pass `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings` (with `#![forbid(unsafe_code)]`), and unit/E2E tests; Python orchestrator changes must pass `unittest`; static UI changes must preserve strict CSP (`script-src 'self'`, zero inline scripts/handlers, zero `innerHTML`, zero external CDNs) and zero-PII checks.
   - **Human PR Review**: Only a reviewed pull request merges into `main`.

## Live Non-Destructive Sync & Stateful Navigation

- **Non-Destructive Reconciliation**: Live sync pulls updated ATS statuses, email events, and recruiter threads into local SQLite while preserving original `applied_date` values, deduplicating strictly on `message_id`, and filtering consumer e-commerce/shipping/billing noise (`order-update@`, `ship-confirm@`, Whole Foods delivery notices, receipts, statements) before reconciliation so unrelated personal mail never mutates job applications or spawns recruiter threads.
- **Stateful Navigation & Chat Continuity**: Active UI panels, ledger filters, and Practice Lab views synchronize with URL hash state so page reloads keep the operator's exact context. Co-Pilot transcripts (`swarm_messages`) and queued improvement items (`self_improvement_proposals`) persist in local SQLite across restarts and reloads.

## Job-Hunt Acceleration Flywheel

```mermaid
flowchart TD
    D["1. Verified ATS Discovery\n(HTTP-200 liveness + Req-ID dedup)"] --> P["2. Policy & Fact-Graph Tailoring\n(CompanyPolicy + RecruiterLock + 1-Page PDF Gate)"]
    P --> S["3. Human-Approved Submission\n(Zero CAPTCHA/login bypass; explicit submit)"]
    S --> R["4. Live Non-Destructive Inbox Sync\n(ATS reconciliation + Consumer Noise Guard)"]
    R --> I["5. Auto-Generated Interview Packs\n(Resume-bound SHA-256 + FactGraph)"]
    I --> L["6. Offline Practice Lab\n(Timed Python/Rust/C++ + Multimodal Screenshot Solver)"]
    L --> C["7. Swarm Co-Pilot & PR-Gated Self-Improvement\n(Grounded telemetry triage + branch/CI/PR upgrades)"]
    C --> D
```

Each cycle compounds local signal in SQLite: verified ATS discoveries feed policy-checked applications, live inbox sync turns recruiter responses into resume-bound interview packs without losing historical `applied_date` records, the offline Practice Lab sharpens technical execution from real problem screenshots, and the Swarm Hub converts observed friction into PR-gated HuntOS improvements.

# HuntOS Architecture

HuntOS is a local-first, cross-platform job search operating system built as a Rust workspace paired with a thin Python multi-agent orchestration sidecar using the Google Antigravity SDK (`google-antigravity`).

## Architectural Principles

- **Typed domain ownership**: Domain invariants (`RecruiterLock`, rolling `CompanyPolicy` windows, `ApplicationStatus` transitions, and zero-PII export rules) live once in `crates/hunt-domain` and are enforced statically in the Rust type system rather than by caller convention.
- **Local-first source of truth**: All authoritative pipeline state, verified career facts, and reconciliation records reside in local SQLite (`crates/hunt-store`), never on third-party SaaS servers.
- **Agents operate through typed MCP contracts**: Autonomous discovery, tailoring, drafting, email reconciliation, and interview prep agents connect exclusively through `crates/hunt-mcp` over stdio and never mutate raw database files or bypass domain guards.
- **Single cross-platform UI crate**: `apps/ui` compiles from one Rust codebase (Leptos + Tauri v2) to Linux, macOS, and Windows Desktop, static WebAssembly for GitHub Pages, and iOS/Android mobile targets.
- **Zero-PII static publishing**: Public telemetry exports pass a strict privacy gate that strips personal contact information, credentials, compensation targets, and private notes; full cross-device sync uses client-side WebCrypto AES-GCM encryption over static GitHub Pages hosting.

## Local agent coordination

The [agent message board](agent-message-board.md) lets shell and MCP clients exchange messages and claim exact resource keys. Both clients import `agent-board`, a reusable Rust crate with a standalone protocol and an optional SQLite store. The board and the job ledger share connection setup through `local-sqlite`, not application data or migrations. The board has its own SQLite file and migration history so workers can coordinate across worktrees without migrating the job ledger. Board messages do not enter Co-Pilot chat or public exports. They cannot grant approval for an application or external message.

## System Topology

```mermaid
flowchart LR
    UI["apps/ui (Leptos + Tauri v2)\nDesktop / WASM Web / iOS / Android"]
    CLI["crates/hunt-cli (hunt binary)\nImport / Stats / Policy Gate / Publish"]
    ORCH["orchestrator/ (Python Sidecar)\nGoogle Antigravity SDK"]
    MCP["crates/hunt-mcp\nTyped MCP Server (stdio)"]
    DOM["crates/hunt-domain\nPure Rust + WASM Domain Core"]
    STORE["crates/hunt-store\nLocal SQLite + Privacy Gate"]
    ATS["crates/hunt-ats\nATS Connectors + 1-Page PDF Gate"]
    PAGES["GitHub Pages Static Host\nSanitized JSON or AES-GCM Blob"]

    UI -->|"Typed Commands / IPC"| STORE
    UI -->|"Live Thoughts & Tool Stream"| ORCH
    CLI --> DOM
    CLI --> STORE
    ORCH -->|"MCP over stdio"| MCP
    MCP --> DOM
    MCP --> STORE
    MCP --> ATS
    STORE --> DOM
    ATS --> DOM
    STORE -->|"Zero-PII / Encrypted Snapshot"| PAGES
    PAGES -->|"Static Read / Client Decrypt"| UI
```

## Workspace Crate Boundaries

| Crate / Package | Target Support | `unsafe` Policy | Ownership & Responsibilities |
| :--- | :--- | :--- | :--- |
| `crates/hunt-domain` | Native + `wasm32-unknown-unknown` | `#[forbid(unsafe_code)]` | Pure typed domain models and invariants: `OpportunityId`, `OpportunityKind` (`FullTime` & `ContractB2B`), `ApplicationStatus`, `CompanyPolicy`, `RecruiterLock`, `PolicyViolation`, `FactGraph`, `EmailEvent`, `InterviewPack`, and unified recruiter messaging (`CommunicationChannel`, `MessageDirection`, `RecruiterThread`, `RecruiterMessage`, `ReplyApprovalState`), and the `assessment` module (Work Style Assessment corpus, deterministic sessions, polarity-aware scoring, consistency audit and role fit; see [Work Style Assessment](work-style-assessment.md)). Holds zero I/O or UI dependencies. |
| `crates/hunt-store` | Native (Desktop / Mobile) | `#[forbid(unsafe_code)]` | Local-first SQLite persistence boundary, idempotent migrations, lossless tracker JSON import, pipeline telemetry aggregation (including W-2 vs. B2B splits), fail-closed zero-PII privacy validator, and GitHub Pages snapshot exporter. |
| `crates/hunt-ats` | Native (Async Runtime) | `#[forbid(unsafe_code)]` | Typed ATS discovery and HTTP-200 liveness connectors (`Workday`, `Greenhouse`, `Ashby`, `Lever`, `SmartRecruiters`, `USAJOBS`, custom feeds), Req-ID deduplication, and the deterministic 1-page resume verification gate (Typst / Tectonic LaTeX compilation + `pdftotext` and dimension validation). |
| `crates/hunt-comms` | Native + `wasm32-unknown-unknown` (`--no-default-features`) | `#[forbid(unsafe_code)]` | Inbound mail classification, Gmail JSON parsing (Gmail MCP, Gmail API and `RawInboundMessage` shapes) keyed by `gmail:<account>:<message id>`, receipt-to-application matching that reports ties as ambiguous, and the read-only America/Phoenix campaign-day receipt report. The default `store` feature adds SQLite reconciliation and approval-gated replies. |
| `crates/hunt-mcp` | Native (stdio MCP) | `#[forbid(unsafe_code)]` | Exposes typed `hunt-domain`, `hunt-store`, and `hunt-ats` operations as an MCP server with valid Python-identifier tool names so external harnesses and the Antigravity SDK sidecar operate through validated contracts. Local practice tools (`assessment_start_session`, `assessment_submit_response`, `assessment_get_report`, `assessment_list_history`) keep Work Style Assessment sessions in private local state only. |
| `crates/hunt-cli` | Native (`hunt` binary) | `#[forbid(unsafe_code)]` | Local operator and CI command-line interface over `hunt-store` and `hunt-domain`: `import`, `stats`, `check-policy` (exits `0` on `ALLOW`, `2` on `BLOCK`), `contracts` (B2B pipeline view), and `publish-pages` (zero-PII snapshot export). |
| `apps/ui` | Desktop + `wasm32-unknown-unknown` + Mobile | `#[forbid(unsafe_code)]` | Single Rust UI crate built with Leptos and Tauri v2. Renders pipeline telemetry, fact-graph controls, approval prompts, and offline-ready interview prep packs without maintaining a second authoritative store. |
| `orchestrator/` | Desktop Sidecar (Python 3.11+) | N/A | Thin Google Antigravity SDK (`google-antigravity`) multi-agent runner connecting to `hunt-mcp` over stdio for Discovery, Fact-Checked Tailoring, Safe Drafting, Email Reconciliation, and Interview Prep. |

## Application Lifecycle Statuses

`ApplicationStatus` in `crates/hunt-domain` is the single status set shared by the tracker JSON, SQLite, `hunt stats`, MCP tools, WASM bindings and the UI:

| Status | Meaning |
| --- | --- |
| `queued` | Discovered and waiting for drafting. |
| `ready_to_submit` | Draft complete and waiting for approval to submit. |
| `action_needed` | Blocked on the operator (login, MFA, CAPTCHA, missing answer). |
| `submitted` | Application reached the employer. |
| `interview` | Employer invited the candidate to interview. |
| `already_applied_prior` | Active application from before this campaign. |
| `declined` | The employer rejected the candidate. |
| `closed` | The employer closed, filled or removed the posting. Not a rejection. |

`closed` is reachable from `queued`, `ready_to_submit`, `action_needed`, `submitted` and `already_applied_prior`, and is terminal. `ApplicationStatus::can_transition_to` owns that rule; the SQLite store, email reconciler and MCP tools all delegate to it. A posting that closed before submission (`submittedVia: pending`) never counts as submitted or toward the daily goal. A posting that closed after submission keeps its original campaign submission. `hunt stats` reports `closed` separately from `declined`, and the dashboard pipeline percentage excludes both from its denominator.

## Dual W-2 Employment & B2B Contracting Pipeline

HuntOS models full-time employment and independent B2B consulting in one unified ledger through `OpportunityKind`:

- **`OpportunityKind::FullTime`**: Tracks W-2 engineering roles with optional leveling and compensation ranges across ATS portals and rolling employer caps.
- **`OpportunityKind::ContractB2B`**: Tracks 1099 / C2C / fractional consulting engagements with explicit `billing_entity`, `rate_range`, `EngagementModel` (`Hourly`, `Retainer`, `FixedScope`, `Fractional`), and `SowStage` (`Lead`, `DiscoveryCall`, `ProposalSent`, `SowNegotiation`, `Active`, `Closed`).
- **Unified telemetry & CLI views**: `hunt-store` computes separate W-2 and B2B totals (`KindSplitStats`) alongside shared funnel telemetry, and `hunt contracts` lists active and queued B2B engagements directly from local SQLite.

## Unified Email + LinkedIn Messaging / InMail Reply Bridge

Recruiter outreach arrives across email threads, LinkedIn InMail, and LinkedIn Chat. HuntOS unifies these channels under one typed conversation model in `hunt-domain`:

- **Channel & Thread Modeling**: `RecruiterThread` and `RecruiterMessage` bind inbound and outbound messages across `CommunicationChannel::Email`, `CommunicationChannel::LinkedInInMail`, and `CommunicationChannel::LinkedInChat` to a `CompanySlug` and optional `OpportunityId`.
- **Two Complementary Transport Bridges**:
  - **Gmail / IMAP LinkedIn Email-Reply Bridge**: Reconciles LinkedIn InMail and message notifications delivered to the user's mailbox into typed `RecruiterThread` records alongside standard recruiter email threads.
  - **Authorized LinkedIn Messaging Connector**: Syncs direct LinkedIn InMail and chat threads through user-authorized access without automating credential bypasses or anti-bot circumvention.
- **Mandatory Approval Gate (`ReplyApprovalState`)**: Every outbound reply enters `ReplyApprovalState::Draft`, requires explicit human confirmation to transition via `RecruiterMessage::approve` into `ReplyApprovalState::Approved { approved_at }`, and only then permits dispatch via `RecruiterMessage::mark_sent` into `ReplyApprovalState::Sent { sent_at, external_message_id }`. Unapproved or duplicate dispatches fail closed with `DomainError::UnapprovedMessageDispatch`.

## Antigravity SDK Orchestrator Sidecar

The `orchestrator/` package separates LLM orchestration from Rust domain enforcement:

- **Backend portability**: `orchestrator/hunt_orchestrator/config.py` supports three explicit runtime configurations through the Google Antigravity SDK:
  - **Hosted Gemini (`LocalAgentConfig`)**: Google AI Studio via `GEMINI_API_KEY`, or Gemini Enterprise Agent Platform (Vertex AI) in Standard Mode (ADC with `vertex=True`, `project`, `location`) or Express Mode (`vertex=True`, `api_key`).
  - **On-device LiteRT (`LiteRTAgentConfig`)**: Local managed execution (such as Gemma 4 26B via `litert-lm`) on GPU (Metal/CUDA) or NPU with zero cloud credentials and automatic context compaction.
  - **Local OpenAI-compatible servers (`LocalOpenAIAgentConfig`)**: Connects to independently managed local endpoints such as Ollama or LM Studio.
- **MCP stdio bridge**: Launches and supervises `hunt-mcp` via `types.McpStdioServer` with explicit per-role tool allowlists (`enabled_tools`) to minimize prompt context and enforce least privilege.
- **Role specialization**: `orchestrator/hunt_orchestrator/runner.py` defines five bounded subagent roles (`discovery`, `tailoring`, `safe_drafting`, `email_reconciliation`, `interview_prep`) with explicit `max_subagent_depth` and `allowed_subagents` scoping.
- **Declarative deny-by-default policies**: Starts from `policy.deny_all()`, explicitly allows only read-only `hunt-mcp` tools, requires interactive `policy.ask_user` confirmation for any state-mutating or external action, and denies raw shell execution (`run_command`) unless explicitly sandboxed and approved.

## Cross-Platform Target Matrix

| Target | Packaging | Local Persistence | Orchestration | Static Sync / Publishing |
| :--- | :--- | :--- | :--- | :--- |
| **Linux / macOS / Windows Desktop** | Tauri v2 + wry (`apps/ui`, `hunt-desktop --ui`) | Local SQLite (`hunt-store`) + OS Keychain | Local `hunt-mcp` + Python Antigravity SDK sidecar | Direct Git / GitHub Pages publisher (public sanitized or encrypted) |
| **Web (GitHub Pages)** | Static Leptos CSR WASM bundle (`apps/ui` on `wasm32`) | Browser memory / WebCrypto decrypted snapshot | Read-only viewer (no local sidecar) | Consumes public sanitized JSON or decrypts AES-GCM sync bundle in-browser |
| **iOS & Android** | Tauri v2 Mobile (`apps/ui`) | Local SQLite + iOS Keychain / Android Keystore | Triggered remotely or via desktop sync | Offline interview dossiers + client-side decrypted GitHub Pages sync |

## Privacy & GitHub Pages Static Hosting Model

HuntOS eliminates always-on SaaS backends by separating local authoritative storage from static GitHub Pages snapshots through a mandatory privacy gate:

1. **Public Sanitized Mode**:
   - Emits funnel counts, Sankey/conversion metrics, track distributions, ATS friction aggregates, and anonymized opportunity progress as static JSON alongside the WASM viewer.
   - A deterministic validator in `hunt-store` rejects any payload containing email addresses, phone numbers, street addresses, OAuth tokens, compensation targets, recruiter names, or private notes before publishing.
2. **Private Encrypted Mode (WebCrypto AES-GCM)**:
   - Serializes the full pipeline and interview prep dossiers, encrypts the payload client-side using AES-GCM with a user-held or passkey-derived key, and publishes only authenticated ciphertext blobs to static GitHub Pages storage.
   - Web, iOS, and Android clients fetch the static ciphertext and decrypt entirely on-device with zero server-side key access.

## Safety, Policy & Verification Invariants

Every application workflow passes hard-coded domain and SDK safety invariants:

- **Recruiter & Warm-Intro Lock (`RecruiterLock`)**: When an active recruiter representation or warm introduction exists for a company, direct portal applications for that company are blocked by `hunt-domain` with a typed `PolicyViolation` until the lock expires or is explicitly cleared.
- **Rolling Company Cap Engine (`CompanyPolicy`)**: Enforces company-specific submission limits (such as rolling 30-day application ceilings, single-active-requisition limits, and post-rejection cooldown windows) before any draft or submission attempt is permitted.
- **Candidate Home Deduplication**: Cross-checks target requisition IDs against existing active and prior applications to prevent duplicate submissions.
- **No CAPTCHA / Anti-Bot Bypass**: Agents never solve, click through, compute, or circumvent CAPTCHAs, proof-of-work gates, or anti-bot challenges; encountering one immediately pauses execution for human action.
- **Mandatory Human Confirmation Before Outbound Actions**: Browser drafting pauses before final submission (`Stop-Before-Submit`) and on any ambiguous or ungrounded question; no outbound application submission, recruiter email, or external message is sent without explicit user confirmation.
- **Fact-Graph Grounding & 1-Page Verification Gate**: Resume tailoring selects and rephrases strictly from verified career facts; compiled PDFs must pass automated page-count (strictly 1 US Letter page), clean `pdftotext` extraction, and SHA-256 provenance binding before attachment.

## Embedded Debug Browser

`hunt-desktop --ui` (crate feature `webview`) opens the existing Tauri v2 shell and a child wry webview over the Browser tab. The shell keeps its strict CSP. The child webview loads only `http` and `https` URLs, receives no Tauri capability, and is given a document-start initialization script built by `hunt-desktop`:

- A built-in attention mask is first when the user leaves it on (the default). It reports `document.visibilityState` as `visible`, `document.hidden` as `false`, and `document.hasFocus()` as true, and stops `visibilitychange`, `webkitvisibilitychange`, `blur`, `focus`, `mouseleave`, `mouseout`, `pointerleave`, `pointerout`, and `pagehide` during the capture phase. The source stays locked. The user can turn the mask off; that preference is the reserved `builtin-keep-visible` row. The mask does not bypass sign-in or anti-bot checks.
- Additional user scripts live in the local `browser_scripts` table (`js` or `ts`, enabled flag, glob match pattern). TypeScript is type-stripped with oxc before injection. A script that fails to parse is rejected on save.
- User scripts are wrapped so a throw cannot skip the attention mask. The Browser tab can swap the child webview among allowlisted user-agent presets. Public snapshot and encrypted vault exports do not read this table.
- `hunt serve` can edit the same rows. Injection itself runs only inside the desktop webview.

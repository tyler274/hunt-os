# HuntOS — Seed Investment Memo

**Company:** HuntOS *(Reignbow Arbiter · Path of the Hunt)*  
**Category:** Local-First Career & Independent Engineering Consulting Operating System  
**Positioning:** Precision targeting, zero spray-and-pray, celestial telemetry clarity  
**Stage / Round:** Seed ($1.5M–$2.5M target; $2.0M base plan for 18–24 months runway)  
**Architecture:** `#![forbid(unsafe_code)]` Rust (8-crate workspace, native + WASM) · Local SQLite · Typed stdio MCP · Google Antigravity SDK (Hosted Gemini / Vertex + On-Device LiteRT + Local OpenAI) · Tauri v2 + Leptos Cross-Platform UI

---

## 1. Executive Summary

HuntOS is the first local-first, policy-enforced autonomous operating system built for high-velocity technical job searches and independent B2B engineering consulting.

Today's job-search software market is bifurcated between passive cloud Kanban trackers (**Teal**, **Huntr**, **Careerflow**, **Simplify**) that require hours of repetitive manual work, and blind "auto-apply" bots (**LazyApply**, **Sonara**, **Massive**) that hallucinate resume bullets, violate employer application caps, burn warm recruiter introductions, and trigger platform bans. Meanwhile, every commercial tool ignores the fastest-growing segment of senior engineering careers: independent B2B, C2C, and fractional consulting engagements ($120–$250+/hr).

HuntOS replaces fragile cloud wrappers with an open-core Rust + Google Antigravity SDK architecture where candidate data stays on-device in SQLite, career invariants are enforced at compile time and at the typed MCP boundary, and resumes are deterministically compiled from an immutable verified Fact Graph. In live production dogfooding, HuntOS executed **181 verified applications across 99 companies in 48 hours** (peaking at **124 applications in a single day** against a 100/day goal), generated **2 real technical recruiter interview invites within 24 hours**, and concurrently managed **11 active B2B consulting leads**—with **0 PII leaks** across public static telemetry.

---

## 2. Why HuntOS Wins

1. **Solves Trust & Velocity Simultaneously**: Employers are rapidly deploying filters against low-effort LLM spam. HuntOS delivers 10× application velocity *without* sacrificing accuracy: every bullet is verified against a canonical `FactGraph`, every PDF passes a 1-page US Letter and clean `pdftotext` ATS gate, and every high-risk step pauses for explicit human sign-off (`Stop-Before-Submit` and `ReplyApprovalState`).
2. **Closed-Loop Truth Across the Full Lifecycle**: Competitors stop at the "Applied" column. HuntOS integrates native public ATS APIs (Workday CXS, Greenhouse, Ashby, Lever, SmartRecruiters, Gem, Amazon), local Gmail/IMAP receipt and 2FA code reconciliation, approval-gated recruiter messaging, and exact-PDF-bound mobile interview prep dossiers.
3. **Eliminates Consumer "Success Churn" via Dual-Engine Retention**: Traditional job trackers lose subscribers the week a candidate accepts an offer. HuntOS models both W-2 job applications (`FullTime`) and independent consulting SOW pipelines (`ContractB2B`: Hourly, Retainer, FixedScope, Fractional) inside the same domain core—retaining senior engineers across full-time roles, $120–$250/hr C2C contracts, advisory retainers, and federal SBIR R&D pursuits.
4. **Built-In Viral Distribution**: Engineers routinely share anonymized job-search Sankey diagrams and velocity charts on Hacker News, Reddit, X, and LinkedIn. HuntOS publishes zero-PII static GitHub Pages dashboards in one command, turning every active user's public job-search update into an organic, zero-CAC product demonstration.

---

## 3. Defensible Technical Moat

HuntOS's moat is structural engineering depth that cloud SaaS prompt-wrappers cannot easily replicate:

- **Single Cross-Platform Rust Core (`#![forbid(unsafe_code)]`)**: `hunt-domain` compiles identically to native host binaries and `wasm32-unknown-unknown`, enforcing identical state machines and policy rules across CLI, Desktop (macOS/Linux/Windows), Mobile (iOS/Android via Tauri v2), and static WebAssembly.
- **Seven Fail-Closed Safety Gates**:
  1. **`RecruiterLock`**: Hard-blocks direct portal applications whenever an active warm recruiter holds exclusivity at a target company.
  2. **`RollingCap`**: Enforces company-specific rolling submission caps (e.g., 3 applications per 30 days or single-active-requisition policies) via one authoritative policy evaluator.
  3. **`FactGraph`**: Validates that every tailored resume claim is a subset of verified candidate facts prior to compilation.
  4. **`1-Page PDF Gate`**: Compiles deterministic LaTeX/Typst resumes and verifies single-page US Letter bounds, clean `pdftotext` extraction, and SHA-256 provenance hashing.
  5. **`ReplyApprovalState`**: Prevents any outbound email or LinkedIn reply from sending without explicit human approval.
  6. **`No-CAPTCHA-Bypass`**: Never circumvents access controls or anti-bot gates; pauses cleanly for human interaction.
  7. **`Zero-PII Gate`**: Runs deterministic PII validation before every public static export and fails closed on any email, phone, street address, or secret token.
- **Zero-Knowledge Encrypted Multi-Device Sync**: Private cross-device state syncs via client-side WebCrypto PBKDF2-SHA256 + AES-256-GCM bundles hosted on static storage or HuntOS Pro sync—eliminating central cloud PII custody and breach liability.
- **Model-Agnostic Antigravity SDK Orchestration**: Supports hosted Gemini / Vertex AI, on-device **LiteRT / Gemma** checkpoints, and local OpenAI-compatible servers (Ollama / LM Studio) over typed stdio MCP (`hunt-mcp`).
- **Verified Engineering Rigor**: 8 Rust workspace crates, 45 Rust + 22 Python automated tests, `cargo-deny` license/advisory enforcement, and sub-2-minute CI.

---

## 4. Business Model & Unit Economics

HuntOS pairs an **open-core local-first acquisition wedge** with high-margin recurring tiers:

- **Community OSS ($0)**: Local CLI, Rust domain core, SQLite store, BYOK / local LiteRT / Ollama, zero-PII GitHub Pages export. Drives viral developer adoption and community ATS connectors.
- **Pro ($29/mo)**: Zero-knowledge encrypted multi-device sync, native iOS/Android interview copilot, managed Gemini/Vertex credit packs, and automated Gmail/IMAP + LinkedIn bridge. *(Comparable to Teal+ ~$29/mo and below Simplify+ $39.99/mo and Huntr Pro $40/mo.)*
- **Studio / B2B Consulting ($79/mo)**: Full `ContractB2B` SOW & retainer CRM, live US/Remote C2C & Federal SBIR/SAM lead radar, founder outreach research workflows, and multi-client proposal tracking.
- **Teams / Universities / Coaching ($19–$49/seat/mo)**: Cohort dashboards, placement verification, and zero-PII outcome analytics for engineering colleges, bootcamps, and technical career coaches.

**Gross Margin Advantage (>85% Blended Target)**: Cloud SaaS competitors absorb $6–$14/user/month in cloud LLM inference, server-side headless browser automation, and hosted PII storage (compressing gross margins to ~52%–65%). Because HuntOS executes locally in Rust, offloads inference to BYOK and on-device LiteRT, and stores encrypted static bundles rather than plaintext cloud databases, marginal infrastructure cost remains under $3–$5/paid user/month—supporting **>85% gross margins** and **>5× LTV/CAC** as Pro users graduate into multi-year Studio subscribers.

**Bottom-Up Market Sizing**: Grounded in 4.5M+ U.S. computer occupations (~13%–18% annual turnover) and 20M+ U.S. skilled knowledge freelancers ($1.5T+ annual earnings, 5.8M+ earning $100K+/yr), HuntOS addresses a **$4.8B global TAM**, **$1.1B U.S./English technical SAM**, and **$64M 5-year beachhead SOM** (75K Pro + 35K Studio + 12K Campus/Coaching seats).

---

## 5. Key Risks & Concrete Mitigations

| Risk | Concrete Architectural & GTM Mitigation |
| :--- | :--- |
| **ATS Terms of Service & Anti-Bot Changes** | HuntOS queries only public, read-only ATS job-board endpoints with polite backoff, never bypasses CAPTCHAs or auth gates, and mandates human Stop-Before-Submit drafting. Unlike mass auto-apply bots (LazyApply), HuntOS aligns with employer anti-spam incentives by enforcing rolling caps and verified resumes. |
| **LinkedIn Messaging & API Access** | HuntOS never runs headless LinkedIn scraping or unsupervised auto-DM bots. All recruiter thread replies require explicit human `ReplyApprovalState` confirmation, using official export/import and email-notification reconciliation today while budgeting Seed funds for official LinkedIn Partner API integration. |
| **Consumer Job-Search Churn** | Solved structurally by the **Dual-Engine Career OS**: W-2 Pro users convert to or retain **Studio ($79/mo)** for fractional consulting, advisory retainers, and SBIR R&D pipelines, while **University/Coaching B2B** contracts provide predictable annual multi-seat recurring revenue. |
| **Incumbent Feature Copying** | Cloud SaaS trackers (Simplify, Teal, Huntr) are architecturally bound to centralized web backends, generic browser autofill, and cloud-hosted candidate PII. Rebuilding into a local-first `#![forbid(unsafe_code)]` Rust + WebCrypto + on-device LiteRT architecture requires a ground-up rewrite that conflicts with their centralized data-monetization models. |

---

## 6. Seed Round & 12-Month Milestones

**Round:** $2.0M Seed ($1.5M–$2.5M range) for 18–24 months runway  
**Use of Funds:** 55% Engineering (Rust/Tauri Mobile iOS & Android, Antigravity SDK & LiteRT agents, ATS connectors) · 25% GTM & OSS Community (viral GitHub Pages dashboards, devrel, campus/consulting partnerships) · 15% Security Audit, SOC 2 & Partner APIs · 5% Ops & Legal

**12-Month Milestones to Series A:**
1. **Product**: Public OSS launch (`hunt-cli` + `hunt-mcp`), Tauri v2 Desktop + iOS/Android mobile copilot, and Studio B2B Consulting CRM in GA.
2. **Distribution**: 10,000+ active local installs, 2,500+ public Zero-PII GitHub Pages dashboards driving organic PLG signups.
3. **Revenue**: 1,500+ paying Pro & Studio subscribers + 5–10 Campus/Coaching B2B pilots, reaching **$750K–$1M+ ARR** at **>85% gross margin** with zero security or PII incidents.

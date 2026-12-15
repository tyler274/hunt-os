# HuntOS — Reignbow Arbiter · Seed Pitch Deck

> **The Local-First Autonomous Operating System for Full-Time Job Hunts & Independent B2B Engineering Consulting**  
> *Path of the Hunt — Precision targeting, zero spray-and-pray, celestial clarity.*

---

## Slide 1 — HuntOS (Reignbow Arbiter)

**The Local-First Autonomous Operating System for Full-Time Job Hunts & Independent B2B Engineering Consulting**

- **Path of the Hunt Philosophy**: Precision targeting over blind spam—every submission verified against a canonical Fact Graph and fail-closed policy engine
- Built in `#![forbid(unsafe_code)]` Rust + Google Antigravity SDK
- One unified pipeline for W-2 career transitions and $120–$250/hr independent B2B engineering studios
- Zero cloud PII custody · Compiler-checked policy guardrails · Fact-grounded 1-page resume compilation

*Speaker Notes:* HuntOS is not another Chrome autofill wrapper or blind spam bot. It is a local-first operating system that turns high-stakes technical job searches and independent B2B engineering consulting into a verifiable, high-velocity, fail-closed pipeline.

---

## Slide 2 — The Problem

**Technical job hunting and independent consulting are trapped between manual toil and reckless spam bots.**

1. **Extreme ATS Fragmentation**: Engineers navigate incompatible portals (Workday, Greenhouse, Ashby, Lever, SmartRecruiters, Amazon, Google, USAJOBS) with duplicate accounts, 2FA email codes, and zero cross-portal deduplication.
2. **Blind "Spray-and-Pray" Bots Destroy Candidate Reputation**: Mass auto-apply extensions hallucinate unverified skills, violate company rolling caps (e.g., 3 applications per 30 days), burn warm recruiter introductions, and trigger platform bans.
3. **Cloud SaaS Privacy Exposure**: Commercial trackers ($24–$99/month) centralize resumes, compensation expectations, EEO answers, and Gmail OAuth tokens on third-party servers.
4. **Zero Support for Independent B2B Consulting**: When senior engineers pursue fractional CTO, C2C, or fixed-scope SOW work alongside W-2 roles, consumer job boards drop out completely.

*Speaker Notes:* High-agency engineers face a lose-lose choice: spend 20+ hours a week manually pasting into Workday forms, or pay $40–$99/mo for a cloud bot that fabricates resume bullets and gets them blacklisted from top employers.

---

## Slide 3 — Why Now

**Three structural shifts make a local-first, fail-closed Career OS inevitable today:**

- **Hybrid Agentic SDKs Have Arrived**: The **Google Antigravity SDK** unifies hosted frontier models (Gemini / Vertex AI), on-device **LiteRT / Gemma** checkpoints, and local OpenAI-compatible servers behind a single typed MCP tool boundary—eliminating mandatory cloud inference rent.
- **White-Collar Velocity + Fractional Engineering Boom**: U.S. tech turnover runs **13%–18% annually** across 4.5M+ computer occupations, while **20M+ U.S. skilled knowledge freelancers** generate **$1.5T+ in annual earnings** (5.8M+ earning $100K+/yr) as enterprises shift toward fractional AI/systems builders.
- **Employer Anti-Bot & Trust Backlash**: Recruiting teams are aggressively filtering generic LLM-generated spam. The winning workflow is **high-velocity, human-in-the-loop, mathematically verified truth**—not blind mass submission.

*Speaker Notes:* The first wave of AI job tools optimized for spam volume and triggered an arms race with recruiters. The second wave—HuntOS—optimizes for verified accuracy, policy compliance, and candidate ownership.

---

## Slide 4 — Solution: HuntOS

**One cross-platform Rust + Antigravity SDK operating system spanning the entire career and consulting lifecycle:**

1. **Native Multi-ATS Discovery**: Queries public read-only ATS endpoints (Workday CXS, Greenhouse, Ashby, Lever, SmartRecruiters, Gem, Amazon) with live HTTP-200 verification and requisition deduplication.
2. **Fact-Graph 1-Page Tailoring**: Compiles role-specific LaTeX/Typst resumes strictly from an immutable verified Fact Graph, passing an automated 1-page US Letter and clean `pdftotext` ATS gate.
3. **Policy-Guarded Drafting**: Enforces `RecruiterLock`, rolling caps, and Candidate Home deduplication with mandatory Stop-Before-Submit human sign-off.
4. **Closed-Loop Email & LinkedIn Reconciliation**: Syncs Gmail/IMAP receipts, 2FA verification codes, interview invites, and approval-gated recruiter replies.
5. **Resume-Bound Interview Dossiers**: Binds the exact submitted PDF hash, JD technical stack, and prep pack to every interviewing role across Desktop, Web, iOS, and Android.
6. **Zero-PII & WebCrypto Static Publishing**: Publishes anonymized telemetry to GitHub Pages or syncs private vaults via client-side PBKDF2-SHA256 + AES-256-GCM encryption.

*Speaker Notes:* Every step feeds the next through one local SQLite database. Nothing is lost between discovering a requisition, compiling the exact PDF sent, reconciling the confirmation email, and walking into the technical screen.

---

## Slide 5 — Technical Moat & Architecture

**A compiler-enforced safety architecture that cloud SaaS wrappers cannot bolt on overnight:**

- **`#![forbid(unsafe_code)]` Rust Domain Core (`hunt-domain`)**: Compiles identically to native host binaries and `wasm32-unknown-unknown`, keeping one single source of truth across CLI, Desktop, Mobile, and Web.
- **8-Crate Workspace + Typed Stdio MCP Boundary (`hunt-mcp`)**: `hunt-domain`, `hunt-store`, `hunt-ats`, `hunt-comms`, `hunt-mcp`, `hunt-cli`, `apps/ui`, and `apps/tauri` expose strictly typed contracts to the Python Antigravity SDK sidecar (`orchestrator/`).
- **Seven Fail-Closed Safety Gates**:
  1. `RecruiterLock` (blocks direct portal applications while a warm recruiter holds an employer)
  2. `RollingCap` (enforces per-company rolling windows and single-active-req rules)
  3. `FactGraph` (rejects any unverified resume claim before compilation)
  4. `1-Page PDF Gate` (enforces exact US Letter single-page layout + clean text extraction)
  5. `ReplyApprovalState` (no external email or LinkedIn message leaves draft without explicit human approval)
  6. `No-CAPTCHA-Bypass` (pauses cleanly for human completion; zero anti-bot evasion)
  7. `Zero-PII Gate` (fails closed if any email, phone, address, or token appears in public snapshots)
- **Zero Cloud PII Liability**: Client-side WebCrypto PBKDF2-SHA256 + AES-256-GCM encrypted vault sync means HuntOS servers never hold candidate credentials or private career records.

*Speaker Notes:* Competitors store prompts in Node.js CRUD apps. HuntOS encodes career invariants into Rust's type system and enforces them at the MCP tool boundary so an autonomous agent literally cannot violate a recruiter lock or leak PII.

---

## Slide 6 — Live Traction & Dogfooding Proof

**Battle-tested in real production job-search combat before raising a dollar of venture capital:**

| Verified Dogfooding Metric | Real Production Outcome |
| :--- | :--- |
| **48-Hour Campaign Volume** | **181** real applications across **99** unique companies |
| **Peak Single-Day Velocity** | **124** applications submitted in one day (**124%** of 100/day goal) |
| **Immediate Conversion Signal** | **2** real technical recruiter interview invites within **24 hours** |
| **B2B Consulting Pipeline** | **11** active B2B / C2C / fractional engineering leads tracked alongside W-2 |
| **Engineering & Quality Gate** | **8** Rust crates · **45** Rust + **22** Python automated tests · **0** PII findings · **<2 min** CI |

- Real production dogfooding uncovered and hardened the exact edge cases competitors miss: Workday Candidate Home deduplication, rolling employer caps, warm recruiter exclusivity locks, and exact PDF provenance binding.

*Speaker Notes:* This is not slideware. We ran the system live on a real technical search—shipping 181 verified applications across 99 companies in 48 hours, peaking at 124 in a single day, generating 2 real recruiter interview invites inside 24 hours, and tracking 11 B2B consulting leads with zero PII leaks.

---

## Slide 7 — Dual-Engine Revenue Surface: W-2 + Independent B2B Consulting

**Consumer job trackers suffer from "success churn"—you cancel the day you sign an offer. HuntOS solves retention with a second, higher-ARPU engine.**

- **Engine 1 — W-2 Job Hunt OS**: High-velocity job discovery, fact-checked resume compilation, policy guardrails, inbox reconciliation, and mobile interview copilot.
- **Engine 2 — Independent B2B Consulting Studio (`ContractB2B`)**: First-class typed support for `Hourly`, `Retainer`, `FixedScope`, and `Fractional` engagements across a structured SOW lifecycle (`Lead → DiscoveryCall → ProposalSent → SowNegotiation → Active → Closed`).
- **Compounding Lifetime Value**:
  - Senior engineers increasingly alternate between W-2 roles, $120–$250/hr C2C contracts, advisory retainers, and federal SBIR R&D bids.
  - Because `hunt-domain` models both W-2 and B2B pipelines natively inside the same local-first OS, users stay subscribed across career transitions rather than churning after 60 days.

*Speaker Notes:* Every consumer job-search startup hits the same wall: high CAC and 2-month LTV because successful users cancel. HuntOS turns a one-off job search into a permanent Career & Consulting OS for senior technical builders.

---

## Slide 8 — Competitive Landscape & Positioning

**Existing tools force a trade-off between passive manual trackers and reckless cloud auto-apply bots.**

| Platform | Funding / Backing (2025–2026) | Pricing | Local-First Privacy | Fail-Closed Truth & Policy Guards | Multi-ATS Native APIs | Email + LinkedIn Loop | B2B SOW Support | On-Device LLM |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Simplify** | ~$4.35M Seed (YC W21 / Craft); 2M+ users | Free / $39.99/mo | No | No | Partial | Basic Gmail | No | No |
| **Teal** | ~$19M ($7.5M Series A Jan 2025); 2M+ users | Free / ~$29/mo | No | No | Clipper only | No | No | No |
| **Huntr** | Bootstrapped / lean profitable SaaS | Free / $40/mo | No | No | Clipper only | Manual | No | No |
| **Jobright** | ~$7.7M ($3.2M mid-2025); 520K+ users | Free / Paid Turbo | No | No | Feed/Agent | Minimal | No | No |
| **Careerflow** | Independent SaaS | Free / $24–$45/mo | No | No | Clipper only | Manual | No | No |
| **LazyApply** | Independent (PEVE Visions) | $99–$999/yr | No | No (ban risks) | Blind bot | No | No | No |
| **Sonara** | Acquired by BOLD LLC post-shutdown | ~$24/4wk or $71/yr | No | No (generic CV) | Auto-queue | Minimal | No | No |
| **HuntOS** | **Seed Stage (Open-Core Rust + SDK)** | **OSS / $29 Pro / $79 Studio** | **Yes** | **7 Hard Gates** | **Yes (7+ ATS)** | **Yes (Approval-Gated)** | **Yes** | **Yes (LiteRT / Ollama)** |

*Speaker Notes:* Simplify and Teal proved massive demand (2M+ users each at $29–$40/mo), while LazyApply and Sonara showed that blind cloud bots destroy trust and suffer fragile unit economics. HuntOS occupies the uncontested upper-right quadrant: maximum workflow depth with local-first privacy and compiler-enforced safety.

---

## Slide 9 — Market Opportunity (Bottom-Up TAM / SAM / SOM)

**Anchored in verified U.S. and global technical workforce and independent consulting fundamentals:**

- **TAM — $4.8B/yr** *(Global Technical Career-Tech & Independent Engineering CRM)*:
  - ~28M global software/IT knowledge workers (~15% annual transition rate = ~4.2M active switchers/yr × $348/yr Pro ACV ≈ **$1.46B**)
  - ~3.2M global high-earning independent software/IT consultants & fractional studios (× $948/yr Studio ACV ≈ **$3.03B**)
  - ~10,000 global universities, bootcamps, and technical career coaching cohorts (average $30K/yr B2B license ≈ **$300M**)
- **SAM — $1.1B/yr** *(U.S. & English-Speaking Technical Workforce + Independent Studios)*:
  - 4.5M+ U.S. computer occupations (~15% annual switching = ~675K active tech switchers/yr × $348 ≈ **$235M**)
  - ~800K U.S. independent software/AI/cloud consultants (subset of 5.8M U.S. $100K+ independents × $948 ≈ **$758M**)
  - ~3,500 U.S. engineering colleges, bootcamps & executive coaching practices (≈ **$105M**)
- **SOM — $64M ARR (5-Year Beachhead Target)**:
  - 75,000 Pro subscribers ($29/mo → **$26.1M ARR**)
  - 35,000 Studio / B2B Consulting subscribers ($79/mo → **$33.2M ARR**)
  - 12,000 University / Coaching seats (~$35/seat/mo avg → **$5.0M ARR**)

*Speaker Notes:* Even capturing under 6% of the U.S./English-speaking technical SAM yields a $64M+ ARR venture-scale business—without needing to monetize non-technical mass-market job boards.

---

## Slide 10 — Business Model & Unit Economics

**Open-core distribution paired with >85% software gross margins by offloading heavy inference to BYOK and on-device LiteRT:**

| Tier | Price | Target Buyer | Core Value Unlock | Est. Gross Margin |
| :--- | :--- | :--- | :--- | :---: |
| **Community (OSS)** | **$0** | Individual engineers | Local CLI, Rust core, SQLite, BYOK/LiteRT/Ollama, static GitHub Pages | N/A (Acquisition) |
| **Pro** | **$29/mo** | Active technical job seekers | Managed encrypted multi-device sync, iOS/Android interview copilot, hosted Gemini/Vertex credits, Gmail/LinkedIn bridge | **~86%** |
| **Studio (B2B)** | **$79/mo** | Independent consultants & fractional CTOs | `ContractB2B` SOW/retainer CRM, C2C & SBIR/SAM lead radar, proposal/outreach workflows | **~90%** |
| **Teams / Campuses** | **$19–$49/seat/mo** | Universities, bootcamps, coaching cohorts | Cohort analytics, anonymized zero-PII placement dashboards, verified resume quality gates | **~88%** |

- **Structural Margin Edge**: Cloud SaaS AI wrappers absorb $6–$14/user/month in hosted LLM tokens, headless browser compute, and database custody (~52%–65% gross margins). HuntOS runs Rust locally, supports on-device **LiteRT** & BYOK, and syncs encrypted static blobs—driving **>85% blended gross margins** and target **LTV/CAC > 5×** via Studio retention.

*Speaker Notes:* Local-first is not just a privacy feature—it is a massive unit-economics weapon. We do not burn VC capital running headless Chrome farms or subsidizing uncontrolled LLM token loops.

---

## Slide 11 — Go-To-Market Flywheel

**Product-led, zero-CAC distribution built directly into how engineers share job-search outcomes:**

1. **Viral "Powered by HuntOS" Zero-PII Public Dashboards**:
   - Engineers love posting anonymized job-search Sankey diagrams and velocity charts on Hacker News, Reddit (`r/cscareerquestions`, `r/ExperiencedDevs`), X, and LinkedIn.
   - HuntOS generates static, zero-PII GitHub Pages dashboards in one command—turning every user's public job-search post into a live interactive product demo.
2. **Open-Source Rust & MCP Developer Community**:
   - MIT-licensed core crates + native stdio MCP server (`hunt-mcp`) plug directly into developer workflows (Antigravity, Claude Code, Codex, local Ollama), driving bottom-up adoption among senior engineers.
3. **B2B Consulting & Coaching Partnerships**:
   - Co-distribute Studio tier through independent consulting networks, technical alumni associations, and engineering bootcamps seeking measurable placement quality over spam volume.

*Speaker Notes:* Every competitor buys expensive Google/TikTok ads to acquire churning users. HuntOS turns the most viral artifact in tech recruiting—the anonymized job-search dashboard—into an organic acquisition loop.

---

## Slide 12 — 18-Month Product & Traction Roadmap

- **Q1 (Months 1–4) — Public OSS Launch & Cross-Platform Beta**:
  - Public GitHub release of `hunt-cli`, `hunt-mcp`, and Tauri v2 Desktop (macOS/Linux/Windows).
  - One-click Zero-PII GitHub Pages dashboard publisher; target **1,500+ GitHub stars** and **1,000 active local installs**.
- **Q2 (Months 5–8) — Pro Cloud Sync & Mobile Interview Copilot**:
  - Launch **Pro ($29/mo)**: zero-knowledge WebCrypto sync across Desktop + iOS/Android Tauri mobile apps, managed Gemini/Vertex credit packs, and automated Gmail/IMAP receipt reconciliation.
  - Target **5,000 MAU** and **500+ paying Pro subscribers**.
- **Q3 (Months 9–13) — Studio Tier & Campus/Coaching Pilots**:
  - Launch **Studio ($79/mo)**: full `ContractB2B` SOW/retainer CRM, live C2C/B2B & Federal SBIR/SAM lead radar, and outbound founder-research playbooks.
  - Sign **5–10 university / bootcamp / coaching B2B pilots**.
- **Q4 (Months 14–18) — Scale & Series A Readiness**:
  - Official LinkedIn Partner API & expanded ATS ecosystem integrations; enterprise placement reporting.
  - Target **$1M+ ARR trajectory**, **>85% gross margin**, and **Series A readiness**.

*Speaker Notes:* Our milestones are sequenced to validate open-source pull first, monetize Pro + mobile sync second, and layer high-LTV Studio and Campus recurring revenue before Series A.

---

## Slide 13 — Founder-Market Fit

**Built by a systems, formal-verification, and Founding Senior Software Engineer who lives inside the problem:**

- **Deep Systems & Verification Pedigree**: Caltech B.S. in Computer Science; taught Caltech CS11 Rust, CS179 CUDA GPU Programming, and CS121 Relational Databases; administered 150TB HA Linux compute infrastructure.
- **Proven Zero-to-One Founding Execution**: Shipped production clinical AI platforms, tool-calling LLM assistants, TLA+ formal models, reproducible Nix/OpenTofu/GCP infrastructure, and Firecracker-sandboxed CI as Founding Senior SWE.
- **Hard-Core Rust & Open-Source Craft**: Authored clean-room Rust systems software—including a pure-Rust `mimalloc` allocator with Kani formal proofs, an incremental GNU-ld-compatible ELF linker, a Rust Kerberos/GSSAPI daemon with Kani wire-codec proofs, and multi-platform Leptos/WASM/Tauri applications.
- **Lived Dogfooding Edge**: Designed, shipped, and stress-tested HuntOS live across 99 companies and 181 real applications—solving the real operational edge cases that only surface at 100+ applications per day.

*Speaker Notes:* Most career-tech founders are marketers wrapping OpenAI prompts around a Kanban board. HuntOS is built by a systems and formal-verification engineer who engineered compiler-checked invariants and ran the product live at 124 applications/day.

---

## Slide 14 — The Seed Ask & Use of Funds

**Raising a $2.0M Seed Round** *(target range: $1.5M–$2.5M)* for **18–24 months of runway** to scale HuntOS from battle-tested open-core system to $1M+ ARR.

### Capital Allocation
- **55% — Engineering, Cross-Platform Mobile & Agents**: Senior Rust/Tauri mobile engineers (iOS/Android), Antigravity SDK & local LiteRT agent reliability, and ATS connector expansion.
- **25% — GTM, Open-Source Community & Partnerships**: Viral GitHub Pages dashboard launch, OSS developer relations, and university/bootcamp/consulting-network distribution.
- **15% — Security, Compliance & Partner APIs**: Independent security audit of WebCrypto vault sync, SOC 2 readiness for campus/team buyers, and official LinkedIn/email partner integrations.
- **5% — Operations & Legal**: Corporate ops, trademark/OSS governance, and developer infrastructure.

### 12-Month Seed Milestones
- **10,000+ active installs** across CLI, Desktop, and Mobile
- **1,500+ paying Pro & Studio subscribers** + **5+ Campus/Coaching B2B accounts**
- **$750K–$1M+ ARR run-rate** at **>85% gross margin** with zero cloud PII breaches

*Speaker Notes:* We are raising $2.0M to turn a proven, live-dogfooded Rust and Antigravity SDK Career OS into the default local-first standard for technical job seekers and independent engineering studios. Let's walk through the live 3-minute product demo.

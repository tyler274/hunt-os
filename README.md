<p align="center">
  <img src="assets/brand/svg/logo-wordmark.svg" alt="HuntOS — Path of the Hunt" width="380" />
</p>

<p align="center">
  <img src="assets/brand/generated/hunt-os-hero.png" alt="HuntOS Reignbow Arbiter Hero Banner" width="100%" />
</p>

# HuntOS — Reignbow Arbiter

**Precision targeting. Zero spray-and-pray. Celestial clarity.**

HuntOS is a local-first, cross-platform operating system for high-velocity technical job hunts and independent B2B engineering consulting—built in `#![forbid(unsafe_code)]` Rust with a Google Antigravity SDK (`google-antigravity`) multi-agent orchestration sidecar and zero-PII GitHub Pages static telemetry publishing. Styled around the **Reignbow Arbiter (Path of the Hunt)** visual identity, HuntOS pairs compiler-checked career invariants with dark obsidian telemetry clarity.

## Core Capabilities

- **Typed policy & dual-engine domain core (`hunt-domain`)**: Compiler-checked `RecruiterLock` exclusivity, rolling `CompanyPolicy` application caps, requisition deduplication, verified `FactGraph` claims, explicit `ApplicationStatus` transitions, and first-class W-2 (`FullTime`) + B2B Consulting (`ContractB2B`) SOW pipelines.
- **Local-first storage & WebCrypto privacy gate (`hunt-store`)**: Authoritative local SQLite storage with deterministic zero-PII validation for public telemetry snapshots and client-side WebCrypto PBKDF2-SHA256 + AES-256-GCM encrypted vault bundles.
- **Native multi-ATS engine & 1-page PDF gate (`hunt-ats`)**: Typed connectors for public ATS endpoints alongside automated 1-page US Letter resume compilation and clean `pdftotext` verification.
- **Closed-loop communications (`hunt-comms`)**: Local email receipt/2FA reconciliation and approval-gated recruiter messaging (`ReplyApprovalState`).
- **Typed MCP tool boundary (`hunt-mcp`)**: Exposes domain, store, comms, and ATS operations over stdio MCP so agent harnesses operate strictly through validated contracts.
- **Work Style Assessment trainer**: Original forced-choice practice items with polarity-aware scoring, a consistency and transitivity audit, role-fit coaching and a dashboard view, all computed in `hunt-domain` and kept in local storage.
- **CLI, demo & static publisher (`hunt-cli`)**: Local server, interactive demo mode, GitHub Pages zero-PII publisher, and encrypted vault tooling.
- **Antigravity SDK orchestrator (`orchestrator/`)**: Python sidecar built on `google-antigravity` supporting hosted Gemini (AI Studio / Vertex AI), on-device LiteRT (`LiteRTAgentConfig`), and local OpenAI-compatible servers (`LocalOpenAIAgentConfig`) with deny-by-default safety policies.
- **Single cross-platform UI (`apps/ui`, `apps/tauri`)**: Leptos + Tauri v2 frontend targeting Desktop (Linux/macOS/Windows), static WebAssembly (GitHub Pages), and Mobile (iOS/Android).

## Workspace Layout

```text
hunt-os/
├── Cargo.toml                  # Rust workspace root & strict Clippy lints
├── rust-toolchain.toml         # Pinned Rust toolchain (host + wasm32)
├── flake.nix                   # Reproducible Nix dev shell
├── assets/
│   └── brand/                  # Reignbow Arbiter brand system, SVGs & rasters
├── crates/
│   ├── hunt-domain/            # Pure WASM-safe domain models & policy invariants
│   ├── hunt-store/             # Local SQLite, zero-PII validator & WebCrypto vault
│   ├── hunt-ats/               # Typed ATS connectors & 1-page resume gate
│   ├── hunt-comms/             # Email reconciliation & approval-gated messaging
│   ├── hunt-mcp/               # Typed stdio MCP server
│   └── hunt-cli/               # CLI, local UI server, demo & static publisher
├── apps/
│   ├── ui/                     # Leptos / static web UI crate
│   └── tauri/                  # Tauri v2 Desktop & Mobile shell + app icons
├── orchestrator/               # Google Antigravity SDK Python sidecar
│   ├── pyproject.toml
│   ├── hunt_orchestrator/
│   │   ├── config.py           # Hosted/Vertex/LiteRT/LocalOpenAI + MCP + safety policies
│   │   └── runner.py           # Multi-agent role definitions & workflow runner
│   └── tests/
│       └── test_config.py      # Offline unit tests for config & safety invariants
├── docs/
│   ├── architecture.md         # System architecture, crate boundaries & invariants
│   ├── competitive-analysis.md # Market comparison matrix & differentiation
│   ├── demo-walkthrough.md     # 3-minute interactive product demo guide
│   └── vc-pitch/               # Investor presentation deck, SVG visuals & seed memo
└── scripts/
    ├── dev-check.sh            # Tiered local & CI verification gate
    └── run-demo.sh             # One-command live local product demo launcher
```

## Development & Verification

Enter the pinned Nix development shell and run the unified local verification entry point:

```sh
nix develop

scripts/dev-check.sh --tier touched      # Changed crates + scripts (default)
scripts/dev-check.sh --tier pre-commit   # Formatting, Clippy, and script checks
scripts/dev-check.sh --tier full         # Every CI gate: fmt, static UI, host + wasm32 Clippy, tests, WASM parity, Leptos UI build, board swarm scenario, Python & zero-PII
```

From outside the shell, run any of these as `nix develop .#agent --command scripts/dev-check.sh --tier full`.

### Orchestrator Setup (Python Sidecar)

Install the Python sidecar in editable mode to run live workflows with the Google Antigravity SDK:

```sh
cd orchestrator
python3 -m pip install -e ".[dev]"
```

Run the offline configuration and safety-policy unit tests without network access or API keys:

```sh
PYTHONPATH=orchestrator python3 -m unittest discover -s orchestrator/tests -v
```

Authentication modes supported by `hunt_orchestrator.config`:
- **Hosted Gemini (default)**: Set `GEMINI_API_KEY` (obtainable via Google AI Studio) or use Vertex AI (`vertex=True` with ADC `project`/`location` or Express Mode `api_key`).
- **On-device LiteRT**: Use `LiteRTLocalConfig` with a local `.litertlm` checkpoint (zero cloud credentials).
- **Local OpenAI-compatible server**: Use `LocalOpenAIConfig` for Ollama or LM Studio endpoints.

## Compile a local resume

Use `nix develop` on Linux with unprivileged user namespaces enabled. The compiler runs Tectonic offline in Bubblewrap. It needs a local package cache. On a new machine, run `tectonic --untrusted trusted-sample.tex` once with a trusted, nonpersonal sample that uses the same packages as your resume. Run this in a private working directory outside the repository.

In `hunt serve`, set `HUNT_RESUME_DIR` to an existing private directory. Open **Resumes**, choose **Open .tex**, and paste a job description. **Reorder existing bullets by match** ranks single-line `\item` entries within each simple `itemize` list. It does not add claims or verify your source facts. Review the draft and select **Compile & preview**. Only PDFs that pass the one-page Letter and text checks appear in the directory. The same draft reuses its PDF.

The CLI uses the same matcher and compiler. Choose new output paths to preserve the original files.

```sh
hunt resume tailor base.tex job.txt > draft.tex
hunt resume compile draft.tex draft.pdf
```

## Documentation & Brand Assets

- [Brand System & Asset Guide](assets/brand/README.md)
- [Architecture Specification](docs/architecture.md)
- [Competitive Analysis](docs/competitive-analysis.md)
- [Work Style Assessment Simulator](docs/work-style-assessment.md)
- [VC Pitch Deck (Markdown)](docs/vc-pitch/pitch-deck.md) · [Interactive HTML/SVG Deck](docs/vc-pitch/index.html) · [Seed Investment Memo](docs/vc-pitch/memo.md)

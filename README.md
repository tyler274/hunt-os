# HuntOS

HuntOS is a local-first, cross-platform job search operating system built in Rust with a Google Antigravity SDK (`google-antigravity`) multi-agent orchestration sidecar and zero-PII GitHub Pages static telemetry publishing.

## Core Capabilities

- **Typed policy enforcement (`hunt-domain`)**: Compiler-checked `RecruiterLock` exclusivity, rolling `CompanyPolicy` application caps, requisition deduplication, and explicit `ApplicationStatus` transitions.
- **Local-first storage & privacy gate (`hunt-store`)**: Authoritative local SQLite storage with deterministic zero-PII validation for public telemetry snapshots and client-side WebCrypto AES-GCM sync bundles.
- **Native multi-ATS engine & 1-page PDF gate (`hunt-ats`)**: Typed connectors for public ATS endpoints alongside automated 1-page resume compilation and clean ATS text verification.
- **Typed MCP tool boundary (`hunt-mcp`)**: Exposes domain, store, and ATS operations over stdio MCP so agent harnesses operate strictly through validated contracts.
- **Antigravity SDK orchestrator (`orchestrator/`)**: Python sidecar built on `google-antigravity` supporting hosted Gemini (AI Studio / Vertex AI), on-device LiteRT (`LiteRTAgentConfig`), and local OpenAI-compatible servers (`LocalOpenAIAgentConfig`) with deny-by-default safety policies.
- **Single cross-platform UI (`apps/ui`)**: Leptos + Tauri v2 frontend targeting Desktop (Linux/macOS/Windows), static WebAssembly (GitHub Pages), and Mobile (iOS/Android).

## Workspace Layout

```text
hunt-os/
├── Cargo.toml                  # Rust workspace root & strict Clippy lints
├── rust-toolchain.toml         # Pinned Rust toolchain (host + wasm32)
├── flake.nix                   # Reproducible Nix dev shell
├── crates/
│   ├── hunt-domain/            # Pure WASM-safe domain models & policy invariants
│   ├── hunt-store/             # Local SQLite boundary & zero-PII privacy validator
│   ├── hunt-ats/               # Typed ATS connectors & 1-page resume gate
│   └── hunt-mcp/               # Typed stdio MCP server
├── apps/
│   └── ui/                     # Leptos + Tauri v2 cross-platform UI crate
├── orchestrator/               # Google Antigravity SDK Python sidecar
│   ├── pyproject.toml
│   ├── hunt_orchestrator/
│   │   ├── config.py           # Hosted/Vertex/LiteRT/LocalOpenAI + MCP + safety policies
│   │   └── runner.py           # Multi-agent role definitions & workflow runner
│   └── tests/
│       └── test_config.py      # Offline unit tests for config & safety invariants
├── docs/
│   ├── architecture.md         # System architecture, crate boundaries & invariants
│   └── competitive-analysis.md # Market comparison matrix & differentiation
└── scripts/
    └── dev-check.sh            # Tiered local & CI verification gate
```

## Development & Verification

Enter the pinned Nix development shell and run the unified local verification entry point:

```sh
nix develop

scripts/dev-check.sh --tier touched      # Changed crates + scripts (default)
scripts/dev-check.sh --tier pre-commit   # Formatting, Clippy, and script checks
scripts/dev-check.sh --tier full         # Full fmt, host + wasm32 Clippy, tests, Python & zero-PII checks
```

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

## Documentation

- [Architecture Specification](docs/architecture.md)
- [Competitive Analysis](docs/competitive-analysis.md)

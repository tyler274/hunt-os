# HuntOS CI Graph & Caching Architecture

HuntOS runs a scoped, parallel GitHub Actions DAG (`.github/workflows/ci.yml`) backed by split Cargo caches, Determinate Nix Magic Cache, a cached GHCR CI runner image (`ci.Dockerfile`), and local `nektos/act` parity (`scripts/run-act-ci.sh`).

## 12-Node Parallel CI DAG

```mermaid
flowchart LR
    SCOPE["1. scope\nSelect CI scope\n(hunt ci-scope select)"]
    FAST["2. fast-gates\ncargo fmt · hunt check-pii\nbash -n"]
    PY["3. python-orchestrator\nCompile + unittest\n(if python=true)"]
    UI["4. ui-static\nNode 22 check-ui-static.mjs\n(if ui=true)"]
    DENY["5. cargo-deny\nAdvisories, licenses, bans\n(if deps=true)"]
    CLIPPY_HOST["6. rust-clippy-host\n--workspace --all-targets\n[cache: clippy-host]"]
    CLIPPY_WASM["7. rust-clippy-wasm\nhunt-domain · hunt-search · hunt-ledger\nhunt-wasm · hunt-ui\n[cache: clippy-wasm]"]
    TEST_CORE["8. rust-test-core\n9 core crates\n[cache: test-core]"]
    TEST_CLI["9. rust-test-cli-desktop\nhunt-cli + hunt-desktop + poppler\n[cache: test-cli-desktop]"]
    WASM_BUNDLE["10. wasm-bundle\nNix rebuild + clean diff\nnative/WASM parity\n(if wasm=true)"]
    NIX["11. nix-devshell\nMagic Nix Cache + flake check\n(if nix=true & !ACT)"]
    RESULT["12. result (Required Gate)\nCI result\n(hunt ci-scope result)"]

    SCOPE --> PY
    SCOPE --> UI
    SCOPE --> DENY
    SCOPE --> CLIPPY_HOST
    SCOPE --> CLIPPY_WASM
    SCOPE --> TEST_CORE
    SCOPE --> TEST_CLI
    SCOPE --> WASM_BUNDLE
    SCOPE --> NIX

    FAST --> CLIPPY_HOST
    FAST --> CLIPPY_WASM
    FAST --> TEST_CORE
    FAST --> TEST_CLI
    FAST --> WASM_BUNDLE
    FAST --> NIX

    SCOPE --> RESULT
    FAST --> RESULT
    PY --> RESULT
    UI --> RESULT
    DENY --> RESULT
    CLIPPY_HOST --> RESULT
    CLIPPY_WASM --> RESULT
    TEST_CORE --> RESULT
    TEST_CLI --> RESULT
    WASM_BUNDLE --> RESULT
    NIX --> RESULT
```

## Fail-Closed Scope Selection (`hunt ci-scope`)

`scope` inspects the PR diff (`merge-base` to `HEAD` with `--no-renames -z`) and fails closed to `full=true` on any diff failure, `push` to `main`, `merge_group`, `workflow_dispatch`, weekly `schedule`, or shared workflow/toolchain changes (`rust-toolchain.toml`, `ci.Dockerfile`, `.github/workflows/*`, `crates/hunt-cli/src/ci_scope.rs`, `scripts/dev-check.sh`):

| Changed Paths | `rust` | `wasm` | `ui` | `python` | `deps` | `nix` | `docs` | Typical Wall Time |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `apps/ui/static/*` | `false` | `false` | `true` | `false` | `false` | `false` | `false` | ~20–30s |
| `orchestrator/*` | `false` | `false` | `false` | `true` | `false` | `false` | `false` | ~20–30s |
| `docs/*`, `README.md` | `false` | `false` | `false` | `false` | `false` | `false` | `true` | ~15–20s |
| `crates/hunt-cli/*` | `true` | `false` | `false` | `false` | `false` | `false` | `false` | ~1.5–2.5m (warm) |
| `crates/hunt-domain/*`, `crates/hunt-search/*`, `crates/hunt-ledger/*`, `crates/hunt-wasm/*`, `apps/ui/src/*`, `apps/ui/static/assets/wasm/*` | `true` | `true` | `false` | `false` | `false` | `false` | `false` | ~1.5–2.5m (warm) |
| `Cargo.lock` + `deny.toml` | `true` | `true` | `false` | `false` | `true` | `false` | `false` | ~2–3m (warm) |
| `flake.nix`, `flake.lock` | `true` | `false` | `false` | `false` | `false` | `true` | `false` | ~2–3m (warm) |
| `push` (`main`), `merge_group`, `schedule`, `workflow_dispatch` | `true` | `true` | `true` | `true` | `true` | `true` | `true` | ~2.5–4m (warm) |

### Single Required Merge Gate (`CI result`)

Branch protection requires only **`CI result`** (`result`). It evaluates `CI_NEEDS` (`toJSON(needs)`) via `hunt ci-scope result`:

- Allows `skipped` **only** when `scope` intentionally set a job's controlling flag to `false` (or for `nix-devshell` when running locally under `ACT=true`).
- Fails immediately on any `failure`, `cancelled`, missing job, or unexpected `skipped`.
- Publishes a Markdown DAG summary table to `$GITHUB_STEP_SUMMARY`.

## Split Cache-Key Isolation & Warmth

Sharing one Cargo cache key across Clippy, `wasm32`, and host test jobs causes target-fingerprint churn and cache thrashing. HuntOS isolates caches by job role and warms them weekly:

- **`Swatinem/rust-cache@v2` Split `shared-key`**:
  - `fast-gates` (`fast-gates`, shared with `scope` and `result` for `hunt check-pii` and `hunt ci-scope`)
  - `clippy-host` (`rust-clippy-host`)
  - `clippy-wasm` (`rust-clippy-wasm`)
  - `test-core` (`rust-test-core`)
  - `test-cli-desktop` (`rust-test-cli-desktop`)
  - Every Rust job sets `cache-on-failure: true` and uses `clang` + `lld` (`RUSTFLAGS="-C link-arg=-fuse-ld=lld"`) to minimize link time.
- **Nix Magic Cache (`nix-devshell`)**: Uses `DeterminateSystems/nix-installer-action` + `DeterminateSystems/magic-nix-cache-action` (`use-flakehub: false`) with a `nix store info` readiness probe.
- **Weekly Cache Warm**: `.github/workflows/ci.yml` runs on `cron: '23 10 * * 1'` (Monday 10:23 UTC) so GitHub Actions cache entries stay warm across idle weeks.

## Cached GHCR Runner Image (`ci.Dockerfile` & `ci-image.yml`)

`.github/workflows/ci-image.yml` builds `ci.Dockerfile` using Docker Buildx GHA layer caching (`cache-from: type=gha`, `cache-to: type=gha,mode=max`) and publishes:

- `ghcr.io/<owner>/hunt-os-ci:latest`
- `ghcr.io/<owner>/hunt-os-ci:<hash(Cargo.lock, rust-toolchain.toml, ci.Dockerfile)>`

The image pre-installs Ubuntu 24.04 system libraries (`clang`, `lld`, `poppler-utils`, GTK/WebKit2GTK for Tauri), Node.js 22, Determinate Nix (`--init none`, flakes enabled), pinned Rust `1.99.1` (`rustfmt`, `clippy`, `wasm32-unknown-unknown`), and `cargo-deny`.

## Local Verification & `act` CI Parity

- **Fast local workspace parity** (matches CI stages without Docker):
  ```sh
  nix develop .#agent --command scripts/dev-check.sh --tier touched   # changed crates + static UI gate if UI changed + Python + Zero-PII
  nix develop .#agent --command scripts/dev-check.sh --tier full      # every CI gate: fmt, static UI, host/wasm32 Clippy, workspace tests, WASM parity, Leptos UI build, board swarm scenario
  ```
  The static UI gate (`scripts/check-ui-static.mjs`) checks app.js syntax, strict CSP, DOM IDs, and innerHTML, and runs in the same dev shell. The checkout scan is `hunt check-pii` (`fast-gates` and the `zero-pii` stage of `scripts/dev-check.sh`).
- **Local GitHub Actions execution via `nektos/act`**:
  ```sh
  # Build the cached runner image once locally (mapped by .actrc):
  scripts/run-act-ci.sh --build-image

  # Run any single DAG job in seconds:
  scripts/run-act-ci.sh --job fast-gates
  scripts/run-act-ci.sh --job ui-static
  scripts/run-act-ci.sh --job python-orchestrator
  scripts/run-act-ci.sh --job rust-clippy-wasm

  # Run the full local workflow DAG:
  scripts/run-act-ci.sh --all
  ```
- Workflow YAML intentionally never sets an empty `env: ACT: ''` variable so Determinate Nix uses systemd cleanly on hosted GitHub runners while `nektos/act` sets `ACT=true` automatically on local runs.

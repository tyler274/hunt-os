# HuntOS Cross-Platform Packaging (Tauri v2, Desktop IPC Host & GitHub Pages)

`apps/tauri/` houses both the Tauri v2 packaging configuration (`tauri.conf.json`) and the native Rust desktop IPC host crate (`apps/tauri/src-tauri/`, package `hunt-desktop`). The same zero-dependency static frontend (`apps/ui/static`) powers Desktop (Linux, macOS, Windows), Mobile (iOS, Android), and GitHub Pages.

## Native Desktop IPC Host (`apps/tauri/src-tauri/` — `hunt-desktop`)

`hunt-desktop` is a `#![forbid(unsafe_code)]`, headless-buildable Rust workspace crate that owns the local SQLite database handle, typed Tauri v2–compatible IPC command routing (`HuntDesktopHost`), and supervised local sidecar lifecycle management (`SidecarSupervisor`). Because it carries no WebKitGTK or native GUI library build dependencies by default, it compiles and tests quickly in headless Linux CI.

### Typed IPC Commands (`IpcRequest` / `IpcResponse<T>`)

| Command | Payload | Behavior & Safety Invariant |
| --- | --- | --- |
| `get_stats` | `{ daily_goal?, campaign_name?, updated_at? }` | Computes `PipelineStats` directly from local SQLite. |
| `list_opportunities` | `{ company_slug?, status?, track?, limit? }` | Returns filtered W-2 and B2B consulting `Opportunity` records. |
| `list_contracts` | *(none)* | Lists `OpportunityKind::ContractB2B` engagements (billing entity, rate range, engagement model, SOW stage). |
| `list_threads` | *(none)* | Lists unified Email + LinkedIn InMail/Chat `RecruiterThread`s and approval states. |
| `get_interview_pack` | `{ opportunity_id }` | Returns the persisted resume-bound `InterviewPack` and rendered Markdown study brief. |
| `check_policy` | `{ company_slug, opportunity_id }` | Evaluates `CompanyPolicy` rolling caps, duplicates, and active `RecruiterLock`s (`RECRUITER_LOCK` / `POLICY_CAP_EXCEEDED`). |
| `approve_reply` | `{ thread_id, message_id?, approved_at }` | Transitions a persisted `Draft` reply into `Approved`; rejects invalid transitions and never auto-sends. |
| `publish_pages` | `{ out_dir, ui_dir?, encrypt_passphrase_env?, ... }` | Enforces fail-closed zero-PII validation before writing `data/applications.json`, `data/stats.json`, static UI assets, and optional env-backed WebCrypto AES-256-GCM `data/encrypted-vault.json`. |
| `sidecar_status` | *(none)* | Returns live `SidecarStatusSnapshot` including buffered NDJSON telemetry and safety-pause counts. |
| `start_sidecar` | `{ spec }` | Launches an allowlisted local `hunt-mcp` or `orchestrator/` Python sidecar process. |
| `stop_sidecar` | *(none)* | Closes stdin for graceful EOF shutdown, then kills and reaps the child process cleanly. |
| `list_browser_scripts` | *(none)* | Returns the locked attention-mask script, including whether the user left it on, plus saved user scripts. |
| `upsert_browser_script` | `{ id?, name, language, source, enabled?, match_pattern? }` | Parses JS or type-strips TS, then stores the original source. |
| `delete_browser_script` | `{ id }` | Deletes a user script. The built-in id is rejected. |
| `navigate_browser` | `{ url }` | Accepts only http(s). Headless sessions return `INVALID_ARGUMENT` because injection runs in `--ui`. |

### Supervised Sidecar Lifecycle (`SidecarSupervisor`)

- **Allowlisted Executables Only**: Accepts strictly `hunt-mcp` (`SidecarKind::HuntMcp`) or Python/orchestrator entrypoints (`SidecarKind::AntigravityOrchestrator`); rejects arbitrary shell interpreters (`sh`, `bash`, `cmd.exe`, `powershell`) and inline `python -c` execution.
- **Bounded NDJSON Telemetry**: Streams child stdout/stderr lines into a bounded ring buffer (`DEFAULT_TELEMETRY_CAPACITY = 256`), parses NDJSON events, and highlights `safety_pause` / `pause_reason` signals.
- **Zero Orphaned Processes**: `stop()` and `Drop` both close child stdin, wait briefly for graceful exit, kill if needed, reap the child PID, and join reader threads.

### Embedded Debug Browser

`hunt-desktop --ui` (Cargo feature `webview`) boots this Tauri v2 shell. The Browser tab in `apps/ui/static` places a child wry webview over the page viewport and injects a document-start script:

- The built-in attention mask is on for every http(s) URL until the user turns it off. It forces `document.visibilityState` to `visible`, `document.hidden` to `false`, and `document.hasFocus()` to true, and stops `visibilitychange`, `blur`, `focus`, `mouseleave`, `mouseout`, `pointerleave`, `pointerout`, and `pagehide` in the capture phase. Saving the reserved id stores that on/off flag and the canonical script.
- The Browser tab can select an allowlisted user agent (`default`, `chrome-linux`, `firefox-linux`, `safari-mac`). An unknown id is rejected. The choice is part of the child webview signature, so a change recreates the page.
- User scripts are stored in local SQLite (`browser_scripts`), edited from the Browser tab or `hunt serve`, and matched with a glob (`*` by default). TypeScript is type-stripped with oxc. Parse failures are rejected on save. A matching script is appended as statements in the document-start bundle, so a page that forbids `eval` still runs it.
- The child webview is outside the shell CSP, has no Tauri capability, and is recreated when the URL or enabled script set changes because wry fixes initialization scripts at creation.
- Headless IPC and `hunt serve` can list, save, and delete scripts. `navigate_browser` returns `INVALID_ARGUMENT` when no desktop webview is attached.

The Nix `desktop` shell supplies WebKitGTK, glib-networking, the CA bundle, and the GStreamer plugins WebKit loads for media. Compile in the default dev shell. The desktop shell's link line overflows `collect2`, so take only its `PKG_CONFIG_PATH` when compiling, then run the binary with the desktop shell's runtime:

```sh
PKG_CONFIG_PATH="$(nix develop .#desktop --command printenv PKG_CONFIG_PATH)" \
  nix develop --command cargo build -p hunt-desktop --features webview
nix develop .#desktop --command ./target/debug/hunt-desktop \
  --db ~/.local/share/huntos/hunt.db --ui
```

### Headless IPC Harness Commands

```sh
# Verify local SQLite schema and desktop host startup
cargo run -q -p hunt-desktop -- --db ~/.local/share/huntos/hunt.db --healthcheck

# Run newline-delimited JSON IPC over stdin/stdout
cargo run -q -p hunt-desktop -- --db ~/.local/share/huntos/hunt.db --stdio-ipc
```

## Target Build Commands

### 1. Desktop (Linux, macOS, Windows)

Requires the Rust toolchain (`nix develop`) and the Tauri v2 CLI (`cargo install tauri-cli --version "^2"`):

```sh
# Local development window
cargo tauri dev --config apps/tauri/tauri.conf.json

# Production desktop installer / binary bundle
cargo tauri build --config apps/tauri/tauri.conf.json
```

### 2. Static Web / GitHub Pages & Local Live Loopback

Generate a complete, privacy-gated GitHub Pages directory (including `index.html`, `styles.css`, `app.js`, `data/applications.json`, and `data/stats.json`), or launch the live loopback server (`127.0.0.1:8787`):

```sh
# Live local SQLite UI + JSON API server (loopback only)
hunt serve --db ~/.local/share/huntos/hunt.db --ui-dir apps/ui/static --port 8787

# Public zero-PII telemetry site
hunt publish-pages \
  --db ~/.local/share/huntos/hunt.db \
  --out ./docs \
  --ui-dir apps/ui/static

# Optional: include a client-side WebCrypto AES-256-GCM encrypted sync vault
HUNT_VAULT_KEY="..." hunt publish-pages \
  --db ~/.local/share/huntos/hunt.db \
  --out ./docs \
  --ui-dir apps/ui/static \
  --encrypt-passphrase-env HUNT_VAULT_KEY
```

### 3. iOS (Tauri v2 Mobile)

Requires **macOS** with **Xcode**, Xcode Command Line Tools, and Apple Rust mobile targets (`aarch64-apple-ios`, `aarch64-apple-ios-sim`):

```sh
cargo tauri ios init --config apps/tauri/tauri.conf.json
cargo tauri ios build --config apps/tauri/tauri.conf.json
```

### 4. Android (Tauri v2 Mobile)

Requires **Android SDK**, **Android NDK**, `JAVA_HOME` (JDK 17+), and Rust Android targets (`aarch64-linux-android`, `armv7-linux-androideabi`, `x86_64-linux-android`):

```sh
cargo tauri android init --config apps/tauri/tauri.conf.json
cargo tauri android build --config apps/tauri/tauri.conf.json
```

## Security & Privacy Defaults

- **Strict CSP**: `apps/tauri/tauri.conf.json` restricts scripts, styles, and connections to `'self'` with zero external CDN dependencies.
- **Zero-PII Public Hosting**: Public telemetry mode serves only privacy-validated JSON; private notes, recruiter threads, and interview prep packs live solely inside `data/encrypted-vault.json` and decrypt in browser memory via WebCrypto (`PBKDF2-SHA256` + `AES-256-GCM`).

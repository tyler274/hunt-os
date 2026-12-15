# HuntOS Cross-Platform Packaging (Tauri v2 & GitHub Pages)

`apps/tauri/tauri.conf.json` configures Tauri v2 to package the zero-dependency static frontend (`apps/ui/static`) across Desktop, iOS, and Android while the exact same static bundle deploys directly to GitHub Pages.

## Target Build Commands

### 1. Desktop (Linux, macOS, Windows)

Requires the Rust toolchain (`nix develop`) and the Tauri v2 CLI (`cargo install tauri-cli --version "^2"`):

```sh
# Local development window
cargo tauri dev --config apps/tauri/tauri.conf.json

# Production desktop installer / binary bundle
cargo tauri build --config apps/tauri/tauri.conf.json
```

### 2. Static Web / GitHub Pages

Generate a complete, privacy-gated GitHub Pages directory (including `index.html`, `styles.css`, `app.js`, `data/applications.json`, and `data/stats.json`):

```sh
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

Preview locally:

```sh
python3 -m http.server -d ./docs 8080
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

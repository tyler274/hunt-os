# HuntOS Brand System — Lan, the Reignbow Arbiter (Path of the Hunt)

HuntOS is styled around an original celestial precision-hunting visual identity inspired by **Lan, the Reignbow Arbiter (Aeon of the Hunt)**: disciplined ballistic clarity, zero spray-and-pray noise, and fail-closed verification across every target.

## Visual Philosophy

- **Precision Targeting**: Every arrow (application, tailored resume, or B2B SOW proposal) is aimed, verified against a canonical Fact Graph, and policy-checked before release.
- **Celestial Clarity**: High-contrast dark obsidian surfaces keep dense pipeline telemetry, ATS status, and security verdicts legible without visual clutter.
- **Prismatic Verification**: A restrained rainbow light-arc accent (`#38e8ff -> #818cf8 -> #e879f9 -> #f5c451`) marks verified telemetry boundaries, active navigation, and encrypted zero-PII proofs.

## Color Palette

| Token | Hex / Value | Role |
| :--- | :--- | :--- |
| **Obsidian Void** | `#070b14` | Primary canvas & viewport backdrop |
| **Midnight Slate** | `#0e1528` | Elevated cards, stage containers, and panels |
| **Deep Indigo Surface** | `#141f38` | Secondary interactive surfaces and badges |
| **Hairline Border** | `#233356` | Subtle structural card & table dividers |
| **Celestial Gold** | `#f5c451` | Primary brand mark, bow geometry, and high-signal accents |
| **Burnished Gold** | `#d99b26` | Secondary metallic bevels and borders |
| **Lux-Arrow Cyan** | `#38e8ff` | Trajectory highlights, telemetry metrics, and active indicators |
| **Stellar Cyan** | `#7df9ff` | Luminous arrowhead highlights and focus rings |
| **Prismatic Light-Arc** | `linear-gradient(90deg, #38e8ff, #818cf8, #e879f9, #f5c451)` | Top progress rail, header hairline, and verified highlight accents |
| **Verified Emerald** | `#10b981` | Passing safety gates, zero-PII verification, and active interviews |
| **Fail-Closed Rose** | `#fb7185` | Blocked policy verdicts (`RecruiterLock`, `RollingCap`, PII rejection) |
| **Primary Ink** | `#f8fafc` | Headings and high-emphasis data values |
| **Secondary Ink** | `#cbd5e1` | Body copy and table text |
| **Muted Telemetry** | `#94a3b8` | Labels, captions, and monospace metadata |

## Typography & Geometric Motifs

- **Typography**: Zero external font CDNs (strict `font-src 'self'` CSP). Uses crisp native geometric system sans (`ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif`) paired with technical monospace (`ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace`) for Req IDs, policy verdicts, SHA-256 hashes, and metrics.
- **Motifs**:
  - **Symmetrical Recurve Bow & Lux-Arrow**: Precision targeting and upward execution velocity (`logo-mark.svg`, `favicon.svg`, `crest.svg`).
  - **Ballistic Arc & Celestial Crosshair**: Telemetry clarity across multi-ATS pipelines (`hero-banner.svg`, `hunt-os-hero.png`).
  - **Faceted Hexagonal Vault Shield**: Local-first WebCrypto PBKDF2-SHA256 + AES-256-GCM protection (`vault-shield.svg`, `hunt-os-vault.png`).

## Asset Inventory

### Canonical Vector Sources (`assets/brand/svg/`)
| File | ViewBox | Usage |
| :--- | :--- | :--- |
| `logo-mark.svg` | `0 0 512 512` | Primary app mark (gold recurve bow + cyan lux-arrow + prismatic arc on obsidian badge) |
| `favicon.svg` | `0 0 64 64` | High-contrast simplified bow + lux-arrow mark for browser tabs (16px/32px) |
| `crest.svg` | `0 0 512 512` | Transparent-ready symmetrical gold bow-limbs & arrowhead monogram with thin prism halo |
| `logo-wordmark.svg` | `0 0 420 96` | Horizontal lockup (`logo-mark` + `HuntOS` + prismatic underline + `PATH OF THE HUNT`) |
| `hero-banner.svg` | `0 0 1600 900` | 16:9 dark cosmic observatory trajectory & crosshair banner |
| `vault-shield.svg` | `0 0 512 512` | Faceted obsidian-and-gold crystalline shield with iridescent prism bevels for WebCrypto Vault |

### Master Generated Rasters (`assets/brand/generated/`)
- `hunt-os-icon.png` — Master high-resolution square app icon artwork
- `hunt-os-hero.png` — Master 16:9 cosmic Reignbow Arbiter hero composition
- `hunt-os-vault.png` — Master crystalline WebCrypto vault shield illustration
- `hunt-os-crest.png` — Master transparent/dark emblem crest render

### Desktop & Mobile App Icons (`apps/tauri/icons/`)
- `32x32.png`, `128x128.png`, `128x128@2x.png`, `512x512.png`, `icon.png`, `icon.ico`

### Web & Pitch Deck Mirrors
- `apps/ui/static/assets/brand/` — Mirrors all 6 SVGs plus web-optimized `hunt-os-icon.png`, `hunt-os-hero.jpg`, `hunt-os-vault.png`, and `hunt-os-crest.png` served directly by `hunt-cli` and exported into GitHub Pages bundles.
- `docs/vc-pitch/assets/brand/` — Mirrors all 6 SVGs plus web-optimized `hunt-os-icon.png`, `hunt-os-hero.jpg`, `hunt-os-vault.png`, and `hunt-os-crest.png` for the offline-capable Investor Presentation Deck.

## Originality & Usage Rules

- **100% Original Assets**: All vectors and rasters are original geometric brand artwork inspired by celestial archery and the Path of the Hunt theme. Never embed third-party game logos, copyrighted character art, or external CDN links inside brand assets.
- **Strict CSP & Offline Safety**: Every SVG is self-contained (zero external `<image href="https://...">`, zero `@import` fonts, zero inline scripts) so all web, Tauri, and GitHub Pages builds remain strict-CSP compliant (`default-src 'self'`).
- **Dark-First Contrast**: Always pair `hunt-os-hero.jpg` / `hunt-os-hero.png` backgrounds with a dark obsidian scrim (`rgba(7, 11, 20, 0.72)` or darker) behind body text to preserve readability.

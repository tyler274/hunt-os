#!/usr/bin/env node
/**
 * HuntOS Static UI CI Gate (zero external npm dependencies — runs on built-in Node 22).
 *
 * Verifies:
 *   1. `node --check apps/ui/static/app.js` syntax validity.
 *   2. Strict Content-Security-Policy in `apps/ui/static/index.html` (`default-src 'self'`; `script-src` limited
 *      to `'self'` plus `'wasm-unsafe-eval'` for the same-origin Rust WASM engine).
 *   3. Zero inline `<script>` blocks and zero inline `on*=` event handlers in `index.html`.
 *   4. Zero external CDN URLs across `index.html`, `styles.css`, and `app.js`.
 *   5. Every `$('id')` lookup in `app.js` resolves to an `id="..."` attribute in `index.html`.
 *   6. Zero new `innerHTML` usage in `app.js` (ratcheted ceiling over existing legacy SVG/vault templates,
 *      or strict zero via `--strict-innerhtml`).
 *   7. Zero real personal emails or US phone numbers in static UI assets.
 *
 * Usage:
 *   node scripts/check-ui-static.mjs [--root <repo-root>] [--strict-innerhtml]
 */

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const LEGACY_INNERHTML_FUNCTIONS = new Set([
  'showTooltip',
  'showDemoResult',
  'loadData',
  'renderUnlockedVault',
  'renderHeaderAndKpis',
  'renderVelocityChart',
  'renderFunnelChart',
  'renderStackedBarChart',
  'populateDropdowns',
  'renderContracts',
]);
const LEGACY_INNERHTML_CEILING = 20;

const EXTERNAL_CDN_PATTERNS = [
  /https?:\/\/[^\s"'`<>]*(?:cdn\.jsdelivr\.net|unpkg\.com|cdnjs\.cloudflare\.com|fonts\.googleapis\.com|fonts\.gstatic\.com|esm\.sh|skypack\.dev|ajax\.googleapis\.com|maxcdn\.bootstrapcdn\.com|stackpath\.bootstrapcdn\.com|code\.jquery\.com)/gi,
];

const EMAIL_RE =
  /\b[A-Za-z0-9._%+-]+@(?!example\.(?:com|org|net|test|invalid)\b|(?:2x|3x)\.(?:png|jpg|jpeg|webp)\b)[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b/g;
const PHONE_RE =
  /(?:\+?1[-.\s])?\((?!555\))\d{3}\)[-.\s]?\d{3}[-.\s]\d{4}|\b(?:\+1[-.\s])?(?!555[-.\s])\d{3}[-.\s]\d{3}[-.\s]\d{4}\b/g;

function parseArgs(argv) {
  let root = '';
  let strictInnerHtml = false;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--root' && argv[i + 1]) {
      root = argv[i + 1];
      i += 1;
    } else if (arg.startsWith('--root=')) {
      root = arg.slice('--root='.length);
    } else if (arg === '--strict-innerhtml') {
      strictInnerHtml = true;
    } else if (arg === '-h' || arg === '--help') {
      console.log('Usage: node scripts/check-ui-static.mjs [--root <repo-root>] [--strict-innerhtml]');
      process.exit(0);
    }
  }
  if (!root) {
    const scriptDir = path.dirname(fileURLToPath(import.meta.url));
    const candidateFromScript = path.resolve(scriptDir, '..');
    if (fs.existsSync(path.join(candidateFromScript, 'apps/ui/static/index.html'))) {
      root = candidateFromScript;
    } else {
      root = process.cwd();
    }
  }
  return { root: path.resolve(root), strictInnerHtml };
}

function findEnclosingFunction(lines, lineIdx) {
  for (let i = lineIdx; i >= 0; i -= 1) {
    const m = lines[i].match(/^\s*(?:async\s+)?function\s+([A-Za-z0-9_$]+)\s*\(/);
    if (m) return m[1];
  }
  return '<top-level>';
}

function main() {
  const { root, strictInnerHtml } = parseArgs(process.argv.slice(2));
  const staticDir = path.join(root, 'apps/ui/static');
  const htmlPath = path.join(staticDir, 'index.html');
  const cssPath = path.join(staticDir, 'styles.css');
  const jsPath = path.join(staticDir, 'app.js');

  const errors = [];

  const wasmGluePath = path.join(staticDir, 'assets/wasm/hunt_wasm.js');
  const wasmBinPath = path.join(staticDir, 'assets/wasm/hunt_wasm_bg.wasm');
  for (const p of [htmlPath, cssPath, jsPath, wasmGluePath, wasmBinPath]) {
    if (!fs.existsSync(p)) {
      console.error(`FAIL: required static UI file missing: ${p}`);
      process.exit(1);
    }
  }

  // 1. Node syntax check on app.js
  try {
    execFileSync(process.execPath, ['--check', jsPath], { stdio: 'pipe' });
  } catch (err) {
    errors.push(`node --check failed for apps/ui/static/app.js:\n${err.stderr?.toString() || err.message}`);
  }

  const html = fs.readFileSync(htmlPath, 'utf8');
  const css = fs.readFileSync(cssPath, 'utf8');
  const js = fs.readFileSync(jsPath, 'utf8');

  // 2. Strict CSP verification
  const cspMatch = html.match(
    /<meta\s+http-equiv=(?:"Content-Security-Policy"|'Content-Security-Policy')\s+content=(?:"([^"]+)"|'([^']+)')/i
  );
  if (!cspMatch) {
    errors.push('Missing Content-Security-Policy <meta> tag in apps/ui/static/index.html');
  } else {
    const csp = cspMatch[1] || cspMatch[2] || '';
    if (!csp.includes("default-src 'self'")) errors.push("CSP missing `default-src 'self'`");
    if (!csp.includes("script-src 'self'")) errors.push("CSP missing `script-src 'self'`");
    const scriptSrc = csp.split(';').map((d) => d.trim()).find((d) => d.split(/\s+/)[0] === 'script-src') || '';
    const scriptSources = scriptSrc.split(/\s+/).slice(1);
    // 'wasm-unsafe-eval' only permits WebAssembly compilation of same-origin modules; it does not
    // enable eval()/new Function(). Everything else must stay 'self'.
    const allowedScriptSources = new Set(["'self'", "'wasm-unsafe-eval'"]);
    const disallowed = scriptSources.filter((src) => !allowedScriptSources.has(src));
    if (disallowed.length > 0) {
      errors.push(`CSP script-src allows only 'self' and 'wasm-unsafe-eval' (found ${disallowed.join(' ')})`);
    }
    for (const name of ['frame-src', 'object-src']) {
      const directives = csp.split(';').map((d) => d.trim()).filter((d) => d.split(/\s+/)[0] === name);
      if (directives.length !== 1 || directives[0] !== `${name} 'self'`) {
        errors.push(`CSP must restrict ${name} to 'self' for PDF preview`);
      }
    }
    if (!csp.includes("base-uri 'self'")) errors.push("CSP missing `base-uri 'self'`");
  }

  // 3. Zero inline <script> tags and zero inline on*= event handlers in index.html
  const inlineScripts = [...html.matchAll(/<script(?![^>]*\bsrc=)[^>]*>/gi)];
  if (inlineScripts.length > 0) {
    errors.push(`Found ${inlineScripts.length} inline <script> block(s) in index.html (must be 0)`);
  }
  const inlineHandlers = [...html.matchAll(/\son[a-z]+\s*=/gi)];
  if (inlineHandlers.length > 0) {
    errors.push(`Found ${inlineHandlers.length} inline on*= event handler(s) in index.html (must be 0)`);
  }

  // 4. Zero external CDN URLs across index.html, styles.css, app.js
  for (const [label, content] of [
    ['index.html', html],
    ['styles.css', css],
    ['app.js', js],
  ]) {
    for (const pat of EXTERNAL_CDN_PATTERNS) {
      const hits = content.match(pat);
      if (hits && hits.length > 0) {
        errors.push(`External CDN URL(s) in ${label}: ${hits.join(', ')}`);
      }
    }
  }

  // 5. Every $('id') lookup in app.js exists in index.html
  const htmlIds = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]));
  const jsRefs = [...new Set([...js.matchAll(/\$\(\s*['"]([A-Za-z0-9_-]+)['"]\s*\)/g)].map((m) => m[1]))];
  const missingIds = jsRefs.filter((id) => !htmlIds.has(id));
  if (missingIds.length > 0) {
    errors.push(`DOM ID(s) referenced via $('...') in app.js missing from index.html: ${missingIds.join(', ')}`);
  }

  // 6. innerHTML guard in app.js
  const jsLines = js.split(/\r?\n/);
  const innerHtmlHits = [];
  for (let i = 0; i < jsLines.length; i += 1) {
    if (/\.innerHTML\b/.test(jsLines[i])) {
      innerHtmlHits.push({
        line: i + 1,
        fn: findEnclosingFunction(jsLines, i),
      });
    }
  }
  if (strictInnerHtml) {
    if (innerHtmlHits.length > 0) {
      errors.push(
        `Strict innerHTML check failed: ${innerHtmlHits.length} usage(s) in app.js (${innerHtmlHits
          .map((h) => `${h.fn}:${h.line}`)
          .join(', ')})`
      );
    }
  } else {
    const disallowed = innerHtmlHits.filter((h) => !LEGACY_INNERHTML_FUNCTIONS.has(h.fn));
    if (disallowed.length > 0) {
      errors.push(
        `New/interactive innerHTML usage forbidden in app.js: ${disallowed
          .map((h) => `${h.fn}:${h.line}`)
          .join(', ')}`
      );
    }
    if (innerHtmlHits.length > LEGACY_INNERHTML_CEILING) {
      errors.push(
        `innerHTML count (${innerHtmlHits.length}) exceeded legacy ratcheting ceiling (${LEGACY_INNERHTML_CEILING})`
      );
    }
  }

  // 7. Zero PII scan in static UI files
  for (const [label, content] of [
    ['index.html', html],
    ['styles.css', css],
    ['app.js', js],
  ]) {
    const emails = content.match(EMAIL_RE) || [];
    const phones = content.match(PHONE_RE) || [];
    if (emails.length > 0) errors.push(`Potential email PII in ${label}: ${emails.join(', ')}`);
    if (phones.length > 0) errors.push(`Potential phone PII in ${label}: ${phones.join(', ')}`);
  }

  if (errors.length > 0) {
    console.error('HuntOS Static UI check FAILED:');
    for (const e of errors) {
      console.error(`  - ${e}`);
    }
    process.exit(1);
  }

  console.log(
    [
      'NODE_CHECK_OK',
      'CSP_OK',
      'INLINE_SCRIPTS_OK (0)',
      'INLINE_HANDLERS_OK (0)',
      'EXTERNAL_CDN_OK (0)',
      `DOM_IDS_OK (${jsRefs.length} refs / ${htmlIds.size} HTML IDs)`,
      `INNERHTML_GUARD_OK (0 new/interactive; ${innerHtmlHits.length}/${LEGACY_INNERHTML_CEILING} legacy SVG/vault)`,
      'ZERO_PII_OK',
    ].join(' | ')
  );
}

main();

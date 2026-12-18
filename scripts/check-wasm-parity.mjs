#!/usr/bin/env node
/**
 * Runs the shipped `apps/ui/static/assets/wasm` module on the demo ledger fixture and requires
 * identical output to the native golden file pinned by `cargo test -p hunt-ledger --test parity`.
 * CI separately rebuilds the bundle with `scripts/build-wasm.sh` and requires a clean diff, so the
 * committed bytes are the bytes this script tests.
 *
 * Usage: node scripts/check-wasm-parity.mjs [--bench]
 */

import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const wasmDir = path.join(root, 'apps/ui/static/assets/wasm');
const fixtureDir = path.join(root, 'crates/hunt-ledger/tests/fixtures');

const glue = await import(pathToFileURL(path.join(wasmDir, 'hunt_wasm.js')).href);
glue.initSync({ module: fs.readFileSync(path.join(wasmDir, 'hunt_wasm_bg.wasm')) });

const ledgerJson = fs.readFileSync(path.join(fixtureDir, 'demo-ledger.json'), 'utf8');
const goldenDoc = JSON.parse(fs.readFileSync(path.join(fixtureDir, 'demo-expected.json'), 'utf8'));
const loadCases = (file) => JSON.parse(fs.readFileSync(path.join(fixtureDir, file), 'utf8'));
const viewCases = loadCases('view-queries.json');
const applyQueueCases = loadCases('apply-queue-cases.json');

const engine = new glue.LedgerEngine(ledgerJson);
const search = {};
for (const query of goldenDoc.queries) {
  search[query] = JSON.parse(engine.searchJson(query, goldenDoc.limit));
}
// Invalid queries must throw the same typed error natively and in WASM, never a partial result.
const outcome = (run) => {
  try {
    return { ok: JSON.parse(run()) };
  } catch (err) {
    return { error: err.message };
  }
};
const runCases = (cases, run) => {
  const out = {};
  for (const { name, query } of cases.valid) out[name] = outcome(() => run(JSON.stringify(query)));
  for (const { name, raw } of cases.invalid) out[name] = outcome(() => run(raw));
  return out;
};
const views = runCases(viewCases, (raw) => engine.viewJson(raw));
const applyQueue = runCases(applyQueueCases, (raw) => engine.applyQueueJson(raw, goldenDoc.today));
const actual = {
  queries: goldenDoc.queries,
  limit: goldenDoc.limit,
  today: goldenDoc.today,
  stats: JSON.parse(engine.statsJson(goldenDoc.today)),
  dashboardStats: JSON.parse(engine.dashboardStatsJson(goldenDoc.today)),
  charts: JSON.parse(engine.chartsJson(goldenDoc.today)),
  views,
  applyQueue,
  search,
};

// Compare parsed values with sorted keys. JSON.parse maps each serde_json f64 to the identical
// IEEE-754 double (both sides print shortest round-trip decimals), so any score difference in
// the canonical text is a real numeric difference, not formatting.
const canonical = (value) => {
  if (Array.isArray(value)) return value.map(canonical);
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.keys(value).sort().map((k) => [k, canonical(value[k])]));
  }
  return value;
};
const actualText = JSON.stringify(canonical(actual), null, 2);
const goldenText = JSON.stringify(canonical(goldenDoc), null, 2);

let failed = false;
const required = [
  'pipeline_stats',
  'opportunity_search',
  'ledger_view',
  'dashboard_charts',
  'apply_queue_ranking',
];
const info = JSON.parse(glue.engineInfo());
const missing = required.filter((cap) => !info.capabilities.includes(cap));
if (missing.length) {
  console.error(`FAIL: engineInfo() is missing capabilities: ${missing.join(', ')}`);
  failed = true;
}
if (actualText !== goldenText) {
  const a = actualText.split('\n');
  const g = goldenText.split('\n');
  const idx = a.findIndex((line, i) => line !== g[i]);
  console.error(`FAIL: WASM output differs from native golden at line ${idx + 1}`);
  console.error(`  native: ${g[idx]}`);
  console.error(`  wasm:   ${a[idx]}`);
  failed = true;
}

console.log(`hunt-wasm ${info.version} capabilities=${info.capabilities.join(',')}`);

if (process.argv.includes('--bench')) {
  const iterations = 200;
  const time = (label, fn) => {
    fn();
    const t0 = performance.now();
    for (let i = 0; i < iterations; i += 1) fn();
    console.log(`bench ${label}: ${((performance.now() - t0) / iterations).toFixed(3)} ms/op`);
  };
  time('LedgerEngine::new (parse + index)', () => new glue.LedgerEngine(ledgerJson).free());
  time('statsJson', () => engine.statsJson(goldenDoc.today));
  time('dashboardStatsJson', () => engine.dashboardStatsJson(goldenDoc.today));
  time("searchJson('gpu compiler')", () => engine.searchJson('gpu compiler', 20));
  time('chartsJson', () => engine.chartsJson(goldenDoc.today));
  const defaultView = JSON.stringify(viewCases.valid[0].query);
  time('viewJson(default)', () => engine.viewJson(defaultView));
  const mixedQueue = JSON.stringify(applyQueueCases.valid[1].query);
  time('applyQueueJson(mixed)', () => engine.applyQueueJson(mixedQueue, goldenDoc.today));
}

engine.free();

if (failed) process.exit(1);
console.log(
  `OK: WASM stats, dashboard stats, charts, ${Object.keys(views).length} ledger views, ${Object.keys(applyQueue).length} apply queues, and ${goldenDoc.queries.length} search queries match the native golden exactly`
);

// Regression mode: screenshot every manifest state on a baseline and a
// candidate Pomb and count the pixels that differ. The two sides run apart, so
// the baseline shots can be kept and reused by later candidates.
//
//   PW_NODE_MODULES=<dir with playwright 1.63> node regress.mjs \
//       --baseline BASE_STATE.json --out DIR [--manifest manifest.json] [--only id,id]
//   PW_NODE_MODULES=<dir with playwright 1.63> node regress.mjs \
//       --candidate CAND_STATE.json --baseline-dir DIR --out DIR \
//       [--manifest manifest.json] [--only id,id] [--expect id,id] [--max-diff N] [--fuzz 1%]
//
// Start each server with dev shots startserver, so both have the same seed and
// frozen clock. The baseline side writes DIR/shots/<id>.png and DIR/baseline.json
// (the Chromium version, the entry ids and any entry that failed to replay) and
// exits 1 when an entry failed. The candidate side reads those shots from the
// folder --baseline-dir names and refuses them before it replays anything when
// their entry ids differ from the manifest's or another Chromium made them. It
// writes DIR/candidate/<id>.png, DIR/baseline/<id>.png, DIR/diff/<id>.png
// (differing pixels in red) and DIR/report.json, and exits 1 when any entry
// differs by more than --max-diff pixels (default 0) or fails to replay. An
// entry that --expect lists by its exact id must differ or change size instead,
// and fails the run when it comes back the same, skipped or in error. The
// report marks it expected and the output ends with an expected: line. An id
// that names no entry or that --only leaves out exits 2 before a browser
// starts. No golden data is used.
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import {
  baselineChromiumProblem,
  baselineEntryProblem,
  entryFails,
  expectedLines,
  expectProblem,
  loadManifest,
  loadPlaywright,
  onlyFilter,
  playEntry,
  readJson,
  reportSummary,
  selectionLines,
} from './lib.mjs';

const args = Object.fromEntries(
  process.argv.slice(2).reduce((a, v, i, all) => (v.startsWith('--') ? [...a, [v.slice(2), all[i + 1]]] : a), []),
);
const here = path.dirname(fileURLToPath(import.meta.url));
const baselineSide = args.baseline && !args.candidate && !args['baseline-dir'];
const candidateSide = args.candidate && args['baseline-dir'] && !args.baseline;
if (!args.out || (!baselineSide && !candidateSide) || (baselineSide && args.expect !== undefined)) {
  console.error('usage: node regress.mjs --baseline STATE.json --out DIR [--only id,id]');
  console.error(
    '       node regress.mjs --candidate STATE.json --baseline-dir DIR --out DIR [--only id,id] [--expect id,id] [--max-diff N]',
  );
  process.exit(2);
}
const manifest = loadManifest(args.manifest || path.join(here, 'manifest.json'));
const selected = onlyFilter(args.only, manifest.entries);
const ids = manifest.entries.filter((entry) => selected(entry.id)).map((entry) => entry.id);
const expectArg = args.expect ?? '';
const expectProblemText = args.expect === undefined ? null : expectProblem(expectArg, manifest.entries, selected);
if (expectProblemText) {
  console.error(expectProblemText);
  process.exit(2);
}
const expected = new Set(args.expect === undefined ? [] : expectArg.split(','));
const started = Date.now();

// Raster on one thread and in full: threaded partial raster flips a few shadow pixels between loads
const launch = () =>
  loadPlaywright().chromium.launch({
    args: ['--num-raster-threads=1', '--disable-partial-raster'],
    ignoreDefaultArgs: ['--hide-scrollbars'],
  });
// The first page a fresh Chromium paints rasterizes blurred shadows slightly
// differently from every later page, so a throwaway render comes first
const warm = async (browser, state) => {
  const warmup = manifest.entries.find((entry) => selected(entry.id) && !entry.skip);
  if (warmup) await playEntry(browser, state, state.base, warmup, (page) => page.screenshot());
};

if (baselineSide) {
  const base = readJson(args.baseline);
  mkdirSync(path.join(args.out, 'shots'), { recursive: true });
  const browser = await launch();
  await warm(browser, base);
  const meta = { base: base.base, chromium: browser.version(), entries: ids, failed: [] };
  let replayMs = 0;
  for (const entry of manifest.entries) {
    if (!selected(entry.id) || entry.skip) continue;
    const file = path.join(args.out, 'shots', `${entry.id}.png`);
    const playStart = Date.now();
    const res = await playEntry(browser, base, base.base, entry, (page) => page.screenshot({ path: file }));
    replayMs += Date.now() - playStart;
    if (res.error) meta.failed.push({ id: entry.id, error: res.error });
  }
  await browser.close();
  writeFileSync(path.join(args.out, 'baseline.json'), JSON.stringify(meta, null, 1) + '\n');
  for (const f of meta.failed) console.log(`${f.id.padEnd(34)} error    baseline: ${f.error}`);
  console.log(`\n${ids.length} entries, ${meta.failed.length} failed to replay; ${((Date.now() - started) / 1000).toFixed(1)}s`);
  console.log(`replay seconds: baseline ${(replayMs / 1000).toFixed(1)}`);
  process.exit(meta.failed.length ? 1 : 0);
}

const cand = readJson(args.candidate);
const shotsDir = args['baseline-dir'];
const meta = readJson(path.join(shotsDir, 'baseline.json'));
const entryProblem = baselineEntryProblem(meta, ids);
if (entryProblem) {
  console.error(entryProblem);
  process.exit(1);
}
const maxDiff = Number(args['max-diff'] ?? 0);
// Software rasterisation can differ by one or two levels per channel on
// anti-aliased corners between two page loads, so levels up to 1% are equal.
const fuzz = args.fuzz ?? '1%';
for (const d of ['candidate', 'baseline', 'diff']) mkdirSync(path.join(args.out, d), { recursive: true });

// Number of pixels where any channel differs by more than fuzz, and the
// red-on-gray diff image.
function diffPixels(a, b, diffOut) {
  const count = spawnSync('magick', [a, b, '-compose', 'difference', '-composite', '-separate',
    '-evaluate-sequence', 'max', '-threshold', fuzz, '-format', '%[fx:round(mean*w*h)]', 'info:'], { encoding: 'utf8' });
  if (count.status !== 0) throw new Error(`The magick compare failed: ${String(count.stderr ?? '').trim()}.`);
  spawnSync('magick', ['compare', '-metric', 'AE', '-fuzz', fuzz, '-highlight-color', 'red', '-lowlight-color', 'gray90', a, b, diffOut]);
  return Number(count.stdout);
}

const size = (f) => spawnSync('magick', ['identify', '-format', '%wx%h', f], { encoding: 'utf8' }).stdout;

const browser = await launch();
const chromiumProblem = baselineChromiumProblem(meta, browser.version());
if (chromiumProblem) {
  await browser.close();
  console.error(chromiumProblem);
  process.exit(1);
}
await warm(browser, cand);
let replayMs = 0;
const report = { candidate: cand.base, baseline: meta.base, chromium: browser.version(), entries: [] };

for (const entry of manifest.entries) {
  if (!selected(entry.id)) continue;
  const rec = { id: entry.id, status: 'same', diffPixels: null };
  if (expected.has(entry.id)) rec.expected = true;
  report.entries.push(rec);
  if (entry.skip) {
    rec.status = 'skipped';
    continue;
  }
  const shots = {
    candidate: path.join(args.out, 'candidate', `${entry.id}.png`),
    baseline: path.join(args.out, 'baseline', `${entry.id}.png`),
  };
  const kept = path.join(shotsDir, 'shots', `${entry.id}.png`);
  if (!existsSync(kept)) {
    rec.status = 'error';
    rec.error = `baseline: the shots hold no ${entry.id}.png`;
    continue;
  }
  copyFileSync(kept, shots.baseline);
  const playStart = Date.now();
  const res = await playEntry(browser, cand, cand.base, entry, (page) => page.screenshot({ path: shots.candidate }));
  replayMs += Date.now() - playStart;
  if (res.error) {
    rec.status = 'error';
    rec.error = `candidate: ${res.error}`;
    continue;
  }
  if (size(shots.candidate) !== size(shots.baseline)) {
    rec.status = 'size';
    rec.sizes = [size(shots.candidate), size(shots.baseline)];
    continue;
  }
  rec.diffPixels = diffPixels(shots.candidate, shots.baseline, path.join(args.out, 'diff', `${entry.id}.png`));
  if (rec.diffPixels > maxDiff) rec.status = 'differs';
}
await browser.close();

console.log(`${'ENTRY'.padEnd(34)} ${'STATUS'.padEnd(8)} DIFF PIXELS`);
let bad = 0;
for (const r of report.entries) {
  if (entryFails(r.status, r.expected === true)) bad++;
  console.log(`${r.id.padEnd(34)} ${r.status.padEnd(8)} ${r.diffPixels ?? ''}${r.error ? ' ' + r.error : ''}${r.sizes ? ' ' + r.sizes.join(' vs ') : ''}`);
}
for (const line of selectionLines(args.only, manifest.entries, selected)) console.log(line);
console.log(`\n${report.entries.length} entries, ${bad} differ or failed; ${((Date.now() - started) / 1000).toFixed(1)}s`);
console.log(`replay seconds: candidate ${(replayMs / 1000).toFixed(1)}`);
for (const line of expectedLines(report.entries)) console.log(line);
report.summary = reportSummary(report.entries, maxDiff);
writeFileSync(path.join(args.out, 'report.json'), JSON.stringify(report, null, 1) + '\n');
process.exit(bad ? 1 : 0);

const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawnSync } = require('child_process');
const { pathToFileURL } = require('url');
const { check, finish } = require('./support/check.js');

const suite = 'regress_expect: ';
const libUrl = pathToFileURL(path.join(__dirname, '..', '..', '.dev', 'parity', 'lib.mjs')).href;
const entries = [{ id: 'board-01' }, { id: 'board-01-dark' }, { id: 'modal-01' }];

const main = async () => {
  const { entryFails, expectProblem, expectedLines, reportSummary } = await import(libUrl);
  const all = () => true;

  for (const status of ['differs', 'size']) {
    check(suite + `a listed entry passes only when it differs: ${status} passes`, entryFails(status, true), false);
  }
  for (const status of ['same', 'skipped', 'error']) {
    check(suite + `a listed entry passes only when it differs: ${status} fails`, entryFails(status, true), true);
  }
  for (const status of ['same', 'skipped']) {
    check(suite + `an unlisted entry keeps the rule of today: ${status} passes`, entryFails(status, false), false);
  }
  for (const status of ['differs', 'size', 'error']) {
    check(suite + `an unlisted entry keeps the rule of today: ${status} fails`, entryFails(status, false), true);
  }

  check(suite + 'an expected id matches only the entry with that exact id', expectProblem('board-01', entries, all), null);
  check(
    suite + 'an expected id matches only the entry with that exact id, never a prefix',
    expectProblem('board', entries, all),
    'The --expect list names no manifest entry: board.',
  );
  check(
    suite + 'an expected id matches only the entry with that exact id, so a dash name is its own',
    expectProblem('board-01,board-01-dark', entries, all),
    null,
  );
  check(
    suite + 'an expected id that names no entry is named in the problem',
    expectProblem('board-01,nope,none', entries, all),
    'The --expect list names no manifest entry: nope, none.',
  );
  check(
    suite + 'an expected id that --only leaves out is a problem',
    expectProblem('board-01,modal-01', entries, (id) => id === 'board-01'),
    'The --expect list names entries that --only leaves out: modal-01.',
  );

  const recs = [
    { id: 'board-01', status: 'differs', diffPixels: 12, expected: true },
    { id: 'board-01-dark', status: 'same', diffPixels: 0, expected: true },
    { id: 'modal-01', status: 'differs', diffPixels: 3 },
    { id: 'modal-02', status: 'same', diffPixels: 0 },
  ];
  check(
    suite + 'the report marks each listed entry and counts the entries that fail the run',
    reportSummary(recs, 0),
    { entries: 4, expected: 2, differing: 2, maxDiff: 0 },
  );
  check(
    suite + 'the report ends with a line that names each listed entry with its status',
    expectedLines(recs),
    ['expected: board-01 differs, board-01-dark same'],
  );
  check(suite + 'a run with no listed entry prints no expected line', expectedLines([recs[2], recs[3]]), []);

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'regress-expect-'));
  const write = (name, value) => fs.writeFileSync(path.join(dir, name), JSON.stringify(value));
  write('manifest.json', { entries });
  write('state.json', { base: 'http://127.0.0.1:1' });
  const run = (...extra) =>
    spawnSync(
      process.execPath,
      [
        path.join(__dirname, '..', '..', '.dev', 'parity', 'regress.mjs'),
        '--candidate', path.join(dir, 'state.json'),
        '--baseline-dir', dir,
        '--out', path.join(dir, 'out'),
        '--manifest', path.join(dir, 'manifest.json'),
        ...extra,
      ],
      { encoding: 'utf8', env: { ...process.env, PW_NODE_MODULES: path.join(dir, 'no-playwright') } },
    );
  const unknown = run('--expect', 'nope');
  check(suite + 'an expected id that names no entry exits 2 before a browser starts', unknown.status, 2);
  check(
    suite + 'an expected id that names no entry is named on stderr',
    unknown.stderr.trim(),
    'The --expect list names no manifest entry: nope.',
  );
  const left = run('--only', 'modal-01', '--expect', 'board-01');
  check(suite + 'an expected id that --only leaves out exits 2 before a browser starts', left.status, 2);
  const empty = run('--expect', '');
  check(suite + 'an empty expect list exits 2 before a browser starts', empty.status, 2);
  const baseline = spawnSync(
    process.execPath,
    [
      path.join(__dirname, '..', '..', '.dev', 'parity', 'regress.mjs'),
      '--baseline', path.join(dir, 'state.json'),
      '--out', path.join(dir, 'out'),
      '--manifest', path.join(dir, 'manifest.json'),
      '--expect', 'board-01',
    ],
    { encoding: 'utf8', env: { ...process.env, PW_NODE_MODULES: path.join(dir, 'no-playwright') } },
  );
  check(suite + 'the baseline side refuses an expect list before a browser starts', baseline.status, 2);
  const stub = path.join(dir, 'stub');
  const stubModule = path.join(stub, 'node_modules', 'playwright');
  fs.mkdirSync(stubModule, { recursive: true });
  fs.writeFileSync(
    path.join(stubModule, 'index.js'),
    "module.exports = { chromium: { launch: async () => ({ version: () => 'stub', close: async () => {} }) } };\n",
  );
  const skipped = [
    { id: 'board-01', skip: true },
    { id: 'modal-01', skip: true },
  ];
  fs.writeFileSync(path.join(stub, 'manifest.json'), JSON.stringify({ entries: skipped }));
  fs.writeFileSync(path.join(stub, 'state.json'), JSON.stringify({ base: 'http://127.0.0.1:1' }));
  fs.writeFileSync(
    path.join(stub, 'baseline.json'),
    JSON.stringify({ chromium: 'stub', entries: ['board-01', 'modal-01'], failed: [] }),
  );
  const replay = (...extra) =>
    spawnSync(
      process.execPath,
      [
        path.join(__dirname, '..', '..', '.dev', 'parity', 'regress.mjs'),
        '--candidate', path.join(stub, 'state.json'),
        '--baseline-dir', stub,
        '--out', path.join(stub, 'out'),
        '--manifest', path.join(stub, 'manifest.json'),
        ...extra,
      ],
      {
        encoding: 'utf8',
        env: { ...process.env, PW_NODE_MODULES: path.join(stub, 'node_modules') },
      },
    );
  const plain = replay();
  check(suite + 'a run with no expect list still passes when every entry is skipped', plain.status, 0);
  const listed = replay('--expect', 'board-01');
  check(suite + 'a listed entry that comes back skipped fails the run', listed.status, 1);
  const report = JSON.parse(fs.readFileSync(path.join(stub, 'out', 'report.json'), 'utf8'));
  check(
    suite + 'the report marks each listed entry in the run itself',
    report.entries.map((rec) => [rec.id, rec.expected === true]),
    [['board-01', true], ['modal-01', false]],
  );
  check(
    suite + 'the report counts the entries that fail the run in the run itself',
    report.summary,
    { entries: 2, expected: 1, differing: 1, maxDiff: 0 },
  );
  check(
    suite + 'the output of the run ends with a line that names each listed entry',
    listed.stdout.trim().split('\n').pop(),
    'expected: board-01 skipped',
  );
  fs.rmSync(dir, { recursive: true, force: true });
  finish();
};

main().catch((err) => {
  console.log('FAIL ' + suite + String((err && err.stack) || err));
  process.exit(1);
});

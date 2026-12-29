const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawnSync } = require('child_process');
const { pathToFileURL } = require('url');
const { check, finish } = require('./support/check.js');

const suite = 'regress_baseline: ';
const libUrl = pathToFileURL(path.join(__dirname, '..', '..', '.dev', 'parity', 'lib.mjs')).href;
const ids = ['board-01-a', 'board-02', 'modal-01'];

const main = async () => {
  const { baselineEntryProblem, baselineChromiumProblem } = await import(libUrl);
  const meta = { chromium: '150.0.1', entries: ids, failed: [] };

  check(suite + 'shots of the same entries and Chromium raise no problem', baselineEntryProblem(meta, ids), null);
  check(suite + 'the same Chromium raises no problem', baselineChromiumProblem(meta, '150.0.1'), null);

  check(
    suite + 'shots made for another entry list are refused',
    baselineEntryProblem(meta, ['board-01-a', 'modal-01']),
    'The baseline shots were made for another entry list (3 entries, this run replays 2).',
  );
  check(
    suite + 'shots with the entries in another order are refused',
    baselineEntryProblem({ ...meta, entries: [...ids].reverse() }, ids) !== null,
    true,
  );
  check(
    suite + 'shots that hold a failed entry are refused',
    baselineEntryProblem({ ...meta, failed: [{ id: 'board-02', error: 'timeout' }] }, ids),
    'The baseline shots hold failed entries: board-02.',
  );
  check(
    suite + 'shots with no entry list are refused',
    baselineEntryProblem({ chromium: '150.0.1' }, ids),
    'The baseline shots were made for another entry list (0 entries, this run replays 3).',
  );
  check(
    suite + 'shots made by another Chromium are refused',
    baselineChromiumProblem(meta, '151.0.0'),
    'The baseline shots were made by Chromium 150.0.1, this run uses 151.0.0.',
  );

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'regress-baseline-'));
  const write = (name, value) => fs.writeFileSync(path.join(dir, name), JSON.stringify(value));
  fs.mkdirSync(path.join(dir, 'shots'));
  write('manifest.json', { entries: [{ id: 'board-01-a' }, { id: 'modal-01' }] });
  write('state.json', { base: 'http://127.0.0.1:1' });
  write('baseline.json', meta);
  const run = spawnSync(
    process.execPath,
    [
      path.join(__dirname, '..', '..', '.dev', 'parity', 'regress.mjs'),
      '--candidate', path.join(dir, 'state.json'),
      '--baseline-dir', dir,
      '--out', path.join(dir, 'out'),
      '--manifest', path.join(dir, 'manifest.json'),
    ],
    { encoding: 'utf8', env: { ...process.env, PW_NODE_MODULES: path.join(dir, 'no-playwright') } },
  );
  check(suite + 'the candidate side refuses shots of another entry list before it starts a browser', run.status, 1);
  check(
    suite + 'the refusal names the entry lists',
    run.stderr.trim(),
    'The baseline shots were made for another entry list (3 entries, this run replays 2).',
  );
  fs.rmSync(dir, { recursive: true, force: true });
  finish();
};

main().catch((err) => {
  console.log('FAIL ' + suite + String(err && err.stack || err));
  process.exit(1);
});

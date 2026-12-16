const path = require('path');
const { pathToFileURL } = require('url');
const { check, finish } = require('./support/check.js');

const suite = 'regress_selection: ';
const libUrl = pathToFileURL(path.join(__dirname, '..', '..', '.dev', 'parity', 'lib.mjs')).href;
const entries = [{ id: 'board-01-a' }, { id: 'board-02' }, { id: 'modal-01' }];

const main = async () => {
  const { onlyFilter, selectionLines } = await import(libUrl);

  const some = onlyFilter('board-01,modal-01', entries);
  check(
    suite + 'a filtered run lists the entries it ran and skipped',
    selectionLines('board-01,modal-01', entries, some),
    ['ran: board-01-a, modal-01', 'skipped: board-02'],
  );

  const all = onlyFilter('board-01,board-02,modal-01', entries);
  check(
    suite + 'a filter that selects every entry skips none',
    selectionLines('board-01,board-02,modal-01', entries, all),
    ['ran: board-01-a, board-02, modal-01', 'skipped: none'],
  );

  check(suite + 'a full run prints no selection lines', selectionLines(undefined, entries, onlyFilter(undefined, entries)), []);
  finish();
};

main().catch((err) => {
  console.log('FAIL ' + suite + String(err && err.stack || err));
  process.exit(1);
});

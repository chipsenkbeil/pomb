const src = require('fs').readFileSync(process.argv[2], 'utf8');
const fn = (start) => {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  return src.slice(from, src.indexOf('\n  };\n', from) + '\n  };\n'.length);
};

const { parseCsv, importRowsFromTable } = require('../../static/pure.js');
const importSummary = eval('(' + fn('  const importSummary = ').replace(/^\s*const importSummary = /, '').replace(/;\s*$/, '') + ')');
const importFromText = eval('(' + fn('  const importFromText = ').replace(/^\s*const importFromText = /, '').replace(/;\s*$/, '') + ')');

const { check, finish } = require('./support/check.js');

const good = 'Task,Column,Points\r\nOne,Todo,2\r\nTwo,Done,\r\n';
const rowsOfGood = [{ name: 'One', column: 'Todo', points: 2 }, { name: 'Two', column: 'Done' }];

(async () => {
  let sent = [];
  const send = (rows) => {
    sent.push(rows);
    return Promise.resolve({ created: 2, skipped: [] });
  };
  const summary = await importFromText(good, send);
  check('a_good_file_posts_its_rows_once', sent, [rowsOfGood]);
  check('a_good_file_shows_the_created_count', summary, 'Created 2 tasks');

  sent = [];
  const refusals = [];
  for (const text of ['Name,Column\r\nOne,Todo\r\n', 'Task,Column\r\n', '']) {
    refusals.push(await importFromText(text, send));
  }
  check('a_refused_file_sends_nothing', sent, []);
  check('a_refused_file_shows_its_error', refusals, [
    'This file has no Task column, so it is not a Pomb export.',
    'This file has no tasks to import.',
    'This file has no Task column, so it is not a Pomb export.',
  ]);

  const failure = await importFromText(good, () => Promise.reject(new Error('boom'))).then(
    () => 'resolved',
    (err) => err.message,
  );
  check('a_failed_send_rejects_with_its_error', failure, 'boom');

  check('import_summary_names_each_skipped_row', importSummary({
    created: 1,
    skipped: [{ row: 2, reason: 'No column named Later' }, { row: 5, reason: 'The task has no name' }],
  }), 'Created 1 task\nRow 2: No column named Later\nRow 5: The task has no name');

  finish();
})();

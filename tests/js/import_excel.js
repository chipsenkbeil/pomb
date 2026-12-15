const { slice } = require('./support/slice.js');

const {
  parseCsv, parseExcelTable, importRowsFromTable, needsImportMapping, escapeHtml,
} = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');

let written = '';
const download = (filename, content) => {
  written = content;
};
function Blob(parts) { this.text = parts.join(''); }
const URL = { createObjectURL: (blob) => { written = blob.text; return 'blob:x'; }, revokeObjectURL: () => {} };
const document = { createElement: () => ({ click: () => {}, remove: () => {} }), body: { appendChild: () => {} } };
eval(slice('  function csvText(value) {', '  function csvCell(')
  + slice('  function csvCell(v) {', '  function downloadCsv(filename, rows) {')
  + slice('  function downloadExcel(filename, rows) {', '  var TimerLogPage')
  + slice('    function downloadCsv(filename, rows) {\n      var out', '    function xmlEscape(')
  + '\nglobalThis.writers = { downloadExcel, downloadCsv };');
const writers = globalThis.writers;
eval(slice('  const importSummary = ', '  const IMPORT_PREVIEW_ROWS')
  + '\nglobalThis.under = { importFromFile };');
const importFromFile = globalThis.under.importFromFile;

const exported = (write, rows) => {
  write('board.file', rows);
  return written;
};

const header = ['Task', 'Description', 'Column', 'Labels', 'Due date', 'Estimate (h)'];
const rows = [
  header,
  ['Plan', 'first line\nsecond  line   spaced', 'Todo', 'a, b', '2026-12-01 09:30 PM', '2'],
  ['<b>"Q" & A</b>', '&lt;i&gt; &amp; &quot; &nbsp; <br>', 'Done', '', '', ''],
];
const xls = exported(writers.downloadExcel, rows);
const csv = exported(writers.downloadCsv, rows);

const want = [
  {
    name: 'Plan',
    description: 'first line\nsecond  line   spaced',
    column: 'Todo',
    labels: ['a', 'b'],
    due_at: '2026-12-01 21:30',
    estimate_hours: 2,
  },
  { name: '<b>"Q" & A</b>', description: '&lt;i&gt; &amp; &quot; &nbsp; <br>', column: 'Done' },
];

check('an_xls_and_a_csv_make_the_same_rows_the_xls_rows', importRowsFromTable(parseExcelTable(xls)).rows, want);
check('an_xls_and_a_csv_make_the_same_rows_the_csv_rows', importRowsFromTable(parseCsv(csv)).rows, want);
check('an_xls_and_a_csv_make_the_same_rows_the_tables_match', parseExcelTable(xls), parseCsv(csv));

check('xls_cells_are_unescaped_markup_quotes_and_ampersands_come_back',
  parseExcelTable(xls)[2].slice(0, 2), rows[2].slice(0, 2));
check('xls_cells_are_unescaped_a_line_break_and_doubled_spaces_come_back',
  parseExcelTable(xls)[1][1], rows[1][1]);
check('xls_cells_are_unescaped_an_ampersand_is_undone_last',
  parseExcelTable('<table><tr><td>&amp;lt;&amp;amp;&amp;nbsp;</td></tr></table>'), [['&lt;&amp;&nbsp;']]);
check('xls_cells_are_unescaped_the_byte_order_mark_is_dropped', parseExcelTable(xls)[0][0], 'Task');
check('xls_cells_are_unescaped_escape_html_and_the_parser_agree',
  parseExcelTable('<table><tr><td>' + escapeHtml('<&>"') + '</td></tr></table>'), [['<&>"']]);

(async () => {
  let sent = [];
  const send = (body) => {
    sent.push(body);
    return Promise.resolve({ created: body.length, skipped: [] });
  };
  const malformed = ['', 'Task,Column\r\nOne,Todo\r\n', '<html><body><p>no table</p></body></html>', '<table></table>'];
  const refusals = [];
  for (const text of malformed) {
    refusals.push(await importFromFile('board.xls', text, send));
  }
  check('a_malformed_xls_creates_nothing_nothing_is_sent', sent, []);
  check('a_malformed_xls_creates_nothing_each_one_shows_the_error',
    refusals, malformed.map(() => 'This file is not a Pomb Excel export.'));

  check('a_malformed_xls_creates_nothing_a_csv_is_not_held_to_the_excel_format',
    await importFromFile('board.csv', 'Task\r\nOne\r\n', send), 'Created 1 task');
  sent = [];
  check('the_xls_name_test_ignores_case',
    await importFromFile('BOARD.XLS', xls, send), 'Created 2 tasks');
  check('an_xls_and_a_csv_make_the_same_rows_the_xls_posts_the_same_rows_as_the_csv', sent, [want]);

  const unnamed = [['Title', 'Notes'], ['One', 'x']];
  const outcome = await importFromFile('board.xls', exported(writers.downloadExcel, unnamed), send);
  check('an_xls_without_a_task_column_reaches_the_mapping',
    [outcome, needsImportMapping(unnamed)], [{ table: unnamed }, true]);

  finish();
})();

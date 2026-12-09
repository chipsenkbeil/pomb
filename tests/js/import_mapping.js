const { slice } = require('./support/slice.js');

const {
  parseCsv, parseExcelTable, needsImportMapping, IMPORT_FIELDS, IMPORT_KEY, IMPORT_IGNORED, autoMatchHeaders, rowsFromMapping,
  importRowsFromTable, IMPORT_FIRST_ROW, splitFirstRow,
} = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');

const element = (tag) => {
  const el = { tag, children: [], value: '', disabled: false, hidden: false, listeners: {}, files: [] };
  let own = '';
  Object.defineProperty(el, 'textContent', {
    get: () => own,
    set: (value) => {
      own = value;
      el.children.length = 0;
    },
  });
  el.click = () => {};
  el.classList = { add: () => {}, remove: () => {} };
  el.appendChild = (child) => {
    el.children.push(child);
    return child;
  };
  el.addEventListener = (type, fn) => {
    el.listeners[type] = fn;
  };
  return el;
};
const dialog = {};
[
  'import-dialog',
  'import-drop',
  'import-file',
  'import-result',
  'import-mapping',
  'import-choose',
  'import-first-row',
  'import-first-row-header',
  'import-first-row-data',
].forEach((id) => {
  dialog[id] = element('div');
});
const document = { createElement: element, getElementById: (id) => dialog[id] };
const apiCalls = [];
const api = (path, method, body) => {
  apiCalls.push({ path, method, body });
  return Promise.resolve({ ok: true, json: () => Promise.resolve({ created: body.rows.length, skipped: [] }) });
};
const boardId = () => 'b1';
const errorMessage = (message) => message;
const window = { location: { reload: () => {} } };

eval(slice('  const importSummary = ', '  function openTimeLogView')
  + '\nglobalThis.under = { importFromFile, renderImportMapping, initImportDialog, openImportDialog };');
const { importFromFile, renderImportMapping, initImportDialog, openImportDialog } = globalThis.under;
const importFromText = (body, send) => importFromFile('f.csv', body, send);

const text = 'Title,Details,Points,Notes\r\nOne,first,2,x\r\n,blank,3,y\r\nThree,third,,z\r\nFour,,,\r\nFive,,,\r\nSix,,,\r\nSeven,,,\r\n';
const table = parseCsv(text);

const open = (send, done) => {
  const host = element('div');
  host.hidden = true;
  renderImportMapping(host, table, IMPORT_FIRST_ROW.HEADER, send, done, () => {});
  const [columns, summary, nav] = host.children;
  const grid = columns.children[0];
  const [count, button] = summary.children;
  const [back, next] = nav.children;
  return { host, grid, count, button, back, next, selects: grid.children[0].children.map((cell) => cell.children[0]) };
};
const firstSelect = (host) => host.children[0].children[0].children[0].children[0].children[0];
const finishButton = (host) => host.children[1].children[1];
const choose = (select, value) => {
  select.value = value;
  select.listeners.change();
};

(async () => {
  let sent = [];
  const send = (rows) => {
    sent.push(rows);
    return Promise.resolve({ created: 1, skipped: [] });
  };

  const request = await importFromText(text, send);
  check('nothing_is_sent_until_the_mapping_is_confirmed_a_header_without_task_asks_for_a_mapping', request, { table });
  check('nothing_is_sent_until_the_mapping_is_confirmed_import_text_sends_nothing', sent, []);
  check('nothing_is_sent_until_the_mapping_is_confirmed_a_header_only_pomb_file_is_still_refused',
    await importFromText('Task,Column\r\n', send), 'This file has no tasks to import.');
  check('nothing_is_sent_until_the_mapping_is_confirmed_an_empty_file_is_still_refused',
    await importFromText('', send), 'This file has no Task column, so it is not a Pomb export.');
  check('nothing_is_sent_until_the_mapping_is_confirmed_a_header_only_file_without_task_is_refused',
    await importFromText('Name,Column\r\n', send), 'This file has no Task column, so it is not a Pomb export.');
  check('nothing_is_sent_until_the_mapping_is_confirmed_a_task_column_skips_the_mapping',
    needsImportMapping(parseCsv('Task,Column\r\nOne,Todo\r\n')), false);

  const results = [];
  const view = open(send, (message) => results.push(message));
  check('nothing_is_sent_until_the_mapping_is_confirmed_rendering_shows_the_step', view.host.hidden, false);
  check('nothing_is_sent_until_the_mapping_is_confirmed_rendering_sends_nothing', sent, []);
  check('nothing_is_sent_until_the_mapping_is_confirmed_changing_a_select_sends_nothing',
    (choose(view.selects[0], IMPORT_KEY.NAME), sent), []);
  view.button.listeners.click();
  check('nothing_is_sent_until_the_mapping_is_confirmed_import_sends_the_mapped_rows_once', sent.length, 1);
  await new Promise((resolve) => setImmediate(resolve));
  check('nothing_is_sent_until_the_mapping_is_confirmed_import_reports_the_summary', results, ['Created 1 task']);

  sent = [];
  const pending = open(send, () => {});
  choose(pending.selects[0], IMPORT_KEY.NAME);
  pending.button.listeners.click();
  choose(pending.selects[1], IMPORT_KEY.DESCRIPTION);
  check('nothing_is_sent_until_the_mapping_is_confirmed_a_pick_while_sending_keeps_import_off',
    pending.button.disabled, true);

  sent = [];
  const guarded = open(send, () => {});
  guarded.next.listeners.click();
  check('nothing_is_sent_until_the_mapping_is_confirmed_next_waits_for_a_name',
    [guarded.next.disabled, guarded.next.textContent], [true, 'Choose a Name column']);

  const failing = [];
  const broken = open(() => Promise.reject(new Error('boom')), (message) => failing.push(message));
  choose(broken.selects[0], IMPORT_KEY.NAME);
  broken.button.listeners.click();
  await new Promise((resolve) => setImmediate(resolve));
  check('nothing_is_sent_until_the_mapping_is_confirmed_a_failed_send_reports_its_error',
    failing, ['Could not import: boom']);

  const named = open(send, () => {});
  check('mapping_count_counts_rows_with_a_name_the_preview_shows_the_first_5_rows',
    named.grid.children.slice(2).map((line) => line.children.map((cell) => cell.textContent)), [
      ['One', 'first', '2', 'x'],
      ['', 'blank', '3', 'y'],
      ['Three', 'third', '', 'z'],
      ['Four', '', '', ''],
      ['Five', '', '', ''],
    ]);
  check('mapping_count_counts_rows_with_a_name_the_header_shows_above_each_column',
    named.grid.children[1].children.map((cell) => cell.textContent), ['Title', 'Details', 'Points', 'Notes']);
  check('mapping_count_counts_rows_with_a_name_no_name_column_counts_zero', named.count.textContent, '0 tasks will be created');
  choose(named.selects[0], IMPORT_KEY.NAME);
  check('mapping_count_counts_rows_with_a_name_skips_rows_with_no_name', named.count.textContent, '6 tasks will be created');
  check('mapping_count_counts_rows_with_a_name_finish_import_enables_with_a_name',
    [named.button.disabled, named.button.textContent], [false, 'Finish import']);
  choose(named.selects[1], IMPORT_KEY.NAME);
  choose(named.selects[0], IMPORT_IGNORED);
  check('mapping_count_counts_rows_with_a_name_follows_the_name_column', named.count.textContent, '3 tasks will be created');
  check('mapping_count_counts_rows_with_a_name_options_list_ignore_then_every_field',
    named.selects[0].children.map((option) => [option.value, option.textContent]),
    [[IMPORT_IGNORED, 'Ignore column']].concat(IMPORT_FIELDS.map((field) => [field.key, field.label])));
  const lone = element('div');
  renderImportMapping(lone, [['Name'], ['Solo']], IMPORT_FIRST_ROW.HEADER, send, () => {}, () => {});
  check('mapping_count_counts_rows_with_a_name_a_lone_task_reads_singular', lone.children[1].children[0].textContent, '1 task will be created');

  const wide = [['Name', 'Notes', 'Points', 'Labels'], ['A', 'n', '4', 'x, y'], ['B', 'm', 'oops', '']];
  check('ignored_columns_leave_the_field_empty_every_other_field_is_filled',
    rowsFromMapping(splitFirstRow(wide, IMPORT_FIRST_ROW.HEADER), [IMPORT_KEY.NAME, IMPORT_KEY.DESCRIPTION, IMPORT_KEY.POINTS, IMPORT_KEY.LABELS]),
    [{ name: 'A', description: 'n', points: 4, labels: ['x', 'y'] }, { name: 'B', description: 'm' }]);
  check('ignored_columns_leave_the_field_empty_an_ignored_column_stays_out',
    rowsFromMapping(splitFirstRow(wide, IMPORT_FIRST_ROW.HEADER), [IMPORT_KEY.NAME, IMPORT_IGNORED, IMPORT_KEY.POINTS, IMPORT_IGNORED]),
    [{ name: 'A', points: 4 }, { name: 'B' }]);
  check('ignored_columns_leave_the_field_empty_reads_cells_like_an_export',
    rowsFromMapping(splitFirstRow([['n', 'd'], ['A', '2026-12-01 09:30 PM']], IMPORT_FIRST_ROW.HEADER), [IMPORT_KEY.NAME, IMPORT_KEY.DUE_AT]),
    [{ name: 'A', due_at: '2026-12-01 21:30' }]);
  check('ignored_columns_leave_the_field_empty_the_export_path_reads_the_same_cell',
    importRowsFromTable([['Task', 'Due date'], ['A', '2026-12-01 09:30 PM']]).rows,
    [{ name: 'A', due_at: '2026-12-01 21:30' }]);
  const ignoredView = open(send, () => {});
  choose(ignoredView.selects[0], IMPORT_KEY.NAME);
  choose(ignoredView.selects[2], IMPORT_IGNORED);
  ignoredView.button.listeners.click();
  check('ignored_columns_leave_the_field_empty_the_sent_rows_leave_it_out',
    sent[0].slice(0, 2), [{ name: 'One' }, { name: '' }]);

  initImportDialog();
  const mappingHost = dialog['import-mapping'];
  const result = dialog['import-result'];
  const input = dialog['import-file'];
  const tick = () => new Promise((resolve) => setImmediate(resolve));
  const pick = async (body, name = 'f.csv') => {
    input.files = [{ name, text: () => Promise.resolve(body) }];
    input.listeners.change();
    await tick();
  };
  mappingHost.hidden = false;
  mappingHost.children.push(element('p'));
  openImportDialog();
  check('nothing_is_sent_until_the_mapping_is_confirmed_opening_the_dialog_clears_a_stale_mapping',
    [mappingHost.hidden, mappingHost.children.length], [true, 0]);
  await pick(text);
  check('nothing_is_sent_until_the_mapping_is_confirmed_a_picked_file_shows_the_mapping_and_posts_nothing',
    [mappingHost.hidden, mappingHost.children.length, result.textContent, apiCalls.length], [false, 3, '', 0]);
  choose(firstSelect(mappingHost), IMPORT_KEY.NAME);
  finishButton(mappingHost).listeners.click();
  await tick();
  check('nothing_is_sent_until_the_mapping_is_confirmed_pressing_import_posts_once_and_hides_the_step',
    [apiCalls.length, apiCalls[0].path, mappingHost.hidden, result.textContent], [1, '/api/boards/b1/import', true, 'Created 7 tasks']);
  await pick(text);
  choose(firstSelect(mappingHost), IMPORT_KEY.NAME);
  finishButton(mappingHost).listeners.click();
  input.files = [{ name: 'g.csv', text: () => Promise.resolve('Task,Column\r\nOne,Todo\r\n') }];
  input.listeners.change();
  await tick();
  check('nothing_is_sent_until_the_mapping_is_confirmed_a_file_picked_while_importing_is_ignored',
    [apiCalls.length, result.textContent], [2, 'Created 7 tasks']);
  await pick(text);
  await pick('Task,Column\r\nOne,Todo\r\n');
  check('nothing_is_sent_until_the_mapping_is_confirmed_a_second_file_replaces_the_first_mapping',
    [mappingHost.hidden, mappingHost.children.length, result.textContent, apiCalls.length], [true, 0, 'Created 1 task', 3]);
  await pick('Task,Column\r\nOne,Todo\r\n', 'b.xls');
  check('a_picked_xls_is_read_as_an_excel_table_a_csv_body_named_xls_is_refused_and_posts_nothing',
    [mappingHost.hidden, result.textContent, apiCalls.length], [true, 'This file is not a Pomb Excel export.', 3]);

  check('headers_match_by_name_ignoring_case_matches_labels_without_case_or_punctuation',
    autoMatchHeaders(['NAME', ' due-DATE ', 'estimate h', 'Swim lane', 'colour', 'Points!']),
    [IMPORT_KEY.NAME, IMPORT_KEY.DUE_AT, IMPORT_KEY.ESTIMATE_HOURS, IMPORT_KEY.SWIMLANE, IMPORT_IGNORED, IMPORT_KEY.POINTS]);
  check('headers_match_by_name_ignoring_case_matches_every_field_label',
    autoMatchHeaders(IMPORT_FIELDS.map((field) => field.label.toUpperCase())),
    IMPORT_FIELDS.map((field) => field.key));
  check('headers_match_by_name_ignoring_case_the_rest_start_as_ignore_column',
    autoMatchHeaders(['Title', 'Notes', '', 'Name']), [IMPORT_IGNORED, IMPORT_IGNORED, IMPORT_IGNORED, IMPORT_KEY.NAME]);
  check('headers_match_by_name_ignoring_case_a_repeated_header_fills_one_column',
    autoMatchHeaders(['Name', 'name']), [IMPORT_KEY.NAME, IMPORT_IGNORED]);
  check('headers_match_by_name_ignoring_case_the_dialog_presets_each_select',
    open(send, () => {}).selects.map((select) => select.value),
    [IMPORT_IGNORED, IMPORT_IGNORED, IMPORT_KEY.POINTS, IMPORT_IGNORED]);

  finish();
})();

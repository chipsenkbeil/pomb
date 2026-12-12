const { slice } = require('./support/slice.js');

const {
  parseCsv, needsImportMapping, importRowsFromTable, IMPORT_FIELDS, IMPORT_KEY, IMPORT_IGNORED, IMPORT_FIRST_ROW,
  splitFirstRow, autoMatchHeaders, rowsFromMapping,
} = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');

const element = (tag) => {
  const el = { tag, children: [], value: '', disabled: false, hidden: false, className: '', listeners: {} };
  let own = '';
  Object.defineProperty(el, 'textContent', {
    get: () => own,
    set: (value) => {
      own = value;
      el.children.length = 0;
    },
  });
  el.appendChild = (child) => {
    el.children.push(child);
    return child;
  };
  el.addEventListener = (type, fn) => {
    el.listeners[type] = fn;
  };
  return el;
};
const document = { createElement: element };

eval(slice('  const importSummary = ', '  const openImportDialog = ')
  + '\nglobalThis.under = { renderImportMapping };');
const { renderImportMapping } = globalThis.under;

const tick = () => new Promise((resolve) => setImmediate(resolve));

const sample = 'Title,Members,Time estimate (hours),Subtasks,Labels,Due dates,Notes\r\n'
  + 'Write docs,"bob, cy",1.5,"Draft\nReview","a, b",2026-12-01 09:30 PM,skip me\r\n'
  + ',nobody,,,,,\r\n'
  + 'Ship,,,,,,\r\n';

const open = (text, send = () => Promise.resolve({ created: 0, skipped: [] }), firstRow = IMPORT_FIRST_ROW.HEADER) => {
  const host = element('div');
  const done = [];
  const firstRowShown = [];
  renderImportMapping(host, parseCsv(text), firstRow, send, (message) => done.push(message), (shown) => firstRowShown.push(shown));
  const [columns, summary, nav] = host.children;
  const grid = columns.children[0];
  return {
    host,
    columns,
    summary,
    grid,
    done,
    firstRowShown,
    count: summary.children[0],
    finish: summary.children[1],
    back: nav.children[0],
    next: nav.children[1],
    selects: grid.children[0].children.map((cell) => cell.children[0]),
  };
};
const choose = (select, value) => {
  select.value = value;
  select.listeners.change();
};

(async () => {
  const fresh = open(sample);
  check('data_columns_offer_every_field_the_select_lists_ignore_then_each_field',
    fresh.selects[0].children.map((option) => option.textContent), [
      'Ignore column',
      'Name',
      'Column',
      'Swimlane',
      'Description',
      'Color',
      'Members',
      'Time estimate (hours)',
      'Subtasks',
      'Labels',
      'Due dates',
      'Points',
    ]);
  check('data_columns_offer_every_field_the_new_fields_use_the_endpoint_keys',
    IMPORT_FIELDS.filter((field) => ['Members', 'Time estimate (hours)', 'Subtasks', 'Due dates'].includes(field.label))
      .map((field) => field.key),
    [IMPORT_KEY.MEMBERS, IMPORT_KEY.ESTIMATE_HOURS, IMPORT_KEY.SUBTASKS, IMPORT_KEY.DUE_AT]);
  check('data_columns_offer_every_field_the_keys_match_the_rows_endpoint',
    [IMPORT_KEY.MEMBERS, IMPORT_KEY.ESTIMATE_HOURS, IMPORT_KEY.SUBTASKS],
    ['members', 'estimate_hours', 'subtasks']);
  check('data_columns_offer_every_field_no_field_is_responsible',
    [IMPORT_KEY.RESPONSIBLE, IMPORT_FIELDS.some((field) => field.label === 'Responsible')], [undefined, false]);
  check('data_columns_offer_every_field_each_option_value_is_its_field_key',
    fresh.selects[0].children.map((option) => option.value), [IMPORT_IGNORED].concat(IMPORT_FIELDS.map((field) => field.key)));
  check('data_columns_offer_every_field_a_field_label_is_never_listed_twice',
    new Set(IMPORT_FIELDS.map((field) => field.key)).size, IMPORT_FIELDS.length);

  check('new_fields_match_by_header_name_each_new_label_picks_its_field',
    autoMatchHeaders(['Members', 'Time estimate (hours)', 'Subtasks', 'Due dates']),
    [IMPORT_KEY.MEMBERS, IMPORT_KEY.ESTIMATE_HOURS, IMPORT_KEY.SUBTASKS, IMPORT_KEY.DUE_AT]);
  check('new_fields_match_by_header_name_case_and_punctuation_do_not_matter',
    autoMatchHeaders([' member-s ', 'time estimate hours', 'sub tasks!', 'due DATES']),
    [IMPORT_KEY.MEMBERS, IMPORT_KEY.ESTIMATE_HOURS, IMPORT_KEY.SUBTASKS, IMPORT_KEY.DUE_AT]);
  check('new_fields_match_by_header_name_a_responsible_header_is_ignored',
    autoMatchHeaders(['Responsible']), [IMPORT_IGNORED]);
  check('new_fields_match_by_header_name_an_export_header_still_matches',
    autoMatchHeaders(['Estimate (h)', 'Due date', 'Task']), [IMPORT_KEY.ESTIMATE_HOURS, IMPORT_KEY.DUE_AT, IMPORT_KEY.NAME]);
  check('new_fields_match_by_header_name_the_sample_header_presets_the_selects',
    fresh.selects.map((select) => select.value), [
      IMPORT_IGNORED,
      IMPORT_KEY.MEMBERS,
      IMPORT_KEY.ESTIMATE_HOURS,
      IMPORT_KEY.SUBTASKS,
      IMPORT_KEY.LABELS,
      IMPORT_KEY.DUE_AT,
      IMPORT_IGNORED,
    ]);
  check('new_fields_match_by_header_name_a_pomb_export_still_imports_as_before',
    [needsImportMapping(parseCsv('Task,Estimate (h)\r\nA,2\r\n')), importRowsFromTable(parseCsv('Task,Estimate (h)\r\nA,2\r\n')).rows],
    [false, [{ name: 'A', estimate_hours: 2 }]]);
  check('new_fields_match_by_header_name_a_file_with_only_new_headers_is_not_an_export',
    needsImportMapping(parseCsv('Members,Subtasks\r\nbob,Draft\r\n')), true);

  check('steps_walk_first_row_columns_summary_the_first_step_shows_the_first_row_panel',
    [fresh.firstRowShown, fresh.grid.children[0].hidden, fresh.columns.hidden, fresh.summary.hidden, fresh.back.hidden, fresh.next.hidden],
    [[true], true, false, true, true, false]);
  check('steps_walk_first_row_columns_summary_the_first_step_can_go_next',
    [fresh.next.disabled, fresh.next.textContent], [false, 'Next']);
  fresh.next.listeners.click();
  check('steps_walk_first_row_columns_summary_the_columns_step_shows_the_selects',
    [fresh.firstRowShown[fresh.firstRowShown.length - 1], fresh.grid.children[0].hidden, fresh.columns.hidden, fresh.summary.hidden, fresh.back.hidden],
    [false, false, false, true, false]);

  const gate = open(sample);
  gate.next.listeners.click();
  check('next_needs_a_name_column_it_is_disabled_and_says_so_with_no_name',
    [gate.next.disabled, gate.next.textContent], [true, 'Choose a Name column']);
  choose(gate.selects[0], IMPORT_KEY.NAME);
  check('next_needs_a_name_column_a_name_column_enables_it',
    [gate.next.disabled, gate.next.textContent], [false, 'Next']);
  choose(gate.selects[0], IMPORT_IGNORED);
  check('next_needs_a_name_column_clearing_the_name_disables_it_again',
    [gate.next.disabled, gate.next.textContent], [true, 'Choose a Name column']);
  choose(gate.selects[0], IMPORT_KEY.NAME);
  gate.next.listeners.click();
  check('steps_walk_first_row_columns_summary_the_summary_step_shows_the_count_and_finish',
    [gate.columns.hidden, gate.summary.hidden, gate.next.hidden, gate.count.textContent, gate.finish.disabled, gate.finish.textContent],
    [true, false, true, '2 tasks will be created', false, 'Finish import']);
  gate.back.listeners.click();
  check('steps_walk_first_row_columns_summary_back_returns_to_the_columns',
    [gate.columns.hidden, gate.summary.hidden, gate.next.hidden], [false, true, false]);
  gate.back.listeners.click();
  check('steps_walk_first_row_columns_summary_back_again_returns_to_the_first_row',
    [gate.firstRowShown[gate.firstRowShown.length - 1], gate.back.hidden], [true, true]);

  const sent = [];
  const twice = open(sample, (rows) => {
    sent.push(rows);
    return Promise.resolve({ created: 2, skipped: [] });
  });
  twice.next.listeners.click();
  choose(twice.selects[0], IMPORT_KEY.NAME);
  twice.next.listeners.click();
  twice.finish.listeners.click();
  twice.finish.listeners.click();
  check('finish_import_sends_the_rows_once_a_double_click_sends_one_request', sent.length, 1);
  check('finish_import_sends_the_rows_once_the_button_and_back_lock_while_sending',
    [twice.finish.disabled, twice.back.disabled], [true, true]);
  await tick();
  check('finish_import_sends_the_rows_once_the_result_is_reported_once', twice.done, ['Created 2 tasks']);

  const refused = open(sample, () => Promise.reject(new Error('boom')));
  refused.next.listeners.click();
  choose(refused.selects[0], IMPORT_KEY.NAME);
  refused.next.listeners.click();
  refused.finish.listeners.click();
  await tick();
  check('finish_import_sends_the_rows_once_a_failed_send_reports_its_error', refused.done, ['Could not import: boom']);

  const flow = [];
  const walk = open(sample, (rows) => {
    flow.push(rows);
    return Promise.resolve({ created: rows.length, skipped: [] });
  });
  walk.next.listeners.click();
  choose(walk.selects[0], IMPORT_KEY.NAME);
  walk.next.listeners.click();
  walk.finish.listeners.click();
  await tick();
  check('sample_csv_imports_as_expected_the_header_row_maps_through_the_steps_and_sends_these_rows', flow, [[
    {
      name: 'Write docs',
      members: 'bob, cy',
      estimate_hours: 1.5,
      subtasks: 'Draft\nReview',
      labels: ['a', 'b'],
      due_at: '2026-12-01 21:30',
    },
    { name: '', members: 'nobody' },
    { name: 'Ship' },
  ]]);
  check('sample_csv_imports_as_expected_the_ignored_notes_column_stays_out',
    flow[0].some((row) => 'notes' in row || 'description' in row), false);
  check('sample_csv_imports_as_expected_the_data_row_choice_sends_the_header_as_a_task',
    rowsFromMapping(splitFirstRow(parseCsv(sample), IMPORT_FIRST_ROW.DATA), [IMPORT_KEY.NAME]).map((row) => row.name),
    ['Title', 'Write docs', '', 'Ship']);

  finish();
})();

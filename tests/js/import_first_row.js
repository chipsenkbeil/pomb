const { slice } = require('./support/slice.js');

const {
  parseCsv, needsImportMapping, importRowsFromTable, IMPORT_FIELDS, IMPORT_KEY, IMPORT_IGNORED, IMPORT_FIRST_ROW,
  splitFirstRow, autoMatchHeaders, rowsFromMapping,
} = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');

const element = (tag) => {
  const el = { tag, children: [], value: '', disabled: false, hidden: false, checked: false, listeners: {}, files: [] };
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
let release = () => {};
const api = (path, method, body) => {
  apiCalls.push({ path, method, body });
  return new Promise((resolve) => {
    release = () => resolve({ ok: true, json: () => Promise.resolve({ created: body.rows.length, skipped: [] }) });
  });
};
const boardId = () => 'b1';
const errorMessage = (message) => message;
const window = { location: { reload: () => {} } };

eval(slice('  const importSummary = ', '  function openTimeLogView')
  + '\nglobalThis.under = { renderImportMapping, initImportDialog, openImportDialog };');
const { renderImportMapping, initImportDialog, openImportDialog } = globalThis.under;

const text = 'Alpha,Beta\r\nOne,first,extra\r\nTwo,second\r\nThree\r\n';
const table = parseCsv(text);
const tick = () => new Promise((resolve) => setImmediate(resolve));

const shown = (host) => {
  const [columns, summary] = host.children;
  const grid = columns.children[0];
  const [count, button] = summary.children;
  return {
    selects: grid.children[0].children.map((cell) => cell.children[0].value),
    heads: grid.children[1].children.map((cell) => cell.textContent),
    preview: grid.children.slice(2).map((line) => line.children.map((cell) => cell.textContent)),
    count: count.textContent,
    button,
  };
};

(async () => {
  const header = splitFirstRow(table, IMPORT_FIRST_ROW.HEADER);
  check('header_row_names_the_columns_the_first_row_becomes_the_header', header.header, ['Alpha', 'Beta']);
  check('header_row_names_the_columns_the_rest_are_the_tasks', header.rows, [['One', 'first', 'extra'], ['Two', 'second'], ['Three']]);

  const headerHost = element('div');
  renderImportMapping(headerHost, table, IMPORT_FIRST_ROW.HEADER, () => Promise.resolve({ created: 0, skipped: [] }), () => {}, () => {});
  const headerView = shown(headerHost);
  check('header_row_names_the_columns_the_grid_heads_are_the_file_header', headerView.heads, ['Alpha', 'Beta']);
  check('header_row_names_the_columns_the_preview_leaves_the_header_out',
    headerView.preview, [['One', 'first'], ['Two', 'second'], ['Three', '']]);

  const data = splitFirstRow(table, IMPORT_FIRST_ROW.DATA);
  check('data_row_keeps_the_first_task_columns_are_named_over_the_widest_row',
    data.header, ['Column 1', 'Column 2', 'Column 3']);
  check('data_row_keeps_the_first_task_every_row_stays_a_task', data.rows, table);
  check('data_row_keeps_the_first_task_the_first_row_maps_to_a_task',
    rowsFromMapping(data, [IMPORT_KEY.NAME, IMPORT_KEY.DESCRIPTION, IMPORT_IGNORED]),
    [{ name: 'Alpha', description: 'Beta' }, { name: 'One', description: 'first' }, { name: 'Two', description: 'second' }, { name: 'Three' }]);

  const dataHost = element('div');
  renderImportMapping(dataHost, table, IMPORT_FIRST_ROW.DATA, () => Promise.resolve({ created: 0, skipped: [] }), () => {}, () => {});
  const dataView = shown(dataHost);
  check('data_row_keeps_the_first_task_the_grid_heads_are_generated', dataView.heads, ['Column 1', 'Column 2', 'Column 3']);
  check('data_row_keeps_the_first_task_every_select_presets_ignore_column',
    dataView.selects, [IMPORT_IGNORED, IMPORT_IGNORED, IMPORT_IGNORED]);
  check('data_row_keeps_the_first_task_the_preview_starts_with_the_first_row',
    dataView.preview[0], ['Alpha', 'Beta', '']);

  initImportDialog();
  const mappingHost = dialog['import-mapping'];
  const firstRowHost = dialog['import-first-row'];
  const headerRadio = dialog['import-first-row-header'];
  const dataRadio = dialog['import-first-row-data'];
  const input = dialog['import-file'];
  const pick = async (body) => {
    input.files = [{ name: 'f.csv', text: () => Promise.resolve(body) }];
    input.listeners.change();
    await tick();
  };
  const nameFirstColumn = () => {
    const select = mappingHost.children[0].children[0].children[0].children[0].children[0];
    select.value = IMPORT_KEY.NAME;
    select.listeners.change();
  };
  const choose = (radio) => {
    headerRadio.checked = radio === headerRadio;
    dataRadio.checked = radio === dataRadio;
    radio.listeners.change();
  };

  await pick(text);
  check('first_row_choice_redraws_the_preview_a_picked_file_starts_at_header_row',
    [firstRowHost.hidden, headerRadio.checked, shown(mappingHost).heads, shown(mappingHost).count],
    [false, true, ['Alpha', 'Beta'], '0 tasks will be created']);

  const [, , navigation] = mappingHost.children;
  navigation.children[1].listeners.click();
  check('first_row_choice_redraws_the_preview_the_choice_hides_after_the_first_step', firstRowHost.hidden, true);
  navigation.children[0].listeners.click();
  check('first_row_choice_redraws_the_preview_back_shows_the_choice_again', firstRowHost.hidden, false);

  nameFirstColumn();
  check('first_row_choice_redraws_the_preview_the_header_count_leaves_the_header_out',
    shown(mappingHost).count, '3 tasks will be created');

  choose(dataRadio);
  const switched = shown(mappingHost);
  check('first_row_choice_redraws_the_preview_data_row_redraws_the_heads_and_rows',
    [switched.heads, switched.preview[0], switched.selects], [['Column 1', 'Column 2', 'Column 3'], ['Alpha', 'Beta', ''], [IMPORT_IGNORED, IMPORT_IGNORED, IMPORT_IGNORED]]);
  check('first_row_choice_redraws_the_preview_data_row_redraws_the_count', switched.count, '0 tasks will be created');

  nameFirstColumn();
  check('first_row_choice_redraws_the_preview_data_row_counts_the_first_row_as_a_task',
    shown(mappingHost).count, '4 tasks will be created');

  choose(headerRadio);
  check('first_row_choice_redraws_the_preview_header_row_restores_the_heads',
    shown(mappingHost).heads, ['Alpha', 'Beta']);

  choose(dataRadio);
  nameFirstColumn();
  mappingHost.children[1].children[1].listeners.click();
  await tick();
  check('first_row_choice_redraws_the_preview_data_row_sends_the_first_row_as_a_task',
    apiCalls[0].body.rows.map((row) => row.name), ['Alpha', 'One', 'Two', 'Three']);
  check('first_row_choice_redraws_the_preview_the_radios_lock_while_sending',
    [headerRadio.disabled, dataRadio.disabled], [true, true]);
  const locked = shown(mappingHost).heads;
  choose(headerRadio);
  check('first_row_choice_redraws_the_preview_a_switch_while_sending_changes_nothing',
    shown(mappingHost).heads, locked);
  release();
  await tick();
  check('first_row_choice_redraws_the_preview_the_radios_unlock_and_hide_after_the_send',
    [headerRadio.disabled, dataRadio.disabled, firstRowHost.hidden, mappingHost.hidden], [false, false, true, true]);

  dataRadio.checked = true;
  headerRadio.checked = false;
  await pick(text);
  check('first_row_choice_redraws_the_preview_a_new_file_starts_at_header_row_again',
    [headerRadio.checked, dataRadio.checked, shown(mappingHost).heads], [true, false, ['Alpha', 'Beta']]);
  await pick('Task,Column\r\nOne,Todo\r\n');
  check('first_row_choice_redraws_the_preview_a_file_with_a_task_column_hides_the_choice',
    [firstRowHost.hidden, mappingHost.hidden], [true, true]);

  firstRowHost.hidden = false;
  openImportDialog();
  check('first_row_choice_redraws_the_preview_opening_the_dialog_hides_the_choice', firstRowHost.hidden, true);

  finish();
})();

const { slice } = require('./support/slice.js');

const elements = {};
const element = (id) => (elements[id] = elements[id] || { value: '', checked: false, hidden: true, focus: () => {} });
const header = { dataset: { columnName: 'Landed', gatePending: '1' } };
const document = {
  getElementById: element,
  querySelector: () => header,
};
const patches = [];
const toast = () => {};
const cssEscape = (value) => value;
const drained = (res) => res;
const columnConfigBag = () => ({});
const columnPropConfig = () => ({ due_dates: 'show' });
const api = (url, method, body) => {
  patches.push({ url, method, body });
  return Promise.resolve({ ok: false });
};
let editColumnId = null;
const window = { location: { reload: () => {} } };
eval(slice('  function openEditColumnDialog(id) {', '\n  // ---------- swimlanes'));

const { check, finish } = require('./support/check.js');

const run = async () => {
  openEditColumnDialog('c1');
  check('column_dialog_should_save_gate_pending: the dialog loads the saved flag', element('ec-gate-pending').checked, true);
  doSaveColumn();
  check('column_dialog_should_save_gate_pending: a checked toggle saves true', patches[0].body.gate_pending, true);

  element('ec-gate-pending').checked = false;
  doSaveColumn();
  check('column_dialog_should_save_gate_pending: an unchecked toggle saves false', patches[1].body.gate_pending, false);

  header.dataset.gatePending = '0';
  openEditColumnDialog('c1');
  check('column_dialog_should_save_gate_pending: an unflagged column loads unchecked', element('ec-gate-pending').checked, false);

  finish();
};
run();

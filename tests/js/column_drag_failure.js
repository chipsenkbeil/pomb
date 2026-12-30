const { block, slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const shown = [];
const toast = (message) => { shown.push(message); };
let reloads = 0;
const window = { location: { reload: () => { reloads++; } } };
let bandRow = null;
let sent = [];
let reply = null;

const makeParent = (names) => {
  const parent = {
    children: names.map((id) => ({ dataset: { columnId: id } })),
    querySelectorAll: () => [...parent.children],
    appendChild(el) { parent.children = parent.children.filter((child) => child !== el); parent.children.push(el); },
  };
  return parent;
};

let headRow = null;
let bodyRows = [];
const document = {
  getElementById: (id) => (id === 'column-headers-row' ? headRow : null),
  querySelectorAll: (selector) => (selector === '.board-table tbody tr' ? bodyRows : []),
  querySelector: (selector) => (selector === '.columnHeader-bandRow' ? bandRow : null),
};
const api = (path, method, body) => {
  sent.push([path, method, body]);
  return reply();
};
const drained = (res) => Promise.resolve(res);

const { saveColumnMove } = eval('(function () {' + block('  const applyColumnOrder = (order) => {', '\n  };\n')
  + slice('  const saveColumnMove', '  function initColumnSortable') + '\n return { saveColumnMove }; })()');

const ids = (parent) => parent.children.map((el) => el.dataset.columnId);

const dragMiddleColumnToTheEnd = () => {
  shown.length = 0;
  sent = [];
  reloads = 0;
  bandRow = null;
  headRow = makeParent(['a', 'b', 'c']);
  bodyRows = [makeParent(['a', 'b', 'c']), makeParent(['a', 'b', 'c'])];
  const dragged = headRow.children[1];
  headRow.appendChild(dragged);
  return { evt: { item: dragged }, previous: ['a', 'b', 'c'] };
};

(async () => {
  let drag = dragMiddleColumnToTheEnd();
  reply = () => Promise.resolve({ ok: false, status: 422 });
  await saveColumnMove(headRow, drag.evt, drag.previous);
  check('save_column_move_should_restore_the_order_when_the_save_is_refused',
    [ids(headRow), bodyRows.map(ids), shown, reloads], [['a', 'b', 'c'], [['a', 'b', 'c'], ['a', 'b', 'c']], ['Could not reorder columns.'], 0]);

  drag = dragMiddleColumnToTheEnd();
  reply = () => Promise.reject(new Error('network down'));
  await saveColumnMove(headRow, drag.evt, drag.previous);
  check('save_column_move_should_restore_the_order_when_the_request_errors',
    [ids(headRow), bodyRows.map(ids), shown, reloads], [['a', 'b', 'c'], [['a', 'b', 'c'], ['a', 'b', 'c']], ['Could not reorder columns.'], 0]);

  drag = dragMiddleColumnToTheEnd();
  reply = () => Promise.resolve({ ok: true, status: 200 });
  await saveColumnMove(headRow, drag.evt, drag.previous);
  check('save_column_move_should_keep_the_new_order_when_the_save_works',
    [ids(headRow), bodyRows.map(ids), sent, shown, reloads],
    [['a', 'c', 'b'], [['a', 'c', 'b'], ['a', 'c', 'b']], [['/api/columns/b/move', 'POST', { position: 2 }]], [], 0]);

  drag = dragMiddleColumnToTheEnd();
  bandRow = {};
  await saveColumnMove(headRow, drag.evt, drag.previous);
  check('save_column_move_should_reload_when_a_band_row_is_on_the_page', [reloads, shown], [1, []]);

  finish();
})();

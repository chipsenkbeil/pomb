var src = require('fs').readFileSync(process.argv[2], 'utf8');
var from = src.indexOf('  var BoardHistoryPage = (function () {');
var to = src.indexOf('  // Calendar report: tasks laid out by due date', from);
if (from < 0 || to < 0) throw new Error('page scripts not found');
var BoardHistoryPage, PrintBoard;
function escapeHtml(s) {
  return String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}
const phrases = {
  related: 'Relates to', blocked_by: 'Depends on', blocks: 'Required by', parent: 'Part of',
  child: 'Umbrella of',
};
var document = {
  querySelector: () => ({
    getAttribute: (name) => (name === 'data-relation-phrases' ? JSON.stringify(phrases) : null),
  }),
};
eval(src.slice(from, to));

const { check, finish } = require('./support/check.js');

var board = {
  board: { name: 'Work <1>' },
  columns: [
    { id: 'c1', name: 'Todo', is_done: false },
    { id: 'c2', name: 'Shipped', is_done: true },
  ],
  colors: [{ id: 'k1', value: 'yellow', label: 'Urgent' }, { id: 'k2', value: 'blue', label: 'Plain' }],
  users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bob' }],
  tasks: [
    { id: 't1', name: 'First', column_id: 'c1', position: 2, color_id: 'k1', member_ids: ['u1'],
      labels: ['api'], description: 'Write <it>', estimate_hours: 1.5, total_minutes: 75,
      timeline_start: '2026-10-01', timeline_end: '2026-10-03',
      subtasks: [{ name: 'a', done: true }, { name: 'b', done: false }],
      comments: [{ author: 'bob', body: 'hi' }],
      links: [{ kind: 'blocked_by', target_id: 't2' }, { kind: 'child', target_id: 't2' }] },
    { id: 't2', name: 'Second', column_id: 'c1', position: 1, color_id: 'k2', member_ids: [], labels: [] },
    { id: 't3', name: 'Old done', column_id: 'c2', position: 1, member_ids: ['u2'], labels: ['api'],
      completed_at: '2026-01-05T10:00:00Z' },
    { id: 't4', name: 'New done', column_id: 'c2', position: 2, member_ids: [], labels: [],
      completed_at: '2026-10-27T10:00:00Z' },
  ],
};
var now = new Date(2026, 9, 28, 12, 0);
function names(filters) {
  var f = { columns: ['c1', 'c2'], props: [], user: '', color: '', label: '', period: 'all' };
  Object.keys(filters).forEach(function (k) { f[k] = filters[k]; });
  return PrintBoard.selectTasks(board, f, now).map(function (t) { return t.name; });
}

check('tasks list by column then position', names({}), ['Second', 'First', 'Old done', 'New done']);
check('columns narrow the sheet', names({ columns: ['c2'] }), ['Old done', 'New done']);
check('user narrows', names({ user: 'u2' }), ['Old done']);
check('unassigned narrows', names({ user: '__unassigned__' }), ['Second', 'New done']);
check('color narrows', names({ color: 'k1' }), ['First']);
check('label narrows', names({ label: 'api' }), ['First', 'Old done']);
check('period keeps open tasks and recent done tasks', names({ period: 'this-month' }), ['Second', 'First', 'New done']);

var sheet = PrintBoard.sheetHtml(board, {
  columns: ['c1'], props: ['description', 'color', 'members', 'estimate', 'spent', 'labels',
    'timeline', 'subtasks', 'comments', 'relations'],
  user: '', color: '', label: '', period: 'all',
}, now);
check('one block per task', (sheet.match(/<section class="print-task">/g) || []).length, 2);
check('the board name is escaped', sheet.indexOf('Work &lt;1&gt;') >= 0, true);
check('the description is escaped', sheet.indexOf('Write &lt;it&gt;') >= 0, true);
check('estimate and spent', sheet.indexOf('1h 30m') >= 0 && sheet.indexOf('1h 15m') >= 0, true);
check('relation names the other task', sheet.indexOf('Depends on Second') >= 0, true);
check('a child link prints its server phrase', sheet.indexOf('Umbrella of Second') >= 0, true);
check('a date-only timeline prints as stored', sheet.indexOf('2026-10-01 to 2026-10-03') >= 0, true);
check('members and color', sheet.indexOf('ann') >= 0 && sheet.indexOf('Urgent') >= 0, true);

var bare = PrintBoard.sheetHtml(board, {
  columns: ['c1'], props: [], user: '', color: '', label: '', period: 'all',
}, now);
check('a block holds only the chosen properties', bare.indexOf('<dl>') < 0, true);
check('an empty result says so', PrintBoard.sheetHtml(board, {
  columns: ['c3'], props: [], user: '', color: '', label: '', period: 'all',
}, now).indexOf('No tasks match the filters.') >= 0, true);
const noColumns = PrintBoard.sheetHtml(board, {
  columns: [], props: [], user: '', color: '', label: '', period: 'all',
}, now);
check('choose_a_column_when_none_is_selected', noColumns.indexOf('Choose at least one column to print.') >= 0, true);
check('choose_a_column_when_none_is_selected also drops the filter message', noColumns.indexOf('No tasks match the filters.') < 0, true);

check('print_starts_from_board_filter user', PrintBoard.startFilters(board, {
  user: 'user:u2', color: 'all', labels: [],
}).user, 'u2');
check('print_starts_from_board_filter unassigned', PrintBoard.startFilters(board, {
  user: 'unassigned', color: 'all', labels: [],
}).user, '__unassigned__');
check('print_starts_from_board_filter unknown user', PrintBoard.startFilters(board, {
  user: 'user:u9', color: 'all', labels: [],
}).user, '');
check('print_starts_from_board_filter color value maps to the id', PrintBoard.startFilters(board, {
  user: 'all', color: 'blue', labels: [],
}).color, 'k2');
check('print_starts_from_board_filter one label', PrintBoard.startFilters(board, {
  user: 'all', color: 'all', labels: ['api'],
}).label, 'api');
check('print_starts_from_board_filter several labels stay at All', PrintBoard.startFilters(board, {
  user: 'all', color: 'all', labels: ['api', 'web'],
}).label, '');
check('print_starts_from_board_filter a label no task holds stays at All', PrintBoard.startFilters(board, {
  user: 'all', color: 'all', labels: ['web'],
}).label, '');
check('print_starts_from_board_filter timer user stays at All', PrintBoard.startFilters(board, {
  user: 'timer', color: 'all', labels: [],
}).user, '');
check('print_starts_from_board_filter unknown color stays at All', PrintBoard.startFilters(board, {
  user: 'all', color: 'green', labels: [],
}).color, '');
check('print_starts_unfiltered', PrintBoard.startFilters(board, {
  user: 'all', color: 'all', labels: [],
}), { user: '', color: '', label: '' });
check('print_starts_unfiltered without a filter object', PrintBoard.startFilters(board), {
  user: '', color: '', label: '',
});

const stubs = {};
const stub = (id) => {
  if (stubs[id]) return stubs[id];
  const el = {
    id, value: '', hidden: true, options: [], children: [],
    classList: { add: () => {}, remove: () => {} },
    addEventListener: () => {}, setAttribute: () => {},
    appendChild(child) { this.options.push(child); },
  };
  Object.defineProperty(el, 'innerHTML', {
    get: () => '', set: () => { el.options = []; },
  });
  stubs[id] = el;
  return el;
};
document.getElementById = stub;
document.createElement = () => ({ value: '', textContent: '', selected: false });
document.addEventListener = () => {};
document.body = { appendChild: () => {}, classList: { add: () => {}, remove: () => {} } };
const apiJson = () => Promise.resolve({ ok: true, json: () => Promise.resolve(board) });
const toast = (message) => { throw new Error(message); };
PrintBoard.open('b1', { user: 'user:u2', color: 'blue', labels: ['api'] });
setTimeout(() => {
  check('print_starts_from_board_filter open sets the selects', [
    stub('print-board-user').value, stub('print-board-color').value, stub('print-board-label').value,
  ], ['u2', 'k2', 'api']);
  finish();
}, 20);

const { slice, block } = require('./support/slice.js');
const pageScripts = slice('  var BoardHistoryPage = (function () {', '  // Calendar report: tasks laid out by due date');
const chromeSrc = block('  var BoardChrome = {', '\n  };');
var BoardHistoryPage, PrintBoard, BoardChrome;
function escapeHtml(s) {
  return String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}
const phrases = {
  related: 'Relates to', blocked_by: 'Depends on', blocks: 'Required by', parent: 'Part of',
  child: 'Umbrella of',
};
const elements = {};
const bodyClasses = [];
const filterControls = {};
const checkedLabels = [];
const element = (id) => {
  if (elements[id]) return elements[id];
  const el = {
    id, hidden: true, html: '', options: [], listeners: {}, chosen: undefined, attributes: {},
    classList: { add: () => {}, remove: () => {} },
    addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); },
    setAttribute(name, value) { this.attributes[name] = value; },
    appendChild(child) { this.options.push(child); },
  };
  Object.defineProperty(el, 'value', {
    get: () => {
      if (el.chosen !== undefined) return el.chosen;
      return el.options.length ? el.options[0].value : '';
    },
    set: (v) => { el.chosen = el.options.some((o) => o.value === v) ? v : ''; },
  });
  Object.defineProperty(el, 'innerHTML', {
    get: () => el.html,
    set: (v) => {
      el.html = v;
      el.options = [];
      el.chosen = undefined;
    },
  });
  elements[id] = el;
  return el;
};
var document = {
  querySelector: () => ({
    getAttribute: (name) => (name === 'data-relation-phrases' ? JSON.stringify(phrases) : null),
  }),
  getElementById: (id) => filterControls[id] || element(id),
  querySelectorAll: (selector) => (selector === 'input[name="f-label"]:checked' ? checkedLabels : []),
  createElement: () => ({ value: '', textContent: '', selected: false }),
  addEventListener: () => {},
  body: {
    appendChild: () => {},
    classList: { add: (name) => { bodyClasses.push(name); }, remove: () => {} },
  },
};
let board = null;
let loadStatus = 200;
const apiPaths = [];
const apiJson = (path) => {
  apiPaths.push(path);
  return Promise.resolve({
    ok: loadStatus === 200, status: loadStatus, json: () => Promise.resolve(board),
  });
};
const toasts = [];
const toast = (message) => { toasts.push(message); };
const boardId = () => 'b1';
eval(pageScripts);
eval(chromeSrc);

const RealDate = Date;
Date = class extends RealDate {
  constructor(...args) { super(...(args.length ? args : [2026, 9, 28, 12, 0])); }
  static now() { return new RealDate(2026, 9, 28, 12, 0).getTime(); }
};

const { check, finish } = require('./support/check.js');

const boardData = () => ({
  board: { name: 'Work <1>' },
  columns: [
    { id: 'c1', name: 'Todo', is_done: false },
    { id: 'c2', name: 'Shipped', is_done: true },
  ],
  colors: [{ id: 'k1', value: 'yellow', label: 'Urgent' }, { id: 'k2', value: 'blue', label: 'Plain' }],
  users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bob' }],
  tasks: [
    { id: 't1', name: 'First', column_id: 'c1', position: 2, color_id: 'k1',
      labels: ['api'], description: 'Write <it>', estimate_hours: 1.5, total_minutes: 75,
      timeline_start: '2026-10-01', timeline_end: '2026-10-03',
      subtasks: [{ name: 'a', done: true }, { name: 'b', done: false }],
      comments: [{ author: 'bob', body: 'hi' }],
      links: [{ kind: 'blocked_by', target_id: 't2' }, { kind: 'child', target_id: 't2' }] },
    { id: 't2', name: 'Second', column_id: 'c1', position: 1, color_id: 'k2', labels: [] },
    { id: 't3', name: 'Old done', column_id: 'c2', position: 1, labels: ['api'],
      completed_at: '2026-01-05T10:00:00Z' },
    { id: 't4', name: 'New done', column_id: 'c2', position: 2, labels: [],
      completed_at: '2026-10-27T10:00:00Z' },
  ],
});

const flush = () => new Promise((resolve) => setImmediate(resolve));
const fire = (id) => { element(id).listeners.change.forEach((fn) => fn()); };
const openSheet = async (active) => {
  board = boardData();
  PrintBoard.open('b1', active);
  await flush();
};
const sheet = () => element('print-board-sheet').innerHTML;
const names = () => (sheet().match(/<h3>[^<]*<\/h3>/g) || []).map((h) => h.slice(4, -5));
const pick = (id, wanted) => {
  element(id).options.forEach((o) => { o.selected = wanted.indexOf(o.value) !== -1; });
  fire(id);
};
const choose = (id, value) => {
  element(id).value = value;
  fire(id);
};
const startedWith = () => [
  element('print-board-color').value, element('print-board-label').value, names(),
];

(async () => {
  await openSheet();
  check('the dialog opens with the filters panel shown',
    [element('print-board-dialog').hidden, element('print-board-filters').hidden, bodyClasses], [false, false, ['print-board-open']]);
  check('every column and property starts selected',
    [element('print-board-columns').options.map((o) => o.selected), element('print-board-props').options.every((o) => o.selected)],
    [[true, true], true]);
  check('tasks list by column then position', names(), ['Second', 'First', 'Old done', 'New done']);
  pick('print-board-columns', ['c2']);
  check('columns narrow the sheet', names(), ['Old done', 'New done']);
  pick('print-board-columns', ['c1', 'c2']);
  choose('print-board-color', 'k1');
  check('color narrows', names(), ['First']);
  choose('print-board-color', '');
  choose('print-board-label', 'api');
  check('label narrows', names(), ['First', 'Old done']);
  choose('print-board-label', '');
  choose('print-board-period', 'this-month');
  check('period keeps open tasks and recent done tasks', names(), ['Second', 'First', 'New done']);
  choose('print-board-period', 'all');

  pick('print-board-columns', ['c1']);
  const html = sheet();
  check('one block per task', (html.match(/<section class="print-task">/g) || []).length, 2);
  check('the board name is escaped', html.indexOf('Work &lt;1&gt;') >= 0, true);
  check('the description is escaped', html.indexOf('Write &lt;it&gt;') >= 0, true);
  check('estimate and spent', html.indexOf('1h 30m') >= 0 && html.indexOf('1h 15m') >= 0, true);
  check('relation names the other task', html.indexOf('Depends on Second') >= 0, true);
  check('a child link prints its server phrase', html.indexOf('Umbrella of Second') >= 0, true);
  check('a date-only timeline prints as stored', html.indexOf('2026-10-01 to 2026-10-03') >= 0, true);
  check('color prints and members do not', [html.indexOf('Urgent') >= 0, html.indexOf('ann') >= 0], [true, false]);

  pick('print-board-props', []);
  check('a block holds only the chosen properties', sheet().indexOf('<dl>') < 0, true);
  pick('print-board-props', ['labels']);
  check('a chosen property prints its row', sheet().indexOf('<dt>Labels</dt><dd>api</dd>') >= 0, true);

  choose('print-board-color', 'k2');
  choose('print-board-label', 'api');
  check('an empty result says so', sheet().indexOf('No tasks match the filters.') >= 0, true);
  choose('print-board-color', '');
  choose('print-board-label', '');

  pick('print-board-columns', []);
  check('choose_a_column_when_none_is_selected', sheet().indexOf('Choose at least one column to print.') >= 0, true);
  check('choose_a_column_when_none_is_selected also drops the filter message',
    sheet().indexOf('No tasks match the filters.') < 0, true);

  await openSheet({ user: 'user:u2', color: 'all', labels: [] });
  check('print_starts_from_board_filter leaves the user out', startedWith(),
    ['', '', ['Second', 'First', 'Old done', 'New done']]);
  await openSheet({ user: 'all', color: 'blue', labels: [] });
  check('print_starts_from_board_filter color value maps to the id', startedWith(), ['k2', '', ['Second']]);
  await openSheet({ user: 'all', color: 'all', labels: ['api'] });
  check('print_starts_from_board_filter one label', startedWith(), ['', 'api', ['First', 'Old done']]);
  await openSheet({ user: 'all', color: 'all', labels: ['api', 'web'] });
  check('print_starts_from_board_filter several labels stay at All', startedWith(),
    ['', '', ['Second', 'First', 'Old done', 'New done']]);
  await openSheet({ user: 'all', color: 'all', labels: ['web'] });
  check('print_starts_from_board_filter a label no task holds stays at All', startedWith(),
    ['', '', ['Second', 'First', 'Old done', 'New done']]);
  await openSheet({ user: 'all', color: 'green', labels: [] });
  check('print_starts_from_board_filter unknown color stays at All', startedWith(),
    ['', '', ['Second', 'First', 'Old done', 'New done']]);
  await openSheet({ user: 'all', color: 'all', labels: [] });
  check('print_starts_unfiltered', startedWith(), ['', '', ['Second', 'First', 'Old done', 'New done']]);
  await openSheet();
  check('print_starts_unfiltered without a filter object', startedWith(),
    ['', '', ['Second', 'First', 'Old done', 'New done']]);
  await openSheet({ user: 'user:u2', color: 'blue', labels: ['api'] });
  check('print_starts_from_board_filter open sets the selects', [
    element('print-board-color').value, element('print-board-label').value,
  ], ['k2', 'api']);

  board = boardData();
  apiPaths.length = 0;
  filterControls['f-user'] = { tagName: 'SELECT', value: 'timer' };
  filterControls['f-color'] = { tagName: 'SELECT', value: 'yellow' };
  checkedLabels.push({ value: 'api' });
  BoardChrome.reportAction('print', 'Print');
  await flush();
  check('print_starts_from_board_filter reportAction loads the board it names', apiPaths,
    ['/api/boards/b1/export-data']);
  check('print_starts_from_board_filter reportAction hands the color and label over', startedWith(),
    ['k1', 'api', ['First']]);
  filterControls['f-user'].value = 'yellow';
  filterControls['f-color'].value = 'all';
  checkedLabels.length = 0;
  BoardChrome.reportAction('print', 'Print');
  await flush();
  check('print_starts_from_board_filter reportAction reads the color from f-color alone', startedWith(),
    ['', '', ['Second', 'First', 'Old done', 'New done']]);

  const before = sheet();
  loadStatus = 500;
  await openSheet();
  check('a board that fails to load toasts and keeps the last sheet', [toasts, sheet() === before],
    [['Could not load the board to print.'], true]);
  loadStatus = 200;
  finish();
})();

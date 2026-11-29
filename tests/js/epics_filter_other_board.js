const src = require('fs').readFileSync(process.argv[2], 'utf8');
const start = src.indexOf('  var BoardChrome = {');
const end = src.indexOf('\n  };', start) + '\n  };'.length;
if (start < 0 || end < start) throw new Error('BoardChrome not found');

const store = () => {
  const m = {};
  return {
    getItem: (k) => (k in m ? m[k] : null),
    setItem: (k, v) => { m[k] = String(v); },
    removeItem: (k) => { delete m[k]; },
  };
};

const classes = () => {
  const set = {};
  return {
    toggle: (name, on) => { set[name] = on === undefined ? !set[name] : !!on; },
    contains: (name) => !!set[name],
  };
};

const card = (id, epicId) => {
  const tag = epicId ? { dataset: { epicId } } : null;
  return {
    dataset: { taskId: id, labels: '[]', filterFields: '{}', memberIds: '', dueAt: '' },
    style: {},
    classList: classes(),
    closest: () => null,
    querySelector: (sel) => (sel === '.card-epic-tag' ? tag : null),
  };
};

const node = (tag) => {
  const el = {
    tagName: tag, children: [], dataset: {}, style: {}, className: '', listeners: {}, parentNode: null,
    classList: classes(),
    appendChild: (child) => { child.parentNode = el; el.children.push(child); return child; },
    insertBefore: (child, ref) => {
      child.parentNode = el;
      const at = el.children.indexOf(ref);
      el.children.splice(at < 0 ? el.children.length : at, 0, child);
      return child;
    },
    remove: () => {
      if (!el.parentNode) return;
      el.parentNode.children.splice(el.parentNode.children.indexOf(el), 1);
      el.parentNode = null;
    },
    setAttribute: () => {},
    addEventListener: (type, fn) => { el.listeners[type] = fn; },
  };
  return el;
};

const findAll = (el, cls, out = []) => {
  if ((' ' + el.className + ' ').indexOf(' ' + cls + ' ') !== -1) out.push(el);
  (el.children || []).forEach((child) => findAll(child, cls, out));
  return out;
};

const find = (el, cls) => findAll(el, cls)[0] || null;

const load = (epics) => {
  const cards = [card('1', 'e1'), card('2', 'e2'), card('3', null), card('4', 'e1')];
  cards.forEach((c) => { c.classList.toggle('task-card', true); c.hidden = false; });
  const scroll = node('div');
  const table = node('div');
  table.className = 'board-table-wrap';
  scroll.appendChild(table);
  const list = node('div');
  list.className = 'task-list';
  cards.forEach((c) => list.appendChild(c));
  table.appendChild(list);
  const opened = [];
  const els = {
    'f-user': { value: 'all' },
    'f-color': { value: 'all' },
    'f-date': { value: 'all' },
    'f-epic': { value: '' },
    'filter-btn': { classList: classes() },
    'filter-panel': { hidden: true },
  };
  const document = {
    getElementById: (id) => els[id] || null,
    querySelector: (sel) => (sel === '.board-table-wrap' ? table : null),
    querySelectorAll: (sel) => {
      if (sel === '.task-card') return cards;
      if (sel === '.epic-other-group') return findAll(scroll, 'epic-other-group');
      if (sel === '.filter-fold') return findAll(scroll, 'filter-fold');
      if (sel === '.task-list') return [list];
      return [];
    },
    createElement: node,
  };
  const window = { sessionStorage: store(), localStorage: store(), addEventListener: () => {} };
  const boardId = () => 'b1';
  const openModal = (id) => { opened.push(id); };
  const chrome = eval('(function () {' + src.slice(start, end) + '\n return BoardChrome; })()');
  chrome.syncLegendFilter = () => {};
  chrome.loadFilterLabels = () => {};
  chrome.addDateOptions = () => {};
  chrome.initFilterBookmarks = () => {};
  chrome.positionFilterPanel = () => {};
  chrome.epics = epics;
  return { chrome, scroll, list, opened };
};

const { check, finish } = require('./support/check.js');

const others = [
  { id: 'x1', name: 'Other card', board_id: 'b2', board_name: 'Ops', done: false },
  { id: 'x2', name: 'Finished card', board_id: 'b3', board_name: 'Web', done: true },
];
const epics = () => [
  { id: 'e1', name: 'One', closed: false, other_board_children: others },
  { id: 'e2', name: 'Two', closed: false, other_board_children: [] },
  { id: 'e3', name: 'Three', closed: false },
];
const groups = (p) => findAll(p.scroll, 'epic-other-group');
const folds = (p) => findAll(p.scroll, 'filter-fold').map((f) => f.textContent);

let page = load(epics());
page.chrome.applyFilter();
check('epics_filter_other_board: no filter shows no group', groups(page).length, 0);

page.chrome.filterOnEpic('e1');
const group = groups(page)[0];
const buttons = findAll(group, 'epic-other-child');
check('epics_filter_other_board: the filter shows one group', groups(page).length, 1);
check('epics_filter_other_board: the group sits before the board table', page.scroll.children.indexOf(group), 0);
check('epics_filter_other_board: the group has a heading', find(group, 'epic-other-heading').textContent, 'On other boards');
check('epics_filter_other_board: the group lists each child with its board', buttons.map((b) => [find(b, 'epic-other-name').textContent, find(b, 'epic-other-tag').textContent]), [['Other card', 'Ops'], ['Finished card', 'Web']]);
check('epics_filter_other_board: a done child is marked done', buttons.map((b) => [b.className.indexOf('is-done') !== -1, !!find(b, 'epic-other-done')]), [[false, false], [true, true]]);
buttons[1].listeners.click();
check('epics_filter_other_board: a child button opens its card', page.opened, ['x2']);

page.chrome.filterOnEpic('e1');
check('epics_filter_other_board: syncing again keeps one group', groups(page).length, 1);

page.chrome.filterOnEpic('');
check('epics_filter_other_board: clearing the filter removes the group', groups(page).length, 0);

page.chrome.filterOnEpic('e1');
page.chrome.filterOnEpic('e2');
check('epics_filter_other_board: an epic with an empty list removes the group', groups(page).length, 0);
page.chrome.filterOnEpic('e1');
page.chrome.filterOnEpic('e3');
check('epics_filter_other_board: an epic with no list removes the group', groups(page).length, 0);
page.chrome.filterOnEpic('gone');
check('epics_filter_other_board: an unknown epic shows no group', groups(page).length, 0);

const plain = load(epics().map((e) => ({ id: e.id, name: e.name, closed: false })));
plain.chrome.filterOnEpic('e1');
page = load(epics());
page.chrome.filterOnEpic('e1');
check('epics_filter_other_board: the fold rows are the same with or without the group', folds(page), folds(plain));
check('epics_filter_other_board: the board folds the cards outside the epic', folds(page), ['2 other cards']);

finish();

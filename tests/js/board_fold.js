const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const FRAGMENT = '#FRAGMENT';

class El {
  constructor(tag, { classes = [], data = {}, attrs = {} } = {}) {
    this.tagName = tag.toUpperCase();
    this.childNodes = [];
    this.parent = null;
    this.attrs = { ...attrs };
    this.dataset = { ...data };
    this.classes = new Set(classes);
    this.style = { vars: {}, setProperty: (name, value) => { this.style.vars[name] = value; } };
    this.hidden = false;
    this.textContent = '';
    this.classList = {
      toggle: (name, on) => { if (on) this.classes.add(name); else this.classes.delete(name); },
      contains: (name) => this.classes.has(name),
    };
    if (this.tagName === 'TEMPLATE') this.content = new El(FRAGMENT);
  }

  get children() { return this.childNodes.slice(); }
  get firstChild() { return this.childNodes[0] || null; }
  get title() { return this.attrs.title; }
  set title(value) { this.attrs.title = value; }
  set className(value) { this.classes = new Set(value.split(' ')); }

  insertBefore(node, ref) {
    const incoming = node.tagName === FRAGMENT ? node.childNodes.splice(0) : [node.remove()];
    incoming.forEach((child) => { child.parent = this; });
    const at = ref ? this.childNodes.indexOf(ref) : this.childNodes.length;
    this.childNodes.splice(at, 0, ...incoming);
    return node;
  }

  appendChild(node) { return this.insertBefore(node, null); }

  remove() {
    if (this.parent) this.parent.childNodes.splice(this.parent.childNodes.indexOf(this), 1);
    this.parent = null;
    return this;
  }

  setAttribute(name, value) { this.attrs[name] = String(value); }
  getAttribute(name) { return this.attrs[name]; }
  removeAttribute(name) { delete this.attrs[name]; }

  closest(tag) {
    let at = this;
    while (at && at.tagName !== tag.toUpperCase()) at = at.parent;
    return at;
  }

  querySelectorAll(selector) {
    const cls = /^\.([\w-]+)$/.exec(selector);
    if (!cls) throw new Error('fake DOM cannot match ' + selector);
    const found = [];
    const walk = (node) => node.childNodes.forEach((child) => {
      if (child.classes.has(cls[1])) found.push(child);
      walk(child);
    });
    walk(this);
    return found;
  }

  querySelector(selector) { return this.querySelectorAll(selector)[0] || null; }

  shape() {
    return this.childNodes.map((child) => child.classes.size ? [...child.classes][0] : child.tagName.toLowerCase());
  }
}

const el = (tag, opts, ...kids) => {
  const node = new El(tag, opts);
  kids.forEach((kid) => node.appendChild(kid));
  return node;
};
const cls = (name, ...kids) => el('span', { classes: [name] }, ...kids);
const template = (...kids) => {
  const tpl = el('template');
  kids.forEach((kid) => tpl.content.appendChild(kid));
  return tpl;
};

const events = [];
const table = el('table');
let headers = [];
let cells = [];
let order = [];
let reply = null;

const headerFixture = (id, name, collapsed) => {
  const strip = () => [cls('columnHeader-titleRow', cls('columnHeader-countBadge'))];
  const full = () => [cls('columnHeader-titleRow', cls('columnHeader-name')), cls('columnHeader-marks'), cls('columnHeader-add')];
  const th = el('th', { data: { columnId: id, columnName: name, collapsed: collapsed ? '1' : '0' }, classes: ['columnHeader'] },
    ...(collapsed ? strip() : full()), template(...(collapsed ? full() : strip())));
  if (collapsed) th.classes.add('columnHeader--collapsed');
  return th;
};

const cellFixture = (columnId, laneId, collapsed, withHead) => {
  const td = el('td', { data: { columnId, swimlaneId: laneId }, classes: ['board-cell'] });
  if (withHead) td.appendChild(cls('lane-cellHead', el('button', { classes: ['lane-chevron--cell'] })));
  const list = cls('task-list');
  td.appendChild(list);
  if (collapsed) td.classes.add('board-cell--collapsed');
  return td;
};

const laneFixture = (id, name, folded, withHead, withLabel = true) => {
  const row = el('tr', { classes: ['swimlane-row'] });
  const open = () => [el('button', { classes: ['lane-chevron'] }), cls('swimlane-name')];
  const shut = () => [el('button', { classes: ['swimlane-expand'] })];
  const label = el('th', { data: { swimlaneId: id, collapsed: folded ? '1' : '0' }, classes: ['swimlane-label'] },
    ...(folded ? shut() : open()), template(...(folded ? open() : shut())));
  if (withLabel) row.appendChild(label);
  const laneCells = ['c1', 'c2'].map((col) => cellFixture(col, id, false, withHead));
  laneCells.forEach((td) => row.appendChild(td));
  if (folded) row.classes.add('swimlane-row--folded');
  order.push(el('span', { data: { laneId: id, laneName: name, laneCollapsed: folded ? '1' : '0' } }));
  return { row, label, laneCells };
};

const query = (selector) => {
  let hit;
  if (selector === '.board-table') return [table];
  if (selector === '#column-headers-row .columnHeader') return headers;
  if ((hit = /^\.columnHeader\[data-column-id="(.+)"\]$/.exec(selector))) return headers.filter((th) => th.dataset.columnId === hit[1]);
  if ((hit = /^td\.board-cell\[data-column-id="(.+)"\]$/.exec(selector))) return cells.filter((td) => td.dataset.columnId === hit[1]);
  if ((hit = /^td\.board-cell\[data-swimlane-id="(.+)"\]$/.exec(selector))) return cells.filter((td) => td.dataset.swimlaneId === hit[1]);
  if ((hit = /^#lane-order \[data-lane-id="(.+)"\]$/.exec(selector))) return order.filter((span) => span.dataset.laneId === hit[1]);
  throw new Error('fake document cannot match ' + selector);
};

const document = {
  createElement: (tag) => new El(tag),
  createDocumentFragment: () => new El(FRAGMENT),
  querySelector: (selector) => query(selector)[0] || null,
  querySelectorAll: query,
};
const chromeCalls = [];
const window = {
  BoardChrome: {
    bindColumnMarks: (marks) => { chromeCalls.push('bind'); marks.bound = true; },
    refreshMarks: () => { chromeCalls.push('marks'); },
    refreshFilteredCounts: () => { chromeCalls.push('counts'); },
  },
};
const cssEscape = (value) => value;
const toast = (text, detail) => { events.push(['toast', text, detail]); };
const api = (url, method, body) => {
  events.push(['api', url, method, body]);
  return reply();
};
const laneById = (id) => {
  const span = order.find((s) => s.dataset.laneId === id);
  return span ? { id, name: span.dataset.laneName, collapsed: span.dataset.laneCollapsed === '1' } : null;
};
eval(slice('  function drained(', '\n  var toastTimer'));
eval(slice('  function refusalMessage(', '\n  function reloadWithRefusal'));
eval(slice('  // swap a column header or a lane label', '\n  // clamp a fixed-position popup'));
eval(slice('    function toggleColumnCollapsed(', '\n    // "Show details"'));
eval(slice('  // fold or unfold a lane the way', '\n  function moveSwimlane'));

const answer = (ok, text) => () => Promise.resolve({ ok, text: () => Promise.resolve(text || '') });
const rejected = () => Promise.reject(new Error('offline'));
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const resetColumns = () => {
  events.length = 0;
  chromeCalls.length = 0;
  headers = [headerFixture('c1', 'Open', false), headerFixture('c2', 'Queue', true)];
  cells = [cellFixture('c1', 'l1', false, true), cellFixture('c2', 'l1', true, true)];
  table.style.vars = {};
};

const resetLanes = (withHead, withLabel = true) => {
  events.length = 0;
  order = [];
  const open = laneFixture('l1', 'Ops', false, withHead, withLabel);
  const shut = laneFixture('l2', 'Dev', true, withHead, withLabel);
  cells = [...open.laneCells, ...shut.laneCells];
  return { open, shut };
};

(async () => {
  resetColumns();
  const [open, strip] = headers;
  const openParts = open.childNodes.filter((n) => n.tagName !== 'TEMPLATE');
  reply = answer(true);
  toggleColumnCollapsed('c1');
  check('collapsing a column swaps its header for the strip before the save answers',
    [open.dataset.collapsed, open.classes.has('columnHeader--collapsed'), open.shape()], ['1', true, ['columnHeader-titleRow', 'template']]);
  check('collapsing a column makes the header a focusable button',
    [open.getAttribute('tabindex'), open.getAttribute('role'), open.getAttribute('aria-expanded')], ['0', 'button', 'false']);
  check('collapsing a column turns its body cells into strips with the name box',
    [cells[0].classes.has('board-cell--collapsed'), cells[0].title, cells[0].firstChild.shape()], [true, 'Open / Click to expand', ['collapsedColumn-name']]);
  check('collapsing a column counts the strips for the table',
    table.style.vars, { '--expanded-columns': '0', '--collapsed-columns': '2' });
  check('collapsing a column rebinds the marks and recounts through the board chrome',
    chromeCalls, ['marks', 'counts']);
  await settle();
  check('collapsing a column saves collapsed true once and keeps the fold',
    [events.filter((e) => e[0] === 'api'), open.dataset.collapsed], [[['api', '/api/columns/c1', 'PATCH', { collapsed: true }]], '1']);

  reply = answer(true);
  toggleColumnCollapsed('c1');
  check('expanding the column again puts back the very header parts it parked',
    open.childNodes.filter((n) => n.tagName !== 'TEMPLATE').every((n, i) => n === openParts[i]), true);
  check('expanding a column drops the strip attributes and the strip cell',
    [open.getAttribute('tabindex'), open.title, cells[0].classes.has('board-cell--collapsed'), cells[0].title, cells[0].querySelector('.collapsedColumn-nameBox')], [undefined, undefined, false, undefined, null]);
  await settle();

  events.length = 0;
  chromeCalls.length = 0;
  toggleColumnCollapsed('c2');
  check('expanding a column that loaded collapsed shows the full header with its marks and add button',
    [strip.dataset.collapsed, strip.shape()], ['0', ['columnHeader-titleRow', 'columnHeader-marks', 'columnHeader-add', 'template']]);
  check('expanding a column that loaded collapsed binds its new marks',
    [strip.querySelector('.columnHeader-marks').bound, chromeCalls], [true, ['bind', 'marks', 'counts']]);
  check('expanding the last strip leaves no collapsed column in the table count',
    table.style.vars, { '--expanded-columns': '2', '--collapsed-columns': '0' });
  await settle();
  check('expanding a column saves collapsed false',
    events.filter((e) => e[0] === 'api'), [['api', '/api/columns/c2', 'PATCH', { collapsed: false }]]);

  resetColumns();
  reply = answer(false, JSON.stringify({ message: 'Column is locked' }));
  toggleColumnCollapsed('c1');
  await settle();
  check('a refused column save puts the header back and toasts the reason',
    [headers[0].dataset.collapsed, headers[0].shape(), cells[0].classes.has('board-cell--collapsed'), events.filter((e) => e[0] === 'toast')],
    ['0', ['columnHeader-titleRow', 'columnHeader-marks', 'columnHeader-add', 'template'], false, [['toast', 'Could not update the column.', 'Column is locked']]]);

  resetColumns();
  reply = rejected;
  toggleColumnCollapsed('c2');
  await settle();
  check('a column save that fails outright puts the strip back and toasts',
    [headers[1].dataset.collapsed, headers[1].classes.has('columnHeader--collapsed'), cells[1].classes.has('board-cell--collapsed'), events.filter((e) => e[0] === 'toast')],
    ['1', true, true, [['toast', 'Could not update the column.', undefined]]]);

  let lanes = resetLanes(true);
  reply = answer(true);
  toggleLaneFold('l1');
  check('folding a lane folds its row, label, lists and cell chevrons before the save answers',
    [lanes.open.row.classes.has('swimlane-row--folded'), lanes.open.label.dataset.collapsed, lanes.open.label.classes.has('swimlane-label--folded'),
      lanes.open.label.shape(), lanes.open.laneCells.map((td) => td.querySelector('.task-list').hidden),
      lanes.open.laneCells[0].querySelector('.lane-chevron--cell').getAttribute('aria-expanded'),
      lanes.open.laneCells[0].querySelector('.lane-chevron--cell').title,
      lanes.open.laneCells[0].querySelector('.lane-chevron--cell').getAttribute('aria-label'),
      order[0].dataset.laneCollapsed],
    [true, '1', true, ['swimlane-expand', 'template'], [true, true], 'false', 'Expand Ops', 'Expand swimlane Ops', '1']);
  await settle();
  check('folding a lane saves collapsed true',
    events.filter((e) => e[0] === 'api'), [['api', '/api/swimlanes/l1', 'PATCH', { collapsed: true }]]);

  events.length = 0;
  toggleLaneFold('l2');
  check('unfolding a lane that loaded folded shows the name and grip again and reopens the lists',
    [lanes.shut.row.classes.has('swimlane-row--folded'), lanes.shut.label.dataset.collapsed, lanes.shut.label.shape(),
      lanes.shut.laneCells.map((td) => td.querySelector('.task-list').hidden), order[1].dataset.laneCollapsed],
    [false, '0', ['lane-chevron', 'swimlane-name', 'template'], [false, false], '0']);
  await settle();
  check('unfolding a lane saves collapsed false',
    events.filter((e) => e[0] === 'api'), [['api', '/api/swimlanes/l2', 'PATCH', { collapsed: false }]]);

  lanes = resetLanes(true);
  reply = answer(false, JSON.stringify({ message: 'Lane is locked' }));
  toggleLaneFold('l1');
  await settle();
  check('a refused lane save unfolds the row again and toasts the reason',
    [lanes.open.row.classes.has('swimlane-row--folded'), lanes.open.label.shape(), lanes.open.laneCells.map((td) => td.querySelector('.task-list').hidden),
      order[0].dataset.laneCollapsed, events.filter((e) => e[0] === 'toast')],
    [false, ['lane-chevron', 'swimlane-name', 'template'], [false, false], '0', [['toast', 'Could not update the swimlane.', 'Lane is locked']]]);

  lanes = resetLanes(true);
  reply = rejected;
  toggleLaneFold('l2');
  await settle();
  check('a lane save that fails outright folds the row back and toasts',
    [lanes.shut.row.classes.has('swimlane-row--folded'), lanes.shut.label.dataset.collapsed, order[1].dataset.laneCollapsed, events.filter((e) => e[0] === 'toast')],
    [true, '1', '1', [['toast', 'Could not update the swimlane.', undefined]]]);

  lanes = resetLanes(false);
  reply = answer(true);
  toggleLaneFold('l1');
  await settle();
  check('a board with no lane headers keeps its rows and saves the fold',
    [lanes.open.row.classes.has('swimlane-row--folded'), lanes.open.label.shape(), order[0].dataset.laneCollapsed, events.filter((e) => e[0] === 'api')],
    [false, ['lane-chevron', 'swimlane-name', 'template'], '1', [['api', '/api/swimlanes/l1', 'PATCH', { collapsed: true }]]]);

  lanes = resetLanes(true, false);
  reply = answer(true);
  toggleLaneFold('l1');
  const chevron = lanes.open.laneCells[0].querySelector('.lane-chevron--cell');
  check('a lane with no label column folds its row, lists and cell chevrons',
    [lanes.open.row.classes.has('swimlane-row--folded'), lanes.open.laneCells.map((td) => td.querySelector('.task-list').hidden),
      chevron.getAttribute('aria-expanded'), chevron.title],
    [true, [true, true], 'false', 'Expand Ops']);
  await settle();

  resetColumns();
  reply = answer(true);
  toggleColumnCollapsed('gone');
  await settle();
  check('a column with no header on the page still saves collapsed true and changes nothing',
    [events.filter((e) => e[0] === 'api'), headers.map((th) => th.dataset.collapsed)],
    [[['api', '/api/columns/gone', 'PATCH', { collapsed: true }]], ['0', '1']]);

  finish();
})();

const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

class Node {
  constructor(tag, { classes = [], data = {}, attrs = {} } = {}) {
    this.tagName = tag.toUpperCase();
    this.childNodes = [];
    this.parentNode = null;
    this.attrs = { ...attrs };
    this.dataset = { ...data };
    this.classes = new Set(classes);
    this.hidden = false;
    this.textContent = '';
    this.title = '';
    this.classList = {
      toggle: (name, on) => { if (on) this.classes.add(name); else this.classes.delete(name); },
      contains: (name) => this.classes.has(name),
    };
  }

  get nextSibling() {
    if (!this.parentNode) return null;
    const siblings = this.parentNode.childNodes;
    return siblings[siblings.indexOf(this) + 1] || null;
  }

  get children() { return this.childNodes.slice(); }

  remove() {
    if (this.parentNode) this.parentNode.childNodes.splice(this.parentNode.childNodes.indexOf(this), 1);
    this.parentNode = null;
  }

  insertBefore(node, ref) {
    if (node.parentNode) node.parentNode.childNodes.splice(node.parentNode.childNodes.indexOf(node), 1);
    node.parentNode = this;
    const at = ref ? this.childNodes.indexOf(ref) : this.childNodes.length;
    this.childNodes.splice(at, 0, node);
    return node;
  }

  appendChild(node) { return this.insertBefore(node, null); }
  setAttribute(name, value) { this.attrs[name] = String(value); }
  getAttribute(name) { return this.attrs[name]; }

  closest(tag) {
    let at = this;
    while (at && at.tagName !== tag.toUpperCase()) at = at.parentNode;
    return at;
  }

  querySelectorAll(selector) {
    const key = { '[data-swimlane-id]': 'swimlaneId', '[data-lane-id]': 'laneId' }[selector];
    if (!key) throw new Error('fake node cannot match ' + selector);
    return this.childNodes.filter((child) => child.dataset[key] !== undefined);
  }
}

const node = (tag, opts, ...kids) => {
  const made = new Node(tag, opts);
  kids.forEach((kid) => made.appendChild(kid));
  return made;
};

const events = [];
const reloads = [];
let reply = null;
let tbody;
let filler;
let orderBox;
let archivedBox;
let layoutList;
let table;
let button;
let cells;

const laneIds = ['l1', 'l2', 'l3'];

const build = ({ collapsed = [], archived = false } = {}) => {
  events.length = 0;
  reloads.length = 0;
  cells = {};
  filler = node('tr', { classes: ['swimlane-filler'] });
  tbody = node('tbody');
  laneIds.forEach((id) => {
    cells[id] = node('td', { classes: ['board-cell'], data: { swimlaneId: id } });
    tbody.appendChild(node('tr', { classes: ['swimlane-row'] }, cells[id]));
  });
  tbody.appendChild(filler);
  orderBox = node('div');
  laneIds.forEach((id) => {
    orderBox.appendChild(node('span', {
      data: { laneId: id, laneName: id, laneCollapsed: collapsed.includes(id) ? '1' : '0' },
    }));
  });
  archivedBox = node('div');
  if (archived) archivedBox.appendChild(node('span', { data: { laneId: 'old', laneName: 'Old', taskCount: '0' } }));
  layoutList = node('ul');
  laneIds.forEach((id) => layoutList.appendChild(node('li', { data: { swimlaneId: id } })));
  table = node('table', { classes: ['board-table'] });
  button = node('button', { attrs: { 'aria-pressed': 'false' } });
  button.textContent = '−';
  button.title = 'Fold the swimlane names';
};

const rowIds = () => tbody.childNodes.map((row) => (row === filler ? 'filler' : row.childNodes[0].dataset.swimlaneId));
const spanIds = () => orderBox.childNodes.map((span) => span.dataset.laneId);
const listIds = () => layoutList.childNodes.map((li) => li.dataset.swimlaneId || li.classes.has('layout-list-inline') && 'inline');
const apis = () => events.filter((e) => e[0] === 'api');
const toasts = () => events.filter((e) => e[0] === 'toast').map((e) => e[1]);
const toastPairs = () => events.filter((e) => e[0] === 'toast').map((e) => [e[1], e[2]]);

const document = {
  querySelector: (selector) => {
    let hit;
    if (selector === '.board-table') return table;
    if (selector === '.swimlane-filler') return filler;
    if ((hit = /^td\.board-cell\[data-swimlane-id="(.+)"\]$/.exec(selector))) return cells[hit[1]] || null;
    if (selector === '#archived-lanes [data-lane-id]') return archivedBox.childNodes[0] || null;
    throw new Error('fake document cannot match ' + selector);
  },
  querySelectorAll: (selector) => {
    if (selector === '#lane-order [data-lane-id]') return orderBox.childNodes.slice();
    if (selector === '#layout-swimlanes-list .layout-list-inline') {
      return layoutList.childNodes.filter((li) => li.classes.has('layout-list-inline'));
    }
    if (selector === '#layout-swimlanes-list [data-swimlane-id][hidden]') {
      return layoutList.childNodes.filter((li) => li.dataset.swimlaneId !== undefined && li.hidden);
    }
    throw new Error('fake document cannot match ' + selector);
  },
  getElementById: (id) => (id === 'layout-swimlanes-list' ? layoutList : null),
};
const window = { location: { reload: () => reloads.push('reload') } };
const cssEscape = (value) => value;
const boardId = () => 'b1';
const toast = (text, detail) => { events.push(['toast', text, detail]); };
const api = (url, method, body) => {
  events.push(['api', url, method, body]);
  return reply();
};
const sortables = [];
class Sortable {
  constructor(el, options) { sortables.push({ el, options }); }
}

eval(slice('  function drained(', '\n  var toastTimer'));
eval(slice('  function refusalMessage(', '\n  function timerJson'));
eval(slice('  function foldAndSave(', '\n  function foldCellStrip'));
eval(slice('  function laneOrder(', '\n  function laneById'));
eval(slice('  function firstOpenLaneId(', '\n  const cardCount'));
eval(slice('  function clearInlineLaneForms(', '\n  function promptFirstLaneNames'));
eval(slice('  function moveSwimlane(', '\n  function confirmMergeAll'));
eval(slice('  function initLayoutSortables(', '\n  // Collapsed columns render'));

const answer = (ok, text) => () => Promise.resolve({ ok, text: () => Promise.resolve(text || '') });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const dragLane = async (id, from, to) => {
  const item = layoutList.childNodes.find((li) => li.dataset.swimlaneId === id);
  const rest = layoutList.childNodes.filter((li) => li !== item);
  layoutList.insertBefore(item, rest[to] || null);
  initLayoutSortables();
  const sortable = sortables.find((s) => s.el === layoutList);
  sortable.options.onEnd({ item, oldIndex: from, newIndex: to });
  await settle();
};

(async () => {
  check('firstOpenLaneId_should_read_the_first_span_that_is_not_collapsed', [
    (build({ collapsed: [] }), firstOpenLaneId()),
    (build({ collapsed: ['l1'] }), firstOpenLaneId()),
    (build({ collapsed: laneIds }), firstOpenLaneId()),
  ], ['l1', 'l2', null]);

  build();
  reply = answer(true);
  moveSwimlane('l3', -1);
  await settle();
  check('lane_reorder_should_patch_without_reload', [
    rowIds(), spanIds(), listIds(), apis(), reloads.length,
  ], [
    ['l1', 'l3', 'l2', 'filler'], ['l1', 'l3', 'l2'], ['l1', 'l3', 'l2'],
    [['api', '/api/swimlanes/l3/move', 'POST', { position: 1 }]], 0,
  ]);

  build();
  moveSwimlane('l2', -1);
  await settle();
  check('lane_reorder_should_reload_when_the_first_open_row_changes', reloads.length, 1);

  build({ collapsed: ['l1'] });
  moveSwimlane('l3', -1);
  await settle();
  check('lane_reorder_should_reload_when_the_first_open_row_changes', reloads.length, 1);

  build({ collapsed: ['l1'] });
  moveSwimlane('l1', 1);
  await settle();
  check('lane_reorder_should_patch_without_reload', [rowIds(), reloads.length], [['l2', 'l1', 'l3', 'filler'], 0]);

  build({ archived: true });
  moveSwimlane('l3', -1);
  await settle();
  check('lane_reorder_should_reload_when_archived_lanes_exist', [rowIds(), spanIds(), listIds(), reloads.length],
    [['l1', 'l2', 'l3', 'filler'], laneIds, laneIds, 1]);

  build();
  reply = answer(false, JSON.stringify({ message: 'Lane is locked' }));
  moveSwimlane('l3', -1);
  await settle();
  check('lane_reorder_should_toast_a_refusal_and_keep_the_order', [rowIds(), spanIds(), listIds(), toastPairs(), reloads.length],
    [['l1', 'l2', 'l3', 'filler'], laneIds, laneIds, [['Could not move swimlane.', 'Lane is locked']], 0]);

  build();
  reply = () => Promise.reject(new Error('offline'));
  moveSwimlane('l3', -1);
  await settle();
  check('lane_reorder_should_toast_a_refusal_and_keep_the_order', [spanIds(), toasts()], [laneIds, ['Could not move swimlane.']]);

  build();
  reply = answer(false);
  await dragLane('l3', 2, 0);
  check('lane_layout_drag_should_restore_the_item_on_a_refusal', [listIds(), spanIds(), toasts(), reloads.length],
    [laneIds, laneIds, ['Could not reorder swimlanes.'], 0]);

  build();
  reply = answer(false);
  layoutList.insertBefore(node('li', { classes: ['layout-list-inline'] }), layoutList.childNodes[1]);
  await dragLane('l2', 2, 0);
  check('lane_layout_drag_should_restore_the_item_on_a_refusal', listIds(), ['l1', 'inline', 'l2', 'l3']);

  build();
  reply = answer(true);
  layoutList.insertBefore(node('li', { classes: ['layout-list-inline'] }), layoutList.childNodes[1]);
  moveSwimlane('l3', -1);
  await settle();
  check('lane_reorder_should_patch_without_reload', [listIds(), reloads.length], [['l1', 'l3', 'l2'], 0]);

  build();
  reply = answer(true);
  await dragLane('l3', 2, 1);
  check('lane_reorder_should_patch_without_reload', [rowIds(), spanIds(), listIds(), apis(), reloads.length], [
    ['l1', 'l3', 'l2', 'filler'], ['l1', 'l3', 'l2'], ['l1', 'l3', 'l2'],
    [['api', '/api/swimlanes/l3/move', 'POST', { position: 1 }]], 0,
  ]);

  build();
  const inline = node('li', { classes: ['layout-list-inline'] });
  const parked = layoutList.childNodes[1];
  parked.hidden = true;
  layoutList.insertBefore(inline, layoutList.childNodes[0]);
  applyLaneOrder(['l3', 'l2', 'l1']);
  check('lane_reorder_should_skip_the_inline_layout_list_and_the_hidden_first_item', [listIds(), layoutList.childNodes[0] === inline, parked.hidden],
    [['inline', 'l2', 'l3', 'l1'], true, true]);

  build();
  reply = answer(true);
  toggleLaneNames(button);
  check('lane_names_toggle_should_flip_the_button_without_reload', [
    table.classes.has('board-table--names-folded'), button.getAttribute('aria-pressed'), button.textContent, button.title,
  ], [true, 'true', '+', 'Unfold the swimlane names']);
  await settle();
  toggleLaneNames(button);
  check('lane_names_toggle_should_flip_the_button_without_reload', [
    table.classes.has('board-table--names-folded'), button.getAttribute('aria-pressed'), button.textContent, button.title, reloads.length,
    apis(),
  ], [
    false, 'false', '−', 'Fold the swimlane names', 0,
    [['api', '/api/boards/b1/config', 'PUT', { lane_names_folded: true }], ['api', '/api/boards/b1/config', 'PUT', { lane_names_folded: false }]],
  ]);
  await settle();

  build();
  reply = answer(false, JSON.stringify({ message: 'Board is locked' }));
  toggleLaneNames(button);
  await settle();
  check('lane_names_toggle_should_revert_when_the_save_is_refused', [
    table.classes.has('board-table--names-folded'), button.getAttribute('aria-pressed'), button.textContent, button.title, toasts(),
  ], [false, 'false', '−', 'Fold the swimlane names', ['Could not update the board.']]);

  build();
  reply = () => Promise.reject(new Error('offline'));
  toggleLaneNames(button);
  await settle();
  check('lane_names_toggle_should_revert_when_the_save_is_refused', [
    table.classes.has('board-table--names-folded'), button.getAttribute('aria-pressed'), toasts(),
  ], [false, 'false', ['Could not update the board.']]);

  build();
  let release;
  reply = () => new Promise((resolve) => { release = () => resolve({ ok: true, text: () => Promise.resolve('') }); });
  toggleLaneNames(button);
  toggleLaneNames(button);
  check('lane_names_toggle_should_ignore_a_click_while_a_save_is_pending', [apis().length, button.getAttribute('aria-pressed')], [1, 'true']);
  release();
  await settle();
  reply = answer(true);
  toggleLaneNames(button);
  check('lane_names_toggle_should_ignore_a_click_while_a_save_is_pending', [apis().length, button.getAttribute('aria-pressed')], [2, 'false']);
  await settle();

  finish();
})();

const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

class Node {
  constructor(tag, { classes = [], data = {} } = {}) {
    this.tagName = tag.toUpperCase();
    this.childNodes = [];
    this.parentNode = null;
    this.dataset = { ...data };
    this.classes = new Set(classes);
    this.hidden = false;
    this.classList = { contains: (name) => this.classes.has(name) };
  }

  remove() {
    if (this.parentNode) this.parentNode.childNodes.splice(this.parentNode.childNodes.indexOf(this), 1);
    this.parentNode = null;
  }

  appendChild(node) {
    node.parentNode = this;
    this.childNodes.push(node);
    return node;
  }

  insertBefore(node, ref) {
    node.parentNode = this;
    this.childNodes.splice(this.childNodes.indexOf(ref), 0, node);
    return node;
  }

  closest(tag) {
    let at = this;
    while (at && at.tagName !== tag.toUpperCase()) at = at.parentNode;
    return at;
  }

  descendants() {
    return this.childNodes.flatMap((child) => [child, ...child.descendants()]);
  }

  querySelectorAll(selector) {
    if (selector === '[data-swimlane-id]') return this.childNodes.filter((child) => child.dataset.swimlaneId !== undefined);
    if (selector === '.task-card') return this.descendants().filter((el) => el.classes.has('task-card'));
    if (selector === '.task-card:not(.task-card-epic)') {
      return this.descendants().filter((el) => el.classes.has('task-card') && !el.classes.has('task-card-epic'));
    }
    throw new Error('fake node cannot match ' + selector);
  }

  querySelector(selector) { return this.querySelectorAll(selector)[0] || null; }
}

const node = (tag, opts, ...kids) => {
  const made = new Node(tag, opts);
  kids.forEach((kid) => made.appendChild(kid));
  return made;
};

const events = [];
const reloads = [];
const dialogs = [];
let reply = null;
let tbody;
let filler;
let orderBox;
let layoutList;
let layoutView;
let cells;
let ids;

const build = ({ lanes = ['l1', 'l2', 'l3'], collapsed = [], counts = {}, cards = {} } = {}) => {
  events.length = 0;
  reloads.length = 0;
  dialogs.length = 0;
  ids = lanes;
  cells = {};
  filler = node('tr', { classes: ['swimlane-filler'] });
  tbody = node('tbody');
  lanes.forEach((id) => {
    cells[id] = node('td', { classes: ['board-cell'], data: { swimlaneId: id } });
    (cards[id] || []).forEach((classes) => cells[id].appendChild(node('div', { classes })));
    tbody.appendChild(node('tr', { classes: ['swimlane-row'] }, cells[id]));
  });
  tbody.appendChild(filler);
  orderBox = node('div');
  lanes.forEach((id) => {
    orderBox.appendChild(node('span', {
      data: { laneId: id, laneName: 'Lane ' + id, laneCollapsed: collapsed.includes(id) ? '1' : '0', taskCount: String(counts[id] || 0) },
    }));
  });
  layoutList = node('ul');
  lanes.forEach((id) => layoutList.appendChild(node('li', { data: { swimlaneId: id } })));
  layoutView = node('div');
};

const rowIds = () => tbody.childNodes.map((row) => (row === filler ? 'filler' : row.childNodes[0].dataset.swimlaneId));
const spanIds = () => orderBox.childNodes.map((span) => span.dataset.laneId);
const listIds = () => layoutList.childNodes.map((li) => li.dataset.swimlaneId || (li.classes.has('layout-list-inline') && 'inline'));
const apis = () => events.filter((e) => e[0] === 'api');
const toastPairs = () => events.filter((e) => e[0] === 'toast').map((e) => [e[1], e[2]]);
const titles = () => dialogs.map((d) => d.title);

const document = {
  querySelector: (selector) => {
    let hit;
    if ((hit = /^td\.board-cell\[data-swimlane-id="(.+)"\]$/.exec(selector))) {
      return cells[hit[1]] && cells[hit[1]].parentNode.parentNode ? cells[hit[1]] : null;
    }
    if (selector === '#layout-swimlanes-list .layout-list-inline') {
      return layoutList.childNodes.find((li) => li.classes.has('layout-list-inline')) || null;
    }
    if ((hit = /^#lane-order \[data-lane-id="(.+)"\]$/.exec(selector))) {
      return orderBox.childNodes.find((span) => span.dataset.laneId === hit[1]) || null;
    }
    throw new Error('fake document cannot match ' + selector);
  },
  querySelectorAll: (selector) => {
    if (selector === '#lane-order [data-lane-id]') return orderBox.childNodes.slice();
    throw new Error('fake document cannot match ' + selector);
  },
  getElementById: (id) => ({ 'layout-swimlanes-list': layoutList, 'layout-view': layoutView })[id] || null,
};
const window = {
  location: { reload: () => reloads.push('reload') },
  BoardChrome: { refold: () => events.push(['refold', rowIds()]) },
};
const BoardChrome = window.BoardChrome;
const cssEscape = (value) => value;
const boardId = () => 'b1';
const toast = (text, detail) => { events.push(['toast', text, detail]); };
const api = (url, method, body) => {
  events.push(['api', url, method, body]);
  return reply();
};
const showConfirmDialog = (title, message, okLabel, onConfirm) => { dialogs.push({ title, message, okLabel, onConfirm }); };

eval(slice('  function drained(', '\n  var toastTimer'));
eval(slice('  function refusalMessage(', '\n  function timerJson'));
eval(slice('  function laneOrder(', '\n  function laneById'));
eval(slice('  function reloadAfter(', '\n  function createLaneAt'));
eval(slice('  function layoutLaneItems(', '\n  // put a dragged layout lane'));
eval(slice('  function confirmMergeAll(', '\n  function inlineLaneForm'));

const answer = (ok, text) => () => Promise.resolve({ ok, text: () => Promise.resolve(text || '') });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const confirmDelete = async (id) => {
  deleteSwimlane(id);
  if (!dialogs.length) return;
  dialogs[dialogs.length - 1].onConfirm();
  await settle();
};

const TASK = ['task-card'];
const EPIC = ['task-card', 'task-card-epic'];

(async () => {
  reply = answer(true);

  build({ cards: { l2: [TASK] } });
  deleteSwimlane('l2');
  check('lane_delete_should_offer_merge_all_when_the_dom_holds_a_task', [titles(), reloads.length], [['Merge all swimlanes?'], 0]);

  build({ cards: { l2: [EPIC, TASK, EPIC] } });
  deleteSwimlane('l2');
  check('lane_delete_should_offer_merge_all_when_the_dom_holds_a_task', titles(), ['Merge all swimlanes?']);

  build({ counts: { l2: 3 }, cards: { l2: [TASK] } });
  deleteSwimlane('l2');
  check('lane_delete_should_offer_merge_all_when_the_dom_holds_a_task', titles(), ['Merge all swimlanes?']);

  build({ cards: { l2: [EPIC] } });
  deleteSwimlane('l2');
  check('lane_delete_should_offer_the_plain_dialog_when_the_row_holds_only_epics', titles(), ['Delete swimlane']);

  build({ cards: { l2: [TASK] } });
  deleteSwimlane('l2');
  check('lane_delete_should_send_no_request_when_it_offers_merge_all', [apis(), rowIds(), spanIds(), listIds(), reloads.length],
    [[], ['l1', 'l2', 'l3', 'filler'], ids, ids, 0]);

  build();
  await confirmDelete('l2');
  check('lane_delete_should_remove_the_row_without_reload', [rowIds(), apis(), reloads.length],
    [['l1', 'l3', 'filler'], [['api', '/api/swimlanes/l2', 'DELETE', undefined]], 0]);

  build();
  await confirmDelete('l2');
  check('lane_delete_should_remove_the_order_span_and_layout_item', [spanIds(), listIds()], [['l1', 'l3'], ['l1', 'l3']]);

  build();
  const inline = node('li', { classes: ['layout-list-inline'], data: { swimlaneId: 'l2' } });
  layoutList.childNodes[0].hidden = true;
  layoutList.insertBefore(inline, layoutList.childNodes[1]);
  removeLaneRow('l2');
  check('lane_delete_should_skip_the_inline_layout_list_and_the_hidden_first_item',
    [layoutList.childNodes.includes(inline), layoutList.childNodes.length, layoutList.childNodes[0].hidden], [true, 3, true]);

  build();
  layoutList.childNodes[1].hidden = true;
  await confirmDelete('l2');
  check('lane_delete_should_skip_the_inline_layout_list_and_the_hidden_first_item', [listIds(), spanIds(), rowIds()],
    [ids, ['l1', 'l3'], ['l1', 'l3', 'filler']]);

  build();
  layoutList.appendChild(node('li', { classes: ['layout-list-inline'] }));
  await confirmDelete('l2');
  check('lane_delete_should_reload_when_an_inline_lane_form_is_open', [reloads.length, rowIds(), spanIds(), listIds()],
    [1, ['l1', 'l2', 'l3', 'filler'], ids, [...ids, 'inline']]);

  build();
  await confirmDelete('l2');
  check('lane_delete_should_keep_the_layout_dialog_open', layoutView.hidden, false);

  build();
  await confirmDelete('l2');
  check('lane_delete_should_refold_after_the_row_goes', events.filter((e) => e[0] === 'refold'), [['refold', ['l1', 'l3', 'filler']]]);

  build();
  reply = answer(false, JSON.stringify({ message: 'Lane is locked' }));
  await confirmDelete('l2');
  check('lane_delete_should_patch_nothing_when_the_server_refuses',
    [rowIds(), spanIds(), listIds(), toastPairs(), reloads.length, events.filter((e) => e[0] === 'refold').length],
    [['l1', 'l2', 'l3', 'filler'], ids, ids, [['Could not delete swimlane.', 'Lane is locked']], 0, 0]);

  build();
  reply = () => Promise.reject(new Error('offline'));
  await confirmDelete('l2');
  check('lane_delete_should_patch_nothing_when_the_fetch_fails',
    [rowIds(), spanIds(), listIds(), toastPairs(), reloads.length], [['l1', 'l2', 'l3', 'filler'], ids, ids, [['Could not delete swimlane.', undefined]], 0]);

  build({ cards: { l2: [EPIC] } });
  reply = answer(true);
  await confirmDelete('l2');
  check('lane_delete_should_reload_when_a_card_is_left', [reloads.length, rowIds()], [1, ['l1', 'l2', 'l3', 'filler']]);

  build({ counts: { l2: 2 } });
  deleteSwimlane('l2');
  check('lane_delete_should_reload_when_the_span_count_is_above_zero_and_the_dom_count_is_zero',
    [reloads.length, titles(), apis()], [1, [], []]);

  build();
  deleteSwimlane('l2');
  cells.l2.appendChild(node('div', { classes: TASK }));
  dialogs[0].onConfirm();
  await settle();
  check('lane_delete_should_reload_when_a_card_appears_before_the_confirm', [reloads.length, apis(), rowIds()],
    [1, [], ['l1', 'l2', 'l3', 'filler']]);

  build();
  reply = () => {
    cells.l2.appendChild(node('div', { classes: TASK }));
    return Promise.resolve({ ok: true, text: () => Promise.resolve('') });
  };
  await confirmDelete('l2');
  check('lane_delete_should_reload_when_a_card_appears_before_the_answer', [reloads.length, rowIds(), spanIds()],
    [1, ['l1', 'l2', 'l3', 'filler'], ids]);

  reply = answer(true);
  build();
  await confirmDelete('l1');
  check('lane_delete_should_reload_when_the_first_open_row_changes', reloads.length, 1);

  build({ collapsed: ['l1'] });
  await confirmDelete('l2');
  check('lane_delete_should_reload_when_the_first_open_row_changes', reloads.length, 1);

  build({ collapsed: ['l1'] });
  await confirmDelete('l3');
  check('lane_delete_should_patch_when_the_first_open_row_is_unchanged', [reloads.length, rowIds()], [0, ['l1', 'l2', 'filler']]);

  build();
  deleteSwimlane('l2');
  cells.l2.parentNode.remove();
  dialogs[0].onConfirm();
  await settle();
  check('lane_delete_should_reload_when_the_row_is_gone_before_the_confirm', [reloads.length, apis(), toastPairs()], [1, [], []]);

  build();
  reply = () => {
    cells.l2.parentNode.remove();
    return Promise.resolve({ ok: true, text: () => Promise.resolve('') });
  };
  await confirmDelete('l2');
  check('lane_delete_should_reload_when_the_row_is_gone_before_the_answer', [reloads.length, toastPairs()], [1, []]);
  reply = answer(true);

  build({ lanes: ['l1', 'l2'] });
  await confirmDelete('l2');
  check('lane_delete_should_reload_when_one_lane_is_left', reloads.length, 1);

  finish();
})();

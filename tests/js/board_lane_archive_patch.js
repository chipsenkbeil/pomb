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

  closest(selector) {
    const byList = selector === '.task-list[data-column-id]';
    let at = this;
    while (at && !(byList ? at.classes.has('task-list') && at.dataset.columnId !== undefined : at.tagName === selector.toUpperCase())) {
      at = at.parentNode;
    }
    return at;
  }

  descendants() {
    return this.childNodes.flatMap((child) => [child, ...child.descendants()]);
  }

  querySelectorAll(selector) {
    if (selector === '[data-swimlane-id]') return this.childNodes.filter((child) => child.dataset.swimlaneId !== undefined);
    if (selector === '.task-card') return this.descendants().filter((el) => el.classes.has('task-card'));
    if (selector === '.columnOverdue') return this.descendants().filter((el) => el.classes.has('columnOverdue'));
    if (selector === '.task-card-epic') return this.descendants().filter((el) => el.classes.has('task-card-epic'));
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
let reply = null;
let tbody;
let filler;
let orderBox;
let layoutList;
let archivedBox;
let cells;
let ids;
let selectedIds = [];
let selectionAnchor = null;

const EPIC = { classes: ['task-card', 'task-card-epic'] };
const card = (taskId, column, extra = {}) => ({ classes: ['task-card'], data: { taskId, ...extra }, column });

const addCard = (cell, spec) => {
  if (spec.column === undefined) return cell.appendChild(node('div', spec));
  let list = cell.childNodes.find((el) => el.dataset.columnId === spec.column);
  if (!list) list = cell.appendChild(node('ul', { classes: ['task-list'], data: { columnId: spec.column } }));
  return list.appendChild(node('div', spec));
};

const build = ({ lanes = ['l1', 'l2', 'l3'], collapsed = [], counts = {}, cards = {} } = {}) => {
  events.length = 0;
  reloads.length = 0;
  ids = lanes;
  cells = {};
  selectedIds = [];
  selectionAnchor = null;
  filler = node('tr', { classes: ['swimlane-filler'] });
  tbody = node('tbody');
  lanes.forEach((id) => {
    cells[id] = node('td', { classes: ['board-cell'], data: { swimlaneId: id } });
    (cards[id] || []).forEach((spec) => addCard(cells[id], spec));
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
  archivedBox = node('div');
};

const rowIds = () => tbody.childNodes.map((row) => (row === filler ? 'filler' : row.childNodes[0].dataset.swimlaneId));
const spanIds = () => orderBox.childNodes.map((span) => span.dataset.laneId);
const listIds = () => layoutList.childNodes.map((li) => li.dataset.swimlaneId);
const apis = () => events.filter((e) => e[0] === 'api');
const toasts = () => events.filter((e) => e[0] === 'toast').map((e) => e[1]);
const totals = () => events.filter((e) => e[0] === 'totals').map((e) => [e[1], e[2]]);
const archivedSpans = () => archivedBox.childNodes.map((span) => span.dataset);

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
  getElementById: (id) => ({ 'layout-swimlanes-list': layoutList, 'archived-lanes': archivedBox })[id] || null,
  createElement: (tag) => new Node(tag),
};
const window = {
  location: { reload: () => reloads.push('reload') },
  BoardChrome: {
    refold: () => events.push(['refold', rowIds()]),
    syncEpicFunnels: () => events.push(['funnels', rowIds()]),
  },
};
const BoardChrome = window.BoardChrome;
const cssEscape = (value) => value;
const toast = (text) => { events.push(['toast', text]); };
const api = (url, method, body) => {
  events.push(['api', url, method, body]);
  return reply();
};
const cardTotals = (el) => (el.classes.has('task-card-epic')
  ? { count: 0, minutes: 0, overdue: 0 }
  : { count: 1, minutes: parseInt(el.dataset.minutes, 10) || 0, overdue: el.dataset.overdue === '1' ? 1 : 0 });
const applyColumnTotals = (column, delta) => { events.push(['totals', column, delta, rowIds()]); };
const setSelection = (next, anchor) => {
  selectedIds = next;
  if (anchor !== undefined) selectionAnchor = anchor;
  events.push(['select', next, selectionAnchor]);
};

eval(slice('  function drained(', '\n  var toastTimer'));
eval(slice('  function laneOrder(', '\n  function laneById'));
eval(slice('  function layoutLaneItems(', '\n  // put a dragged layout lane'));
const { setLaneArchived } = eval('(() => {' + slice('  function laneRow(', '\n  function inlineLaneForm') +
  'return { setLaneArchived }; })()');

const answer = (ok, body) => () => Promise.resolve({
  ok,
  text: () => Promise.resolve(''),
  json: () => Promise.resolve(body),
});
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const archive = async (id) => {
  setLaneArchived(id, true, 'Could not archive swimlane.');
  await settle();
};

(async () => {
  reply = answer(true, {});

  build({ cards: { l2: [card('t1', 'c1')] } });
  await archive('l2');
  check('lane_archive_should_remove_the_row_without_reload',
    [rowIds(), spanIds(), listIds(), apis(), reloads.length],
    [['l1', 'l3', 'filler'], ['l1', 'l3'], ['l1', 'l3'], [['api', '/api/swimlanes/l2', 'PATCH', { archived: true }]], 0]);

  build({ counts: { l2: 9 }, cards: { l2: [card('t1', 'c1'), card('t2', 'c1'), card('t3', 'c2')] } });
  await archive('l2');
  check('lane_archive_should_write_the_archived_span_with_the_row_card_count', archivedSpans(),
    [{ laneId: 'l2', laneName: 'Lane l2', taskCount: '3' }]);

  build({
    cards: {
      l2: [card('t1', 'c1', { minutes: '30', overdue: '1' }), card('t2', 'c1', { minutes: '15' }), card('t3', 'c2')],
    },
  });
  await archive('l2');
  check('lane_archive_should_apply_column_totals_per_column', totals(), [
    ['c1', { count: -2, minutes: -45, overdue: -1 }],
    ['c2', { count: -1, minutes: 0, overdue: 0 }],
  ]);

  build({ cards: { l2: [card('t1', 'c1', { overdue: '0' })] } });
  reply = () => {
    cells.l2.descendants().find((el) => el.classes.has('task-card')).dataset.overdue = '1';
    return answer(true, {})();
  };
  await archive('l2');
  check('lane_archive_should_apply_column_totals_per_column', totals(), [['c1', { count: -1, minutes: 0, overdue: -1 }]]);

  build({ cards: { l2: [card('t1', 'c1')] } });
  reply = () => {
    addCard(cells.l2, card('t2', 'c1', { minutes: '10' }));
    return answer(true, {})();
  };
  await archive('l2');
  check('lane_archive_should_apply_column_totals_per_column', [totals(), archivedSpans()[0].taskCount],
    [[['c1', { count: -2, minutes: -10, overdue: 0 }]], '2']);
  reply = answer(true, {});

  build({ cards: { l2: [card('t1', 'c1')] } });
  await archive('l2');
  const gone = ['l1', 'l3', 'filler'];
  check('lane_archive_should_run_refold_and_totals_after_the_row_is_gone',
    [events.filter((e) => e[0] === 'refold'), events.filter((e) => e[0] === 'totals').map((e) => e[3])], [[['refold', gone]], [gone]]);

  build({ cards: { l1: [card('x9', 'c1')], l2: [card('t1', 'c1'), card('t2', 'c1')] } });
  selectedIds = ['t1', 'x9', 't2'];
  selectionAnchor = 't1';
  await archive('l2');
  check('lane_archive_should_drop_the_lane_cards_and_null_a_removed_anchor', [selectedIds, selectionAnchor], [['x9'], null]);

  build({ cards: { l1: [card('x9', 'c1')], l2: [card('t1', 'c1')] } });
  selectedIds = ['t1', 'x9'];
  selectionAnchor = 'x9';
  await archive('l2');
  check('lane_archive_should_keep_an_anchor_that_stays', [selectedIds, selectionAnchor], [['x9'], 'x9']);

  build({ cards: { l2: [card('t1', 'c1')] } });
  reply = answer(false, { message: 'cannot archive the last unarchived swimlane on a board' });
  await archive('l2');
  check('lane_archive_should_toast_the_server_message_when_refused',
    [toasts(), rowIds(), spanIds(), listIds(), archivedSpans(), totals(), reloads.length],
    [['cannot archive the last unarchived swimlane on a board'], ['l1', 'l2', 'l3', 'filler'], ids, ids, [], [], 0]);

  build({ cards: { l2: [card('t1', 'c1')] } });
  reply = () => Promise.reject(new Error('offline'));
  await archive('l2');
  check('lane_archive_should_patch_nothing_when_the_fetch_fails',
    [toasts(), rowIds(), spanIds(), archivedSpans(), totals(), reloads.length],
    [['Could not archive swimlane.'], ['l1', 'l2', 'l3', 'filler'], ids, [], [], 0]);
  reply = answer(true, {});

  build({ cards: { l2: [EPIC, card('t1', 'c1')] } });
  await archive('l2');
  check('lane_archive_should_reload_when_the_lane_holds_an_epic',
    [reloads.length, rowIds(), archivedSpans(), totals()], [1, ['l1', 'l2', 'l3', 'filler'], [], []]);

  build();
  await archive('l1');
  check('lane_archive_should_reload_when_the_first_open_row_changes', reloads.length, 1);

  build({ collapsed: ['l1'] });
  await archive('l2');
  check('lane_archive_should_reload_when_the_first_open_row_changes', reloads.length, 1);

  build({ collapsed: ['l1'] });
  await archive('l3');
  check('lane_archive_should_patch_when_the_first_open_row_is_unchanged', [reloads.length, rowIds()], [0, ['l1', 'l2', 'filler']]);

  build({ lanes: ['l1', 'l2'] });
  await archive('l2');
  check('lane_archive_should_reload_when_one_lane_is_left', reloads.length, 1);

  build({ cards: { l2: [card('t1', 'c1')] } });
  layoutList.appendChild(node('li', { classes: ['layout-list-inline'] }));
  await archive('l2');
  check('lane_archive_should_reload_when_an_inline_lane_form_is_open',
    [reloads.length, rowIds(), archivedSpans(), totals()], [1, ['l1', 'l2', 'l3', 'filler'], [], []]);

  build({ cards: { l2: [card('t1', 'c1')] } });
  cells.l2.appendChild(node('div', { classes: ['columnOverdue'] }));
  await archive('l2');
  check('lane_archive_should_reload_when_the_row_holds_an_overdue_strip',
    [reloads.length, rowIds(), archivedSpans(), totals()], [1, ['l1', 'l2', 'l3', 'filler'], [], []]);

  build({ cards: { l2: [card('t1', 'c1')] } });
  reply = () => {
    cells.l2.parentNode.remove();
    return answer(true, {})();
  };
  await archive('l2');
  check('lane_archive_should_reload_when_the_row_is_gone_before_the_answer',
    [reloads.length, toasts(), archivedSpans(), totals()], [1, [], [], []]);
  reply = answer(true, {});

  build({ cards: { l2: [card('t1', 'c1')] } });
  reply = () => {
    orderBox.childNodes.find((span) => span.dataset.laneId === 'l2').remove();
    return answer(true, {})();
  };
  await archive('l2');
  check('lane_archive_should_reload_when_the_order_span_is_gone_before_the_answer',
    [reloads.length, toasts(), rowIds(), archivedSpans(), totals()], [1, [], ['l1', 'l2', 'l3', 'filler'], [], []]);
  reply = answer(true, {});

  build({ cards: { l2: [card('t1', 'c1')] } });
  archivedBox = null;
  await archive('l2');
  check('lane_archive_should_reload_when_the_archived_box_is_missing',
    [reloads.length, toasts(), rowIds(), totals()], [1, [], ['l1', 'l2', 'l3', 'filler'], []]);

  build({ cards: { l2: [card('t1', 'c1')] } });
  await archive('l2');
  check('lane_archive_should_refresh_the_epic_funnels', events.filter((e) => e[0] === 'funnels'), [['funnels', ['l1', 'l3', 'filler']]]);

  finish();
})();

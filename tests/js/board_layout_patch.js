const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const FRAGMENT = '#FRAGMENT';

const matches = (node, selector) => {
  const parts = /^([a-z]+)?((?:\.[\w-]+)*)((?:\[[^\]]+\])*)$/.exec(selector);
  if (!parts) throw new Error('fake DOM cannot match ' + selector);
  if (parts[1] && node.tagName !== parts[1].toUpperCase()) return false;
  if (!parts[2].split('.').filter(Boolean).every((name) => node.classes.has(name))) return false;
  return (parts[3].match(/\[[^\]]+\]/g) || []).every((attr) => {
    const [, name, value] = /^\[([\w-]+)(?:="(.*)")?\]$/.exec(attr);
    const key = name.replace(/^data-/, '').replace(/-(\w)/g, (_, letter) => letter.toUpperCase());
    return value === undefined ? key in node.dataset : node.dataset[key] === value;
  });
};

class El {
  constructor(tag, { classes = [], data = {}, attrs = {}, value } = {}) {
    this.tagName = tag.toUpperCase();
    this.childNodes = [];
    this.parent = null;
    this.attrs = { ...attrs };
    this.dataset = { ...data };
    this.classes = new Set(classes);
    this.value = value;
    if (this.tagName === 'TEMPLATE') this.content = new El(FRAGMENT);
  }

  get children() { return this.childNodes.slice(); }
  get firstChild() { return this.childNodes[0] || null; }
  get options() { return this.childNodes.slice(); }
  get nextSibling() {
    if (!this.parent) return null;
    const siblings = this.parent.childNodes;
    return siblings[siblings.indexOf(this) + 1] || null;
  }

  set innerHTML(html) {
    const svg = /class="([^"]+)" width="(\d+)"/.exec(html);
    this.content.appendChild(new El('svg', { classes: [svg[1]], attrs: { width: svg[2], html } }));
  }

  insertBefore(node, ref) {
    node.remove();
    node.parent = this;
    const at = ref ? this.childNodes.indexOf(ref) : this.childNodes.length;
    this.childNodes.splice(at, 0, node);
    return node;
  }

  appendChild(node) { return this.insertBefore(node, null); }

  remove() {
    if (this.parent) this.parent.childNodes.splice(this.parent.childNodes.indexOf(this), 1);
    this.parent = null;
    return this;
  }

  querySelectorAll(selector) {
    const found = [];
    const walk = (node) => node.childNodes.forEach((child) => {
      if (matches(child, selector)) found.push(child);
      walk(child);
    });
    walk(this);
    return found;
  }

  querySelector(selector) { return this.querySelectorAll(selector)[0] || null; }
}

const el = (tag, opts, ...kids) => {
  const node = new El(tag, opts);
  kids.forEach((kid) => node.appendChild(kid));
  return node;
};
const cls = (name, ...kids) => el('span', { classes: [name] }, ...kids);
const icon = (size) => el('svg', { classes: ['columnHeader-watch'], attrs: { width: String(size) } });

const C1 = 'c/1';
const IDS = [C1, 'c2', 'c3'];
const events = [];
const sortables = [];
let headRow;
let bodyRows;
let optionList;
let layoutList;
let positions;
let band;
let reply = null;

class Sortable {
  constructor(node, options) { sortables.push({ node, options }); }
}

const byId = {
  'column-headers-row': () => headRow,
  'board-column-options': () => optionList,
  'layout-columns-list': () => layoutList,
  'ac-position': () => positions,
};
const document = {
  createElement: (tag) => new El(tag),
  getElementById: (id) => (byId[id] ? byId[id]() : null),
  querySelector: (selector) => document.querySelectorAll(selector)[0] || null,
  querySelectorAll: (selector) => {
    let hit;
    if (selector === '#column-headers-row .columnHeader') return headRow.querySelectorAll('.columnHeader');
    if (selector === '.board-table tbody tr') return bodyRows;
    if (selector === '.columnHeader-bandRow') return band ? [band] : [];
    if ((hit = /^\.columnHeader\[data-column-id="(.+)"\]$/.exec(selector))) {
      return headRow.querySelectorAll('.columnHeader').filter((th) => cssEscape(th.dataset.columnId) === hit[1]);
    }
    throw new Error('fake document cannot match ' + selector);
  },
};
const window = { location: { reload: () => { events.push(['reload']); } } };
const cssEscape = (value) => value.replace(/\//g, '\\/');
const toast = (text, detail) => { events.push(['toast', text, detail]); };
const api = (url, method, body) => {
  events.push(['api', url, method, body]);
  return reply();
};
eval([
  slice('  function drained(', '\n  var toastTimer'),
  slice('  function refusalMessage(', '\n  function timerJson'),
  slice('  // ---------- column drag reorder ----------', '\n  // Collapsed columns render a narrow header'),
  slice('  // swap a column header or a lane label', '\n  // clamp a fixed-position popup'),
  slice('    function toggleColumnWatched(', '\n    // flip a column'),
  slice('  function moveColumnBy(', '\n  // styled confirmation dialog'),
].join('\n'));

const answer = (ok, text) => () => Promise.resolve({ ok, text: () => Promise.resolve(text || '') });
const rejected = () => Promise.reject(new Error('offline'));
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const refusal = answer(false, JSON.stringify({ message: 'Column is locked' }));

const headerFixture = (id) => el('th', { data: { columnId: id, collapsed: '0', watched: '0' }, classes: ['columnHeader'] });

const reset = (withBand) => {
  events.length = 0;
  sortables.length = 0;
  band = withBand ? el('tr', { classes: ['columnHeader-bandRow'] }) : null;
  headRow = el('tr', {}, el('th', { classes: ['corner-cell'] }), ...IDS.map(headerFixture));
  bodyRows = [0, 1].map((lane) => el('tr', {}, el('th', { classes: ['swimlane-label'] }),
    ...IDS.map((id) => el('td', { data: { columnId: id, swimlaneId: 'l' + lane }, classes: ['board-cell'] }))));
  optionList = el('div', {}, ...IDS.map((id) => el('span', { data: { columnId: id } })));
  layoutList = el('ul', {}, ...IDS.map((id) => el('li', { data: { columnId: id }, classes: ['layout-list-item'] })));
  positions = el('select', {}, el('option', { value: 'beginning' }), ...IDS.map((id) => el('option', { value: 'after:' + id })));
  initColumnSortable();
  initLayoutSortables();
};

const ids = (nodes) => nodes.map((node) => node.dataset.columnId);
const snapshot = () => ({
  headers: ids(headRow.querySelectorAll('.columnHeader')),
  rows: bodyRows.map((tr) => ids(tr.querySelectorAll('.board-cell'))),
  options: ids(optionList.childNodes),
  layout: ids(layoutList.childNodes),
  positions: positions.options.map((opt) => opt.value),
});
const reloads = () => events.filter((e) => e[0] === 'reload').length;
const toasts = () => events.filter((e) => e[0] === 'toast');
const apiCalls = () => events.filter((e) => e[0] === 'api');

const OLD = IDS.slice();
const NEW = ['c2', C1, 'c3'];
const oldSnapshot = { headers: OLD, rows: [OLD, OLD], options: OLD, layout: OLD, positions: ['beginning', ...OLD.map((id) => 'after:' + id)] };
const newSnapshot = { headers: NEW, rows: [NEW, NEW], options: NEW, layout: NEW, positions: ['beginning', ...NEW.map((id) => 'after:' + id)] };
const moveCall = ['api', '/api/columns/c%2F1/move', 'POST', { position: 1 }];

const dragHeader = () => {
  const [, c1, , c3] = headRow.childNodes;
  const { options } = sortables.find((s) => s.node === headRow);
  options.onStart();
  headRow.insertBefore(c1, c3);
  options.onEnd({ item: c1 });
};
const dragLayoutItem = () => {
  const [c1, , c3] = layoutList.childNodes;
  layoutList.insertBefore(c1, c3);
  sortables.find((s) => s.node === layoutList).options.onEnd({ item: c1 });
};
const clickMove = () => moveColumnBy(C1, 1);
const actions = { drag: dragHeader, move: clickMove, layout: dragLayoutItem };

const play = async (action, replyFn, withBand) => {
  reset(withBand);
  reply = replyFn;
  actions[action]();
  await settle();
  return { shown: snapshot(), reloads: reloads(), toasts: toasts(), calls: apiCalls() };
};

const watchFixture = (collapsed, watched) => {
  const full = () => cls('columnHeader-titleRow', cls('columnHeader-name'), ...(watched ? [icon(14)] : []), cls('columnHeader-count'));
  const strip = () => cls('columnHeader-titleRow', cls('columnHeader-countBadge'), ...(watched ? [icon(12)] : []));
  const th = headerFixture(C1);
  th.dataset.collapsed = collapsed ? '1' : '0';
  th.dataset.watched = watched ? '1' : '0';
  th.appendChild(collapsed ? strip() : full());
  const parked = el('template');
  parked.content.appendChild(collapsed ? full() : strip());
  th.appendChild(parked);
  headRow = el('tr', {}, th);
  return th;
};
const rowShape = (titleRow) => titleRow.childNodes.map((node) =>
  node.classes.has('columnHeader-watch') ? 'watch' + node.attrs.width : [...node.classes][0]);
const watchShape = (th) => ({
  watched: th.dataset.watched,
  live: rowShape(th.querySelector('.columnHeader-titleRow')),
  parked: rowShape(th.childNodes.find((node) => node.tagName === 'TEMPLATE').content.querySelector('.columnHeader-titleRow')),
});
const toggleWatch = async (th, replyFn) => {
  events.length = 0;
  reply = replyFn;
  toggleColumnWatched(C1);
  const during = watchShape(th);
  await settle();
  return { during, after: watchShape(th), reloads: reloads(), toasts: toasts(), calls: apiCalls() };
};

(async () => {
  const patched = {};
  for (const action of Object.keys(actions)) patched[action] = await play(action, answer(true), false);
  check('column_reorder_should_patch_without_reload',
    Object.keys(actions).map((action) => [action, patched[action].shown.headers, patched[action].shown.rows, patched[action].reloads]),
    Object.keys(actions).map((action) => [action, NEW, [NEW, NEW], 0]));
  check('column_drag_should_patch_without_reload',
    [patched.drag.shown, patched.drag.reloads, patched.drag.calls], [newSnapshot, 0, [moveCall]]);

  reset(false);
  let release;
  reply = () => new Promise((resolve) => { release = () => resolve({ ok: true, text: () => Promise.resolve('') }); });
  clickMove();
  const waiting = snapshot();
  release();
  await settle();
  check('column_move_should_patch_after_the_save_answers_ok',
    [waiting, snapshot(), reloads()], [oldSnapshot, newSnapshot, 0]);

  reset(false);
  reply = () => new Promise((resolve) => { release = () => resolve({ ok: true, text: () => Promise.resolve('') }); });
  dragLayoutItem();
  const layoutWaiting = snapshot();
  release();
  await settle();
  check('column_layout_list_should_patch_after_the_save_answers_ok',
    [layoutWaiting.headers, layoutWaiting.rows, snapshot(), reloads()],
    [OLD, [OLD, OLD], newSnapshot, 0]);

  const banded = {};
  for (const action of Object.keys(actions)) banded[action] = await play(action, answer(true), true);
  check('column_reorder_should_reload_for_a_band_row',
    Object.keys(actions).map((action) => [action, banded[action].reloads, banded[action].calls.length]),
    Object.keys(actions).map((action) => [action, 1, 1]));
  check('column_drag_should_reload_for_a_band_row',
    [banded.drag.reloads, banded.drag.calls], [1, [moveCall]]);
  check('column_move_should_reload_for_a_band_row',
    [banded.move.shown, banded.move.reloads, banded.move.calls], [oldSnapshot, 1, [moveCall]]);
  check('column_layout_list_should_reload_for_a_band_row',
    [banded.layout.shown.headers, banded.layout.reloads, banded.layout.calls], [OLD, 1, [moveCall]]);

  const toastText = { move: 'Could not move column.', layout: 'Could not reorder columns.' };
  const refused = {};
  for (const action of ['move', 'layout']) {
    refused[action] = [await play(action, refusal, false), await play(action, rejected, false)];
  }
  check('column_reorder_should_toast_a_refusal_and_keep_the_order',
    ['move', 'layout'].map((action) => refused[action].map((run) => [run.shown, run.reloads, run.toasts.length])),
    ['move', 'layout'].map(() => [[oldSnapshot, 0, 1], [oldSnapshot, 0, 1]]));
  check('column_move_should_toast_a_refusal_and_keep_the_order',
    refused.move.map((run) => [run.shown, run.reloads, run.toasts]),
    [[oldSnapshot, 0, [['toast', toastText.move, undefined]]], [oldSnapshot, 0, [['toast', toastText.move, undefined]]]]);
  check('column_layout_list_should_toast_a_refusal_and_keep_the_order',
    refused.layout.map((run) => [run.shown, run.reloads, run.toasts]),
    [[oldSnapshot, 0, [['toast', toastText.layout, undefined]]], [oldSnapshot, 0, [['toast', toastText.layout, undefined]]]]);

  const dragFailed = [await play('drag', refusal, false), await play('drag', rejected, false)];
  check('column_drag_should_restore_the_order_when_the_save_fails',
    dragFailed.map((run) => [run.shown, run.reloads, run.calls.length, run.toasts]),
    [[oldSnapshot, 0, 1, [['toast', toastText.layout, undefined]]], [oldSnapshot, 0, 1, [['toast', toastText.layout, undefined]]]]);

  check('column_reorder_should_keep_the_column_lists_in_step',
    Object.keys(actions).map((action) => [action, patched[action].shown.options, patched[action].shown.layout, patched[action].shown.positions]),
    Object.keys(actions).map((action) => [action, NEW, NEW, newSnapshot.positions]));

  const url = '/api/columns/c%2F1';
  let th = watchFixture(false, false);
  let run = await toggleWatch(th, answer(true));
  check('column_watch_should_set_the_header_without_reload',
    [run.during, run.after, run.reloads, run.calls],
    [{ watched: '1', live: ['columnHeader-name', 'watch14', 'columnHeader-count'], parked: ['columnHeader-countBadge', 'watch12'] },
      { watched: '1', live: ['columnHeader-name', 'watch14', 'columnHeader-count'], parked: ['columnHeader-countBadge', 'watch12'] },
      0, [['api', url, 'PATCH', { watched: true }]]]);
  const parkedRow = th.childNodes.find((node) => node.tagName === 'TEMPLATE').content;
  check('column_watch_should_set_the_header_without_reload labels the icon for assistive tech in both forms',
    [th.querySelector('.columnHeader-watch'), parkedRow.querySelector('.columnHeader-watch')]
      .map((svg) => ['role="img"', 'aria-label="Watched"', '<title>Watched</title>'].every((part) => svg.attrs.html.includes(part))),
    [true, true]);

  th = watchFixture(true, false);
  run = await toggleWatch(th, answer(true));
  check('column_watch_should_set_the_header_without_reload on a collapsed strip',
    [run.after, run.reloads], [{ watched: '1', live: ['columnHeader-countBadge', 'watch12'], parked: ['columnHeader-name', 'watch14', 'columnHeader-count'] }, 0]);

  th = watchFixture(false, true);
  run = await toggleWatch(th, answer(true));
  check('column_unwatch_should_clear_the_header_without_reload',
    [run.during, run.after, run.reloads, run.calls],
    [{ watched: '0', live: ['columnHeader-name', 'columnHeader-count'], parked: ['columnHeader-countBadge'] },
      { watched: '0', live: ['columnHeader-name', 'columnHeader-count'], parked: ['columnHeader-countBadge'] },
      0, [['api', url, 'PATCH', { watched: false }]]]);

  th = watchFixture(false, false);
  run = await toggleWatch(th, refusal);
  check('column_watch_should_revert_when_the_save_is_refused',
    [run.after, run.reloads, run.toasts],
    [{ watched: '0', live: ['columnHeader-name', 'columnHeader-count'], parked: ['columnHeader-countBadge'] },
      0, [['toast', 'Could not update the column.', 'Column is locked']]]);

  th = watchFixture(false, true);
  run = await toggleWatch(th, rejected);
  check('column_watch_should_revert_when_the_save_is_refused for an unwatch that fails outright',
    [run.after, run.reloads, run.toasts],
    [{ watched: '1', live: ['columnHeader-name', 'watch14', 'columnHeader-count'], parked: ['columnHeader-countBadge', 'watch12'] },
      0, [['toast', 'Could not update the column.', undefined]]]);

  finish();
})();

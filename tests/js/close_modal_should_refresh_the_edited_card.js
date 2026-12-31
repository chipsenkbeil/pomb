const { slice, block } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const settle = () => new Promise((resolve) => setImmediate(resolve));

let activeWorld = null;

const modalSrc = [
  slice('  function modalTaskId() {', '  var TASK_HASH'),
  slice('  function openModal(', '  function refreshModal'),
  slice('  function closeModal() {', '  function saveModalName() {'),
  slice('  function startRelationPick() {', '  function endRelationPick'),
  slice('  function doMoveTask() {', '  // a 184 px popover'),
  slice('  function deleteModalTask() {', '  function buildModalColorPicker'),
  block('  function refreshAfterLinkChange(otherId) {'),
  block('  function pickChild(targetId) {'),
].join('\n');

const totalsSrc = [
  block('  function cardEstimateMinutes(card) {'),
  slice('  function refreshBoardCard(taskId, onTotals, strict) {', '  const boardCardById'),
  slice('  function formatColumnHours', '  const refreshGroupCounts'),
  block('  function syncWarningLine(th, warn, overdue) {'),
  slice('  const cardTotals', '  const fragmentPlacement'),
  slice('  const applyColumnTotals', '  var selectedIds = [];'),
].join('\n');

const removeSrc = [
  block('  function cardEstimateMinutes(card) {'),
  slice('  const cardTotals', '  const fragmentPlacement'),
  slice('  const leaveBoardCard', '  const putBoardCard'),
].join('\n');

const makeCard = (id, column, minutes, flags = {}) => ({
  dataset: {
    taskId: id,
    estimateMinutes: String(minutes),
    ...(flags.overdue ? { overdue: '1' } : {}),
    ...(flags.epic ? { kind: 'epic' } : {}),
  },
  spec: [id, column, minutes, flags],
  closest: (selector) => (selector === '.task-list[data-column-id]' ? { dataset: { columnId: column } } : null),
  remove() { this.gone = true; },
  replaceWith(fresh) { activeWorld.cards[id] = fresh; },
});

const makeHeader = (spec) => {
  const th = {
    dataset: {
      taskCount: String(spec.count),
      estimateMinutes: String(spec.minutes),
      overdueCount: String(spec.overdue),
      ...(spec.wip ? { wipLimit: String(spec.wip) } : {}),
    },
    classes: {},
    title: '',
    line: spec.line ? { remove() { th.line = null; } } : null,
    count: { textContent: '' },
    badge: { textContent: '', dataset: {}, classList: { toggle: (name, on) => { th.classes['badge:' + name] = !!on; } } },
    classList: { toggle: (name, on) => { th.classes[name] = !!on; } },
    querySelector: (selector) => {
      if (selector === '.columnHeader-count') return th.count;
      if (selector === '.columnHeader-countBadge') return th.badge;
      if (selector === '.columnHeader-warningLine') return th.line;
      return null;
    },
    appendChild: (el) => { th.line = el; el.remove = () => { th.line = null; }; },
  };
  return th;
};

const makeStrip = (world, column) => {
  const strip = {
    title: '',
    text: { textContent: '' },
    querySelector: () => strip.text,
    remove() { world.strips[column].splice(world.strips[column].indexOf(strip), 1); },
  };
  return strip;
};

const makeWorld = () => {
  const world = {
    html: '',
    open: null,
    cards: {},
    next: {},
    headers: {},
    strips: {},
    log: [],
    refreshed: [],
    placed: [],
    removed: [],
    failing: false,
    placeFails: false,
    reloads: 0,
    idleReloads: 0,
    groups: 0,
    lanes: 0,
    filtered: 0,
  };
  activeWorld = world;
  const root = {
    get innerHTML() { return world.html; },
    set innerHTML(html) {
      world.html = html;
      if (html === '') world.open = null;
    },
  };
  const dialog = () => ({ hidden: false });
  const document = {
    body: { classList: { remove: () => {} } },
    getElementById: (id) => {
      if (id === 'modal-root') return root;
      if (id === 'rel-kind') return { value: 'relates' };
      return dialog();
    },
    querySelector: (selector) => {
      if (selector === '#modal-root .task-modal') return world.open === null ? null : { dataset: { taskId: world.open } };
      const card = /^\.task-card\[data-task-id="(.*)"\]$/.exec(selector);
      if (card) return world.cards[card[1]] || null;
      const header = /^\.columnHeader\[data-column-id="(.*)"\]$/.exec(selector);
      return header ? world.headers[header[1]] || null : null;
    },
    querySelectorAll: (selector) => {
      const strips = /^\.board-cell\[data-column-id="(.*)"\] \.columnOverdue$/.exec(selector);
      return strips ? (world.strips[strips[1]] || []).slice() : [];
    },
    createElement: () => {
      const holder = { card: null, setAttribute: () => {}, querySelector: () => holder.card };
      Object.defineProperty(holder, 'innerHTML', { set: (html) => { holder.card = makeCard(...JSON.parse(html)); } });
      return holder;
    },
  };
  const window = { location: { reload: () => { world.reloads += 1; } } };
  const stubs = {
    world,
    document,
    window,
    BoardChrome: new Proxy({}, { get: (target, name) => window.BoardChrome[name] }),
    BoardLive: {
      queue: Promise.resolve(),
      reloadWhenIdle: () => { world.idleReloads += 1; },
      enqueue(job) {
        this.queue = this.queue.then(job).catch(() => this.reloadWhenIdle());
        return this.queue;
      },
    },
    cssEscape: (value) => value,
    CARD_KIND: { EPIC: 'epic' },
    clearTaskHash: () => {},
    boardCardById: (id) => world.cards[id] || null,
    refreshGroupCounts: () => { world.groups += 1; },
    refreshLaneCounts: () => { world.lanes += 1; world.log.push('lane'); },
    paintSelection: () => {},
    applyCardSecState: () => {},
    fetch: (url) => {
      const id = /\/api\/tasks\/([^/]+)\/card/.exec(url)[1];
      world.refreshed.push([id, world.html]);
      world.log.push('refresh:' + id);
      if (world.failing) return Promise.reject(new Error('offline'));
      const next = world.next[id];
      return Promise.resolve({ ok: !!next, text: () => Promise.resolve(JSON.stringify(next.spec)) });
    },
    placeBoardCard: (...args) => {
      world.placed.push(args);
      return world.placeFails ? Promise.reject(new Error('refused')) : Promise.resolve();
    },
    removeBoardCard: (id) => { world.removed.push(id); return Promise.resolve(); },
  };
  const body = [
    'let modalDirty = false;',
    'let modalSubviewOpen = false;',
    'let modalTab = "description";',
    'const RELATION_VIEW = { LIST: "list" };',
    'let relationView = "x";',
    'let relationPick = null;',
    'const descEditorDraft = () => null;',
    'const setRelationPickBanner = () => {};',
    'const renderModal = (taskId, html, keepDirty) => { modalDirty = !!keepDirty; world.open = String(taskId); world.html = html; };',
    'const showPendingModal = () => { world.open = null; world.html = "<pending>"; };',
    'const pendingModal = () => true;',
    'const fetchModalHtml = () => Promise.resolve("<modal>");',
    'const moveBulkIds = null;',
    'const moveTaskId = "A";',
    'const moveTargetColumnId = "c2";',
    'const moveSwimlaneId = null;',
    'const moveWithWip = () => Promise.resolve({ ok: true });',
    'const toastRefusal = () => {};',
    'const toast = () => {};',
    'const epicModalFacts = () => null;',
    'const deleteModalEpic = () => {};',
    'const showConfirmDialog = (title, message, label, run) => run();',
    'const api = () => Promise.resolve({ ok: true });',
    'const drained = (res) => res;',
    'const refreshModal = () => {};',
    'const LinkKind = { CHILD: "child" };',
    'const linkFailure = () => "failed";',
    'const addTaskLink = () => Promise.resolve();',
    modalSrc,
    totalsSrc,
    'return { openModal, closeModal, startRelationPick, doMoveTask, deleteModalTask, markModalEdit, MODAL_EDIT, applyColumnTotals, cardTotals,',
    '  refreshBoardCard, refreshAfterLinkChange, pickChild,',
    '  setDirty: (on) => { modalDirty = on; }, dirty: () => modalDirty };',
  ].join('\n');
  Object.assign(world, new Function(...Object.keys(stubs), body)(...Object.values(stubs)));
  world.window = window;
  world.live = stubs.BoardLive;
  return world;
};

const openWith = (world, id, dirty) => {
  world.open = id;
  world.html = '<modal>';
  world.setDirty(dirty);
};

const outcome = (world) => [world.refreshed, world.placed, world.removed, world.reloads, world.idleReloads];

const run = async () => {
  let w = makeWorld();
  w.cards.A = makeCard('A', 'c1', 30);
  w.cards.B = makeCard('B', 'c1', 30);
  w.next.A = makeCard('A', 'c1', 30);
  w.next.B = makeCard('B', 'c1', 30);
  openWith(w, 'A', true);
  w.openModal('B', true);
  await settle();
  check('opening a linked card keeps the edit of the card it leaves', [w.open, w.dirty()], ['B', false]);
  w.setDirty(true);
  w.closeModal();
  await settle();
  check('closing after an edit refreshes the edited cards',
    outcome(w),
    [[['A', ''], ['B', '']], [], [], 0, 0]);

  w = makeWorld();
  w.cards.A = makeCard('A', 'c1', 30);
  openWith(w, 'A', false);
  w.closeModal();
  await settle();
  check('closing without an edit refreshes nothing', outcome(w), [[], [], [], 0, 0]);

  w = makeWorld();
  w.cards.A = makeCard('A', 'c1', 30);
  w.cards.B = makeCard('B', 'c1', 30);
  openWith(w, 'A', true);
  w.markModalEdit('B');
  w.startRelationPick();
  await settle();
  check('closing without an edit refreshes nothing after a relation pick starts', [outcome(w), w.dirty()], [[[], [], [], 0, 0], false]);

  w = makeWorld();
  openWith(w, 'A', true);
  w.doMoveTask();
  await settle();
  check('closing after a move places the card',
    [w.placed, w.refreshed, w.removed, w.reloads, w.idleReloads],
    [[['A']], [], [], 0, 0]);

  w = makeWorld();
  openWith(w, 'A', true);
  w.deleteModalTask();
  await settle();
  check('closing after a delete removes the card',
    [w.removed, w.placed, w.refreshed, w.reloads, w.idleReloads],
    [['A'], [], [], 0, 0]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0 });
  w.cards.A = makeCard('A', 'c1', 30);
  w.next.A = makeCard('A', 'c1', 90);
  openWith(w, 'A', true);
  w.closeModal();
  await settle();
  check('closing after an estimate edit updates the header totals',
    [w.headers.c1.dataset.estimateMinutes, w.headers.c1.dataset.taskCount, w.log, w.reloads, w.idleReloads],
    ['160', '3', ['refresh:A', 'lane'], 0, 0]);

  w = makeWorld();
  w.headers.c3 = makeHeader({ count: 40, minutes: 1200, overdue: 0 });
  w.cards.A = makeCard('A', 'c3', 30);
  w.next.A = makeCard('A', 'c3', 60);
  openWith(w, 'A', true);
  w.closeModal();
  await settle();
  check('closing in a done column with hidden cards applies the exact delta',
    [w.headers.c3.dataset.estimateMinutes, w.headers.c3.dataset.taskCount, w.reloads, w.idleReloads],
    ['1230', '40', 0, 0]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0 });
  w.strips.c1 = [];
  w.cards.A = makeCard('A', 'c1', 30);
  w.next.A = makeCard('A', 'c1', 30, { overdue: true });
  openWith(w, 'A', true);
  w.closeModal();
  await settle();
  check('closing without a rendered strip reloads when idle',
    [w.idleReloads, w.reloads, w.strips.c1.length, w.headers.c1.line],
    [1, 0, 0, null]);

  w = makeWorld();
  check('cardTotals should read count minutes and overdue from a card',
    [w.cardTotals(makeCard('A', 'c1', 45, { overdue: true })), w.cardTotals(makeCard('B', 'c1', 0))],
    [{ count: 1, minutes: 45, overdue: 1 }, { count: 1, minutes: 0, overdue: 0 }]);
  check('cardTotals should return zeros for an epic',
    w.cardTotals(makeCard('E', 'c1', 45, { epic: true, overdue: true })),
    { count: 0, minutes: 0, overdue: 0 });

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0 });
  w.window.BoardChrome = {
    isFiltering: () => true,
    refreshFilteredCounts: () => { w.filtered += 1; },
  };
  w.applyColumnTotals('c1', { count: 1, minutes: 30, overdue: 0 });
  check('totals should defer to refreshFilteredCounts under a filter',
    [w.filtered, w.headers.c1.dataset.taskCount, w.headers.c1.count.textContent, w.lanes],
    [1, '4', '', 1]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0, wip: 3 });
  w.applyColumnTotals('c1', { count: 1, minutes: 30, overdue: 0 });
  check('totals should update the wip warning and group counts',
    [w.headers.c1.count.textContent, w.headers.c1.classes['columnHeader--warning'], w.headers.c1.classes['badge:columnHeader-countBadge--over'], w.groups],
    ['4 / 3', true, true, 1]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 1 });
  w.strips.c1 = [makeStrip(w, 'c1')];
  w.applyColumnTotals('c1', { count: 1, minutes: 0, overdue: 1 });
  check('totals should update the overdue strip text and title',
    [w.strips.c1[0].title, w.strips.c1[0].text.textContent, w.idleReloads],
    ['Overdue tasks: 2 / Total tasks: 4', '2 overdue tasks', 0]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 2, line: true });
  w.strips.c1 = [makeStrip(w, 'c1')];
  w.applyColumnTotals('c1', { count: 0, minutes: 0, overdue: -1 });
  const keptLine = !!w.headers.c1.line;
  w.applyColumnTotals('c1', { count: 0, minutes: 0, overdue: -1 });
  check('totals should update the overdue warning line', [keptLine, w.headers.c1.line], [true, null]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 1 });
  w.strips.c1 = [makeStrip(w, 'c1')];
  w.applyColumnTotals('c1', { count: 0, minutes: 0, overdue: -1 });
  check('totals should remove the overdue strip at zero', [w.strips.c1.length, w.headers.c1.dataset.overdueCount, w.idleReloads], [0, '0', 0]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0 });
  w.applyColumnTotals('c1', { count: -1, minutes: -30, overdue: 0 });
  check('totals should recount the lane badges through refreshLaneCounts', [w.lanes, w.log], [1, ['lane']]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0 });
  w.applyColumnTotals('gone', { count: 1, minutes: 30, overdue: 1 });
  check('totals should skip a lane that no longer exists',
    [w.lanes, w.groups, w.idleReloads, w.headers.c1.dataset.taskCount],
    [0, 0, 0, '3']);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0 });
  w.cards.A = makeCard('A', 'c1', 30);
  w.next.A = makeCard('A', 'c1', 90);
  w.refreshBoardCard('A');
  await settle();
  openWith(w, 'A', true);
  w.closeModal();
  await settle();
  check('closing after a live refresh keeps the header delta', [w.headers.c1.dataset.estimateMinutes, w.reloads, w.idleReloads], ['160', 0, 0]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0 });
  w.cards.A = makeCard('A', 'c1', 30);
  w.next.A = makeCard('A', 'c1', 90);
  const handed = [];
  w.refreshBoardCard('A', (column, delta) => { handed.push([column, delta]); });
  await settle();
  check('a refresh with an onTotals hands the delta to it and leaves the header alone',
    [handed, w.headers.c1.dataset.estimateMinutes],
    [[['c1', { count: 0, minutes: 60, overdue: 0 }]], '100']);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0 });
  w.cards.A = makeCard('A', 'c1', 30);
  w.next.A = makeCard('A', 'c1', 90);
  w.refreshBoardCard('A', 1);
  await settle();
  check('a refresh whose second argument is a forEach index still applies the totals itself',
    [w.headers.c1.dataset.estimateMinutes, w.idleReloads], ['160', 0]);

  w = makeWorld();
  openWith(w, 'A', false);
  w.markModalEdit('A', w.MODAL_EDIT.PLACE);
  w.placeFails = true;
  w.closeModal();
  await settle();
  check('closing reloads when idle if the card cannot be placed', [w.placed, w.idleReloads, w.reloads], [[['A']], 1, 0]);

  w = makeWorld();
  let release;
  w.live.enqueue(() => new Promise((resolve) => { release = resolve; }));
  openWith(w, 'A', false);
  w.markModalEdit('A', w.MODAL_EDIT.PLACE);
  w.closeModal();
  await settle();
  const waiting = w.placed.length;
  release();
  await settle();
  check('closing should place a card after the live plans queued before it', [waiting, w.placed], [0, [['A']]]);

  w = makeWorld();
  w.headers.c1 = makeHeader({ count: 3, minutes: 100, overdue: 0 });
  openWith(w, 'A', true);
  w.closeModal();
  await settle();
  check('closing after an edit of a card not on the page changes no totals',
    [w.headers.c1.dataset.taskCount, w.lanes, w.idleReloads, w.reloads],
    ['3', 0, 0, 0]);

  w = makeWorld();
  w.cards.A = makeCard('A', 'c1', 30);
  w.cards.B = makeCard('B', 'c1', 30);
  w.next.A = makeCard('A', 'c1', 30);
  w.next.B = makeCard('B', 'c1', 30);
  openWith(w, 'A', false);
  w.refreshAfterLinkChange('B');
  w.closeModal();
  await settle();
  check('closing after a link change refreshes the other card too', w.refreshed.map((entry) => entry[0]), ['B', 'A']);

  w = makeWorld();
  w.cards.A = makeCard('A', 'c1', 30);
  w.cards.B = makeCard('B', 'c1', 30);
  w.next.A = makeCard('A', 'c1', 30);
  w.next.B = makeCard('B', 'c1', 30);
  openWith(w, 'A', false);
  w.pickChild('B');
  await settle();
  w.closeModal();
  await settle();
  check('closing after picking a child refreshes the child card', w.refreshed.map((entry) => entry[0]), ['B', 'A']);

  await removeRoutesTotals();
  finish();
};

const removeRoutesTotals = async () => {
  const applied = [];
  const cards = { A: makeCard('A', 'c1', 45, { overdue: true }), E: makeCard('E', 'c1', 45, { epic: true }) };
  const stubs = {
    boardCardById: (id) => cards[id] || null,
    cssEscape: (value) => value,
    CARD_KIND: { EPIC: 'epic' },
    BoardLive: { reloadWhenIdle: () => {} },
    setSelection: () => {},
    selectedIds: [],
    refreshLaneCounts: () => {},
    updateColumnCount: () => {},
    applyColumnTotals: (column, delta) => { applied.push([column, delta]); },
    window: {},
  };
  const body = removeSrc + '\nreturn { removeBoardCard };';
  const { removeBoardCard } = new Function(...Object.keys(stubs), body)(...Object.values(stubs));
  await removeBoardCard('A');
  await removeBoardCard('E');
  check('removeBoardCard should route its totals through applyColumnTotals',
    applied,
    [['c1', { count: -1, minutes: -45, overdue: -1 }]]);
};

run();

const { check, finish } = require('./support/check.js');
const { slice, block } = require('./support/slice.js');
const { cardInsertIndex, heldBoardPlan } = require('../../static/pure.js');

const settle = () => new Promise((resolve) => setImmediate(resolve));
const deferred = () => {
  const out = {};
  out.promise = new Promise((resolve) => { out.resolve = resolve; });
  return out;
};

const makeClock = () => {
  const clock = { now: 0, timers: [], next: 1 };
  const add = (run, ms, every) => {
    const id = clock.next++;
    clock.timers.push({ id, run, at: clock.now + ms, every });
    return id;
  };
  const drop = (id) => {
    clock.timers = clock.timers.filter((t) => t.id !== id);
  };
  clock.setTimeout = (run, ms) => add(run, ms, 0);
  clock.setInterval = (run, ms) => add(run, ms, ms);
  clock.clearTimeout = drop;
  clock.clearInterval = drop;
  clock.advance = (ms) => {
    const end = clock.now + ms;
    for (;;) {
      const due = clock.timers.filter((t) => t.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!due) break;
      clock.now = due.at;
      if (due.every) due.at += due.every;
      else drop(due.id);
      due.run();
    }
    clock.now = end;
  };
  return clock;
};

const constants = slice('  const BOARD_LIVE_WAIT_SECS', '  const BoardLive = {');
const liveSrc = block('  const BoardLive = {', '\n  };\n');
const estimateSrc = block('  function cardEstimateMinutes(card) {');
const tailSrc = block('  const finishCardPlace = (list, card) => {', '\n  };\n');
const helperSrc = slice('  const boardCardById', '  // ---------- column drag reorder');
const poll = Number(/BOARD_LIVE_IDLE_POLL_MS = (\d+)/.exec(constants)[1]);

const fragment = (id, column, lane, after, minutes = 30, extra = {}) => ({ id, column, lane, after, minutes, placeable: '1', ...extra });

const makeCard = (spec, owner) => {
  const card = {
    list: owner || null,
    dataset: {
      taskId: spec.id,
      estimateMinutes: String(spec.minutes === undefined ? 0 : spec.minutes),
      columnId: spec.column,
      swimlaneId: spec.lane,
      afterId: spec.after,
      placeable: spec.placeable,
      ...(spec.overdue ? { overdue: '1' } : {}),
    },
    closest(selector) {
      if (!card.list) return null;
      if (selector === '.task-list[data-column-id]') return card.list;
      if (selector === '.task-list[data-done-column]') return card.list.dataset.doneColumn ? card.list : null;
      throw new Error('unexpected selector ' + selector);
    },
    remove() {
      card.list.cards.splice(card.list.cards.indexOf(card), 1);
      card.list = null;
    },
    after(el) {
      el.list = card.list;
      card.list.cards.splice(card.list.cards.indexOf(card) + 1, 0, el);
    },
  };
  if (spec.kind) card.dataset.kind = spec.kind;
  return card;
};

const makeList = (column, lane, extra) => {
  const list = {
    hidden: true,
    cards: [],
    dataset: { columnId: column, swimlaneId: lane, ...extra },
    querySelectorAll: (selector) => {
      if (selector !== '.task-card') throw new Error('unexpected selector ' + selector);
      return list.cards.slice();
    },
    insertBefore(el, ref) {
      el.list = list;
      list.cards.splice(list.cards.indexOf(ref), 0, el);
    },
    appendChild(el) {
      el.list = list;
      list.cards.push(el);
    },
    removeAttribute(name) {
      if (name === 'hidden') list.hidden = false;
    },
  };
  return list;
};

const makeWorld = () => {
  const world = {
    clock: makeClock(),
    lists: [],
    replies: {},
    gates: {},
    fetched: [],
    log: [],
    counts: [],
    overdue: [],
    laneRuns: [],
    refreshed: [],
    modalRefreshes: [],
    processed: [],
    secStates: [],
    timer: [],
    selected: [],
    reloads: 0,
    painted: 0,
    refolds: 0,
    secRefreshes: 0,
    marks: 0,
    funnels: 0,
    filters: 0,
    filtering: false,
    modalOpen: false,
    modalId: null,
  };
  const everyCard = () => world.lists.flatMap((list) => list.cards);
  world.list = (column, lane) => world.lists.find((list) => list.dataset.columnId === column && list.dataset.swimlaneId === lane);
  world.order = (column, lane) => world.list(column, lane).cards.map((card) => card.dataset.taskId);
  world.snapshot = () => Object.fromEntries(world.lists.map((list) => [list.dataset.columnId + '|' + list.dataset.swimlaneId, list.cards.map((card) => card.dataset.taskId)]));
  world.addList = (column, lane, extra, cards) => {
    const list = makeList(column, lane, extra);
    cards.forEach(([id, minutes]) => {
      const card = makeCard({ id, minutes, column, lane }, list);
      list.cards.push(card);
      list.hidden = false;
    });
    world.lists.push(list);
  };
  const document = {
    createElement: () => {
      const holder = { card: null };
      Object.defineProperty(holder, 'innerHTML', { set: (html) => { holder.card = makeCard(JSON.parse(html), null); } });
      holder.querySelector = () => holder.card;
      return holder;
    },
    querySelector: (selector) => {
      const card = /^\.task-card\[data-task-id="(.*)"\]$/.exec(selector);
      if (card) return everyCard().find((el) => el.dataset.taskId === card[1]) || null;
      const list = /^\.task-list\[data-column-id="(.*)"\]\[data-swimlane-id="(.*)"\]$/.exec(selector);
      if (list) return world.list(list[1], list[2]) || null;
      return world.modalOpen ? {} : null;
    },
    querySelectorAll: (selector) => (selector === '.task-card[data-task-id]' ? everyCard() : []),
  };
  const window = {
    setTimeout: (...args) => world.clock.setTimeout(...args),
    clearTimeout: (id) => world.clock.clearTimeout(id),
    setInterval: (...args) => world.clock.setInterval(...args),
    clearInterval: (id) => world.clock.clearInterval(id),
    location: { reload: () => { world.reloads += 1; } },
    htmx: { process: (el) => { world.processed.push(el.dataset.taskId); } },
    BoardChrome: {
      refold: () => { world.refolds += 1; },
      refreshMarks: () => { world.marks += 1; },
      syncEpicFunnels: () => { world.funnels += 1; },
      isFiltering: () => world.filtering,
      applyFilter: () => { world.filters += 1; },
    },
  };
  const fetch = (url) => {
    const id = /\/api\/tasks\/([^/]+)\/card/.exec(url)[1];
    world.fetched.push(url);
    world.log.push('fetch:' + id);
    const reply = world.replies[id];
    const gate = world.gates[id];
    return Promise.resolve(gate && gate.promise).then(() => {
      if (reply === 'network') throw new Error('offline');
      if (typeof reply === 'number') return { ok: reply < 400, status: reply, text: () => Promise.resolve('') };
      return { ok: true, status: 200, text: () => Promise.resolve(JSON.stringify(reply)) };
    });
  };
  const stubs = {
    world,
    window,
    BoardChrome: window.BoardChrome,
    document,
    fetch,
    cssEscape: (value) => value,
    CARD_KIND: { EPIC: 'epic' },
    cardInsertIndex,
    heldBoardPlan,
    paintSelection: () => { world.painted += 1; },
    applyCardSecState: (card) => { world.secStates.push(card.dataset.taskId); },
    refreshCardSecStates: () => { world.secRefreshes += 1; },
    TimerUI: {
      updateCardIndicators: () => { world.timer.push('indicators'); },
      updateCardLive: () => { world.timer.push('live'); },
    },
    updateColumnCount: (column, delta, minutes) => {
      world.counts.push([column, delta, minutes]);
      world.log.push('count:' + column);
    },
    applyColumnTotals: (column, delta) => {
      world.counts.push([column, delta.count, delta.minutes]);
      world.overdue.push([column, delta.overdue]);
      world.log.push('count:' + column);
    },
    refreshLaneCounts: () => { world.laneRuns.push(world.snapshot()); },
    modalTaskId: () => world.modalId,
    refreshOpenModal: (id) => { world.modalRefreshes.push(id); },
    refreshBoardCard: (id) => { world.refreshed.push(id); },
  };
  const body = [
    'let selectedIds = world.selected;',
    'let dragging = false;',
    'const setSelection = (ids) => { selectedIds = ids; world.selected = ids; };',
    constants,
    liveSrc,
    estimateSrc,
    tailSrc,
    helperSrc,
    'return { BoardLive, removeBoardCard, placeBoardCard, setDragging: (on) => { dragging = on; }, select: (ids) => { selectedIds = ids; world.selected = ids; } };',
  ].join('\n');
  Object.assign(world, new Function(...Object.keys(stubs), body)(...Object.values(stubs)));
  world.page = () => {
    world.addList('c1', 's1', {}, [['t1', 60], ['t2', 30]]);
    world.addList('c2', 's1', {}, []);
    world.addList('c3', 's1', { doneColumn: 'true' }, [['d1', 10]]);
    world.list('c2', 's1').hidden = true;
    return world;
  };
  return world;
};

const plan = (parts) => ({ refresh: [], reload: false, insert: [], move: [], remove: [], ...parts });
const freshPage = () => makeWorld().page();

const run = async () => {
  let w = freshPage();
  w.replies.t9 = fragment('t9', 'c1', 's1', 't1', 30);
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  await settle();
  check('apply_should_insert_the_card_and_count_it',
    [w.order('c1', 's1'), w.counts, w.reloads, w.fetched, w.laneRuns.at(-1)],
    [['t1', 't9', 't2'], [['c1', 1, 30]], 0, ['/api/tasks/t9/card?placement=1'], w.snapshot()]);

  w = freshPage();
  w.replies.t1 = fragment('t1', 'c2', 's1', '', 45);
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  check('apply_should_move_the_card_and_count_both_columns',
    [w.order('c1', 's1'), w.order('c2', 's1'), w.counts, w.reloads, w.laneRuns.at(-1)],
    [['t2'], ['t1'], [['c1', -1, -60], ['c2', 1, 45]], 0, w.snapshot()]);

  w = freshPage();
  w.list('c1', 's1').cards[0].dataset.overdue = '1';
  w.replies.t1 = fragment('t1', 'c2', 's1', '', 45, { overdue: true });
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  check('apply_should_move_the_overdue_mark_between_the_columns', [w.overdue, w.reloads], [[['c1', -1], ['c2', 1]], 0]);

  w = freshPage();
  w.select(['t1', 't2']);
  w.BoardLive.apply(plan({ remove: ['t1'] }));
  await settle();
  check('apply_should_remove_the_card_and_count_it',
    [w.order('c1', 's1'), w.counts, w.selected, w.fetched, w.laneRuns.at(-1)],
    [['t2'], [['c1', -1, -60]], ['t2'], [], w.snapshot()]);

  w = freshPage();
  w.filtering = true;
  w.replies.t9 = fragment('t9', 'c2', 's1', '', 20);
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  await settle();
  check('apply_should_restore_the_page_state_of_a_placed_card',
    {
      unhidden: w.list('c2', 's1').hidden === false,
      processed: w.processed,
      refolds: w.refolds,
      secRefreshes: w.secRefreshes,
      secStates: w.secStates,
      painted: w.painted,
      timer: w.timer,
      funnels: w.funnels,
      marks: w.marks,
      filters: w.filters,
    },
    { unhidden: true, processed: ['t9'], refolds: 1, secRefreshes: 1, secStates: ['t9'], painted: 1, timer: ['indicators', 'live'], funnels: 1, marks: 1, filters: 1 });

  w = freshPage();
  w.replies.a = fragment('a', 'c1', 's1', 't1');
  w.replies.b = fragment('b', 'c1', 's1', 'a');
  w.replies.c = fragment('c', 'c1', 's1', 'b');
  w.BoardLive.apply(plan({ insert: ['a', 'b', 'c'] }));
  await settle();
  check('apply_should_place_a_burst_of_adds_in_order',
    [w.order('c1', 's1'), w.fetched.map((url) => /tasks\/(\w+)\//.exec(url)[1]), w.reloads],
    [['t1', 'a', 'b', 'c', 't2'], ['a', 'b', 'c'], 0]);

  w = freshPage();
  w.gates.t8 = deferred();
  w.replies.t8 = fragment('t8', 'c1', 's1', 't1');
  w.replies.t9 = fragment('t9', 'c1', 's1', 't8');
  w.BoardLive.apply(plan({ insert: ['t8'] }));
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  await settle();
  check('apply_should_run_batches_in_order', [w.fetched.length, w.order('c1', 's1')], [1, ['t1', 't2']]);
  w.gates.t8.resolve();
  await settle();
  check('apply_should_run_batches_in_order_once_the_first_lands', [w.fetched.length, w.order('c1', 's1')], [2, ['t1', 't8', 't9', 't2']]);

  w = freshPage();
  w.replies.t1 = fragment('t1', 'c2', 's1', '', 60);
  w.replies.t9 = fragment('t9', 'c1', 's1', '', 30);
  w.BoardLive.apply(plan({ remove: ['t2'], move: ['t1'], insert: ['t9'] }));
  await settle();
  check('apply_should_run_removes_then_moves_then_inserts',
    w.log, ['count:c1', 'fetch:t1', 'count:c1', 'count:c2', 'fetch:t9', 'count:c1']);

  w = freshPage();
  w.replies.t1 = fragment('t1', 'c2', 's1', '', 60);
  w.BoardLive.apply(plan({ move: ['t1'], remove: ['t1'] }));
  await settle();
  check('apply_should_remove_the_card_when_a_batch_moves_then_deletes_it',
    [w.order('c1', 's1'), w.order('c2', 's1'), w.fetched, w.counts], [['t2'], [], [], [['c1', -1, -60]]]);

  w = freshPage();
  w.replies.d1 = fragment('d1', 'c1', 's1', '', 10);
  w.BoardLive.apply(plan({ move: ['d1'] }));
  await settle();
  const leaving = [w.reloads, w.order('c3', 's1'), w.order('c1', 's1'), w.counts];
  w = freshPage();
  w.BoardLive.apply(plan({ remove: ['d1'] }));
  await settle();
  check('apply_should_reload_for_a_card_leaving_a_done_list',
    [leaving, [w.reloads, w.order('c3', 's1'), w.counts]],
    [[1, ['d1'], ['t1', 't2'], []], [1, ['d1'], []]]);

  w = freshPage();
  w.replies.t1 = fragment('t1', 'c2', 's1', '', 60, { placeable: '0' });
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  check('apply_should_reload_for_a_placement_that_is_not_placeable', [w.reloads, w.order('c1', 's1'), w.order('c2', 's1')], [1, ['t1', 't2'], []]);

  const strays = [];
  for (const reply of [fragment('t1', 'c9', 's1', '', 60), fragment('t1', 'c2', 's9', '', 60)]) {
    w = freshPage();
    w.replies.t1 = reply;
    w.BoardLive.apply(plan({ move: ['t1'] }));
    await settle();
    strays.push([w.reloads, w.order('c1', 's1')]);
  }
  check('apply_should_reload_when_the_column_or_lane_is_not_on_the_page', strays, [[1, ['t1', 't2']], [1, ['t1', 't2']]]);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c1', 's1', 'zz');
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  await settle();
  check('apply_should_reload_when_the_card_before_is_missing', [w.reloads, w.order('c1', 's1'), w.counts], [1, ['t1', 't2'], []]);

  w = freshPage();
  w.modalOpen = true;
  w.modalId = 't1';
  w.BoardLive.apply(plan({ remove: ['t1'] }), [{ kind: 'task_deleted', task_id: 't1', column_id: 'c1' }]);
  await settle();
  const waiting = [w.reloads, w.BoardLive.reloadHeld, w.order('c1', 's1')];
  w.modalOpen = false;
  w.clock.advance(poll);
  check('apply_should_reload_for_a_delete_of_the_open_modal_card', [waiting, w.reloads], [[0, true, ['t2']], 1]);

  const failures = [];
  for (const reply of [500, 'network']) {
    w = freshPage();
    w.replies.t1 = reply;
    w.BoardLive.apply(plan({ move: ['t1'] }));
    await settle();
    failures.push([w.reloads, w.order('c1', 's1'), w.counts]);
  }
  check('apply_should_reload_when_the_card_fetch_fails_with_a_server_error', failures, [[1, ['t1', 't2'], []], [1, ['t1', 't2'], []]]);

  w = freshPage();
  w.replies.t1 = 404;
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  check('apply_should_remove_the_card_on_a_404', [w.order('c1', 's1'), w.counts, w.reloads], [['t2'], [['c1', -1, -60]], 0]);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c1', 's1', 't1', 30);
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  await settle();
  check('apply_should_place_a_card_once_when_it_is_placed_twice',
    [w.order('c1', 's1'), w.counts, w.reloads], [['t1', 't9', 't2'], [['c1', 1, 30], ['c1', 0, 0]], 0]);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c1', 's1', 't1', 30);
  w.setDragging(true);
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  await settle();
  const dragged = [w.fetched.slice(), w.order('c1', 's1')];
  w.setDragging(false);
  w.clock.advance(poll);
  await settle();
  check('apply_should_wait_for_a_drag_before_writing', [dragged, w.order('c1', 's1')], [[[], ['t1', 't2']], ['t1', 't9', 't2']]);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c1', 's1', 't1', 30);
  w.gates.t9 = deferred();
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  await settle();
  w.setDragging(true);
  w.gates.t9.resolve();
  await settle();
  const midFetch = [w.fetched.length, w.order('c1', 's1')];
  w.setDragging(false);
  w.clock.advance(poll);
  await settle();
  check('apply_should_wait_for_a_drag_before_writing_after_the_fetch', [midFetch, w.order('c1', 's1'), w.fetched.length], [[1, ['t1', 't2']], ['t1', 't9', 't2'], 2]);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c2', 's1', '', 30);
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  w.BoardLive.apply(plan({}), [{ kind: 'task_deleted', task_id: 't9', column_id: 'c2' }]);
  await settle();
  check('apply_should_remove_a_card_deleted_in_a_later_batch_though_it_was_not_on_the_page_when_planned', [w.order('c2', 's1'), w.counts], [[], [['c2', 1, 30], ['c2', -1, -30]]]);

  w = freshPage();
  w.select(['t1']);
  w.replies.t1 = fragment('t1', 'c2', 's1', '', 60);
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  check('apply_should_keep_a_moved_card_selected', w.selected, ['t1']);

  w = freshPage();
  w.BoardLive.apply(plan({ remove: ['t1'] }));
  await settle();
  check('apply_should_refold_after_a_remove', w.refolds, 1);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c1', 's1', 't1', 30, { kind: 'epic' });
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  await settle();
  const insertedEpic = [w.counts.slice(), w.marks];
  w.replies.t9 = fragment('t9', 'c2', 's1', '', 30, { kind: 'epic' });
  w.BoardLive.apply(plan({ move: ['t9'] }));
  await settle();
  w.BoardLive.apply(plan({ remove: ['t9'] }));
  await settle();
  check('apply_should_not_count_an_epic_in_a_column', [insertedEpic, w.counts, w.order('c2', 's1')], [[[], 2], [], []]);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c2', 's1', 'ignored', 30);
  w.placeBoardCard('t9', { column: 'c1', lane: 's1', after: 't2', placeable: true });
  await settle();
  check('placeBoardCard_should_use_a_given_placement_and_skip_the_placement_query',
    [w.order('c1', 's1'), w.order('c2', 's1'), w.fetched], [['t1', 't2', 't9'], [], ['/api/tasks/t9/card']]);

  const looped = [];
  const loopSrc = 'return ({' + slice('    loop(token)', '    apply(plan') + '});';
  const loop = new Function('fetch', 'window', 'BOARD_LIVE_RETRY_MS', 'BOARD_LIVE_MAX_RETRY_MS', loopSrc)(
    () => Promise.resolve({ ok: false, status: 410 }),
    { setTimeout: () => {} },
    1000,
    60000,
  );
  const token = { signal: {} };
  Object.assign(loop, {
    abort: token,
    cursor: 'old',
    delay: 1000,
    url: () => '/events',
    apply(given) {
      looped.push(given);
      loop.abort = null;
    },
  });
  loop.loop(token);
  await settle();
  check('loop_should_pass_every_plan_key_for_a_410', [looped.length, Object.keys(looped[0] || {}).sort(), looped[0] && looped[0].reload, loop.cursor],
    [1, ['insert', 'move', 'refresh', 'reload', 'remove'], true, null]);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c1', 's1', 't1', 30);
  let release = w.BoardLive.hold();
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  await settle();
  const whileHeld = [w.fetched.slice(), w.order('c1', 's1'), w.BoardLive.held.length];
  release();
  await settle();
  check('apply_should_run_nothing_while_a_hold_is_open', [whileHeld, w.order('c1', 's1')], [[[], ['t1', 't2'], 1], ['t1', 't9', 't2']]);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c1', 's1', 't1', 30);
  w.replies.t1 = fragment('t1', 'c1', 's1', '', 60);
  release = w.BoardLive.hold();
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  w.BoardLive.apply(plan({ insert: ['t9'], move: ['t1'] }));
  w.BoardLive.apply(plan({ move: ['t1'], refresh: ['t1'] }));
  release();
  await settle();
  check('apply_should_fetch_a_card_once_when_held_events_name_it_twice', w.fetched.map((url) => /tasks\/(\w+)\//.exec(url)[1]).sort(), ['t1', 't9']);

  w = freshPage();
  w.replies.t9 = fragment('t9', 'c1', 's1', '', 30);
  w.replies.t1 = fragment('t1', 'c2', 's1', '', 60);
  release = w.BoardLive.hold();
  w.BoardLive.apply(plan({ insert: ['t9'] }));
  w.BoardLive.apply(plan({ move: ['t1'], refresh: ['t2'] }), [{ kind: 'task_updated', task_id: 't2', column_id: 'c1' }]);
  w.BoardLive.apply(plan({ remove: ['t2'] }));
  release();
  await settle();
  check('apply_should_queue_plans_while_held_and_replan_on_release',
    [w.snapshot(), w.log.filter((entry) => entry.startsWith('fetch')), w.refreshed, w.BoardLive.held.length],
    [{ 'c1|s1': ['t9'], 'c2|s1': ['t1'], 'c3|s1': ['d1'] }, ['fetch:t1', 'fetch:t9'], [], 0]);

  w = freshPage();
  w.select(['x']);
  await w.removeBoardCard('zz');
  check('removeBoardCard_should_do_nothing_for_an_id_not_on_the_page',
    [w.counts, w.laneRuns.length, w.reloads, w.selected, w.snapshot()],
    [[], 0, 0, ['x'], { 'c1|s1': ['t1', 't2'], 'c2|s1': [], 'c3|s1': ['d1'] }]);

  finish();
};

run();

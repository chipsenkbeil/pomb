const { CARD_KIND } = require('../../static/pure.js');
const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const state = { lists: [], cards: [] };
const shown = [];
const totals = [];
const swaps = [];
const reloads = [];
const requests = [];
const refreshed = [];
let selectedIds = [];
let bulkReply = null;
let deleteReply = null;
let moveBulkIds = null;
let moveTargetColumnId = null;
const dialog = { hidden: false };

const cssEscape = (s) => s;
const toast = (message) => { shown.push(message); };
const drained = (res) => Promise.resolve(res);
const postBulk = (body) => { requests.push(body); return bulkReply(); };
const api = (path, method) => deleteReply(path, method);
const setSelection = (ids) => { selectedIds = ids; };
const cardEstimateMinutes = (card) => parseInt(card.dataset.estimateMinutes, 10) || 0;
const applyColumnTotals = (column, delta) => { totals.push([column, delta.count, delta.minutes, delta.overdue]); };
const refreshLaneCounts = () => {};
let swapFails = false;
let onSwap = null;
const swapCell = (column, lane) => {
  swaps.push([column, lane]);
  if (onSwap) onSwap(column, lane);
  return swapFails ? Promise.reject(new Error('cell fetch failed')) : Promise.resolve();
};
const BoardChrome = { refold: () => {}, refreshMarks: () => {} };
const window = { BoardChrome, location: { reload: () => { reloads.push('reload'); } } };
const BoardLive = {
  reloadWhenIdle: () => { reloads.push('idle'); },
  enqueue: (job) => Promise.resolve().then(job).catch(() => { reloads.push('idle'); }),
};
const refreshBoardCard = (id) => { refreshed.push(id); return refreshReply(id); };
let refreshReply = () => Promise.resolve();
const document = {
  getElementById: () => dialog,
  querySelector: (sel) => {
    const card = /^\.task-card\[data-task-id="(.*)"\]$/.exec(sel);
    if (card) return state.cards.find((el) => el.dataset.taskId === card[1] && el.list) || null;
    const cell = /^\.task-list\[data-column-id="(.*)"\]\[data-swimlane-id="(.*)"\]$/.exec(sel);
    if (cell) return state.lists.find((list) => list.dataset.columnId === cell[1] && list.dataset.swimlaneId === cell[2]) || null;
    return null;
  },
};

const helpers = eval('(function () {'
  + slice('  const boardCardById', '  // Puts a fetched card on the page')
  + slice('  const settleBulkMove', '  // ---------- column drag reorder')
  + slice('  const putCardBack', '  const WIP_LIMIT_CODE')
  + slice('  const declineMove', '  const refuseMove')
  + slice('  function moveSelectionTo', '  function postBulk')
  + slice('  function refreshBulkCards', '  function bulkColor')
  + slice('  function doMoveTask() {', '  // a 184 px popover')
  + '\n return { moveSelectionTo, deleteCards, refreshBulkCards, doMoveTask, declineMove }; })()');

const newList = (columnId, lane, extra = {}) => {
  const list = {
    dataset: Object.assign({ columnId, swimlaneId: lane }, extra),
    order: [],
    querySelectorAll: () => list.order.slice(),
    insertBefore(card, before) {
      if (card.list) card.list.order = card.list.order.filter((el) => el !== card);
      list.order = list.order.filter((el) => el !== card);
      list.order.splice(list.order.indexOf(before), 0, card);
      card.list = list;
    },
    appendChild(card) {
      list.order = list.order.filter((el) => el !== card);
      list.order.push(card);
      card.list = list;
    },
  };
  state.lists.push(list);
  return list;
};

const newCard = (id, list, minutes = 10, extra = {}) => {
  const card = {
    dataset: Object.assign({ taskId: id, estimateMinutes: String(minutes) }, extra),
    list,
    closest: () => card.list,
    remove() {
      if (card.list) card.list.order = card.list.order.filter((el) => el !== card);
      card.list = null;
    },
    after(other) {
      const at = card.list.order.indexOf(other);
      card.list.order.splice(at + 1, 0, card);
    },
  };
  list.order.push(card);
  state.cards.push(card);
  return card;
};

const reset = () => {
  state.lists.length = 0;
  state.cards.length = 0;
  [shown, totals, swaps, reloads, requests, refreshed].forEach((log) => { log.length = 0; });
  selectedIds = [];
  moveBulkIds = null;
  moveTargetColumnId = null;
  dialog.hidden = false;
  refreshReply = () => Promise.resolve();
};

const ids = (list) => list.order.map((el) => el.dataset.taskId);
const okReply = () => Promise.resolve({ ok: true, status: 200 });

const dragSetup = () => {
  reset();
  const from = newList('c1', 'L');
  const to = newList('c2', 'L');
  newCard('o', from, 5);
  newCard('a1', from, 10);
  newCard('a2', from, 20);
  const dragged = newCard('d', to, 30);
  return { from, to, dragged };
};

(async () => {
  let s = dragSetup();
  selectedIds = [];
  bulkReply = okReply;
  await helpers.moveSelectionTo(['a1', 'a2', 'd'], s.to, 0, () => {}, { card: s.dragged, list: s.from });
  check('bulk_drag_should_swap_the_target_cell_once',
    [swaps, ids(s.from), ids(s.to), totals, reloads],
    [[['c2', 'L']], ['o'], [],
      [['c1', -1, -10, 0], ['c1', -1, -20, 0], ['c1', -1, -30, 0], ['c2', 1, 10, 0], ['c2', 1, 20, 0], ['c2', 1, 30, 0]], []]);

  s = dragSetup();
  s.from.dataset.sorted = '1';
  await helpers.moveSelectionTo(['a1', 'd'], s.to, 0, () => {}, { card: s.dragged, list: s.from });
  check('bulk_drag_should_swap_the_old_sorted_cell', swaps, [['c1', 'L'], ['c2', 'L']]);

  s = dragSetup();
  await helpers.moveSelectionTo(['a1', 'a2'], s.from, 0, () => {});
  check('bulk_drag_should_leave_the_totals_alone_inside_one_column', [totals, swaps], [[], [['c1', 'L']]]);

  const arrive = (target, overdue) => {
    onSwap = (column) => { if (column === 'c2') newCard('a1', target, 10, { overdue }); };
  };

  s = dragSetup();
  s.from.order[1].dataset.overdue = '1';
  arrive(s.to, '1');
  await helpers.moveSelectionTo(['a1'], s.to, 0, () => {});
  check('bulk_drag_should_move_the_overdue_count_with_the_card', totals, [['c1', -1, -10, -1], ['c2', 1, 10, 1]]);

  s = dragSetup();
  s.from.order[1].dataset.overdue = '1';
  arrive(s.to, '0');
  await helpers.moveSelectionTo(['a1'], s.to, 0, () => {});
  check('bulk_drag_should_take_the_overdue_count_of_a_card_entering_done_from_the_swapped_card',
    totals, [['c1', -1, -10, -1], ['c2', 1, 10, 0]]);

  s = dragSetup();
  s.from.dataset.doneColumn = 'true';
  arrive(s.to, '1');
  await helpers.moveSelectionTo(['a1'], s.to, 0, () => {});
  check('bulk_drag_should_take_the_overdue_count_of_a_card_leaving_done_from_the_swapped_card',
    totals, [['c1', -1, -10, 0], ['c2', 1, 10, 1]]);
  onSwap = null;

  s = dragSetup();
  swapFails = true;
  await helpers.moveSelectionTo(['a1'], s.to, 0, () => {});
  swapFails = false;
  check('bulk_drag_should_reload_when_the_cell_swap_fails', [reloads, shown], [['idle'], []]);

  s = dragSetup();
  s.from.dataset.doneColumn = 'true';
  await helpers.moveSelectionTo(['a1', 'd'], s.to, 0, () => {}, { card: s.dragged, list: s.from });
  check('bulk_drag_should_swap_the_old_done_cell', swaps, [['c1', 'L'], ['c2', 'L']]);

  s = dragSetup();
  const offPage = { dataset: { columnId: 'gone', swimlaneId: 'L' } };
  await helpers.moveSelectionTo(['a1', 'a2'], offPage, 0, () => {});
  check('bulk_drag_should_remove_a_card_moved_to_a_column_off_the_page',
    [ids(s.from), totals, swaps, reloads], [['o'], [['c1', -1, -10, 0], ['c1', -1, -20, 0]], [], []]);

  s = dragSetup();
  const start = ids(s.from);
  const handler = new Function('window', 'markDoneTarget', 'foldUnderPointer', 'droppedOnCollapsedStrip', 'toast',
    'dragGroup', 'isSelected', 'clearSelection', 'moveSelectionTo', 'moveWithWip', 'finishCardMove', 'declineMove',
    'return ({ ' + slice('onEnd: function (evt) {', '}), card, fromList, evt.oldDraggableIndex, crossesDone);')
      + '}), card, fromList, evt.oldDraggableIndex, crossesDone);\n} });');
  selectedIds = ['a1', 'd'];
  let pending = null;
  bulkReply = () => Promise.resolve({ ok: false, status: 422 });
  s.to.dataset.sorted = '0';
  s.to.closest = () => null;
  s.from.closest = () => null;
  handler({ setTimeout: () => 0 }, () => {}, () => null, () => false, () => {}, ['a1', 'd'],
    (el) => selectedIds.includes(el.dataset.taskId), () => { selectedIds = []; },
    (...args) => { pending = helpers.moveSelectionTo(...args); }, () => Promise.resolve(null), () => {}, helpers.declineMove)
    .onEnd({ item: s.dragged, from: s.from, to: s.to, oldDraggableIndex: 0 });
  await pending;
  check('bulk_drag_should_put_the_card_back_when_the_move_fails',
    [ids(s.from), selectedIds, shown, swaps, totals, reloads], [['d', ...start], [], ['Could not move the selected tasks.'], [], [], []]);

  reset();
  const list = newList('c1', 'L');
  ['a1', 'a2', 'a3'].forEach((id) => newCard(id, list, 10));
  selectedIds = ['a1', 'a2', 'a3'];
  deleteReply = (path) => Promise.resolve({ ok: !path.endsWith('/a2'), status: 200 });
  await helpers.deleteCards(list.order.slice());
  check('delete_selection_should_remove_only_the_cards_that_were_deleted',
    [ids(list), selectedIds, totals, shown, reloads], [['a2'], ['a2'], [['c1', -1, -10, 0], ['c1', -1, -10, 0]], ['Could not delete 1 task.'], []]);

  reset();
  const doneList = newList('c1', 'L', { doneColumn: 'true' });
  newCard('a1', doneList, 10);
  selectedIds = ['a1'];
  deleteReply = okReply;
  swapFails = true;
  await helpers.deleteCards(doneList.order.slice());
  swapFails = false;
  check('delete_selection_should_reload_when_a_cell_swap_fails', [reloads, shown], [['idle'], []]);

  reset();
  const lane1 = newList('c1', 'L1');
  const lane2 = newList('c1', 'L2');
  newList('c3', 'L1');
  newList('c3', 'L2');
  newCard('a1', lane1, 10);
  newCard('a2', lane1, 20);
  newCard('b1', lane2, 30);
  selectedIds = ['a1', 'a2', 'b1'];
  moveBulkIds = ['a1', 'a2', 'b1'];
  moveTargetColumnId = 'c3';
  bulkReply = okReply;
  helpers.doMoveTask();
  await new Promise((resolve) => setTimeout(resolve, 0));
  check('bulk_move_dialog_should_swap_one_cell_per_target_lane',
    [requests[0].swimlane_id, swaps, ids(lane1), ids(lane2), selectedIds, dialog.hidden, reloads],
    [null, [['c3', 'L1'], ['c3', 'L2']], [], [], [], true, []]);

  reset();
  const home = newList('c1', 'L1');
  newCard('a1', home, 10);
  selectedIds = ['a1'];
  moveBulkIds = ['a1'];
  moveTargetColumnId = 'other-board-column';
  bulkReply = okReply;
  helpers.doMoveTask();
  await new Promise((resolve) => setTimeout(resolve, 0));
  check('bulk_move_dialog_should_remove_a_card_moved_to_another_board',
    [ids(home), totals, swaps, selectedIds, reloads], [[], [['c1', -1, -10, 0]], [], [], []]);

  for (const [name, reply] of [
    ['bulk_move_dialog_should_settle_nothing_when_the_server_refuses', () => Promise.resolve({ ok: false, status: 422 })],
    ['bulk_move_dialog_should_settle_nothing_when_the_move_is_declined', () => Promise.resolve(null)],
  ]) {
    reset();
    const kept = newList('c1', 'L1');
    newList('c3', 'L1');
    newCard('a1', kept, 10);
    selectedIds = ['a1'];
    moveBulkIds = ['a1'];
    moveTargetColumnId = 'c3';
    bulkReply = reply;
    helpers.doMoveTask();
    await new Promise((resolve) => setTimeout(resolve, 0));
    check(name, [ids(kept), selectedIds, totals, swaps, dialog.hidden, reloads],
      [['a1'], ['a1'], [], [], true, []]);
  }

  reset();
  const swapped = newList('c1', 'L1');
  newList('c3', 'L1');
  newCard('a1', swapped, 10);
  moveBulkIds = ['a1'];
  moveTargetColumnId = 'c3';
  bulkReply = okReply;
  swapFails = true;
  helpers.doMoveTask();
  await new Promise((resolve) => setTimeout(resolve, 0));
  swapFails = false;
  check('bulk_move_dialog_should_reload_when_the_cell_swap_fails', reloads, ['idle']);

  reset();
  const cell = newList('c1', 'L');
  newCard('a1', cell);
  newCard('b1', cell);
  await helpers.refreshBulkCards(['a1', 'gone', 'b1']);
  check('refresh_bulk_cards_should_skip_ids_not_on_the_page', refreshed, ['a1', 'b1']);

  const gates = {};
  refreshReply = (id) => new Promise((resolve) => { gates[id] = resolve; });
  let settled = false;
  const all = helpers.refreshBulkCards(['a1', 'b1']).then(() => { settled = true; });
  gates.a1();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const early = settled;
  gates.b1();
  await all;
  check('refresh_bulk_cards_should_return_when_every_refresh_settles', [early, settled], [false, true]);

  finish();
})();

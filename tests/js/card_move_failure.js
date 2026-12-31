const { CARD_KIND } = require('../../static/pure.js');
const { block, slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const shown = [];
const toast = (message, detail) => { shown.push(detail ? [message, detail] : [message]); };
let reloads = 0;
const window = { location: { reload: () => { reloads++; } }, BoardChrome: { refold: () => {} } };
const BoardChrome = window.BoardChrome;
const counts = [];
const refreshed = [];
let swapError = null;
const updateColumnCount = (column, delta, minutes) => { counts.push([column, delta, minutes]); };
const refreshBoardCard = (id) => { refreshed.push(id); };
const settled = [];
const swapped = [];
const totalsApplied = [];
const settleMovedCard = (id, column) => {
  settled.push([id, column]);
  return Promise.resolve();
};
const swapCell = (column, lane) => {
  swapped.push([column, lane]);
  return Promise.resolve();
};
const applyColumnTotals = (column, totals) => { totalsApplied.push([column, totals]); };
const BoardLive = { enqueue: (job) => Promise.resolve().then(job) };
const { cardTotals, negateTotals } = eval('(function () {'
  + slice('  const cardTotals', '  const fragmentPlacement') + '\nreturn { cardTotals, negateTotals }; })()');
const refreshLaneCounts = () => {};
const paintSelection = () => {};
const cardEstimateMinutes = (card) => parseInt(card.dataset.estimateMinutes, 10) || 0;
const applyCardSecState = () => { if (swapError) throw swapError; };
const document = { createElement: () => ({ firstElementChild: {} }) };

eval(block('  function refusalMessage(res) {'));
eval(block('  function toastRefusal(res, title) {'));
const { finishCardMove } = eval('(function () {' + slice('  const putCardBack', '  // where the pointer was last seen') + '\n return { finishCardMove }; })()');

const makeList = (columnId, cards) => {
  const list = {
    dataset: { columnId },
    order: [...cards],
    querySelectorAll: () => list.order,
    insertBefore(card, before) {
      list.order = list.order.filter((el) => el !== card);
      list.order.splice(list.order.indexOf(before), 0, card);
    },
    appendChild(card) { list.order = list.order.filter((el) => el !== card); list.order.push(card); },
  };
  return list;
};

const setup = () => {
  shown.length = 0;
  counts.length = 0;
  refreshed.length = 0;
  settled.length = 0;
  swapped.length = 0;
  totalsApplied.length = 0;
  reloads = 0;
  swapError = null;
  const other = { dataset: { taskId: 'o' } };
  const fromList = makeList('c1', [other]);
  const toList = makeList('c2', []);
  const card = { dataset: { taskId: 't1', estimateMinutes: '30' }, parentNode: toList, replaceWith: () => {}, remove() { this.removed = true; } };
  toList.order.push(card);
  return { card, fromList, ids: () => fromList.order.map((el) => el.dataset.taskId) };
};

const answer = (status, body) => ({ ok: status >= 200 && status < 300, status, text: () => Promise.resolve(body) });

(async () => {
  let s = setup();
  await finishCardMove(Promise.resolve(answer(403, '{"message":"not yours"}')), s.card, s.fromList, 0, false);
  check('finish_card_move_should_put_the_card_back_on_a_403_refusal', [s.ids(), shown, reloads, counts],
    [['t1', 'o'], [['Could not move task.', 'not yours']], 0, []]);

  s = setup();
  await finishCardMove(Promise.reject(new Error('network down')), s.card, s.fromList, 0, false);
  check('finish_card_move_should_put_the_card_back_when_the_request_fails_before_acceptance',
    [s.ids(), shown, reloads, counts, refreshed], [['t1', 'o'], [['Could not move task.']], 0, [], []]);

  s = setup();
  await finishCardMove(Promise.resolve(answer(409, 'column is full')), s.card, s.fromList, 0, false);
  check('finish_card_move_should_put_the_card_back_on_a_409_refusal', [s.ids(), shown, reloads],
    [['t1', 'o'], [['Could not move task.', 'column is full']], 0]);

  s = setup();
  await finishCardMove(Promise.resolve(answer(500, 'boom')), s.card, s.fromList, 0, false);
  check('finish_card_move_should_put_the_card_back_on_a_500_answer', [s.ids(), shown, reloads],
    [['t1', 'o'], [['Could not move task.', 'boom']], 0]);

  s = setup();
  await finishCardMove(Promise.resolve(null), s.card, s.fromList, 0, false);
  check('finish_card_move_should_put_the_card_back_when_no_answer_arrives', [s.ids(), shown, reloads],
    [['t1', 'o'], [], 0]);

  s = setup();
  swapError = new Error('swap failed');
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, false);
  check('finish_card_move_should_refresh_the_card_when_the_swap_throws_after_acceptance',
    [s.ids(), refreshed, counts, reloads, shown],
    [['o'], ['t1'], [['c1', -1, -30], ['c2', 1, 30]], 0, [['Could not show the moved task. Refreshing it.']]]);

  s = setup();
  s.card.parentNode.dataset.columnId = 'c1';
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, false);
  check('finish_card_move_should_leave_the_counts_alone_inside_one_column', counts, []);

  s = setup();
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, false);
  check('finish_card_move_should_move_both_counts_once_on_success', [counts, refreshed, shown, reloads],
    [[['c1', -1, -30], ['c2', 1, 30]], [], [], 0]);

  s = setup();
  s.card.dataset.kind = CARD_KIND.EPIC;
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, false);
  check('finish_card_move_should_leave_the_counts_alone_for_an_epic', counts, []);

  s = setup();
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, true);
  check('finish_card_move_should_place_a_card_crossing_a_done_column', [reloads, counts, settled, swapped, shown],
    [0, [], [['t1', 'c2']], [], []]);
  check('finish_card_move_should_take_the_totals_off_the_column_a_card_left_for_done', [totalsApplied, s.card.removed],
    [[['c1', { count: -1, minutes: -30, overdue: 0 }]], true]);

  s = setup();
  s.card.dataset.overdue = '1';
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, true);
  check('finish_card_move_should_take_the_overdue_mark_off_the_column_a_card_left_for_done', totalsApplied,
    [['c1', { count: -1, minutes: -30, overdue: -1 }]]);

  s = setup();
  s.card.dataset.kind = CARD_KIND.EPIC;
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, true);
  check('finish_card_move_should_take_no_totals_off_the_column_an_epic_left_for_done', [totalsApplied, settled],
    [[['c1', { count: 0, minutes: 0, overdue: 0 }]], [['t1', 'c2']]]);

  s = setup();
  s.fromList.dataset.columnId = 'c2';
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, true);
  check('finish_card_move_should_take_the_totals_off_the_column_when_the_lane_changes', totalsApplied,
    [['c2', { count: -1, minutes: -30, overdue: 0 }]]);

  s = setup();
  s.fromList.dataset.doneColumn = '1';
  s.fromList.dataset.swimlaneId = 'l1';
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, true);
  check('finish_card_move_should_swap_the_done_cell_the_card_left', [reloads, settled, swapped],
    [0, [['t1', 'c2']], [['c1', 'l1']]]);

  s = setup();
  s.fromList.dataset.sorted = '1';
  s.fromList.dataset.columnId = 'c2';
  s.fromList.dataset.swimlaneId = 'l1';
  s.card.parentNode.dataset.swimlaneId = 'l1';
  await finishCardMove(Promise.resolve(answer(200, '<div></div>')), s.card, s.fromList, 0, true);
  check('finish_card_move_should_leave_the_cell_alone_when_the_card_stays_in_it', [settled, swapped], [[['t1', 'c2']], []]);

  s = setup();
  s.fromList.dataset.doneColumn = '1';
  await finishCardMove(Promise.resolve(answer(409, 'column is full')), s.card, s.fromList, 0, true);
  check('finish_card_move_should_put_the_card_back_when_a_done_crossing_is_refused',
    [s.ids(), shown, reloads, counts, totalsApplied, settled, swapped, s.card.removed === true],
    [['t1', 'o'], [['Could not move task.', 'column is full']], 0, [], [], [], [], false]);

  s = setup();
  const target = s.card.parentNode;
  const settling = finishCardMove(new Promise((resolve) => { setTimeout(() => resolve(answer(200, '<div></div>')), 0); }),
    s.card, s.fromList, 0, true);
  s.card.parentNode = null;
  await settling;
  check('finish_card_move_should_read_the_target_before_the_answer_arrives', [settled, shown, target.dataset.columnId],
    [[['t1', 'c2']], [], 'c2']);

  const dropped = async ({ group = null, fromDone = false, toDone = false, sorted = false }) => {
    const calls = { finish: [], selection: [] };
    const fromList = makeList('c1', []);
    const toList = makeList('c2', []);
    fromList.closest = () => (fromDone ? {} : null);
    toList.closest = () => (toDone ? {} : null);
    toList.dataset.sorted = sorted ? '1' : '0';
    const card = { dataset: { taskId: 't1' } };
    fromList.order = [{ dataset: { taskId: 'o' } }];
    toList.order = [card];
    const build = new Function('window', 'markDoneTarget', 'foldUnderPointer', 'droppedOnCollapsedStrip', 'toast',
      'dragGroup', 'isSelected', 'clearSelection', 'moveSelectionTo', 'moveWithWip', 'finishCardMove', 'declineMove',
      'return ({ ' + slice('onEnd: function (evt) {', '}), card, fromList, evt.oldDraggableIndex, crossesDone);')
        + '}), card, fromList, evt.oldDraggableIndex, crossesDone);\n} });');
    const handler = build({ setTimeout: () => 0 }, () => {}, () => null, () => false, () => {}, group,
      () => false, () => {}, (ids, list, position, undo) => { calls.selection.push([ids, position, undo]); },
      () => Promise.resolve(null), (...args) => { calls.finish.push(args.slice(1)); },
      (...args) => { calls.declined = args; });
    handler.onEnd({ item: card, from: fromList, to: toList, oldDraggableIndex: 0 });
    return { calls, fromList, card };
  };

  let drop = await dropped({ group: ['t1', 'x'] });
  drop.calls.selection[0][2]();
  check('card_drag_should_hand_a_group_move_an_undo_for_the_dragged_card',
    [drop.calls.selection.length, drop.calls.finish.length, drop.calls.declined[0] === drop.card, drop.calls.declined[1] === drop.fromList, drop.calls.declined[2]],
    [1, 0, true, true, 0]);

  const crossings = [];
  for (const options of [{}, { fromDone: true }, { toDone: true }, { sorted: true }]) {
    drop = await dropped(options);
    crossings.push(drop.calls.finish[0][3]);
  }
  check('card_drag_should_flag_only_a_done_or_sorted_drop_as_crossing', crossings, [false, true, true, true]);

  finish();
})();

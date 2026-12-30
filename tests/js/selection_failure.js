const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const shown = [];
const toast = (message) => { shown.push(message); };
const reloads = [];
const reloadWithToast = (message) => { reloads.push(message); };
const removed = [];
const removeBoardCard = (id) => { removed.push(id); return Promise.resolve(); };
let bulkReply = null;
const postBulk = () => bulkReply();
let deleteReply = null;
const api = (path, method) => deleteReply(path, method);
const drained = (res) => Promise.resolve(res);

const { moveSelectionTo, deleteCards } = eval('(function () {' + slice('  function reloadSelectionSoon', '  function postBulk')
  + '\n return { moveSelectionTo, deleteCards }; })()');

const toList = { dataset: { columnId: 'c2' } };

const reset = () => {
  shown.length = 0;
  reloads.length = 0;
  removed.length = 0;
};

const moveWith = async (reply) => {
  reset();
  let undone = 0;
  bulkReply = reply;
  await moveSelectionTo(['t1', 't2'], toList, 0, () => { undone++; });
  return [undone, shown.slice(), reloads.length];
};

const cardsOf = (ids, doneIds = []) => ids.map((id) => ({
  dataset: { taskId: id },
  closest: () => (doneIds.includes(id) ? {} : null),
}));

(async () => {
  check('failed_selection_move_should_put_the_card_back_when_the_server_refuses',
    await moveWith(() => Promise.resolve({ ok: false, status: 422 })), [1, ['Could not move the selected tasks.'], 0]);
  check('failed_selection_move_should_put_the_card_back_when_the_move_is_declined',
    await moveWith(() => Promise.resolve(null)), [1, ['Could not move the selected tasks.'], 0]);
  check('failed_selection_move_should_put_the_card_back_when_the_request_errors',
    await moveWith(() => Promise.reject(new Error('network down'))), [1, ['Could not move the selected tasks.'], 0]);
  check('selection_move_should_reload_when_the_server_accepts',
    await moveWith(() => Promise.resolve({ ok: true, status: 200 })), [0, [], 1]);

  reset();
  deleteReply = (path) => (path.endsWith('/t2') ? Promise.reject(new Error('network down')) : Promise.resolve({ ok: true, status: 200, text: () => Promise.resolve('') }));
  await deleteCards(cardsOf(['t1', 't2', 't3']));
  check('failed_selection_delete_should_remove_the_cards_that_were_deleted', [removed, shown, reloads.length],
    [['t1', 't3'], ['Could not delete 1 task.'], 0]);

  reset();
  deleteReply = (path) => Promise.resolve({ ok: !path.endsWith('/t2'), status: 200, text: () => Promise.resolve('') });
  await deleteCards(cardsOf(['t1', 't2'], ['t1']));
  check('failed_selection_delete_should_carry_the_toast_through_the_reload_when_a_done_card_was_deleted',
    [removed, shown, reloads], [[], [], ['Could not delete 1 task.']]);

  reset();
  deleteReply = () => Promise.resolve({ ok: false, status: 403 });
  await deleteCards(cardsOf(['t1', 't2']));
  check('failed_selection_delete_should_only_toast_when_every_delete_fails', [removed, shown, reloads.length],
    [[], ['Could not delete 2 tasks.'], 0]);

  reset();
  deleteReply = () => Promise.resolve({ ok: true, status: 200 });
  await deleteCards(cardsOf(['t1', 't2']));
  check('failed_selection_delete_should_reload_when_every_delete_works', [removed, shown, reloads.length], [[], [], 1]);

  finish();
})();

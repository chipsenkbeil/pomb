const { block } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const deleteSrc = block('    function deleteCardTask(card) {', '\n    }\n');
const routeSrc = block('    const routeCardMenu = ', '\n    };\n');

const build = (deps) => new Function(
  'deps',
  'const { api, drained, toast, showConfirmDialog, deleteConfirmMessage, cardEstimateMinutes, ' +
  'updateColumnCount, syncTimerAfterDelete, isSelected, selectedCards, openBulkMenu, cardMenu, ' +
  'window, CARD_KIND } = deps;\n' +
  deleteSrc + routeSrc +
  'return { remove: deleteCardTask, route: routeCardMenu };',
)(deps);

const flush = () => new Promise((resolve) => setImmediate(resolve));

const setup = () => {
  const log = { requests: [], dialogs: [], toasts: [], counts: [], opened: [] };
  const page = build({
    api: (path, method) => new Promise((resolve) => {
      log.requests.push({
        path,
        method,
        answer: (ok) => resolve({ ok, text: () => Promise.resolve('') }),
      });
    }),
    drained: (res) => res.text().then(() => res),
    toast: (message) => log.toasts.push(message),
    showConfirmDialog: (title, message, okLabel, onConfirm) => log.dialogs.push({ title, message, okLabel, onConfirm }),
    deleteConfirmMessage: (name) => 'Delete "' + name + '"?',
    cardEstimateMinutes: (card) => (card ? parseInt(card.dataset.estimateMinutes, 10) || 0 : 0),
    updateColumnCount: (colId, delta, minutes) => log.counts.push([colId, delta, minutes]),
    syncTimerAfterDelete: () => {},
    isSelected: () => false,
    selectedCards: () => [],
    openBulkMenu: () => {},
    cardMenu: { open_menu: (card, x, y) => log.opened.push({ card: card.dataset.taskId, x, y }) },
    window: {},
    CARD_KIND: { EPIC: 'epic' },
  });
  return { page, log };
};

const makeCard = (id, columnId, estimateMinutes) => {
  const card = {
    dataset: { taskId: id, taskName: 'Task ' + id, estimateMinutes: String(estimateMinutes), kind: 'task' },
    parentNode: {},
    closest: () => ({ dataset: { columnId } }),
    remove() { this.parentNode = null; },
  };
  return card;
};

const onBoard = (card) => card.parentNode !== null;

const run = async () => {
  let t = setup();
  let a = makeCard('a', 'col-1', 30);
  t.page.remove(a);
  check('one_delete: the dialog asks about the card', [t.log.dialogs.length, t.log.dialogs[0].message, t.log.dialogs[0].okLabel], [1, 'Delete "Task a"?', 'Delete']);
  check('one_delete: nothing is sent before the confirm', t.log.requests, []);
  t.log.dialogs[0].onConfirm();
  check('one_delete: the confirm sends one DELETE for the card', t.log.requests.map((r) => [r.method, r.path]), [['DELETE', '/api/tasks/a']]);
  check('one_delete: the card stays until the answer arrives', onBoard(a), true);
  t.log.requests[0].answer(true);
  await flush();
  check('one_delete: the answer removes the card', onBoard(a), false);
  check('one_delete: the answer recounts its column and estimate', t.log.counts, [['col-1', -1, -30]]);

  t = setup();
  a = makeCard('a', 'col-1', 30);
  let b = makeCard('b', 'col-2', 10);
  t.page.remove(a);
  t.log.dialogs[0].onConfirm();
  t.page.route(b, 4, 5);
  check('menu_on_other: the menu opens on the other card', t.log.opened, [{ card: 'b', x: 4, y: 5 }]);
  t.log.requests[0].answer(true);
  await flush();
  check('menu_on_other: the deleted card leaves the board', onBoard(a), false);
  check('menu_on_other: the other card stays on the board', onBoard(b), true);
  check('menu_on_other: only the deleted card column is recounted', t.log.counts, [['col-1', -1, -30]]);

  t = setup();
  a = makeCard('a', 'col-1', 30);
  b = makeCard('b', 'col-2', 10);
  t.page.remove(a);
  t.log.dialogs[0].onConfirm();
  t.page.remove(b);
  check('dialog_on_other: the second dialog asks about the other card', t.log.dialogs[1].message, 'Delete "Task b"?');
  t.log.requests[0].answer(true);
  await flush();
  check('dialog_on_other: the deleted card leaves the board', onBoard(a), false);
  check('dialog_on_other: the other card stays on the board', onBoard(b), true);
  check('dialog_on_other: only the deleted card column is recounted', t.log.counts, [['col-1', -1, -30]]);

  for (const order of [[0, 1], [1, 0]]) {
    const label = 'two_deletes_' + order.join('_');
    t = setup();
    a = makeCard('a', 'col-1', 30);
    b = makeCard('b', 'col-2', 10);
    t.page.remove(a);
    t.log.dialogs[0].onConfirm();
    t.page.remove(b);
    t.log.dialogs[1].onConfirm();
    check(label + ': both DELETEs are in flight', t.log.requests.map((r) => r.path), ['/api/tasks/a', '/api/tasks/b']);
    const cards = [a, b];
    const first = order[0];
    t.log.requests[first].answer(true);
    await flush();
    check(label + ': the first answer removes only its own card', [onBoard(a), onBoard(b)], cards.map((_, i) => i !== first));
    t.log.requests[order[1]].answer(true);
    await flush();
    check(label + ': both cards are gone', [onBoard(a), onBoard(b)], [false, false]);
    const want = { 0: ['col-1', -1, -30], 1: ['col-2', -1, -10] };
    check(label + ': each column is recounted once for its own card', t.log.counts, order.map((i) => want[i]));
  }

  t = setup();
  a = makeCard('a', 'col-1', 30);
  t.page.remove(a);
  t.log.dialogs[0].onConfirm();
  t.log.requests[0].answer(false);
  await flush();
  check('refused: the card stays on the board', onBoard(a), true);
  check('refused: the toast says the task could not be deleted', t.log.toasts, ['Could not delete task.']);
  check('refused: no column is recounted', t.log.counts, []);

  finish();
};

run();

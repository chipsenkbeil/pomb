const { block, slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

process.on('unhandledRejection', (error) => {
  check('board_move_in_place_should_leave_no_rejection_unhandled', String(error), '');
  process.exitCode = 1;
});

const page = { columns: [], done: null, card: null };
const events = [];
const toasts = [];
const sent = [];
let reloads = 0;
let reloadsWhenIdle = 0;
let placeError = null;
let groupingDateTaskId = null;
let copySource = null;
let moveBulkIds = null;
let moveTaskId = null;
let moveTargetColumnId = null;
let moveSwimlaneId = null;
let modalOpen = null;
let modalDirty = false;
let answers = [];
const fields = {};
const dialogs = {};

const cssEscape = (value) => value;
const MODAL_EDIT = { PLACE: 2 };
const markModalEdit = (id, edit) => { events.push(['markModalEdit', id, edit]); };
const closeModal = () => { events.push(['closeModal']); };
const modalTaskId = () => modalOpen;
const toast = (message) => { toasts.push(message); };
const toastRefusal = (res, title) => { toasts.push(title); return Promise.resolve(); };
const withForce = (body) => body;
const withWip = (send) => send(false);
const window = { location: { reload: () => { reloads++; } } };
const BoardLive = Object.assign({
  queue: Promise.resolve(),
  reloadWhenIdle: () => { reloadsWhenIdle++; },
}, eval('({' + slice('    enqueue(job) {', '\n\n    idle() {') + '})'));

const document = {
  querySelector: (selector) => {
    if (selector === '.columnHeader[data-is-done="1"]') return page.done ? { dataset: { columnId: page.done } } : null;
    if (selector.startsWith('.task-card[data-task-id=')) return page.card;
    const header = /^\.columnHeader\[data-column-id="(.*)"\]$/.exec(selector);
    return header && page.columns.includes(header[1]) ? {} : null;
  },
  getElementById: (id) => {
    if (id.endsWith('-dialog')) {
      dialogs[id] = dialogs[id] || { hidden: false };
      return dialogs[id];
    }
    fields[id] = fields[id] || { value: '', disabled: false, options: [], selectedIndex: 0 };
    return fields[id];
  },
  createElement: () => {
    const holder = { card: null };
    Object.defineProperty(holder, 'innerHTML', {
      set: (html) => {
        const id = /data-task-id="([^"]+)"/.exec(html);
        holder.card = id ? { dataset: { taskId: id[1] } } : null;
      },
    });
    holder.querySelector = () => holder.card;
    return holder;
  },
};

const placeBoardCard = (id) => {
  events.push(['place', id]);
  return placeError ? Promise.reject(placeError) : Promise.resolve();
};
const removeBoardCard = (id) => {
  events.push(['remove', id]);
  return Promise.resolve();
};
const api = (path, method, data) => {
  sent.push([path, method, data]);
  return Promise.resolve(answers.shift());
};
const moveWithWip = (id, body) => {
  sent.push(['move', id, body]);
  return Promise.resolve(answers.shift());
};

eval(block('  function drained(res) {'));
const { settleMovedCard, placeCopiedCard } = eval('(function () {'
  + slice('  const columnOnPage', '  // ---------- column drag reorder') + '\nreturn { settleMovedCard, placeCopiedCard }; })()');
const { menuMoveCard, menuCopyHere } = eval('(function () {'
  + slice('    const menuMoveCard', '    const cardMenuBridge = {') + '\nreturn { menuMoveCard, menuCopyHere }; })()');
const { saveGroupingDate } = eval('(function () {'
  + slice('    const saveGroupingDate', "    document.getElementById('gd-update')") + '\nreturn { saveGroupingDate }; })()');
const moveTaskToDone = eval('(function () {' + block('  function moveTaskToDone(taskId) {') + '\nreturn moveTaskToDone; })()');
const doCopyTask = eval('(function () {' + block('  function doCopyTask() {') + '\nreturn doCopyTask; })()');
const doMoveTask = eval('(function () {' + block('  function doMoveTask() {') + '\nreturn doMoveTask; })()');

const reply = (ok, text = '') => ({ ok, status: ok ? 200 : 409, text: () => Promise.resolve(text) });
const card = (id) => '<div class="task-card" data-task-id="' + id + '"></div>';
const settle = () => new Promise((resolve) => { setTimeout(resolve, 0); });

const reset = (columns, replies) => {
  page.columns = columns;
  page.done = null;
  page.card = null;
  events.length = 0;
  toasts.length = 0;
  sent.length = 0;
  reloads = 0;
  reloadsWhenIdle = 0;
  placeError = null;
  BoardLive.queue = Promise.resolve();
  modalOpen = null;
  modalDirty = false;
  answers = replies;
  Object.keys(fields).forEach((key) => { delete fields[key]; });
  Object.keys(dialogs).forEach((key) => { delete dialogs[key]; });
};

(async () => {
  reset([], []);
  const ran = [];
  BoardLive.enqueue(() => { ran.push('first'); });
  BoardLive.enqueue(() => { throw new Error('placement failed'); });
  await BoardLive.enqueue(() => { ran.push('third'); }).catch(() => {});
  check('board_live_enqueue_should_reload_when_idle_once_and_run_the_later_jobs_in_order', [ran, reloadsWhenIdle],
    [['first', 'third'], 1]);

  reset(['c2'], [reply(true, card('t1'))]);
  await menuMoveCard('t1', { column_id: 'c2', position: 0 });
  check('menu_move_should_place_the_card_without_a_reload', [events, reloads, reloadsWhenIdle, toasts],
    [[['place', 't1']], 0, 0, []]);

  reset(['c2'], [reply(false, 'column is full')]);
  await menuMoveCard('t1', { column_id: 'c2', position: 0 });
  check('menu_move_should_leave_the_card_alone_when_the_server_refuses', [events, reloads, toasts],
    [[], 0, ['Could not move task.']]);

  reset(['c2'], [null]);
  await menuMoveCard('t1', { column_id: 'c2', position: 0 });
  check('menu_move_should_leave_the_card_alone_when_the_move_is_declined', [events, reloads, toasts], [[], 0, []]);

  reset(['c2'], [reply(true)]);
  await menuMoveCard('t1', { column_id: 'other-board-column', position: 0 });
  check('menu_move_should_remove_a_card_moved_to_another_board', [events, reloads, reloadsWhenIdle],
    [[['remove', 't1']], 0, 0]);

  reset(['c2'], [reply(true)]);
  placeError = new Error('card fetch failed: 500');
  await menuMoveCard('t1', { column_id: 'c2', position: 0 });
  check('menu_move_should_reload_when_idle_if_the_placement_fails', [events, reloads, reloadsWhenIdle],
    [[['place', 't1']], 0, 1]);

  reset(['c2'], [reply(true, card('n9'))]);
  await menuCopyHere({ column_id: 'c2', name: 'copy' });
  check('copy_here_should_place_the_copy_without_a_reload', [events, reloads, reloadsWhenIdle, toasts],
    [[['place', 'n9']], 0, 0, []]);

  reset(['c2'], [reply(true, card('n9'))]);
  await menuCopyHere({ column_id: 'elsewhere', name: 'copy' });
  check('copy_here_should_place_nothing_when_the_column_is_off_the_page', [events, reloads, reloadsWhenIdle],
    [[], 0, 0]);

  reset(['c2'], [reply(true, '<div></div>')]);
  await menuCopyHere({ column_id: 'c2', name: 'copy' });
  check('copy_here_should_reload_when_idle_if_the_answer_holds_no_card', [events, reloads, reloadsWhenIdle],
    [[], 0, 1]);

  reset(['c2'], [reply(false, 'column is full')]);
  await menuCopyHere({ column_id: 'c2', name: 'copy' });
  check('copy_here_should_leave_the_page_alone_when_the_server_refuses', [events, reloads, toasts],
    [[], 0, ['Could not copy task.']]);

  reset(['cd'], [reply(true, card('t1'))]);
  page.done = 'cd';
  page.card = { closest: () => ({ dataset: { swimlaneId: 'l1' } }) };
  moveTaskToDone('t1');
  await settle();
  check('move_task_to_done_should_place_the_card_without_a_reload', [sent, events, reloads, reloadsWhenIdle],
    [[['move', 't1', { column_id: 'cd', swimlane_id: 'l1', position: 0 }]], [['place', 't1']], 0, 0]);

  reset([], [reply(true)]);
  groupingDateTaskId = 't1';
  fields['gd-input'] = { value: '2026-12-30' };
  await saveGroupingDate();
  check('grouping_date_should_swap_the_done_cell_without_a_reload',
    [sent, events, reloads, dialogs['grouping-date-dialog'].hidden, toasts],
    [[['/api/tasks/t1', 'PATCH', { grouping_date: '2026-12-30' }]], [['place', 't1']], 0, true, []]);

  reset([], [reply(false)]);
  fields['gd-input'] = { value: '2026-12-30' };
  await saveGroupingDate();
  check('grouping_date_should_place_nothing_when_the_save_fails', [events, reloads, toasts],
    [[], 0, ['Could not save the grouping date.']]);

  const copyForm = (column) => {
    copySource = { swimlane_id: 'l1', description: 'd', color_id: null, labels: [], timeline_start: null, timeline_end: null };
    fields['cp-col'] = { value: column, selectedIndex: 0, options: [{ textContent: 'Doing' }] };
    fields['cp-name'] = { value: 'Copy' };
    fields['cp-copy-btn'] = { disabled: false };
  };

  reset(['c2'], [reply(true, card('n9'))]);
  copyForm('c2');
  doCopyTask();
  await settle();
  check('copy_dialog_should_place_the_copy_without_a_reload',
    [events, reloads, reloadsWhenIdle, toasts, dialogs['copy-task-dialog'].hidden, fields['cp-copy-btn'].disabled],
    [[['place', 'n9']], 0, 0, ['Task was copied to column Doing.'], true, false]);

  reset(['c2'], [reply(true, card('n9'))]);
  copyForm('elsewhere');
  doCopyTask();
  await settle();
  check('copy_dialog_should_only_toast_when_the_target_column_is_off_the_page', [events, reloads, reloadsWhenIdle, toasts],
    [[], 0, 0, ['Task was copied to column Doing.']]);

  reset(['c2'], [reply(true, card('n9'))]);
  copyForm('c2');
  modalOpen = 't1';
  doCopyTask();
  await settle();
  check('copy_dialog_should_leave_the_page_to_the_modal_when_one_is_open', [events, reloads, toasts, modalDirty],
    [[], 0, ['Task was copied to column Doing.'], true]);

  const moveForm = (column) => {
    moveBulkIds = null;
    moveTaskId = 't1';
    moveTargetColumnId = column;
    moveSwimlaneId = 'l1';
  };

  reset(['c2'], [reply(true)]);
  moveForm('c2');
  doMoveTask();
  await settle();
  check('move_dialog_should_place_the_card_without_a_reload',
    [sent, events, reloads, reloadsWhenIdle, dialogs['move-task-dialog'].hidden],
    [[['move', 't1', { column_id: 'c2', swimlane_id: 'l1' }]], [['place', 't1']], 0, 0, true]);

  reset(['c2'], [reply(true)]);
  moveForm('other-board-column');
  doMoveTask();
  await settle();
  check('move_dialog_should_remove_a_card_moved_to_another_board', [events, reloads, reloadsWhenIdle],
    [[['remove', 't1']], 0, 0]);

  reset(['c2'], [reply(true)]);
  moveForm('c2');
  modalOpen = 't1';
  doMoveTask();
  await settle();
  check('move_dialog_should_leave_the_page_to_the_modal_when_one_is_open', [events, reloads],
    [[['markModalEdit', 't1', 2], ['closeModal']], 0]);

  reset(['c2'], [reply(true)]);
  let release = null;
  BoardLive.queue = new Promise((resolve) => { release = resolve; });
  const queued = menuMoveCard('t1', { column_id: 'c2', position: 0 });
  await settle();
  const early = events.slice();
  release();
  await queued;
  check('menu_move_should_queue_its_placement_behind_the_live_events', [early, events], [[], [['place', 't1']]]);

  reset(['c2'], [reply(true, card('n9'))]);
  placeError = new Error('card fetch failed: 500');
  await menuCopyHere({ column_id: 'c2', name: 'copy' });
  check('copy_here_should_reload_when_idle_if_the_placement_fails', [reloads, reloadsWhenIdle], [0, 1]);

  reset(['cd'], [reply(false)]);
  page.done = 'cd';
  moveTaskToDone('t1');
  await settle();
  check('move_task_to_done_should_place_nothing_when_the_server_refuses', [events, reloads, reloadsWhenIdle], [[], 0, 0]);

  reset(['cd'], [null]);
  page.done = 'cd';
  moveTaskToDone('t1');
  await settle();
  check('move_task_to_done_should_place_nothing_when_the_move_is_declined', [events, reloads, reloadsWhenIdle], [[], 0, 0]);

  reset(['cd'], [reply(true)]);
  page.done = 'cd';
  placeError = new Error('card fetch failed: 500');
  moveTaskToDone('t1');
  await settle();
  check('move_task_to_done_should_reload_when_idle_if_the_placement_fails', [reloads, reloadsWhenIdle], [0, 1]);

  reset([], [reply(true)]);
  groupingDateTaskId = 't1';
  fields['gd-input'] = { value: '2026-12-30' };
  placeError = new Error('card fetch failed: 500');
  await saveGroupingDate();
  check('grouping_date_should_reload_when_idle_if_the_placement_fails', [reloads, reloadsWhenIdle], [0, 1]);

  reset(['c2'], [reply(false, 'column is full')]);
  copyForm('c2');
  doCopyTask();
  await settle();
  check('copy_dialog_should_place_nothing_when_the_server_refuses',
    [events, reloads, toasts, dialogs['copy-task-dialog'], fields['cp-copy-btn'].disabled],
    [[], 0, ['Could not copy task.'], undefined, false]);

  reset(['c2'], [reply(true, card('n9'))]);
  copyForm('c2');
  placeError = new Error('card fetch failed: 500');
  doCopyTask();
  await settle();
  check('copy_dialog_should_reload_when_idle_if_the_placement_fails', [reloads, reloadsWhenIdle], [0, 1]);

  reset(['c2'], [reply(false, 'column is full')]);
  moveForm('c2');
  doMoveTask();
  await settle();
  check('move_dialog_should_place_nothing_when_the_server_refuses', [events, reloads, toasts],
    [[], 0, ['Could not move task.']]);

  reset(['c2'], [null]);
  moveForm('c2');
  doMoveTask();
  await settle();
  check('move_dialog_should_place_nothing_when_the_move_is_declined', [events, reloads, toasts, dialogs['move-task-dialog'].hidden],
    [[], 0, [], true]);

  reset(['c2'], [reply(true)]);
  moveForm('c2');
  placeError = new Error('card fetch failed: 500');
  doMoveTask();
  await settle();
  check('move_dialog_should_reload_when_idle_if_the_placement_fails', [reloads, reloadsWhenIdle], [0, 1]);

  finish();
})();

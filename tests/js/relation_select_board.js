const { block: fn, slice } = require('./support/slice.js');

let log = [];
let modalTask = 'T1';
let modalDirty = false;
const modalEdits = new Map();
const markModalEdit = (id, edit) => { log.push(['markModalEdit', id, edit]); };
let modalTab = 'relations';
let draft = 'unsaved words';
let reopenAs = null;
let linkResult = () => Promise.resolve();
let fellThrough = false;
let relationPick = { active: false, taskId: null, kind: null, dirty: false, tab: null, draft: null };

const element = (extra) => {
  const el = Object.assign({ hidden: true, value: '', handlers: {} }, extra);
  el.addEventListener = (type, handler) => { el.handlers[type] = handler; };
  return el;
};
const banner = element();
const dialog = element();
const kind = element({ value: 'blocks' });
const selectButton = element();
const cancelButton = element();
const elements = {
  'relation-pick-banner': banner,
  'relation-dialog': dialog,
  'rel-kind': kind,
  'rel-select-board': selectButton,
  'relation-pick-cancel': cancelButton,
};
const clicks = [];
const document = {
  getElementById: (id) => elements[id] || null,
  addEventListener: (type, handler, capture) => { clicks.push({ type, handler, capture }); },
};
const TimerUI = { selecting: false };
const modalTaskId = () => modalTask;
const descEditorDraft = () => draft;
const descEditorRestore = (d) => { log.push(['descEditorRestore', d]); };
const selectModalTab = (name) => { log.push(['selectModalTab', name]); };
const closeModal = () => {
  log.push('closeModal');
  if (modalDirty) log.push('reload');
  modalTask = null;
};
const openModal = (id, dirty) => {
  log.push(['openModal', id, dirty]);
  return Promise.resolve().then(() => {
    modalTask = reopenAs || id;
    modalDirty = !!dirty;
  });
};
const openRelationDialog = () => {
  log.push('openRelationDialog');
  dialog.hidden = false;
  kind.value = 'related';
};
const addTaskLink = (id, relation, target) => {
  log.push(['addTaskLink', id, relation, target]);
  return linkResult();
};
const toast = (message) => { log.push(['toast', message]); };
const clearColumnHints = () => false;
const closeLinkPicker = () => false;
const closeAllTmMenus = () => false;
const hideFloatingMenus = () => false;
const topmostOverlay = () => {
  fellThrough = true;
  throw new Error('escape fell through');
};
eval(fn('  function linkFailure(err, fallback) {'));
eval(fn('  function setRelationPickBanner(shown) {'));
eval(fn('  function startRelationPick() {'));
eval(fn('  function endRelationPick() {'));
eval(fn('  function reopenPickedTask(picked, dirty) {'));
eval(fn('  function cancelRelationPick() {'));
eval(fn('  function pickRelationCard(cardId) {'));
eval(fn('  function initRelationPick() {'));
eval(fn('  function handleEscape() {'));

const { check, finish } = require('./support/check.js');
const settle = () => new Promise((r) => setTimeout(r, 0)).then(() => new Promise((r) => setTimeout(r, 0)));
const reset = () => {
  log = [];
  modalTask = 'T1';
  modalDirty = false;
  modalTab = 'relations';
  draft = 'unsaved words';
  reopenAs = null;
  linkResult = () => Promise.resolve();
  fellThrough = false;
  dialog.hidden = false;
  banner.hidden = true;
  kind.value = 'blocks';
  relationPick = { active: false, taskId: null, kind: null, dirty: false, tab: null, draft: null };
};
const click = (card) => {
  const event = {
    target: { closest: (sel) => (sel === '.task-card' ? card : null) },
    prevented: false,
    stopped: false,
    preventDefault() { this.prevented = true; },
    stopPropagation() { this.stopped = true; },
  };
  listenersOf('click', true)[0](event);
  return event;
};
const listenersOf = (type, capture) => clicks
  .filter((c) => c.type === type && !!c.capture === capture)
  .map((c) => c.handler);
const keyEvent = (key, target, repeat) => ({
  key,
  target,
  repeat: !!repeat,
  prevented: false,
  stopped: false,
  preventDefault() { this.prevented = true; },
  stopPropagation() { this.stopped = true; },
});
const pressCapture = (event) => {
  listenersOf('keydown', true).forEach((h) => h(event));
  return event;
};
const press = (event) => {
  pressCapture(event);
  if (!event.stopped) listenersOf('keydown', false).forEach((h) => h(event));
  return event;
};
const cardTarget = (id) => ({ classList: { contains: (c) => c === 'task-card' }, dataset: { taskId: id } });
const buttonTarget = { classList: { contains: () => false }, dataset: {} };
const opened = () => log.filter((e) => Array.isArray(e) && e[0] === 'openModal');
const toasts = () => log.filter((e) => Array.isArray(e) && e[0] === 'toast').map((e) => e[1]);
const restored = [
  ['descEditorRestore', 'unsaved words'],
  ['selectModalTab', 'relations'],
];

initRelationPick();

(async () => {
  check('the_pick_handlers_run_in_the_capture_phase', clicks.map((c) => [c.type, c.capture]), [['click', true], ['keydown', true]]);
  eval(slice('    // Enter on a focused card opens it', '    // Task-URL deep links'));

  reset();
  check('the_banner_follows_the_mode: before', banner.hidden, true);
  selectButton.handlers.click();
  check('select_on_board_closes_the_modal_and_shows_the_banner', {
    log,
    dialogHidden: dialog.hidden,
    bannerHidden: banner.hidden,
    active: relationPick.active,
    kind: relationPick.kind,
  }, {
    log: ['closeModal'],
    dialogHidden: true,
    bannerHidden: false,
    active: true,
    kind: 'blocks',
  });
  check('the_banner_follows_the_mode: during', banner.hidden, false);

  reset();
  modalDirty = true;
  selectButton.handlers.click();
  check('a_dirty_modal_does_not_reload_the_board_while_picking', log, ['closeModal']);
  await cancelRelationPick();
  check('a_cancel_restores_the_dirty_state', opened(), [['openModal', 'T1', true]]);

  reset();
  selectButton.handlers.click();
  const reopened = cancelButton.handlers.click();
  check('escape_cancels_and_returns_to_the_dialog: banner at once', banner.hidden, true);
  await reopened;
  check('escape_cancels_and_returns_to_the_dialog: cancel', {
    log,
    dialogHidden: dialog.hidden,
    kind: kind.value,
    active: relationPick.active,
  }, {
    log: ['closeModal', ['openModal', 'T1', false], ...restored, 'openRelationDialog'],
    dialogHidden: false,
    kind: 'blocks',
    active: false,
  });
  check('the_banner_follows_the_mode: after cancel', banner.hidden, true);

  reset();
  selectButton.handlers.click();
  log = [];
  try { handleEscape(); } catch (e) { /* a fall-through is reported below */ }
  await settle();
  check('escape_cancels_and_returns_to_the_dialog: escape', {
    fellThrough,
    log,
    dialogHidden: dialog.hidden,
    bannerHidden: banner.hidden,
    active: relationPick.active,
  }, {
    fellThrough: false,
    log: [['openModal', 'T1', false], ...restored, 'openRelationDialog'],
    dialogHidden: false,
    bannerHidden: true,
    active: false,
  });

  reset();
  selectButton.handlers.click();
  reopenAs = 'T2';
  log = [];
  await cancelRelationPick();
  check('a_cancel_leaves_the_dialog_shut_when_another_task_came_back', {
    log,
    dialogHidden: dialog.hidden,
  }, {
    log: [['openModal', 'T1', false]],
    dialogHidden: true,
  });

  reset();
  selectButton.handlers.click();
  log = [];
  const missed = click(null);
  check('a_click_outside_a_card_keeps_the_mode', {
    prevented: missed.prevented,
    stopped: missed.stopped,
    active: relationPick.active,
    log,
  }, { prevented: false, stopped: false, active: true, log: [] });

  const hit = click({ dataset: { taskId: 'C9' } });
  await settle();
  check('a_card_click_adds_the_relation_and_reopens_the_task', {
    prevented: hit.prevented,
    stopped: hit.stopped,
    log,
    active: relationPick.active,
    bannerHidden: banner.hidden,
  }, {
    prevented: true,
    stopped: true,
    log: [
      ['addTaskLink', 'T1', 'blocks', 'C9'],
      ['toast', 'Relation added.'],
      ['markModalEdit', 'C9', undefined],
      ['openModal', 'T1', true],
      ...restored,
    ],
    active: false,
    bannerHidden: true,
  });
  check('the_banner_follows_the_mode: after a pick', banner.hidden, true);

  log = [];
  const after = click({ dataset: { taskId: 'C8' } });
  check('a_click_after_the_mode_ends_is_left_alone', { prevented: after.prevented, log }, { prevented: false, log: [] });

  reset();
  selectButton.handlers.click();
  log = [];
  linkResult = () => Promise.reject(Object.assign(new Error('Those tasks are already related.'), { readable: true }));
  click({ dataset: { taskId: 'C9' } });
  await settle();
  check('a_refused_link_toasts_the_reason_and_reopens_the_task', log, [
    ['addTaskLink', 'T1', 'blocks', 'C9'],
    ['toast', 'Those tasks are already related.'],
    ['openModal', 'T1', false],
    ...restored,
  ]);

  reset();
  selectButton.handlers.click();
  log = [];
  const enter = press(keyEvent('Enter', cardTarget('C9')));
  await settle();
  check('Enter on a focused card should add the relation and reopen the task', {
    prevented: enter.prevented,
    stopped: enter.stopped,
    log,
    active: relationPick.active,
    bannerHidden: banner.hidden,
  }, {
    prevented: true,
    stopped: true,
    log: [
      ['addTaskLink', 'T1', 'blocks', 'C9'],
      ['toast', 'Relation added.'],
      ['markModalEdit', 'C9', undefined],
      ['openModal', 'T1', true],
      ...restored,
    ],
    active: false,
    bannerHidden: true,
  });

  reset();
  modalEdits.set('B2', 1);
  selectButton.handlers.click();
  check('select_on_board_keeps_the_edits_of_other_cards_for_the_reopen', [relationPick.edits, modalEdits.size], [[['B2', 1]], 0]);
  log = [];
  await cancelRelationPick();
  check('a_cancel_restores_the_edits_of_other_cards', log[0], ['markModalEdit', 'B2', 1]);

  reset();
  const idle = pressCapture(keyEvent('Enter', cardTarget('C9')));
  selectButton.handlers.click();
  log = [];
  const others = [
    keyEvent(' ', cardTarget('C9')),
    keyEvent('Enter', buttonTarget),
    keyEvent('Enter', { dataset: {} }),
  ].map(pressCapture);
  check('Other keys and targets should leave the relation mode alone', {
    idle: [idle.prevented, idle.stopped],
    others: others.map((e) => [e.prevented, e.stopped]),
    log,
    active: relationPick.active,
  }, {
    idle: [false, false],
    others: [[false, false], [false, false], [false, false]],
    log: [],
    active: true,
  });

  reset();
  press(keyEvent('Enter', cardTarget('C5')));
  press(keyEvent('Enter', cardTarget('C5'), true));
  check('A held Enter should act once on a focused card: mode off', opened(), [['openModal', 'C5', undefined]]);

  reset();
  selectButton.handlers.click();
  log = [];
  press(keyEvent('Enter', cardTarget('C9')));
  press(keyEvent('Enter', cardTarget('C9'), true));
  await settle();
  check('A held Enter should act once on a focused card: mode on', opened(), [['openModal', 'T1', true]]);

  reset();
  selectButton.handlers.click();
  log = [];
  linkResult = () => Promise.reject(new Error('network'));
  click({ dataset: { taskId: 'C9' } });
  await settle();
  check('an_unreadable_failure_toasts_the_fallback', toasts(), ['Could not add the relation.']);

  elements['relation-pick-banner'] = null;
  selectButton.hidden = false;
  initRelationPick();
  check('the_button_hides_without_a_banner', selectButton.hidden, true);

  finish();
})().catch((e) => { console.log('ERROR ' + e.stack); process.exit(1); });

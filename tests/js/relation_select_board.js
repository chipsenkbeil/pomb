const src = require('fs').readFileSync(process.argv[2], 'utf8');
const fn = (start) => {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  return src.slice(from, src.indexOf('\n  }\n', from) + '\n  }\n'.length);
};

let log = [];
let modalTask = 'T1';
let modalDirty = false;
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
  clicks[0].handler(event);
  return event;
};
const opened = () => log.filter((e) => Array.isArray(e) && e[0] === 'openModal');
const toasts = () => log.filter((e) => Array.isArray(e) && e[0] === 'toast').map((e) => e[1]);
const restored = [
  ['descEditorRestore', 'unsaved words'],
  ['selectModalTab', 'relations'],
];

initRelationPick();

(async () => {
  check('the_click_handler_runs_in_the_capture_phase', clicks.map((c) => [c.type, c.capture]), [['click', true]]);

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

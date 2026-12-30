const { slice } = require('./slice.js');
const { heldBoardPlan } = require('../../../static/pure.js');

const makeModalPage = () => {
  const page = {
    task: null,
    panel: '',
    fields: [],
    buttons: {},
    scrollers: [],
    active: null,
    editorOpen: false,
    openEditors: [],
    wired: 0,
    fits: 0,
    chatFits: 0,
    fetched: [],
    replies: {},
    gate: undefined,
    refuse: null,
  };

  const makeField = (spec) => ({
    id: spec.id,
    type: spec.type || 'textarea',
    value: spec.value,
    defaultValue: spec.value,
    selectionStart: spec.value.length,
    selectionEnd: spec.value.length,
    selectionDirection: 'none',
    closest: (selector) => {
      if (selector === '#modal-root') return {};
      if (selector === '[data-question-form]' && spec.question) return { getAttribute: () => spec.question };
      return null;
    },
    focus() { page.active = this; },
    setSelectionRange(start, end, direction) {
      this.selectionStart = start;
      this.selectionEnd = end;
      this.selectionDirection = direction;
    },
  });

  const makeButton = (id) => ({
    id,
    closest: () => ({}),
    focus() { page.active = this; },
  });

  const root = {
    set innerHTML(html) {
      const screen = JSON.parse(html);
      page.task = screen.task;
      page.panel = screen.panel;
      page.fields = screen.fields.map(makeField);
      page.buttons = {};
      (screen.buttons || []).forEach((id) => { page.buttons[id] = makeButton(id); });
      page.scrollers = Array.from({ length: screen.scrollers || 1 }, () => ({ scrollTop: 0 }));
      page.active = null;
    },
  };

  const typedFields = (selector) => {
    const excluded = Array.from(selector.matchAll(/:not\(\[type="(\w+)"\]\)/g), (m) => m[1]);
    return page.fields.filter((f) => f.type === 'textarea' || !excluded.includes(f.type));
  };

  const document = {
    body: { classList: { add: () => {} } },
    get activeElement() { return page.active; },
    getElementById: (id) => {
      if (id === 'modal-root') return root;
      if (id === 'desc-editor') return { hidden: !page.editorOpen };
      return page.buttons[id] || null;
    },
    querySelector: (selector) => {
      if (selector === '#modal-root .task-modal') return page.task ? { dataset: { taskId: page.task } } : null;
      const open = selector.split(', ').some((part) => page.openEditors.some((name) => part.includes(name)));
      return open ? {} : null;
    },
    querySelectorAll: (selector) => {
      if (selector.includes('textarea')) return typedFields(selector);
      if (selector.includes('#modal-overlay')) return page.scrollers;
      return [];
    },
  };

  const fetch = (url) => {
    page.fetched.push(url);
    const id = /\/api\/tasks\/([^/]+)\/modal/.exec(url)[1];
    const reply = JSON.stringify(page.replies[id]);
    const refuse = page.refuse;
    return Promise.resolve(page.gate).then(() => {
      if (refuse === 'network') throw new Error('offline');
      return refuse ? { ok: false, status: 500 } : { ok: true, text: () => Promise.resolve(reply) };
    });
  };

  const show = (screen) => { root.innerHTML = JSON.stringify(screen); };
  const close = () => { page.task = null; page.panel = ''; page.fields = []; page.buttons = {}; };
  const field = (id) => page.fields.find((f) => f.id === id);
  const type = (id, value, caret) => {
    const box = field(id);
    box.value = value;
    box.selectionStart = caret;
    box.selectionEnd = caret;
    page.active = box;
  };
  const holdReplies = () => {
    const gate = {};
    gate.promise = new Promise((release) => { gate.release = release; });
    page.gate = gate.promise;
    return gate;
  };

  return Object.assign(page, { document, fetch, show, close, field, type, holdReplies });
};

const loadModalRefresh = (page) => {
  const body = [
    'let modalDirty = false;',
    'let modalSubviewOpen = false;',
    'let modalTab = "description";',
    slice('  function modalTaskId', '  var TASK_HASH'),
    slice('  function descEditorOpen', '  function descEditorTab'),
    slice('  const fetchModalHtml', '  var modalSubviewOpen'),
    'return {',
    '  modalTaskId,',
    '  refreshOpenModal,',
    '  setSubview: (on) => { modalSubviewOpen = on; },',
    '  setTab: (name) => { modalTab = name; },',
    '  setDirty: (on) => { modalDirty = on; },',
    '  dirty: () => modalDirty,',
    '};',
  ].join('\n');
  const stubs = {
    document: page.document,
    fetch: page.fetch,
    wireModal: () => { page.wired++; },
    showTaskHash: () => {},
    descEditorDraft: () => null,
    descEditorRestore: () => {},
    revealComment: () => {},
    fitOpenCommentBox: () => { page.fits++; },
    fitOpenChatBox: () => { page.chatFits++; },
  };
  return new Function(...Object.keys(stubs), body)(...Object.values(stubs));
};

const loadBoardLiveApply = (modal) => {
  const state = { dragging: false, boardRefreshes: [], placed: [], removed: [], timers: [] };
  const body = 'return ({' + slice('    apply(plan, events = [])', '    busy()') + '});';
  const window = { setTimeout: (run) => { state.timers.push(run); } };
  const live = new Function('modalTaskId', 'refreshOpenModal', 'refreshBoardCard', 'placeBoardCard', 'removeBoardCard', 'heldBoardPlan', 'window', 'BOARD_LIVE_IDLE_POLL_MS', 'state', body.replace(/\bdragging\b/g, 'state.dragging'))(
    modal.modalTaskId,
    modal.refreshOpenModal,
    (id) => { state.boardRefreshes.push(id); },
    (id) => { state.placed.push(id); return Promise.resolve(); },
    (id) => { state.removed.push(id); return Promise.resolve(); },
    heldBoardPlan,
    window,
    1000,
    state,
  );
  Object.assign(live, { holds: 0, held: [], queue: Promise.resolve(), cardColumns: () => ({}) });
  live.reloadWhenIdle = () => { state.reloaded = true; };
  return Object.assign(state, { live });
};

const settle = () => new Promise((resolve) => setImmediate(resolve));

module.exports = { makeModalPage, loadModalRefresh, loadBoardLiveApply, settle };

const src = require('fs').readFileSync(process.argv[2], 'utf8');
const fn = (start) => {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  return src.slice(from, src.indexOf('\n  }\n', from) + '\n  }\n'.length);
};

const RELATION_VIEW = Object.freeze({ LIST: 'list', BOARD: 'board' });
let relationView = RELATION_VIEW.LIST;
let modalDirty = false;
let modalSubviewOpen = false;
let modalTab = 'relations';

const button = (view) => {
  const el = { view, pressed: null, handlers: {} };
  el.getAttribute = (name) => (name === 'data-relation-view' ? view : null);
  el.setAttribute = (name, value) => { if (name === 'aria-pressed') el.pressed = value; };
  el.addEventListener = (type, handler) => { el.handlers[type] = handler; };
  return el;
};

let dom = null;
const mount = () => {
  dom = {
    list: { hidden: false },
    board: { hidden: true },
    buttons: [button('list'), button('board')],
  };
  return {
    querySelectorAll: (sel) => (sel === '[data-relation-view]' ? dom.buttons : []),
  };
};

const root = { innerHTML: '<div class="task-modal"></div>' };
const document = {
  body: { classList: { remove: () => {} } },
  getElementById: (id) => {
    if (id === 'modal-root') return root;
    if (!dom) return null;
    if (id === 'tm-relations') return dom.list;
    if (id === 'tm-relations-board') return dom.board;
    return null;
  },
  querySelectorAll: (sel) => (dom && sel === '[data-relation-view]' ? dom.buttons : []),
};
const clearTaskHash = () => {};
const closeAllTmMenus = () => {};
const deleteRelation = () => {};
const changeRelationType = () => {};

eval(fn('  function paintRelationView(view) {'));
eval(fn('  function wireRelations(overlay) {'));
eval(fn('  function closeModal() {'));

const { check, finish } = require('./support/check.js');

const shown = () => (dom.board.hidden ? 'list' : 'board');
const pressed = () => dom.buttons.map((btn) => btn.pressed);

const the_toggle_switches_between_list_and_board = () => {
  wireRelations(mount());
  check('the modal opens on the list', shown(), 'list');
  check('the list button starts pressed', pressed(), ['true', 'false']);
  dom.buttons[1].handlers.click();
  check('the board button shows the board', shown(), 'board');
  check('the board hides the list', dom.list.hidden, true);
  check('the board button is pressed', pressed(), ['false', 'true']);
  dom.buttons[0].handlers.click();
  check('the list button shows the list', shown(), 'list');
  check('the list shows again', dom.list.hidden, false);
  check('the list button is pressed', pressed(), ['true', 'false']);
};

const the_choice_survives_a_modal_refresh_and_resets_on_close = () => {
  relationView = RELATION_VIEW.LIST;
  wireRelations(mount());
  dom.buttons[1].handlers.click();
  wireRelations(mount());
  check('a refresh keeps the board', shown(), 'board');
  check('a refresh keeps the board button pressed', pressed(), ['false', 'true']);
  closeModal();
  check('closing empties the modal', root.innerHTML, '');
  wireRelations(mount());
  check('the next modal opens on the list', shown(), 'list');
};

the_toggle_switches_between_list_and_board();
the_choice_survives_a_modal_refresh_and_resets_on_close();

finish();

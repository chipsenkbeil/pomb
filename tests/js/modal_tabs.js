const { slice } = require('./support/slice.js');
const tabCode = slice('  var modalSubviewOpen = false;', '\n  var LINK_PICKER_DEBOUNCE_MS');

const TAB_NAMES = ['description', 'children', 'subtasks', 'comments', 'chat', 'relations', 'attachments', 'history'];
let document = null;

const load = (dom) => {
  document = dom;
  const modalTaskId = () => null;
  eval(tabCode);
  return { selectModalTab, wireModalTabs };
};

const tabElement = (name, hidden, focused) => ({
  name,
  hidden,
  tabIndex: -1,
  attrs: { 'data-tm-tab': name },
  listeners: {},
  getAttribute(attr) { return this.attrs[attr] === undefined ? null : this.attrs[attr]; },
  setAttribute(attr, value) { this.attrs[attr] = String(value); },
  addEventListener(type, fn) { this.listeners[type] = fn; },
  focus() { focused.push(name); },
});

const makeDom = () => {
  const focused = [];
  const tabs = TAB_NAMES.map((name) => tabElement(name, name === 'subtasks', focused));
  const panels = {};
  TAB_NAMES.forEach((name) => { panels[`tm-panel-${name}`] = { hidden: true }; });
  const byId = {};
  tabs.forEach((tab) => { byId[`tm-tab-${tab.name}`] = tab; });
  return {
    tabs,
    panels,
    focused,
    querySelectorAll: (selector) => (selector === '#modal-root [data-tm-tab]' ? tabs : []),
    getElementById: (id) => byId[id] || panels[id] || null,
  };
};

const press = (dom, name, key) => {
  const tab = dom.tabs.filter((t) => t.name === name)[0];
  dom.focused.length = 0;
  tab.listeners.keydown({ key, metaKey: false, ctrlKey: false, altKey: false, preventDefault: () => {} });
  return dom.focused.slice();
};

const { check, finish } = require('./support/check.js');

const selectDom = makeDom();
const selectUi = load(selectDom);
selectUi.wireModalTabs();
const acceptance = selectDom.getElementById('tm-tab-subtasks');
check('the Acceptance tab starts hidden', acceptance.hidden, true);
selectUi.selectModalTab('subtasks');
check('selecting the hidden Acceptance tab unhides it', acceptance.hidden, false);
check('selecting the hidden Acceptance tab marks it selected', acceptance.getAttribute('aria-selected'), 'true');
check('selecting the hidden Acceptance tab makes it the focusable tab', acceptance.tabIndex, 0);
check('selecting the hidden Acceptance tab shows its panel', selectDom.panels['tm-panel-subtasks'].hidden, false);
check('selecting the hidden Acceptance tab deselects the others', selectDom.tabs
  .filter((t) => t !== acceptance)
  .every((t) => t.getAttribute('aria-selected') === 'false'), true);

selectUi.selectModalTab('chat');
check('selecting the Chat tab shows its panel', selectDom.panels['tm-panel-chat'].hidden, false);
check('selecting the Chat tab marks it selected', selectDom.getElementById('tm-tab-chat').getAttribute('aria-selected'), 'true');

const keyDom = makeDom();
const keyUi = load(keyDom);
keyUi.wireModalTabs();
const keyAcceptance = keyDom.getElementById('tm-tab-subtasks');
const landings = [
  ['ArrowRight from Children skips the hidden Acceptance tab', press(keyDom, 'children', 'ArrowRight'), ['comments']],
  ['ArrowLeft from Comments skips the hidden Acceptance tab', press(keyDom, 'comments', 'ArrowLeft'), ['children']],
  ['ArrowRight from Comments lands on Chat', press(keyDom, 'comments', 'ArrowRight'), ['chat']],
  ['ArrowLeft from Chat lands on Comments', press(keyDom, 'chat', 'ArrowLeft'), ['comments']],
  ['ArrowLeft from Children goes to Description', press(keyDom, 'children', 'ArrowLeft'), ['description']],
  ['ArrowLeft from Description wraps to History', press(keyDom, 'description', 'ArrowLeft'), ['history']],
  ['ArrowRight from History wraps to Description', press(keyDom, 'history', 'ArrowRight'), ['description']],
  ['End from Comments lands on History', press(keyDom, 'comments', 'End'), ['history']],
  ['Home from Comments lands on Description', press(keyDom, 'comments', 'Home'), ['description']],
];
landings.forEach((c) => check(c[0], c[1], c[2]));
check('no arrow, Home or End key focuses the hidden Acceptance tab', landings.some((c) => c[1].includes('subtasks')), false);
check('the arrow and Home/End keys leave the Acceptance tab hidden', keyAcceptance.hidden, true);

finish();

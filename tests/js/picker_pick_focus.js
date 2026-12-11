const fs = require('fs');
const src = fs.readFileSync('static/pages.js', 'utf8');
const formStart = src.indexOf('  var TokenForm = {');
const formEnd = src.indexOf('\n  };\n', formStart) + '\n  };\n'.length;
const menuStart = src.indexOf('  var pickerMenu = null;');
const menuEnd = src.indexOf('  function confirmThen(', menuStart);
const mountStart = src.indexOf('  function mountPermissionPicker(');
const mountEnd = src.indexOf('  const TabKeys = {', mountStart);
if (formStart < 0 || formEnd < formStart) throw new Error('TokenForm not found');
if (menuStart < 0 || menuEnd < menuStart) throw new Error('picker menu not found');
if (mountStart < 0 || mountEnd < mountStart) throw new Error('mountPermissionPicker not found');

let focused = null;
let mounted = [];
const handlers = {};

const matches = (node, selector) => {
  if (selector === '[data-pick-key]') return node.dataset.pickKey !== undefined;
  if (selector === 'button:not([disabled]), input:not([disabled])') {
    return (node.tag === 'button' || node.tag === 'input') && !node.disabled;
  }
  if (selector === 'button') return node.tag === 'button';
  if (selector === 'label') return node.tag === 'label';
  throw new Error('selector not faked: ' + selector);
};

class Node {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.own = '';
    this.dataset = {};
    this.className = '';
    this.value = '';
    this.style = {};
    this.offsetHeight = 40;
    this.offsetWidth = 100;
    this.listeners = {};
    this.classList = { add: () => {} };
  }

  get textContent() {
    return this.own + this.children.map((child) => child.textContent).join('');
  }

  set textContent(value) {
    this.own = value;
    this.children = [];
  }

  appendChild(child) {
    this.children.push(child);
    return child;
  }

  setAttribute() {}

  addEventListener(type, fn) {
    this.listeners[type] = (this.listeners[type] || []).concat(fn);
  }

  click() {
    (this.listeners.click || []).forEach((fn) => fn({ target: this }));
  }

  focus() {
    focused = this;
  }

  contains(target) {
    return target === this || this.children.some((child) => child.contains(target));
  }

  getBoundingClientRect() {
    return { top: 100, bottom: 120, left: 0 };
  }

  remove() {
    document.body.children = document.body.children.filter((child) => child !== this);
  }

  querySelectorAll(selector) {
    return this.children.flatMap((child) => [child].concat(child.querySelectorAll(selector)))
      .filter((node) => matches(node, selector));
  }
}

const document = {
  body: new Node('body'),
  createElement: (tag) => new Node(tag),
  createElementNS: (ns, tag) => new Node(tag),
  createTextNode: (text) => {
    const node = new Node('#text');
    node.own = text;
    return node;
  },
  addEventListener: (type, fn) => { handlers[type] = fn; },
  querySelectorAll: (selector) => mounted.flatMap((root) => root.querySelectorAll(selector)),
};
const window = { innerHeight: 800, innerWidth: 1000, addEventListener() {} };
eval(src.slice(formStart, formEnd));
eval(src.slice(menuStart, menuEnd));
eval(src.slice(mountStart, mountEnd));

const { check, finish } = require('./support/check.js');

const catalog = [
  { name: 'boards.read', group: 'boards', description: 'See boards.', presets: ['read'], required: true },
  { name: 'tasks.read', group: 'tasks', description: 'Read tasks.', presets: ['read'] },
  { name: 'tasks.create', group: 'tasks', description: 'Create tasks.', presets: ['work'] },
];
const roles = [
  { id: 'r1', name: 'reviewer', permissions: ['tasks.read'] },
  { id: 'r2', name: 'planner', permissions: ['tasks.read', 'tasks.create'] },
];

const freshRoot = (id) => {
  closePickerMenu();
  focused = null;
  const root = new Node('div');
  root.id = id;
  mounted = [root];
  return root;
};
const mountPicker = () => {
  const root = freshRoot('picker');
  mountPermissionPicker(root, catalog, roles).start(['tasks.read']);
  return root;
};
const mountBoards = () => {
  const root = freshRoot('boards');
  const picker = mountBoardPicker(root);
  picker.setBoards([{ id: 'b1', name: 'Alpha' }]);
  return root;
};
const mountExpiry = () => {
  const root = freshRoot('expiry');
  mountChoiceMenu(root);
  return root;
};

const triggerFor = (key) => document.querySelectorAll('[data-pick-key]')
  .filter((node) => node.dataset.pickKey === key)[0];
const optionNamed = (name) => pickerMenu.node.querySelectorAll('button')
  .filter((node) => node.children[1] && node.children[1].children[0].textContent === name)[0];
const escape = () => handlers.keydown({ key: 'Escape', target: null, stopPropagation() {}, preventDefault() {} });

const pick = (key, name) => {
  const before = triggerFor(key);
  before.click();
  optionNamed(name).click();
  const after = triggerFor(key);
  return { onNewTrigger: focused === after, onOldTrigger: focused === before, menuClosed: pickerMenu === null };
};
const pressEscape = (key) => {
  triggerFor(key).click();
  escape();
  return { onTrigger: focused === triggerFor(key), menuClosed: pickerMenu === null };
};
const picked = { onNewTrigger: true, onOldTrigger: false, menuClosed: true };
const escaped = { onTrigger: true, menuClosed: true };

const writeLabel = TokenForm.levelLabels.write;
const accessOnly = 'Only select boards';
const monthLabel = TokenForm.expiryChoices(Date.now())[1].label;

mountPicker();
check('pick_returns_focus_role', pick('role', 'planner'), picked);
mountPicker();
check('escape_returns_focus_role', pressEscape('role'), escaped);

mountPicker();
check('pick_returns_focus_level', pick('level-tasks', writeLabel), picked);
mountPicker();
check('escape_returns_focus_level', pressEscape('level-tasks'), escaped);

mountBoards();
check('pick_returns_focus_access', pick('access', accessOnly), picked);
mountBoards();
check('escape_returns_focus_access', pressEscape('access'), escaped);

const mountSelectable = () => {
  const root = mountBoards();
  triggerFor('access').click();
  optionNamed(accessOnly).click();
  return root;
};
mountSelectable();
const selectTrigger = triggerFor('select');
selectTrigger.click();
pickerMenu.node.querySelectorAll('button')
  .filter((node) => node.textContent === '×')[0].click();
check('pick_returns_focus_select', {
  onTrigger: focused === triggerFor('select'),
  sameTrigger: focused === selectTrigger,
  menuClosed: pickerMenu === null,
}, { onTrigger: true, sameTrigger: true, menuClosed: true });
mountSelectable();
check('escape_returns_focus_select', pressEscape('select'), escaped);

mountExpiry();
check('pick_returns_focus_expiry', pick('expiry', monthLabel), picked);
mountExpiry();
check('escape_returns_focus_expiry', pressEscape('expiry'), escaped);

finish();

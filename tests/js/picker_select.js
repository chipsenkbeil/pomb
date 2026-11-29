const fs = require('fs');
const src = fs.readFileSync('static/pages.js', 'utf8');
const from = src.indexOf('  function pickerEl');
const to = src.indexOf('  function pickerTrigger(', from);
if (from < 0 || to < from || src.indexOf('function pickerSelect', from) < 0) throw new Error('picker select not found');

const makeNode = (tag) => ({
  tag,
  className: '',
  textContent: '',
  dataset: {},
  attrs: {},
  children: [],
  listeners: {},
  setAttribute(name, value) { this.attrs[name] = value; },
  appendChild(child) { this.children.push(child); return child; },
  addEventListener(type, fn) { this.listeners[type] = fn; },
});
const document = {
  createElement: makeNode,
  createElementNS(ns, tag) { return makeNode(tag); },
};

let pickerMenu = null;
let opened = [];
let closed = 0;
function closePickerMenu() {
  if (!pickerMenu) return;
  closed++;
  pickerMenu = null;
}
function openPickerMenu(anchor, node) {
  opened.push({ anchor, node });
  pickerMenu = { anchor, node };
}
eval(src.slice(from, to));

const { check, finish } = require('./support/check.js');

let filled = [];
const build = (note) => pickerSelect('tok-role', 'role', 'Reviewer', note, (menu) => { filled.push(menu); });

let button = build('role');
check(
  'picker-select-builds-one-trigger',
  [button.tag, button.className, button.type, button.id, button.dataset.pickKey, button.attrs['aria-haspopup'], button.attrs['aria-expanded']],
  ['button', 'pk-select', 'button', 'tok-role', 'role', 'menu', 'false'],
);
check(
  'picker_select_should_add_name_note_and_chevron_in_order',
  button.children.map((child) => [child.tag, child.className, child.textContent]),
  [['span', 'pk-select-name', 'Reviewer'], ['span', 'pk-select-note', 'role'], ['svg', '', '']],
);

button = build(null);
check(
  'picker_select_should_omit_the_note_span_when_note_is_null',
  button.children.map((child) => child.tag + ':' + child.className),
  ['span:pk-select-name', 'svg:'],
);

button = build('');
check('picker_select_should_keep_an_empty_note_span', button.children.length, 3);

button = build('role');
button.listeners.click();
const menu = opened[0].node;
check(
  'picker_select_should_fill_a_roles_menu_and_open_it_on_click',
  [opened.length, opened[0].anchor === button, menu.tag, menu.className, menu.attrs.role, filled.length, filled[0] === menu],
  [1, true, 'div', 'pk-menu pk-menu-roles', 'menu', 1, true],
);

button.listeners.click();
check(
  'picker_select_should_close_its_own_open_menu_on_click',
  [closed, opened.length, filled.length, pickerMenu],
  [1, 1, 1, null],
);

const other = build('role');
other.listeners.click();
const third = build('role');
pickerMenu = { anchor: other, node: {} };
third.listeners.click();
check(
  'picker_select_should_open_its_own_menu_when_another_is_open',
  [closed, opened.length, opened[opened.length - 1].anchor === third],
  [1, 3, true],
);

finish();

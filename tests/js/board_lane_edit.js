const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

class Node {
  constructor(tag, { id = '', classes = [], data = {}, attrs = {}, text = '', title = '' } = {}) {
    this.tagName = tag.toUpperCase();
    this.id = id;
    this.childNodes = [];
    this.parentNode = null;
    this.attrs = { ...attrs };
    this.dataset = { ...data };
    this.classes = new Set(classes);
    this.hidden = false;
    this.textContent = text;
    this.title = title;
    this.content = null;
  }

  set className(value) { this.classes = new Set(value.split(' ')); }

  appendChild(child) {
    child.parentNode = this;
    this.childNodes.push(child);
    return child;
  }

  after(sibling) {
    const siblings = this.parentNode.childNodes;
    sibling.parentNode = this.parentNode;
    siblings.splice(siblings.indexOf(this) + 1, 0, sibling);
  }

  remove() {
    this.parentNode.childNodes.splice(this.parentNode.childNodes.indexOf(this), 1);
    this.parentNode = null;
  }

  setAttribute(name, value) { this.attrs[name] = String(value); }
  getAttribute(name) { return this.attrs[name]; }
  querySelectorAll(selector) { return queryAll(this, selector); }
  querySelector(selector) { return queryAll(this, selector)[0] || null; }
}

const camel = (attr) => attr.slice(5).replace(/-(\w)/g, (_, c) => c.toUpperCase());

const matches = (n, selector) => {
  const parts = /^([a-z]*)(#[\w-]+)?((?:\.[\w-]+)*)((?:\[[\w-]+(?:="[^"]*")?\])*)$/.exec(selector);
  if (!parts) throw new Error('fake node cannot match ' + selector);
  if (parts[1] && n.tagName !== parts[1].toUpperCase()) return false;
  if (parts[2] && n.id !== parts[2].slice(1)) return false;
  if (!parts[3].split('.').filter(Boolean).every((name) => n.classes.has(name))) return false;
  return Array.from(parts[4].matchAll(/\[([\w-]+)(?:="([^"]*)")?\]/g)).every(([, attr, value]) => {
    const have = n.dataset[camel(attr)];
    return have !== undefined && (value === undefined || have === value);
  });
};

const descendants = (n) => n.childNodes.flatMap((kid) => [kid, ...descendants(kid)]);

const queryAll = (root, selector) => selector.split(' ').reduce(
  (scope, part) => scope.flatMap((from) => descendants(from).filter((n) => matches(n, part))),
  [root],
);

const node = (tag, opts, ...kids) => {
  const made = new Node(tag, opts);
  kids.forEach((kid) => made.appendChild(kid));
  return made;
};

const serialize = (n) => ({
  tag: n.tagName,
  classes: Array.from(n.classes),
  data: n.dataset,
  attrs: n.attrs,
  title: n.title,
  text: n.textContent,
  kids: n.childNodes.map(serialize),
  content: n.content ? serialize(n.content) : null,
});

const events = [];
const reloads = [];
let refreshes = 0;
let reply = null;
let page;
let dialog;
let nameInput;
let descriptionInput;

const columns = [['c1', 'Todo'], ['c2', 'Doing']];

const chevron = (id, name, open) => node('button', {
  classes: open ? ['lane-chevron'] : ['swimlane-expand', 'lane-chevron'],
  data: { laneFoldToggle: id },
  attrs: { 'aria-expanded': open ? 'true' : 'false', 'aria-label': (open ? 'Collapse' : 'Expand') + ' swimlane ' + name },
  title: (open ? 'Collapse ' : 'Expand ') + name,
});

const openVariant = (id, name, info) => [
  chevron(id, name, true),
  node('span', { classes: ['swimlane-name'], data: { laneFoldToggle: id }, text: name }),
  ...(info ? [node('span', { classes: ['swimlane-info'], text: 'i', title: info, attrs: { 'aria-label': info } })] : []),
];

const label = (id, name, folded, info) => {
  const alt = node('template', { classes: ['fold-alt'] });
  alt.content = node('#document-fragment');
  (folded ? openVariant(id, name, info) : [chevron(id, name, false)]).forEach((kid) => alt.content.appendChild(kid));
  const live = folded ? [chevron(id, name, false)] : openVariant(id, name, info);
  return node('th', { classes: ['swimlane-label'], data: { swimlaneId: id, swimlaneName: name } }, ...live, alt);
};

const cell = (id, name, columnId, columnName, { single, headless }) => {
  const kids = headless ? [] : [node('div', { classes: ['lane-cellHead'] },
    ...(single ? [node('button', {
      classes: ['lane-chevron', 'lane-chevron--cell'],
      attrs: { 'aria-expanded': 'true', 'aria-label': 'Collapse swimlane ' + name },
      title: 'Collapse ' + name,
    })] : []),
    node('span', { classes: ['lane-cellCount'], data: { laneCount: '', limit: columnId === 'c1' ? '3' : '' } }),
    node('button', {
      classes: ['lane-cellAdd'],
      attrs: { 'aria-label': 'Add task to ' + columnName + ' in ' + name },
    }),
  )];
  return node('td', { classes: ['board-cell'], data: { columnId, swimlaneId: id } }, ...kids);
};

const build = ({ folded = false, single = false, headless = false, info = '' } = {}) => {
  events.length = 0;
  reloads.length = 0;
  refreshes = 0;
  const ids = single ? ['l1'] : ['l1', 'l2'];
  const names = { l1: 'Old', l2: 'Other' };
  page = node('div');
  ids.forEach((id) => {
    const row = node('tr');
    if (!single) row.appendChild(label(id, names[id], folded, id === 'l1' ? info : ''));
    columns.forEach(([columnId, columnName]) => row.appendChild(cell(id, names[id], columnId, columnName, { single, headless })));
    page.appendChild(row);
  });
  page.appendChild(node('div', { id: 'lane-order' }, ...ids.map((id) => node('span', {
    data: { laneId: id, laneName: names[id], laneDescription: id === 'l1' ? info : '', laneLimits: '[{"column_id":"c1","max":3}]' },
  }))));
  page.appendChild(node('ul', { id: 'layout-swimlanes-list' }, ...ids.map((id) => node('li', { data: { swimlaneId: id } },
    node('span', { classes: ['layout-list-name'], text: names[id] }),
    node('button', { classes: ['layout-list-menu'], attrs: { 'aria-label': 'Menu for swimlane ' + names[id] } }),
  ))));
  page.appendChild(node('div', { id: 'board-column-options' }, ...columns.map(([id, name]) => node('span', {
    data: { columnId: id, columnName: name },
  }))));
  dialog = { hidden: false };
  nameInput = { value: '  New  ' };
  descriptionInput = { value: '' };
  editLaneId = 'l1';
  editLaneLimits = [{ column_id: 'c1', max: 2 }, { column_id: 'c2', max: 5 }];
  editLaneDescription = info;
};

let editLaneId = null;
let editLaneLimits = [];
let editLaneDescription = '';

const ids = { 'le-name': () => nameInput, 'le-description': () => descriptionInput, 'lane-edit-dialog': () => dialog };
const document = {
  querySelector: (selector) => queryAll(page, selector)[0] || null,
  querySelectorAll: (selector) => queryAll(page, selector),
  createElement: (tag) => new Node(tag),
  getElementById: (id) => ids[id](),
};
const window = { location: { reload: () => reloads.push('reload') } };
const cssEscape = (value) => value;
const toast = (text, detail) => { events.push(['toast', text, detail]); };
const api = (url, method, body) => {
  events.push(['api', url, method, body]);
  return reply();
};
const refreshLaneCounts = () => { refreshes += 1; };

eval(slice('  function drained(', '\n  var toastTimer'));
eval(slice('  function refusalMessage(', '\n  function timerJson'));
eval(slice('  function boardColumns(', '\n  function reloadAfter'));
eval(slice('  function setLaneChevronName(', '\n  function initLaneResize'));
eval(slice('  function doSaveLane() {', '\n  function onLaneNameKeydown'));

const answer = (ok, text) => () => Promise.resolve({ ok, text: () => Promise.resolve(text || '') });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const toastPairs = () => events.filter((e) => e[0] === 'toast').map((e) => [e[1], e[2]]);
const apis = () => events.filter((e) => e[0] === 'api');

const text = (parent, selector) => {
  const hit = parent.querySelector(selector);
  return hit ? hit.textContent : null;
};
const label1 = () => document.querySelector('th.swimlane-label[data-swimlane-id="l1"]');
const alt1 = () => label1().querySelector('template.fold-alt').content;
const info = (parent) => {
  const hit = parent.querySelector('.swimlane-info');
  return hit ? [hit.textContent, hit.title, hit.getAttribute('aria-label')] : null;
};
const cellOf = (lane, columnId) => document.querySelector('td.board-cell[data-swimlane-id="' + lane + '"]').parentNode
  .querySelectorAll('td.board-cell').find((td) => td.dataset.columnId === columnId);
const cell1 = (columnId) => cellOf('l1', columnId);

(async () => {
  build();
  reply = answer(true);
  doSaveLane();
  check('lane_edit_should_patch_the_label_and_fold_alt_template_name', dialog.hidden, true);
  await settle();
  check('lane_edit_should_patch_the_label_and_fold_alt_template_name', [
    text(label1(), '.swimlane-name'), label1().dataset.swimlaneName, text(alt1(), '.swimlane-name'), reloads.length,
    apis(),
  ], [
    'New', 'New', null, 0,
    [['api', '/api/swimlanes/l1', 'PATCH', {
      name: 'New', limits: [{ column_id: 'c1', max: 2 }, { column_id: 'c2', max: 5 }],
    }]],
  ]);
  check('lane_edit_should_patch_the_label_and_fold_alt_template_name', text(
    document.querySelector('th.swimlane-label[data-swimlane-id="l2"]'), '.swimlane-name',
  ), 'Other');

  const other = document.querySelector('th.swimlane-label[data-swimlane-id="l2"]');
  check('lane_edit_should_patch_the_label_and_fold_alt_template_name', [
    other.dataset.swimlaneName, other.querySelector('button[data-lane-fold-toggle]').title,
    cellOf('l2', 'c1').querySelector('.lane-cellAdd').getAttribute('aria-label'),
    cellOf('l2', 'c1').querySelector('[data-lane-count]').dataset.limit,
  ], ['Other', 'Collapse Other', 'Add task to Todo in Other', '3']);

  build({ folded: true });
  reply = answer(true);
  doSaveLane();
  await settle();
  check('lane_edit_should_patch_the_label_and_fold_alt_template_name', [
    text(label1(), '.swimlane-name'), text(alt1(), '.swimlane-name'), reloads.length,
  ], [null, 'New', 0]);

  build();
  reply = answer(true);
  doSaveLane();
  await settle();
  const live = label1().querySelector('button[data-lane-fold-toggle]');
  const parked = alt1().querySelector('button[data-lane-fold-toggle]');
  check('lane_edit_should_patch_the_chevron_and_add_button_names', [
    live.title, live.getAttribute('aria-label'), parked.title, parked.getAttribute('aria-label'),
    cell1('c1').querySelector('.lane-cellAdd').getAttribute('aria-label'),
    cell1('c2').querySelector('.lane-cellAdd').getAttribute('aria-label'),
  ], [
    'Collapse New', 'Collapse swimlane New', 'Expand New', 'Expand swimlane New',
    'Add task to Todo in New', 'Add task to Doing in New',
  ]);

  build({ single: true });
  reply = answer(true);
  doSaveLane();
  await settle();
  const cellChevron = cell1('c1').querySelector('.lane-chevron--cell');
  check('lane_edit_should_patch_the_chevron_and_add_button_names', [
    cellChevron.title, cellChevron.getAttribute('aria-label'), cell1('c2').querySelector('.lane-cellAdd').getAttribute('aria-label'),
  ], ['Collapse New', 'Collapse swimlane New', 'Add task to Doing in New']);

  build();
  reply = answer(true);
  doSaveLane();
  await settle();
  const item = (id) => document.querySelector('#layout-swimlanes-list [data-swimlane-id="' + id + '"]');
  check('lane_edit_should_patch_the_layout_item', [
    text(item('l1'), '.layout-list-name'), item('l1').querySelector('.layout-list-menu').getAttribute('aria-label'),
    text(item('l2'), '.layout-list-name'), item('l2').querySelector('.layout-list-menu').getAttribute('aria-label'),
  ], ['New', 'Menu for swimlane New', 'Other', 'Menu for swimlane Other']);

  build();
  reply = answer(true);
  descriptionInput.value = '  Notes  ';
  doSaveLane();
  await settle();
  const order = (id) => document.querySelector('#lane-order [data-lane-id="' + id + '"]');
  check('lane_edit_should_patch_the_lane_order_data', [
    order('l1').dataset.laneName, order('l1').dataset.laneDescription, order('l1').dataset.laneLimits,
    cell1('c1').querySelector('[data-lane-count]').dataset.limit, cell1('c2').querySelector('[data-lane-count]').dataset.limit,
    refreshes, order('l2').dataset.laneName, order('l2').dataset.laneLimits,
  ], [
    'New', 'Notes', '[{"column_id":"c1","max":2},{"column_id":"c2","max":5}]',
    '2', '5',
    1, 'Other', '[{"column_id":"c1","max":3}]',
  ]);

  build();
  reply = answer(true);
  editLaneLimits = [{ column_id: 'c2', max: 4 }];
  doSaveLane();
  await settle();
  check('lane_edit_should_patch_the_lane_order_data', [
    order('l1').dataset.laneDescription,
    cell1('c1').querySelector('[data-lane-count]').dataset.limit, cell1('c2').querySelector('[data-lane-count]').dataset.limit,
  ], ['', '', '4']);

  build();
  reply = answer(true);
  descriptionInput.value = '  Notes  ';
  doSaveLane();
  await settle();
  check('lane_edit_should_patch_the_description_span', [info(label1()), info(alt1()), text(label1(), '.swimlane-name')],
    [['i', 'Notes', 'Notes'], null, 'New']);
  check('lane_edit_should_patch_the_description_span', label1().childNodes.map((kid) => kid.classes.has('swimlane-info')),
    [false, false, true, false]);

  build({ folded: true });
  reply = answer(true);
  descriptionInput.value = 'Notes';
  doSaveLane();
  await settle();
  check('lane_edit_should_patch_the_description_span', [info(label1()), info(alt1())], [null, ['i', 'Notes', 'Notes']]);

  build({ info: 'Old notes' });
  reply = answer(true);
  descriptionInput.value = 'Fresh';
  doSaveLane();
  await settle();
  check('lane_edit_should_patch_the_description_span', [info(label1()), label1().querySelectorAll('.swimlane-info').length],
    [['i', 'Fresh', 'Fresh'], 1]);

  build({ info: 'Old notes', folded: true });
  reply = answer(true);
  descriptionInput.value = '   ';
  doSaveLane();
  await settle();
  check('lane_edit_should_patch_the_description_span', [info(label1()), info(alt1()), order('l1').dataset.laneDescription],
    [null, null, '']);

  build({ info: 'Old notes' });
  reply = answer(true);
  descriptionInput.value = 'Old notes';
  doSaveLane();
  await settle();
  check('lane_edit_should_patch_the_description_span', [info(label1()), order('l1').dataset.laneDescription, apis()[0][3].description],
    [['i', 'Old notes', 'Old notes'], 'Old notes', undefined]);

  build({ info: 'Old notes' });
  const before = JSON.stringify(serialize(page));
  reply = answer(false, JSON.stringify({ message: 'Lane is locked' }));
  doSaveLane();
  await settle();
  check('lane_edit_should_patch_nothing_when_the_save_is_refused', [
    JSON.stringify(serialize(page)) === before, toastPairs(), reloads.length, refreshes, dialog.hidden,
  ], [true, [['Could not save the swimlane.', 'Lane is locked']], 0, 0, true]);

  build({ info: 'Old notes' });
  const untouched = JSON.stringify(serialize(page));
  reply = () => Promise.reject(new Error('offline'));
  doSaveLane();
  await settle();
  check('lane_edit_should_toast_when_the_fetch_fails', [
    JSON.stringify(serialize(page)) === untouched, toastPairs(), reloads.length, refreshes, dialog.hidden,
  ], [true, [['Could not save the swimlane.', undefined]], 0, 0, true]);

  build();
  let release;
  reply = () => new Promise((resolve) => { release = () => resolve({ ok: true, text: () => Promise.resolve('') }); });
  descriptionInput.value = 'Kept';
  doSaveLane();
  editLaneId = 'l2';
  nameInput.value = 'Changed';
  descriptionInput.value = 'Changed';
  editLaneLimits[0].max = 99;
  editLaneLimits.push({ column_id: 'c3', max: 1 });
  release();
  await settle();
  check('lane_edit_should_apply_the_values_captured_before_the_save', [
    order('l1').dataset.laneName, order('l1').dataset.laneDescription, order('l1').dataset.laneLimits,
    order('l2').dataset.laneName, order('l2').dataset.laneLimits,
  ], [
    'New', 'Kept', '[{"column_id":"c1","max":2},{"column_id":"c2","max":5}]',
    'Other', '[{"column_id":"c1","max":3}]',
  ]);

  build({ folded: true, info: 'Old notes' });
  applyLaneEdit('l1', { name: 'New', limits: [], description: '' });
  check('lane_edit_should_skip_the_folded_owner_name', [
    text(label1(), '.swimlane-name'), label1().querySelector('button[data-lane-fold-toggle]').title, info(label1()), info(alt1()),
  ], [null, 'Expand New', null, null]);

  build({ single: true, headless: true });
  let threw = null;
  try {
    applyLaneEdit('l1', { name: 'New', limits: [{ column_id: 'c1', max: 2 }], description: 'Notes' });
  } catch (err) {
    threw = String(err);
  }
  check('lane_edit_should_not_fail_on_the_single_main_lane_board', [
    threw, order('l1').dataset.laneName, order('l1').dataset.laneDescription, text(item('l1'), '.layout-list-name'), refreshes,
  ], [null, 'New', 'Notes', 'New', 1]);

  finish();
})();

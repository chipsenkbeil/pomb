const src = require('fs').readFileSync(process.argv[2], 'utf8');
const start = src.indexOf('  var BoardChrome = {');
const end = src.indexOf('\n  };', start) + '\n  };'.length;
if (start < 0 || end < start) throw new Error('BoardChrome not found');

const element = (tag) => {
  const el = {
    tagName: tag,
    children: [],
    dataset: {},
    style: {},
    attrs: {},
    listeners: {},
    className: '',
    own: '',
    appendChild: (child) => { el.children.push(child); return child; },
    setAttribute: (k, v) => { el.attrs[k] = String(v); },
    addEventListener: (type, fn) => { (el.listeners[type] = el.listeners[type] || []).push(fn); },
    click: () => { (el.listeners.click || []).forEach((fn) => fn({})); },
  };
  Object.defineProperty(el, 'textContent', {
    get: () => el.own + el.children.map((c) => c.textContent).join(''),
    set: (v) => { el.own = String(v); el.children = []; },
  });
  return el;
};

const all = (node, cls) => {
  const out = [];
  const walk = (n) => {
    if ((' ' + n.className + ' ').indexOf(' ' + cls + ' ') !== -1) out.push(n);
    n.children.forEach(walk);
  };
  walk(node);
  return out;
};

const render = (list) => {
  const body = element('div');
  const panel = element('aside');
  panel.hidden = false;
  const els = { 'epics-body': body, 'epics-panel': panel };
  const document = {
    getElementById: (id) => els[id] || null,
    createElement: element,
    querySelector: () => null,
  };
  const opened = [];
  const openModal = (id) => { opened.push(id); };
  const chrome = eval('(function () {' + src.slice(start, end) + '\n return BoardChrome; })()');
  chrome.epics = list;
  chrome.renderEpics();
  return { body, opened };
};

const { check, finish } = require('./support/check.js');

const epic = (id, name, extra) => Object.assign({ id, name, closed: false, parent_id: null, children_total: 0, children_done: 0 }, extra);

let page = render([epic('e', 'E', {
  other_board_children: [
    { id: 'c1', name: 'Wire it', board_id: 'b2', board_name: 'Ops', column_name: 'Doing', done: false },
    { id: 'c2', name: '<img onerror=x>', board_id: 'b3', board_name: 'Web', column_name: 'Done', done: true },
  ],
})]);
const items = all(page.body, 'epic-other-child');
check('epics_panel_other_board: one list under the epic', all(page.body, 'epic-other-boards').length, 1);
check('epics_panel_other_board: each child is listed by name', all(page.body, 'epic-other-name').map((n) => n.textContent), ['Wire it', '<img onerror=x>']);
check('epics_panel_other_board: each child carries its board name', all(page.body, 'epic-other-tag').map((n) => n.textContent), ['Ops', 'Web']);
check('epics_panel_other_board: only the done child has a done mark', items.map((b) => all(b, 'epic-other-done').length), [0, 1]);
check('epics_panel_other_board: only the done child button is marked done', items.map((b) => all(b, 'is-done').length), [0, 1]);
items[0].click();
items[1].click();
check('epics_panel_other_board: a click opens that child card', page.opened, ['c1', 'c2']);

page = render([epic('e', 'E', { other_board_children: [] }), epic('f', 'F')]);
check('epics_panel_other_board: no list for an empty or missing set', all(page.body, 'epic-other-boards').length, 0);

finish();

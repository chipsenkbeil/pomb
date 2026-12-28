const { block } = require('./support/slice.js');
const { loadApiJson } = require('./support/api_json.js');
const apiJson = loadApiJson((...args) => fetch(...args));
const fn = (start, indent) => block(start, '\n' + (indent || '  ') + '}\n');
const chromeSrc = block('  var BoardChrome = {', '\n  };');

const { check, finish } = require('./support/check.js');
function flush() {
  return new Promise(function (resolve) { setImmediate(resolve); });
}
function response(ok, body) {
  return { ok: ok, text: function () { return Promise.resolve(body); } };
}
const jsonResponse = (ok, body) => ({ ok, json: () => Promise.resolve(body) });

function element(tag) {
  var listeners = {};
  var attrs = {};
  var el = {
    tag: tag,
    children: [],
    style: { setProperty: function (k, v) { el.style[k] = v; } },
    dataset: {},
    hidden: false,
    disabled: false,
    textContent: '',
    setAttribute: function (k, v) { attrs[k] = String(v); },
    getAttribute: function (k) { return k in attrs ? attrs[k] : null; },
    appendChild: (child) => { child.parentNode = el; el.children.push(child); return child; },
    replaceChild: (next, prev) => {
      el.children[el.children.indexOf(prev)] = next;
      next.parentNode = el;
      prev.parentNode = null;
    },
    focus: () => {},
    value: '',
    clickStops: 0,
    key: (key) => {
      const ev = { key: key, preventDefault: () => {}, stopPropagation: () => {} };
      (listeners.keydown || []).forEach((handler) => handler(ev));
    },
    addEventListener: function (type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
    click: () => {
      const ev = { stopPropagation: () => { el.clickStops++; } };
      (listeners.click || []).forEach((fn) => { fn(ev); });
    },
    classList: { add: function () {}, remove: function () {} },
    label: function () {
      return el.textContent + el.children.map(function (c) { return c.text || ''; }).join('');
    },
  };
  return el;
}

var trigger0;
var calls, toasts, refreshed, reloads, menusClosed, replies, els, umbrellaLine, umbrellaNames, tmId;
let pageBoard, taskModal;
var window = {};
var BoardChrome;
const refreshBoardCard = (id) => { refreshed.push(id); };
const BoardLive = { hold: () => () => {} };

function reset() {
  calls = [];
  toasts = [];
  refreshed = [];
  reloads = 0;
  menusClosed = 0;
  replies = [];
  els = { 'tm-epic-list': element('div') };
  trigger0 = element('button');
  els['tm-epic-list'].hidden = true;
  umbrellaLine = false;
  umbrellaNames = [];
  tmId = 'c1';
  pageBoard = 'b1';
  taskModal = null;
  window = { location: { reload: function () { reloads++; } } };
}

var document = {
  getElementById: function (id) { return els[id] || null; },
  querySelector: function (sel) {
    if (sel === '[data-tm-act="add-to-epic"]') return trigger0;
    if (sel === '#modal-root .task-modal') return taskModal;
    return sel === '#modal-root .tm-umbrella-line' && umbrellaLine ? {} : null;
  },
  querySelectorAll: (sel) => (sel === '#modal-root .tm-umbrella-line .tm-umbrella-name' ? umbrellaNames : []),
  createElement: element,
  createTextNode: function (text) { return { text: text }; },
};
function fetch(path, init) {
  calls.push({ path: path, method: init.method, headers: init.headers, body: init.body });
  return Promise.resolve(replies.shift());
}
function toast(message) { toasts.push(message); }
function modalTaskId() { return tmId; }
function closeAllTmMenus() { menusClosed++; }
function refreshAfterLinkChange() { refreshed.push('modal'); }
function boardId() { return pageBoard; }

eval(fn('  function linkError(message) {'));
eval(fn('  function linkFailure(err, fallback) {'));
const withWip = (send) => send(false);
const withForce = (body) => body;
const WIP_DECLINED = new Error('declined');
eval(fn('  function epicRequest(path, method, body, verb) {'));
eval(fn('  function epicLinkCall(taskId, epicId, hasParent) {'));
eval(fn('  function addToEpic(taskId, epicId, hasParent, refresh) {'));
const arrowConst = (name) => {
  const head = '  const ' + name + ' = ';
  const text = block(head, '\n  };\n');
  return eval('(' + text.slice(head.length).trim().replace(/;$/, '') + ')');
};
const fetchBoardEpics = arrowConst('fetchBoardEpics');
const epicChoiceList = arrowConst('epicChoiceList');
eval(fn('  function toastRefusal(res, title) {'));
eval(fn('  function postEpic(name) {'));
eval(fn('  function createEpicThen(name, link) {'));
eval(fn('  function newEpicRow(onNew) {'));
eval(fn('  function appendEpicChoices(container, choices, makeButton, currentId, onNew) {'));
eval(fn('  function addCardToEpic(card, epicId) {'));
eval(fn('  function modalTaskBoard() {'));
eval(fn('  function toggleModalEpicList(trigger) {'));
var realCloseAllTmMenus = eval('(' + fn('  function closeAllTmMenus() {').replace('function closeAllTmMenus', 'function') + ')');
BoardChrome = eval('(function () {' + chromeSrc + '\n return BoardChrome; })()');
const realEpicChoices = BoardChrome.epicChoices;
const realLoadEpics = BoardChrome.loadEpics;

var JSON_HEADERS = { 'Content-Type': 'application/json', 'Accept': 'application/json' };

function epic(id, name, extra) {
  var base = { id: id, name: name, closed: false, parent_id: null };
  Object.keys(extra || {}).forEach(function (k) { base[k] = extra[k]; });
  return base;
}

function names(choices) {
  return choices && choices.map(function (c) { return c.depth + ':' + c.name; });
}

function card(hasPill) {
  return {
    dataset: { taskId: 'c1' },
    querySelector: function (sel) { return sel === '.card-epic-tag' && hasPill ? {} : null; },
  };
}

function trigger() {
  var t = element('button');
  t.setAttribute('aria-expanded', 'false');
  return t;
}

(async function () {
  reset();
  BoardChrome.epics = [
    epic('e1', 'Alpha'),
    epic('e2', 'Beta', { closed: true }),
    epic('e3', 'Alpha child', { parent_id: 'e1' }),
    epic('e4', 'Gamma'),
    epic('c1', 'The card itself'),
    epic('e5', 'Under the card', { parent_id: 'c1' }),
    epic('e6', 'Below that', { parent_id: 'e5' }),
    epic('e7', 'Under a closed epic', { parent_id: 'e2' }),
  ];
  BoardChrome.epicsLoaded = true;
  var got = await BoardChrome.epicChoices('c1');
  check('lists open epics only, minus the item and its descendants, nested under parents', names(got),
    ['0:Alpha', '1:Alpha child', '0:Gamma', '0:Under a closed epic']);

  reset();
  BoardChrome.epics = [];
  BoardChrome.epicsLoaded = false;
  var loads = 0;
  BoardChrome.loadEpics = function () {
    loads++;
    BoardChrome.epics = [epic('e1', 'Alpha')];
    BoardChrome.epicsLoaded = true;
    return Promise.resolve();
  };
  got = await BoardChrome.epicChoices('c1');
  check('an unloaded list loads once before it is listed', [loads, names(got)], [1, ['0:Alpha']]);
  got = await BoardChrome.epicChoices('c1');
  check('a loaded list is not fetched again', loads, 1);

  BoardChrome.epicsLoaded = false;
  BoardChrome.loadEpics = function () { return Promise.resolve(); };
  check('a list that failed to load gives no choices', await BoardChrome.epicChoices('c1'), null);

  BoardChrome.epics = [epic('e2', 'Closed', { closed: true })];
  BoardChrome.epicsLoaded = true;
  got = await BoardChrome.epicChoices('c1');
  check('only closed epics leave an empty list', got, []);
  var box = element('div');
  appendEpicChoices(box, got, function () { throw new Error('no buttons expected'); });
  check('an empty list shows one disabled No open epics item', box.children.map(function (b) {
    return [b.label(), b.disabled, b.tag];
  }), [['No open epics', true, 'button']]);

  reset();
  replies.push(response(true, '{}'));
  addCardToEpic(card(false), 'e1');
  await flush();
  await flush();
  check('a card without an epic is linked as a child with the JSON Accept header', calls, [
    { path: '/api/tasks/e1/links', method: 'POST', headers: JSON_HEADERS, body: '{"kind":"child","target_id":"c1"}' },
  ]);
  check('success re-fetches the card, once', [refreshed, reloads, toasts], [['c1'], 0, []]);

  reset();
  replies.push(response(true, '{}'));
  addCardToEpic(card(true), 'e9');
  await flush();
  await flush();
  check('a card already in an epic uses the umbrella route', calls, [
    { path: '/api/tasks/c1/umbrella', method: 'PUT', headers: JSON_HEADERS, body: '{"target_id":"e9"}' },
  ]);
  check('a moved card is re-fetched', refreshed, ['c1']);

  reset();
  replies.push(response(false, '{"message":"the link would put the umbrella under its own child"}'));
  addCardToEpic(card(false), 'e1');
  await flush();
  await flush();
  check('a refusal toasts the server message and refreshes nothing', [toasts, refreshed, reloads],
    [['the link would put the umbrella under its own child'], [], 0]);

  reset();
  replies.push(response(false, ''));
  addCardToEpic(card(true), 'e1');
  await flush();
  await flush();
  check('an empty refusal falls back to a fixed message', toasts, ['Could not add the card to the epic.']);

  reset();
  BoardChrome.epics = [epic('e1', 'Alpha'), epic('e3', 'Kid', { parent_id: 'e1' }), epic('c1', 'Self')];
  BoardChrome.epicsLoaded = true;
  var t = trigger();
  toggleModalEpicList(t);
  await flush();
  check('the modal list shows open epics, nested, minus the item', els['tm-epic-list'].children.map(function (b) {
    return b.label();
  }), ['Alpha', '↳ Kid', '+ New epic…']);
  check('the modal list opens', [els['tm-epic-list'].hidden, t.getAttribute('aria-expanded')], [false, 'true']);
  toggleModalEpicList(t);
  check('a second click closes the list', [els['tm-epic-list'].hidden, t.getAttribute('aria-expanded')], [true, 'false']);

  toggleModalEpicList(t);
  await flush();
  replies.push(response(true, '{}'));
  els['tm-epic-list'].children[0].click();
  await flush();
  await flush();
  check('picking in the modal closes the menus, links the child and refreshes the modal', [menusClosed, calls, refreshed], [
    1,
    [{ path: '/api/tasks/e1/links', method: 'POST', headers: JSON_HEADERS, body: '{"kind":"child","target_id":"c1"}' }],
    ['modal'],
  ]);

  reset();
  BoardChrome.epics = [epic('e1', 'Alpha')];
  BoardChrome.epicsLoaded = true;
  umbrellaLine = true;
  toggleModalEpicList(trigger());
  await flush();
  replies.push(response(true, '{}'));
  els['tm-epic-list'].children[0].click();
  await flush();
  await flush();
  check('a modal card with an umbrella line uses the umbrella route', calls.map(function (c) {
    return [c.method, c.path, c.body];
  }), [['PUT', '/api/tasks/c1/umbrella', '{"target_id":"e1"}']]);

  reset();
  BoardChrome.epics = [epic('e1', 'Alpha')];
  BoardChrome.epicsLoaded = true;
  toggleModalEpicList(trigger());
  await flush();
  replies.push(response(false, '{"message":"target is not an epic"}'));
  els['tm-epic-list'].children[0].click();
  await flush();
  await flush();
  check('a refused modal link toasts and does not refresh', [toasts, refreshed], [['target is not an epic'], []]);

  reset();
  tmId = 'e1';
  BoardChrome.epics = [epic('e1', 'Self'), epic('e2', 'Own child', { parent_id: 'e1' }), epic('e3', 'Other')];
  BoardChrome.epicsLoaded = true;
  toggleModalEpicList(trigger());
  await flush();
  check('an epic can pick another epic but not itself or its own descendants', els['tm-epic-list'].children.map(function (b) {
    return b.label();
  }), ['Other', '+ New epic…']);

  const labels = () => els['tm-epic-list'].children.map((b) => b.label());
  const otherEpics = [epic('o1', 'Other epic'), epic('o2', 'Other kid', { parent_id: 'o1' }), epic('o3', 'Other closed', { closed: true })];

  reset();
  pageBoard = 'b1';
  taskModal = { dataset: { boardId: 'b2', boardName: 'Other board' } };
  BoardChrome.epics = [epic('p1', 'Page epic')];
  BoardChrome.epicsLoaded = true;
  replies.push(jsonResponse(true, otherEpics));
  toggleModalEpicList(trigger());
  await flush();
  await flush();
  check('modal_other_board_list: a task on another board lists that board open epics, nested, not the page board', [
    calls.map((c) => c.path), labels(),
  ], [['/api/boards/b2/epics'], ['Other epic', '↳ Other kid']]);
  check('modal_other_board_keeps_page_epics: that fetch leaves BoardChrome.epics and epicsLoaded as the page left them', [
    BoardChrome.epics.map((e) => e.id), BoardChrome.epicsLoaded,
  ], [['p1'], true]);

  reset();
  pageBoard = null;
  taskModal = { dataset: { boardId: 'b2', boardName: 'Other board' } };
  BoardChrome.epics = [];
  BoardChrome.epicsLoaded = false;
  replies.push(jsonResponse(true, otherEpics));
  toggleModalEpicList(trigger());
  await flush();
  await flush();
  check('modal_no_board_page: with no board on the page, the modal loads the task board and shows no failure toast', [
    calls.map((c) => c.path), toasts, labels(),
  ], [['/api/boards/b2/epics'], [], ['Other epic', '↳ Other kid']]);

  reset();
  BoardChrome.epics = [epic('p1', 'Page epic')];
  BoardChrome.epicsLoaded = true;
  taskModal = { dataset: { boardId: 'b1', boardName: 'Page board' } };
  toggleModalEpicList(trigger());
  await flush();
  check('modal_own_board_no_fetch: a task on the page board lists the loaded epics with no extra fetch', [
    calls.length, labels(),
  ], [0, ['Page epic', '+ New epic…']]);

  reset();
  BoardChrome.epicChoices = function () { return Promise.resolve(null); };
  toggleModalEpicList(trigger());
  await flush();
  check('a modal list that cannot load toasts and stays closed', [toasts, els['tm-epic-list'].hidden], [['Could not load epics.'], true]);

  reset();
  var trig = trigger();
  trig.setAttribute('aria-expanded', 'true');
  trigger0 = trig;
  els['tm-epic-list'].hidden = false;
  realCloseAllTmMenus();
  check('closing the menus collapses the epic list and its trigger', [els['tm-epic-list'].hidden, trig.getAttribute('aria-expanded')], [true, 'false']);

  reset();
  var lone = element('div');
  appendEpicChoices(lone, [{ id: 'e1', name: 'Kid', depth: 2 }, { id: 'e2', name: 'Root', depth: 0 }], function (label) {
    var b = element('button');
    b.textContent = label;
    return b;
  });
  check('depth goes to the --depth property, none for a root', lone.children.map(function (b) { return b.style['--depth']; }), [2, undefined]);

  BoardChrome.epicChoices = realEpicChoices;
  BoardChrome.loadEpics = realLoadEpics;
  const rowState = (box) => box.children.map((b) => [b.label(), b.disabled, b.getAttribute('aria-checked')]);
  const nameSpan = (id) => {
    const span = element('span');
    span.setAttribute('data-open-task', id);
    return span;
  };

  reset();
  BoardChrome.epics = [epic('e1', 'Alpha'), epic('e4', 'Gamma')];
  BoardChrome.epicsLoaded = true;
  umbrellaNames = [nameSpan('e9'), nameSpan('e1')];
  const modalTrigger = trigger();
  toggleModalEpicList(modalTrigger);
  await flush();
  check('the modal list checks and disables the direct parent only', rowState(els['tm-epic-list']), [
    ['Alpha', true, 'true'],
    ['Gamma', false, null],
    ['+ New epic…', false, null],
  ]);
  replies.push(response(true, '{}'));
  els['tm-epic-list'].children[1].click();
  await flush();
  await flush();
  check('an unchecked modal row still adds the card', calls.map((c) => [c.method, c.path, c.body]), [
    ['POST', '/api/tasks/e4/links', '{"kind":"child","target_id":"c1"}'],
  ]);

  reset();
  BoardChrome.epics = [epic('e1', 'Alpha'), epic('e4', 'Gamma')];
  BoardChrome.epicsLoaded = true;
  umbrellaNames = [nameSpan('e1'), nameSpan('e9')];
  toggleModalEpicList(trigger());
  await flush();
  check('an ancestor above the direct parent checks no modal row', rowState(els['tm-epic-list']), [
    ['Alpha', false, null],
    ['Gamma', false, null],
    ['+ New epic…', false, null],
  ]);

  let reloadedEpics = 0;
  BoardChrome.loadEpics = () => { reloadedEpics++; return Promise.resolve(); };
  const lastOf = (box) => box.children[box.children.length - 1];
  const typeName = (box, text) => {
    lastOf(box).click();
    const input = lastOf(box);
    input.value = text;
    return input;
  };
  const created = jsonResponse(true, { id: 'n1' });
  const postBodies = () => calls.map((c) => [c.method, c.path, c.body]);

  reset();
  const named = [];
  const rowBox = element('div');
  appendEpicChoices(rowBox, [], () => element('button'), null, (name) => { named.push(name); });
  const row = lastOf(rowBox);
  let input = typeName(rowBox, '   ');
  check('opening the row stops the click so the click-away handler leaves the menu open', row.clickStops, 1);
  input.key('Enter');
  check('an empty name reaches no creator and toasts', [named, toasts], [[], ['Name the epic first.']]);
  input.key('Escape');
  check('escape puts the row back', [lastOf(rowBox).tag, lastOf(rowBox).label()], ['button', '+ New epic…']);
  input = typeName(rowBox, '  Fresh  ');
  input.key('Enter');
  check('a typed name is trimmed and reaches the creator', named, ['Fresh']);

  reset();
  reloadedEpics = 0;
  BoardChrome.epics = [epic('e1', 'Alpha')];
  BoardChrome.epicsLoaded = true;
  toggleModalEpicList(trigger());
  await flush();
  input = typeName(els['tm-epic-list'], 'Modal epic');
  replies.push(created, response(true, '{}'));
  input.key('Enter');
  await flush();
  await flush();
  await flush();
  check('the modal row closes the menus, creates the epic, links the card and refreshes the modal', [menusClosed, postBodies(), refreshed, reloadedEpics], [
    1,
    [['POST', '/api/tasks', '{"kind":"epic","board_id":"b1","name":"Modal epic"}'],
      ['POST', '/api/tasks/n1/links', '{"kind":"child","target_id":"c1"}'],
    ],
    ['modal'], 1,
  ]);

  reset();
  BoardChrome.epics = [];
  BoardChrome.epicsLoaded = true;
  toggleModalEpicList(trigger());
  await flush();
  check('the modal list of an empty board still ends with the new epic row', els['tm-epic-list'].children.map((b) => [b.label(), b.disabled]), [
    ['No open epics', true], ['+ New epic…', false],
  ]);
  input = typeName(els['tm-epic-list'], '');
  input.key('Enter');
  await flush();
  check('an empty modal name adds no link and toasts', [calls, toasts, menusClosed], [[], ['Name the epic first.'], 0]);

  reset();
  BoardChrome.epics = [];
  BoardChrome.epicsLoaded = true;
  toggleModalEpicList(trigger());
  await flush();
  input = typeName(els['tm-epic-list'], 'Refused');
  replies.push(response(false, '{"message":"no"}'));
  input.key('Enter');
  await flush();
  await flush();
  await flush();
  check('a refused modal create adds no link and toasts', [postBodies().map((c) => c[1]), toasts, refreshed], [['/api/tasks'], ['Could not create the epic.'], []]);

  finish();
})();

const { slice } = require('./support/slice.js');

var members = [
  { id: '1', username: 'ada', display_name: 'Ada Lovelace' },
  { id: '2', username: 'bob', display_name: 'Bobby' },
  { id: '3', username: 'abe', display_name: 'abe' },
];
var calls = [];
const boardRoster = [
  { id: '1', username: 'ada', role: 'owner' },
  { id: '2', username: 'bob', role: 'member' },
  { id: '3', username: 'abe', role: 'viewer' },
];
let failNext = false;
function api(path, method, data) {
  calls.push([method, path, data]);
  if (failNext) { failNext = false; return Promise.resolve({ ok: false }); }
  const roster = path.indexOf('/api/boards/') === 0 ? boardRoster : members;
  return Promise.resolve({ ok: true, json: function () { return Promise.resolve(roster); } });
}
function makeEl(tag) {
  return {
    tag: tag, children: [], attrs: {}, listeners: {}, style: {}, hidden: false,
    get textContent() { return ''; },
    set textContent(v) { this.children = []; },
    setAttribute: function (k, v) { this.attrs[k] = v; },
    appendChild: function (c) { this.children.push(c); },
    addEventListener: function (t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
    getBoundingClientRect: function () { return { left: 1, bottom: 2 }; },
    focus: function () {}, setSelectionRange: function (a) { this.selectionStart = a; },
  };
}
Object.defineProperty(makeEl('x'), 'x', { value: 1 });
var body = makeEl('body');
var input = makeEl('input');
let openBoard = { id: 'b 1', name: 'One' };
const modalTaskBoard = () => openBoard;
var document = {
  createElement: makeEl,
  body: body,
  activeElement: input,
};
var SETTLE_MS = 20;
eval(slice('  const cycleIndex', '\n\n') + slice('  var MENTION_LIST_MAX = 8;', '  function wireModalTaskRefs'));

const { check, finish } = require('./support/check.js');

check('an @ at the start is a mention', mentionAt('@a', 2), { start: 0, query: 'a' });
check('an @ after a space is a mention', mentionAt('hi @Ad', 6), { start: 3, query: 'ad' });
check('an email is not a mention', mentionAt('me@a', 4), null);
check('a space after the name ends the mention', mentionAt('@ada ', 5), null);
check('a bare @ lists everyone', mentionAt('x @', 3), { start: 2, query: '' });

check('the query narrows by username', mentionMatches(members, 'bo').map(function (m) { return m.username; }), ['bob']);
check('the query narrows by display name', mentionMatches(members, 'love').map(function (m) { return m.username; }), ['ada']);
check('an empty query lists all', mentionMatches(members, '').length, 3);

check('choosing inserts the username and a space', mentionInsert('hi @a there', 5, { start: 3, query: 'a' }, 'ada'), { value: 'hi @ada there', caret: 7 });

input.value = '';
input.selectionStart = 0;
wireMentions(input);
function fire(type, ev) { (input.listeners[type] || []).forEach(function (fn) { fn(ev); }); }

input.value = 'hello @a';
input.selectionStart = 8;
fire('input', {});
Promise.resolve().then(function () { return Promise.resolve(); }).then(function () { return Promise.resolve(); }).then(function () {
  var pop = body.children[0];
  check('typing @a opens the list', pop && !pop.hidden && pop.children.map(function (b) { return b.attrs['data-mention']; }), ['ada', 'abe']);
  check('members are fetched from the board members route', calls[0].slice(0, 2), ['GET', '/api/boards/b%201/members']);
  var enterEvent = { key: 'Enter', preventDefault: function () {}, stopImmediatePropagation: function () { enterEvent.stopped = true; } };
  fire('keydown', { key: 'ArrowDown', preventDefault: function () {} });
  fire('keydown', enterEvent);
  check('Enter chooses the highlighted member', input.value, 'hello @abe ');
  check('Enter does not reach the submit handler', enterEvent.stopped, true);
  check('the list closes after choosing', pop.hidden, true);
  input.value = 'plain';
  input.selectionStart = 5;
  fire('input', {});
  check('text without @ opens nothing', pop.hidden, true);

  var task = { watched: false };
  var posts = [];
  function api2(path, method, data) {
    posts.push([method, path]);
    return Promise.resolve({ ok: true, json: function () { return Promise.resolve({}); } });
  }
  const ta = { value: ' note ', focus: () => {}, classList: { toggle: () => {} }, setAttribute: () => {} };
  var documentWatch = { getElementById: function (id) { return id === 'modal-comment-input' ? ta : null; } };
  var watchUI = [];
  var refreshed = 0;
  function modalTaskId() { return 't1'; }
  function modalWatchedState() { return task.watched; }
  function setModalWatchUI(v) { watchUI.push(v); }
  const modalDirty = false;
  const fetchModalHtml = () => Promise.resolve('<html>');
  const renderModal = () => { refreshed++; };
  function toast() {}
  var addSrc = slice('  function addModalComment() {', '  function closeCommentEditors');
  (function (api, document) { eval(addSrc); addModalComment(); })(api2, documentWatch);
  return new Promise(function (r) { setTimeout(r, SETTLE_MS); }).then(function () {
    check('a comment posts then watches', posts, [['POST', '/api/tasks/t1/comments'], ['POST', '/api/tasks/t1/watch']]);
    check('the watch button follows', watchUI, [true]);
    check('the modal refreshes', refreshed, 1);
    task.watched = true;
    ta.disabled = false;
    posts.length = 0;
    (function (api, document) { eval(addSrc); addModalComment(); })(api2, documentWatch);
    return new Promise(function (r) { setTimeout(r, SETTLE_MS); });
  }).then(function () {
    check('an already watched task is not watched again', posts, [['POST', '/api/tasks/t1/comments']]);
  });
}).then(function () {
  const pop = body.children[0];
  const typeAndSettle = (text) => {
    input.value = text;
    input.selectionStart = text.length;
    fire('input', {});
    return Promise.resolve().then(() => Promise.resolve()).then(() => Promise.resolve());
  };
  const handles = () => pop.children.map((b) => b.attrs['data-mention']);
  const routes = () => calls.map((c) => c[1]);
  const callsBefore = calls.length;
  return typeAndSettle('hello @a').then(() => {
    check('a repeat on the same board fetches nothing', calls.length, callsBefore);
    openBoard = { id: 'b2', name: 'Two' };
    return typeAndSettle('again @b');
  }).then(() => {
    check('mention_list_should_follow_the_open_board', routes().slice(callsBefore), ['/api/boards/b2/members']);
    check('a board roster lists the handles matching the query', handles(), ['bob', 'abe']);
    check('a board roster carries no display name to match', mentionMatches(boardRoster, 'lovelace'), []);
    fire('keydown', { key: 'Enter', preventDefault: function () {}, stopImmediatePropagation: function () {} });
    check('picking a handle from a board roster inserts it', input.value, 'again @bob ');
    openBoard = { id: 'b3', name: 'Three' };
    failNext = true;
    return typeAndSettle('x @a');
  }).then(() => {
    check('a failed roster fetch lists nothing', pop.hidden, true);
    return typeAndSettle('x @ad');
  }).then(() => {
    check('a failed roster fetch is tried again', routes().slice(-2), ['/api/boards/b3/members', '/api/boards/b3/members']);
    check('the retry lists the roster', handles(), ['ada']);
    openBoard = null;
    return typeAndSettle('y @a');
  }).then(() => {
    check('with no open board the account roster is used', routes().slice(-1), ['/api/members']);
    return typeAndSettle('z @');
  }).then(() => {
    const selected = () => pop.children.findIndex((b) => b.attrs['aria-selected'] === 'true');
    const arrow = (key) => fire('keydown', { key: key, preventDefault: () => {} });
    arrow('ArrowUp');
    const afterUp = selected();
    arrow('ArrowDown');
    check('mention_picker_arrow_up_wraps_to_the_last', [afterUp, selected()], [2, 0]);
  });
}).then(function () {
  finish();
});

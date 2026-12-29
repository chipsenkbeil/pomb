const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const events = [];
let taskId = 'task-1';
let postReply = null;
let postFailure = null;
let htmlFailure = null;
let release = null;
const classes = new Set();
const attrs = {};
const box = {
  value: '',
  disabled: false,
  focused: 0,
  focus() { this.focused += 1; },
  classList: { toggle: (name, on) => { if (on) classes.add(name); else classes.delete(name); } },
  setAttribute: (name, value) => { attrs[name] = value; },
};
const document = { getElementById: (id) => (id === 'modal-comment-input' ? box : null) };
const modalDirty = false;
const modalTaskId = () => taskId;
const modalWatchedState = () => true;
const setModalWatchUI = () => {};
const errorMessage = (text) => JSON.parse(text).message;
const refusal = (message) => ({ ok: false, text: () => Promise.resolve(JSON.stringify({ message })) });
const toast = (message, detail) => { events.push(['toast', message, detail]); };
const fetchModalHtml = (id) => {
  events.push(['fetch', id]);
  return htmlFailure ? Promise.reject(htmlFailure) : Promise.resolve('<html>');
};
const renderModal = (id, html, keepDirty, commentId) => { events.push(['render', id, html, keepDirty, commentId]); };
const api = (path, method, body) => {
  events.push(['api', method, path, body]);
  if (postFailure) return Promise.reject(postFailure);
  if (release) return new Promise((resolve) => { release = () => resolve(postReply); });
  return Promise.resolve(postReply);
};

const { addModalComment } = eval(
  '(() => {' + slice('  function addModalComment() {', '  function closeCommentEditors') +
  'return { addModalComment };})()');

const created = (id) => ({ ok: true, json: () => Promise.resolve({ id }) });
const reset = () => {
  events.length = 0;
  classes.clear();
  postFailure = null;
  htmlFailure = null;
  release = null;
  taskId = 'task-1';
  box.disabled = false;
  box.focused = 0;
  box.value = ' hello ';
};

(async () => {
  reset();
  postReply = created('c9');
  release = true;
  const first = addModalComment();
  check('comment_send: the box is disabled while the comment posts', box.disabled, true);
  check('comment_send: the box shows the pending state', [[...classes], attrs['aria-busy']], [['tm-comment-sending'], 'true']);
  check('comment_send: the typed text stays in place while sending', box.value, ' hello ');
  addModalComment();
  check('comment_send: a second Enter posts nothing', events.filter((e) => e[0] === 'api').length, 1);
  release();
  await first;
  check('comment_send: the post sends the trimmed text', events[0], ['api', 'POST', '/api/tasks/task-1/comments', { body: 'hello' }]);
  check('comment_send: the dialog renders with the new comment id before the toast', events.slice(1), [
    ['fetch', 'task-1'],
    ['render', 'task-1', '<html>', false, 'c9'],
    ['toast', 'Comment added.', undefined],
  ]);

  reset();
  postReply = refusal('The board is locked.');
  await addModalComment();
  check('comment_send: a refused post keeps the typed text', box.value, ' hello ');
  check('comment_send: a refused post enables the box again', [box.disabled, [...classes], attrs['aria-busy']], [false, [], 'false']);
  check('comment_send: a refused post puts focus back in the box', box.focused, 1);
  check('comment_send: a refused post says why and refreshes nothing', events.slice(1), [
    ['toast', 'Could not add the comment.', 'The board is locked.'],
  ]);

  reset();
  postFailure = new Error('offline');
  await addModalComment();
  check('comment_send: a failed request keeps the text and says why', [box.value, box.disabled, events.slice(1)], [' hello ', false, [
    ['toast', 'Could not add the comment.', 'offline'],
  ]]);
  postFailure = null;

  reset();
  postReply = created('c10');
  htmlFailure = 503;
  await addModalComment();
  check('comment_send: a refresh that fails clears the posted text and enables the box', [box.value, box.disabled], ['', false]);
  check('comment_send: a refresh that fails says the comment exists and renders nothing', events.slice(1), [
    ['fetch', 'task-1'],
    ['toast', 'Comment added.', 'The dialog could not refresh. Reload to see it.'],
  ]);

  reset();
  postReply = created('c11');
  const closing = addModalComment();
  taskId = null;
  await closing;
  check('comment_send: a dialog closed meanwhile is not drawn again', events.map((e) => e[0]), ['api', 'fetch', 'toast']);

  reset();
  box.value = '   ';
  await addModalComment();
  check('comment_send: an empty box posts nothing and keeps focus', [events.length, box.disabled, box.focused], [0, false, 1]);

  finish();
})();

const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

const { check, finish } = require('./support/check.js');

const tabs = [];
const timers = [];
const selectModalTab = (name) => { tabs.push(name); };
const replaced = [];
const boardId = () => 'b1';
const window = {
  setTimeout: (fn, ms) => { timers.push({ fn, ms }); },
  location: { hash: '', pathname: '/b/b1', search: '' },
  history: { state: null, replaceState: (state, title, url) => { replaced.push(url); } },
};
const makeRow = (id) => {
  const classes = new Set();
  return {
    scrolled: null,
    classes,
    getAttribute: (name) => (name === 'data-comment-id' ? id : null),
    scrollIntoView(opts) { this.scrolled = opts; },
    classList: { add: (c) => classes.add(c), remove: (c) => classes.delete(c) },
  };
};
let rows = [];
const document = { querySelectorAll: () => rows };

const { parseTaskHash, revealComment, showTaskHash, COMMENT_LOCATED_MS } = eval(
  '(() => {' + slice('  var TASK_HASH', '  function clearTaskHash') +
  'return { parseTaskHash, revealComment, showTaskHash, COMMENT_LOCATED_MS };})()');

const taskId = '3f2a9c10-1111-4222-8333-444455556666';
const commentId = 'c8480390-aaaa-4bbb-8ccc-ddddeeeeffff';

check('comment_link: a task hash has no comment', parseTaskHash('#task-' + taskId), { taskId, commentId: null });
check('comment_link: a comment hash names the task and the comment', parseTaskHash('#task-' + taskId + '/comment-' + commentId), { taskId, commentId });
check('comment_link: a hash that is not a task hash is ignored', parseTaskHash('#find-abc'), null);
check('comment_link: an empty hash is ignored', parseTaskHash(''), null);
check('comment_link: a comment hash with no comment id is ignored', parseTaskHash('#task-' + taskId + '/comment-'), null);

const first = makeRow('11111111-1111-4111-8111-111111111111');
const wanted = makeRow(commentId);
rows = [first, wanted];
revealComment(commentId);
check('comment_link: the Comments tab opens', tabs, ['comments']);
check('comment_link: the matching row scrolls into view', wanted.scrolled, { block: 'center' });
check('comment_link: the other row stays put', first.scrolled, null);
check('comment_link: the matching row is highlighted', [...wanted.classes], ['tm-comment-located']);
check('comment_link: the other row is not highlighted', [...first.classes], []);
check('comment_link: the highlight lasts a moment', timers.map((t) => t.ms), [COMMENT_LOCATED_MS]);
timers[0].fn();
check('comment_link: the highlight clears', [...wanted.classes], []);

tabs.length = 0;
timers.length = 0;
const lone = makeRow('11111111-1111-4111-8111-111111111111');
rows = [lone];
revealComment('99999999-9999-4999-8999-999999999999');
check('comment_link: an unknown comment id leaves the tab alone', tabs, []);
check('comment_link: an unknown comment id scrolls nothing', lone.scrolled, null);
check('comment_link: an unknown comment id highlights nothing', [...lone.classes], []);
check('comment_link: an unknown comment id sets no timer', timers.length, 0);
revealComment(null);
check('comment_link: no comment id does nothing', tabs, []);

window.location.hash = '#task-' + taskId + '/comment-' + commentId;
showTaskHash(taskId);
check('comment_link: opening the card keeps the comment in the hash', replaced, []);
window.location.hash = '#task-' + taskId;
showTaskHash(taskId);
check('comment_link: opening the card by its own hash rewrites nothing', replaced, []);
window.location.hash = '';
showTaskHash(taskId);
check('comment_link: opening a card from a bare board adds the task hash', replaced, ['/b/b1#task-' + taskId]);
window.location.hash = '#task-' + taskId + '/comment-' + commentId;
showTaskHash('other-card');
check('comment_link: opening another card replaces the comment hash', replaced[1], '/b/b1#task-other-card');

finish();

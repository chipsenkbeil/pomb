const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

const { check, finish } = require('./support/check.js');

const calls = [];
const toasts = [];
let refreshed = 0;
let modalDirty = false;
let reply = { ok: true };
let failure = null;
const modalTaskId = () => 'task-1';
const refreshModal = () => { refreshed++; };
const toast = (message) => { toasts.push(message); };
const api = (path, method, body) => {
  calls.push({ path, method, body });
  return failure ? Promise.reject(failure) : Promise.resolve(reply);
};

const { answerQuestionClick, answerQuestionSubmit, answerQuestionSubmitEvent } = eval(
  '(() => {' + slice('  const lockQuestion =', '  function hasFiles') +
  'return { answerQuestionClick, answerQuestionSubmit, answerQuestionSubmitEvent };})()');

const makeBlock = () => {
  const controls = [{ disabled: false }, { disabled: false }, { disabled: false }];
  return { controls, querySelectorAll: () => controls };
};
const button = (comment, number, block) => {
  const attrs = { 'data-question-comment': comment, 'data-question-choice': String(number) };
  const el = { getAttribute: (name) => attrs[name] };
  el.closest = (sel) => (sel === '[data-question-choice]' ? el : sel === '.tm-question' ? block : null);
  return el;
};
const form = (comment, text, block) => {
  const input = { value: text };
  const el = {
    getAttribute: (name) => (name === 'data-question-form' ? comment : null),
    querySelector: (sel) => (sel === '[data-question-other]' ? input : null),
    closest: (sel) => (sel === '.tm-question' ? block : null),
  };
  return el;
};
const locked = (block) => block.controls.map((c) => c.disabled);
const settle = () => new Promise((resolve) => setImmediate(resolve));

(async () => {
  const first = makeBlock();
  check('question_answer: a choice click is handled', answerQuestionClick(button('c1', 2, first)), true);
  check('question_answer: a choice click posts the choice number to the answer route', calls[0], {
    path: '/api/tasks/task-1/comments/c1/answer',
    method: 'POST',
    body: { choice: 2 },
  });
  check('question_answer: a click locks every control of the question', locked(first), [true, true, true]);
  await settle();
  check('question_answer: an answered choice reloads the modal', refreshed, 1);
  check('question_answer: an answered choice reloads the board on close', modalDirty, true);

  const stuck = button('c1', 1, first);
  stuck.disabled = true;
  check('question_answer: a click on a locked choice is consumed', answerQuestionClick(stuck), true);
  check('question_answer: a click on a locked choice posts nothing', calls.length, 1);
  check('question_answer: a click on a locked choice reloads nothing', refreshed, 1);

  check('question_answer: a click elsewhere is not handled', answerQuestionClick({ closest: () => null }), false);
  check('question_answer: a click elsewhere posts nothing', calls.length, 1);

  const second = makeBlock();
  check('question_answer: the Other submit is handled', answerQuestionSubmit(form('c2', '  later  ', second)), true);
  check('question_answer: the Other submit posts its trimmed text', calls[1], {
    path: '/api/tasks/task-1/comments/c2/answer',
    method: 'POST',
    body: { other: 'later' },
  });
  check('question_answer: the Other submit locks every control of the question', locked(second), [true, true, true]);
  await settle();
  check('question_answer: an Other answer reloads the modal', refreshed, 2);

  const blank = makeBlock();
  check('question_answer: a blank Other submit is not handled', answerQuestionSubmit(form('c3', '   ', blank)), false);
  check('question_answer: a blank Other submit posts nothing', calls.length, 2);
  check('question_answer: a blank Other submit locks nothing', locked(blank), [false, false, false]);

  let prevented = 0;
  const submitted = form('c5', 'maybe', makeBlock());
  answerQuestionSubmitEvent({ target: { closest: () => submitted }, preventDefault: () => { prevented++; } });
  check('question_answer: a submit event on the Other form stops the page reload', prevented, 1);
  check('question_answer: a submit event on the Other form posts the answer', calls[2].body, { other: 'maybe' });
  answerQuestionSubmitEvent({ target: { closest: () => null }, preventDefault: () => { prevented++; } });
  check('question_answer: a submit event elsewhere is left alone', [prevented, calls.length], [1, 3]);
  await settle();

  reply = { ok: false };
  const refused = makeBlock();
  answerQuestionClick(button('c4', 1, refused));
  await settle();
  check('question_answer: a refused answer shows a toast', toasts, ['Could not save the answer.']);
  check('question_answer: a refused answer does not reload the modal', refreshed, 3);
  check('question_answer: a refused answer unlocks the controls for a retry', locked(refused), [false, false, false]);

  failure = new Error('offline');
  const offline = makeBlock();
  answerQuestionClick(button('c6', 1, offline));
  await settle();
  check('question_answer: a failed request shows a toast', toasts.length, 2);
  check('question_answer: a failed request unlocks the controls for a retry', locked(offline), [false, false, false]);

  check('question_answer: the click handler tries the question click first', src.includes('if (answerQuestionClick(e.target)) return;'), true);
  check('question_answer: the document listens for the Other form submit', src.includes("document.addEventListener('submit', answerQuestionSubmitEvent);"), true);

  finish();
})();

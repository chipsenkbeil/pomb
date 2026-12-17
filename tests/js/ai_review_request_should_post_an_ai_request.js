const src = require('fs').readFileSync(process.argv[2], 'utf8');
const { slice } = require('./support/slice.js');

const { check, finish } = require('./support/check.js');

const calls = [];
const toasts = [];
let reply = { ok: true };
let failure = null;
let taskId = 'task-1';
const modalTaskId = () => taskId;
const errorMessage = (text) => JSON.parse(text).message;
const refusal = (message) => ({ ok: false, text: () => Promise.resolve(JSON.stringify({ message })) });
const toast = (message) => { toasts.push(message); };
const api = (path, method, body) => {
  calls.push({ path, method, body });
  return failure ? Promise.reject(failure) : Promise.resolve(reply);
};

const { requestAiReview, aiReviewClick } = eval(
  '(() => {' + slice('  const AI_REVIEW_REQUEST =', '  function hasFiles(') +
  'return { requestAiReview, aiReviewClick };})()');

const makeButton = () => {
  const button = { disabled: false };
  button.closest = (sel) => (sel === '[data-ai-review]' ? button : null);
  return button;
};
const settle = () => new Promise((resolve) => setImmediate(resolve));

(async () => {
  const button = makeButton();
  check('ai_review_request: a click on the button is handled', aiReviewClick(button), true);
  check('ai_review_request: the click posts an ai_request comment', calls, [{
    path: '/api/tasks/task-1/comments',
    method: 'POST',
    body: { body: 'Please review this card.', kind: 'ai_request' },
  }]);
  check('ai_review_request: the post locks the button', button.disabled, true);
  await settle();
  check('ai_review_request: an accepted post shows no toast', toasts, []);
  check('ai_review_request: an accepted post leaves the button to the modal refresh', button.disabled, true);

  check('ai_review_request: a click on a locked button posts nothing', [aiReviewClick(button), calls.length], [true, 1]);

  const refused = makeButton();
  reply = refusal('An AI review of the card task-9 is already generating. Only one runs at a time, so try again when it ends.');
  requestAiReview(refused);
  await settle();
  check('ai_review_request: a 429 shows the server message', toasts, ['An AI review of the card task-9 is already generating. Only one runs at a time, so try again when it ends.']);
  check('ai_review_request: a refused post unlocks the button for a retry', refused.disabled, false);

  reply = refusal('AI is off on this server');
  requestAiReview(refused);
  await settle();
  check('ai_review_request: a 400 shows the server message', toasts[1], 'AI is off on this server');

  failure = new Error('offline');
  requestAiReview(refused);
  await settle();
  check('ai_review_request: a failed request shows a toast', toasts[2], 'offline');
  check('ai_review_request: a failed request unlocks the button', refused.disabled, false);

  taskId = null;
  const idle = makeButton();
  requestAiReview(idle);
  check('ai_review_request: no open card posts nothing', [calls.length, idle.disabled], [4, false]);

  check('ai_review_request: a click elsewhere is not handled', aiReviewClick({ closest: () => null }), false);
  check('ai_review_request: the click handler tries the review button', src.includes('if (aiReviewClick(e.target)) return;'), true);

  finish();
})();

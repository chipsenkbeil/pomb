const src = require('fs').readFileSync(process.argv[2], 'utf8');
const { slice } = require('./support/slice.js');

const { check, finish } = require('./support/check.js');

const calls = [];
const toasts = [];
const refreshed = [];
let modalDirty = false;
let pending = null;
let failure = null;
let blocks = {};
const modalTaskId = () => 'task-1';
const errorMessage = (text) => JSON.parse(text).message;
const toast = (message) => { toasts.push(message); };
const refreshModal = () => { refreshed.push(modalTaskId()); return Promise.resolve(); };
const document = { querySelector: (sel) => blocks[sel] || null };
const api = (path, method, body) => {
  calls.push({ path, method, body });
  return failure ? Promise.reject(failure) : new Promise((resolve) => { pending = resolve; });
};

const { dismissProposal, proposalClick } = eval(
  '(() => {' + slice('  const lockQuestion =', '  function hasFiles') +
  'return { dismissProposal, proposalClick };})()');

const makeBlock = (commentId) => {
  const boxes = [{ checked: true, disabled: false, getAttribute: () => '0' }, { checked: true, disabled: false, getAttribute: () => '1' }];
  const apply = { disabled: false };
  const dismiss = { disabled: false };
  const block = {
    apply,
    dismiss,
    getAttribute: (name) => (name === 'data-proposal' ? commentId : null),
    querySelectorAll: (sel) => (sel === '[data-proposal-action]' ? boxes : [apply, dismiss, ...boxes]),
  };
  apply.closest = (sel) => (sel === '[data-proposal-apply]' ? apply : sel === '[data-proposal]' ? block : null);
  dismiss.closest = (sel) => (sel === '[data-proposal-dismiss]' ? dismiss : sel === '[data-proposal]' ? block : null);
  blocks['[data-proposal="' + commentId + '"]'] = block;
  return block;
};
const settle = () => new Promise((resolve) => setImmediate(resolve));

(async () => {
  const block = makeBlock('c1');
  check('proposal_dismiss: a click on Dismiss is handled', proposalClick(block.dismiss), true);
  check('proposal_dismiss: Dismiss posts no actions even with boxes ticked', calls, [{
    path: '/api/tasks/task-1/comments/c1/proposal',
    method: 'POST',
    body: { status: 'dismissed', applied: [] },
  }]);
  check('proposal_dismiss: both buttons are disabled while the request runs', [block.apply.disabled, block.dismiss.disabled], [true, true]);
  check('proposal_dismiss: a second click posts nothing', [proposalClick(block.dismiss), calls.length], [true, 1]);
  pending({ ok: true });
  await settle();
  check('proposal_dismiss: a dismissed proposal reloads the modal once', refreshed, ['task-1']);
  check('proposal_dismiss: a dismissed proposal marks the board dirty', modalDirty, true);
  check('proposal_dismiss: a dismissed proposal shows no toast', toasts, []);

  failure = new Error('offline');
  const offline = makeBlock('c2');
  dismissProposal('c2');
  await settle();
  check('proposal_dismiss: a failed request shows a toast', toasts, ['offline']);
  check('proposal_dismiss: a failed request unlocks the buttons', [offline.apply.disabled, offline.dismiss.disabled], [false, false]);
  check('proposal_dismiss: the page calls only the proposal route', calls.every((call) => call.path.endsWith('/proposal')), true);
  check('proposal_dismiss: the click handler tries the proposal buttons', src.includes('if (proposalClick(e.target)) return;'), true);

  finish();
})();

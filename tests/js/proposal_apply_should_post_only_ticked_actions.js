const src = require('fs').readFileSync(process.argv[2], 'utf8');
const { slice } = require('./support/slice.js');

const { check, finish } = require('./support/check.js');

const calls = [];
const toasts = [];
const refreshed = [];
let modalDirty = false;
let pending = null;
let blocks = {};
const modalTaskId = () => 'task-1';
const errorMessage = (text) => JSON.parse(text).message;
const refusal = (message) => ({ ok: false, text: () => Promise.resolve(JSON.stringify({ message })) });
const toast = (message) => { toasts.push(message); };
const refreshModal = () => { refreshed.push(modalTaskId()); return Promise.resolve(); };
const document = { querySelector: (sel) => blocks[sel] || null };
const api = (path, method, body) => {
  calls.push({ path, method, body });
  return new Promise((resolve) => { pending = resolve; });
};

const { applyProposal, proposalClick } = eval(
  '(() => {' + slice('  const lockQuestion =', '  function hasFiles') +
  'return { applyProposal, proposalClick };})()');

const makeBlock = (commentId, ticks) => {
  const boxes = ticks.map((checked, index) => ({
    checked,
    disabled: false,
    getAttribute: (name) => (name === 'data-proposal-action' ? String(index) : null),
  }));
  const apply = { disabled: false };
  const dismiss = { disabled: false };
  const block = {
    boxes,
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
  const block = makeBlock('c1', [true, false, true]);
  check('proposal_apply: a click on Apply is handled', proposalClick(block.apply), true);
  check('proposal_apply: Apply posts only the ticked indexes to the proposal route', calls, [{
    path: '/api/tasks/task-1/comments/c1/proposal',
    method: 'POST',
    body: { status: 'applied', applied: [0, 2] },
  }]);
  check('proposal_apply: both buttons are disabled while the request runs', [block.apply.disabled, block.dismiss.disabled], [true, true]);
  check('proposal_apply: a click on the locked Apply posts nothing', [proposalClick(block.apply), calls.length], [true, 1]);
  check('proposal_apply: a click on the locked Dismiss posts nothing', [proposalClick(block.dismiss), calls.length], [true, 1]);
  check('proposal_apply: the modal is not reloaded before the reply', refreshed, []);
  pending({ ok: true });
  await settle();
  check('proposal_apply: an applied proposal reloads the modal once', refreshed, ['task-1']);
  check('proposal_apply: an applied proposal marks the board dirty', modalDirty, true);
  check('proposal_apply: an applied proposal shows no toast', toasts, []);

  makeBlock('c2', [false, false]);
  applyProposal('c2');
  check('proposal_apply: nothing ticked posts an empty list', calls[1].body, { status: 'applied', applied: [] });
  pending({ ok: true });
  await settle();

  const refused = makeBlock('c3', [true]);
  applyProposal('c3');
  pending(refusal('The proposal was already settled.'));
  await settle();
  check('proposal_apply: a refusal shows the server message', toasts, ['The proposal was already settled.']);
  check('proposal_apply: a refusal unlocks the buttons', [refused.apply.disabled, refused.dismiss.disabled], [false, false]);
  check('proposal_apply: a refusal reloads the modal', refreshed.length, 3);
  check('proposal_apply: every press made one request', calls.length, 3);

  check('proposal_apply: a click elsewhere is not handled', proposalClick({ closest: () => null }), false);
  check('proposal_apply: an unknown comment posts nothing', [await applyProposal('missing'), calls.length], [false, 3]);
  check('proposal_apply: the page never calls the move, comment or subtask routes', calls.every((call) => call.path.endsWith('/proposal')), true);
  check('proposal_apply: the click handler tries the proposal buttons', src.includes('if (proposalClick(e.target)) return;'), true);

  finish();
})();

const src = require('fs').readFileSync(process.argv[2], 'utf8');
const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const calls = [];
const toasts = [];
let refreshes = 0;
let reply = { ok: true };
let failure = null;
let taskId = 'task-1';
let modalTab = 'comments';
const box = { value: '', focused: 0, focus() { this.focused += 1; } };
const document = { getElementById: (id) => (id === 'modal-chat-input' ? box : null) };
const modalTaskId = () => taskId;
const errorMessage = (text) => JSON.parse(text).message;
const refusal = (message) => ({ ok: false, text: () => Promise.resolve(JSON.stringify({ message })) });
const toast = (message) => { toasts.push(message); };
const refreshModal = () => { refreshes += 1; return Promise.resolve(); };
const api = (path, method, body) => {
  calls.push({ path, method, body });
  return failure ? Promise.reject(failure) : Promise.resolve(reply);
};

const { addChatMessage, onChatKeydown } = eval(
  '(() => {' + slice('  const addChatMessage =', '  function hasFiles(') +
  'return { addChatMessage, onChatKeydown };})()');

(async () => {
  box.value = '  What blocks this card?  ';
  check('chat_send: a message is sent', await addChatMessage(), true);
  check('chat_send: it posts a comment of kind chat with the trimmed text', calls, [{
    path: '/api/tasks/task-1/comments',
    method: 'POST',
    body: { body: 'What blocks this card?', kind: 'chat' },
  }]);
  check('chat_send: the box is cleared', box.value, '');
  check('chat_send: the modal redraws on the Chat tab', [refreshes, modalTab], [1, 'chat']);

  box.value = '   ';
  check('chat_send: an empty box sends nothing', [await addChatMessage(), calls.length, box.focused], [false, 1, 1]);

  box.value = 'keep me';
  reply = refusal('Only the admin may chat.');
  check('chat_send: a refused send reports failure', await addChatMessage(), false);
  check('chat_send: a refused send toasts the reason', toasts, ['Only the admin may chat.']);
  check('chat_send: a refused send keeps the typed text', [box.value, refreshes], ['keep me', 1]);

  failure = new Error('offline');
  check('chat_send: a failed request reports failure', await addChatMessage(), false);
  check('chat_send: a failed request toasts and keeps the text', [toasts[1], box.value], ['offline', 'keep me']);
  failure = null;

  taskId = null;
  check('chat_send: no open card sends nothing', [await addChatMessage(), calls.length], [false, 3]);
  taskId = 'task-1';

  reply = { ok: true };
  let prevented = 0;
  const key = (extra) => Object.assign({ key: 'Enter', shiftKey: false, isComposing: false, keyCode: 13, preventDefault: () => { prevented += 1; } }, extra);
  onChatKeydown(key({ shiftKey: true }));
  onChatKeydown(key({ key: 'a' }));
  onChatKeydown(key({ isComposing: true }));
  check('chat_send: Shift+Enter, other keys and composition send nothing', [calls.length, prevented], [3, 0]);
  onChatKeydown(key());
  check('chat_send: Enter sends the message', [calls.length, prevented], [4, 1]);

  check('chat_send: the chat box sends on Enter once wired', src.includes("chatInput.addEventListener('keydown', onChatKeydown);"), true);

  finish();
})();

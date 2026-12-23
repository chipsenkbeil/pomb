const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const helpers = slice('  function drained(res)', '  var toastTimer');
const refusal = slice('  function refusalMessage', '  function reloadWithRefusal');

const toasts = [];
const toast = (title, message) => { toasts.push([title, message]); };
eval(helpers + refusal);

const once = (text) => {
  let used = false;
  return {
    ok: false,
    text: () => {
      if (used) return Promise.reject(new TypeError('body stream already read'));
      used = true;
      return Promise.resolve(text);
    },
  };
};

(async () => {
  const plain = await drained(once('column WIP limit reached (3/3)'));
  const result = await toastRefusal(plain, 'Could not move task.');
  check('a drained plain-text refusal shows its message in a toast', toasts[0], ['Could not move task.', 'column WIP limit reached (3/3)']);
  check('the drained refusal resolves null', result, null);

  const json = await drained(once('{"code":"stale_fence","message":"a fence is held"}'));
  await toastRefusal(json, 'Could not move task.');
  check('a drained JSON refusal shows its message field', toasts[1], ['Could not move task.', 'a fence is held']);

  await toastRefusal(once('plain and fresh'), 'Could not copy task.');
  check('a refusal that was never drained is read once', toasts[2], ['Could not copy task.', 'plain and fresh']);
  finish();
})();

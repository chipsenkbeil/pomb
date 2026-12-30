const { slice } = require('./support/slice.js');

const events = [];
let header = null;
let reply = null;
const api = (url, method, body) => {
  events.push(['api', url, method, body]);
  return reply();
};
const toast = (text, detail) => { events.push(['toast', text, detail]); };
const cssEscape = (value) => value;
const document = { querySelector: () => header };
const window = { location: { reload: () => { events.push(['reload']); } } };
eval(slice('  function drained(', '\n  var toastTimer'));
eval(slice('  function refusalMessage(', '\n  function reloadWithRefusal'));
eval(slice('  // swap a column header or a lane label', '\n  // clamp a fixed-position popup'));
eval(slice('    function toggleColumnWatched(', '\n    // flip a column'));

const { check, finish } = require('./support/check.js');
const answer = (ok) => () => Promise.resolve({ ok, text: () => Promise.resolve('') });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const bareHeader = (watched) => ({ dataset: { watched }, children: [], querySelector: () => null });
const run = async (hdr, replyFn) => {
  events.length = 0;
  header = hdr;
  reply = replyFn;
  toggleColumnWatched('col/1');
  await settle();
  return events.map((e) => e[0] === 'api' ? e.slice(1) : e);
};
const url = '/api/columns/col%2F1';

(async () => {
  check('column_watch_sends watched true on an unwatched column',
    await run(bareHeader('0'), answer(true)),
    [[url, 'PATCH', { watched: true }]]);
  check('column_watch_sends watched true when the header is missing',
    await run(null, answer(true)),
    [[url, 'PATCH', { watched: true }]]);
  check('column_watch_sends watched false on a watched column',
    await run(bareHeader('1'), answer(true)),
    [[url, 'PATCH', { watched: false }]]);

  check('column_watch_failure toasts the reason and skips the reload on a not-ok watch',
    await run(bareHeader('0'), () => Promise.resolve({ ok: false, text: () => Promise.resolve(JSON.stringify({ message: 'Column is locked' })) })),
    [[url, 'PATCH', { watched: true }], ['toast', 'Could not update the column.', 'Column is locked']]);
  check('column_watch_failure toasts and skips the reload on a rejected watch',
    await run(bareHeader('0'), () => Promise.reject(new Error('offline'))),
    [[url, 'PATCH', { watched: true }], ['toast', 'Could not update the column.', undefined]]);

  finish();
})();

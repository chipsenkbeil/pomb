const { slice } = require('./support/slice.js');

const events = [];
let header = null;
let reply = null;
const api = (url, method, body) => {
  events.push(['api', url, method, body]);
  return reply();
};
const toast = (text) => { events.push(['toast', text]); };
const document = { querySelector: () => header };
const window = { location: { reload: () => { events.push(['reload']); } } };
eval(slice('    function patchColumn(', '\n    // "Show details"'));

const { check, finish } = require('./support/check.js');
const answer = (ok) => () => Promise.resolve({ ok, text: () => { events.push(['drain']); return Promise.resolve(''); } });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const run = async (toggle, hdr, replyFn) => {
  events.length = 0;
  header = hdr;
  reply = replyFn;
  toggle('col/1');
  await settle();
  return events.map((e) => e[0] === 'api' ? e.slice(1) : e);
};
const url = '/api/columns/col%2F1';

(async () => {
  check('column_watch_sends watched true on an unwatched column',
    await run(toggleColumnWatched, { dataset: { watched: '0' } }, answer(true)),
    [[url, 'PATCH', { watched: true }], ['drain'], ['reload']]);
  check('column_watch_sends watched true when the header is missing',
    await run(toggleColumnWatched, null, answer(true)),
    [[url, 'PATCH', { watched: true }], ['drain'], ['reload']]);
  check('column_watch_sends watched false on a watched column',
    await run(toggleColumnWatched, { dataset: { watched: '1' } }, answer(true)),
    [[url, 'PATCH', { watched: false }], ['drain'], ['reload']]);

  check('column_collapse_sends collapsed true on an open column',
    await run(toggleColumnCollapsed, { dataset: { collapsed: '0' } }, answer(true)),
    [[url, 'PATCH', { collapsed: true }], ['drain'], ['reload']]);
  check('column_collapse_sends collapsed true when the header is missing',
    await run(toggleColumnCollapsed, null, answer(true)),
    [[url, 'PATCH', { collapsed: true }], ['drain'], ['reload']]);
  check('column_collapse_sends collapsed false on a collapsed column',
    await run(toggleColumnCollapsed, { dataset: { collapsed: '1' } }, answer(true)),
    [[url, 'PATCH', { collapsed: false }], ['drain'], ['reload']]);

  const failed = ['toast', 'Could not update the column.'];
  const rejected = () => Promise.reject(new Error('offline'));
  check('column_patch_failure toasts and skips the reload on a not-ok watch',
    await run(toggleColumnWatched, { dataset: { watched: '0' } }, answer(false)),
    [[url, 'PATCH', { watched: true }], ['drain'], failed]);
  check('column_patch_failure toasts and skips the reload on a not-ok collapse',
    await run(toggleColumnCollapsed, { dataset: { collapsed: '0' } }, answer(false)),
    [[url, 'PATCH', { collapsed: true }], ['drain'], failed]);
  check('column_patch_failure toasts and skips the reload on a rejected watch',
    await run(toggleColumnWatched, { dataset: { watched: '0' } }, rejected),
    [[url, 'PATCH', { watched: true }], failed]);
  check('column_patch_failure toasts and skips the reload on a rejected collapse',
    await run(toggleColumnCollapsed, { dataset: { collapsed: '0' } }, rejected),
    [[url, 'PATCH', { collapsed: true }], failed]);

  finish();
})();

const { slice } = require('./support/slice.js');
const { requestProgress, trackedFetch } = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');

const timers = [];
const settles = [];
const body = [];
const element = () => ({ attrs: {}, hidden: false, setAttribute(key, value) { this.attrs[key] = value; } });
let made = null;
const document = {
  body: { appendChild: (node) => body.push(node) },
  getElementById: (id) => (made && made.id === id ? made : null),
  createElement: () => { made = element(); return made; },
};
const window = {
  fetch: (url) => new Promise((resolve) => { settles.push({ url, resolve }); }),
  setTimeout: (run, ms) => { timers.push({ run, ms }); return timers.length; },
  clearTimeout: (handle) => { timers[handle - 1] = null; },
};
eval(slice('  const PAGE_PROGRESS_DELAY_MS', '  if (window.htmx)'));

const barHidden = () => (made ? made.hidden : true);
const fire = () => { timers.splice(0).forEach((timer) => { if (timer) timer.run(); }); };

(async () => {
  const quick = window.fetch('/api/tasks/t1/modal');
  settles[0].resolve('ok');
  await quick;
  fire();
  check('a quick request never creates the bar', [made, body.length], [null, 0]);

  const slow = window.fetch('/api/tasks/t2/modal');
  fire();
  check('a slow request shows the bar', [barHidden(), made.id, made.attrs.role], [false, 'page-progress', 'progressbar']);
  settles[1].resolve('ok');
  await slow;
  check('the bar hides when the slow request settles', barHidden(), true);

  const live = window.fetch('/api/boards/b1/events/wait?timeout=25');
  fire();
  check('the live event wait never shows the bar', barHidden(), true);
  check('the live event wait reaches the real fetch', settles[2].url, '/api/boards/b1/events/wait?timeout=25');
  settles[2].resolve('events');
  await live;
  finish();
})();

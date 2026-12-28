const { isBackgroundRequest, requestProgress, trackedFetch, uploadProgressText } = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');

const clock = () => {
  const timers = new Map();
  let next = 1;
  return {
    set: (run, ms) => { timers.set(next, { run, ms }); return next++; },
    clear: (id) => { timers.delete(id); },
    pending: () => timers.size,
    delay: () => [...timers.values()].map((timer) => timer.ms),
    fire: () => { [...timers.entries()].forEach(([id, timer]) => { timers.delete(id); timer.run(); }); },
  };
};

const tracker = () => {
  const timers = clock();
  const shown = [];
  return { timers, shown, progress: requestProgress(300, timers, (on) => shown.push(on)) };
};

(async () => {
  const quick = tracker();
  quick.progress.begin();
  check('a request that settles before the delay never shows the bar', [quick.shown, quick.timers.pending()], [[], 1]);
  quick.progress.end();
  quick.timers.fire();
  check('a quick request leaves no timer and no bar', [quick.shown, quick.timers.pending()], [[], 0]);

  const slow = tracker();
  slow.progress.begin();
  check('the bar waits the delay', slow.timers.delay(), [300]);
  slow.timers.fire();
  check('a request past the delay shows the bar', slow.shown, [true]);
  slow.progress.end();
  check('the bar hides when the request settles', slow.shown, [true, false]);

  const overlap = tracker();
  overlap.progress.begin();
  overlap.progress.begin();
  overlap.timers.fire();
  overlap.progress.end();
  check('the bar stays while one request is in flight', overlap.shown, [true]);
  overlap.progress.end();
  check('the bar hides after the last request', overlap.shown, [true, false]);

  const extra = tracker();
  extra.progress.end();
  extra.progress.begin();
  extra.progress.end();
  check('an unmatched end is ignored', [extra.shown, extra.timers.pending()], [[], 0]);

  const again = tracker();
  again.progress.begin();
  again.timers.fire();
  again.progress.end();
  again.progress.begin();
  check('a later slow request arms the delay again', [again.shown, again.timers.pending()], [[true, false], 1]);

  check('the board live wait is background', isBackgroundRequest('/api/boards/b1/events/wait?timeout=25&after=3'), true);
  check('the timer poll is background', isBackgroundRequest('/api/timer/status'), true);
  check('an absolute live wait url is background', isBackgroundRequest('https://pomb.example/api/boards/b1/events/wait?timeout=25'), true);
  check('a card request is not background', isBackgroundRequest('/api/tasks/t1/modal'), false);
  check('a similar timer path is not background', isBackgroundRequest('/api/timer/statuses'), false);
  check('a board events list is not background', isBackgroundRequest('/api/boards/b1/events'), false);

  const calls = [];
  let settle = null;
  const real = (input, init) => { calls.push([input, init]); return new Promise((resolve, reject) => { settle = { resolve, reject }; }); };
  const fetched = tracker();
  const tracked = trackedFetch(() => real, fetched.progress);

  const live = tracked('/api/boards/b1/events/wait?timeout=25', { signal: 'abort' });
  fetched.timers.fire();
  check('a background request never shows the bar', [fetched.shown, fetched.timers.pending()], [[], 0]);
  check('a background request passes its arguments through', calls[0], ['/api/boards/b1/events/wait?timeout=25', { signal: 'abort' }]);
  settle.resolve('live');
  check('a background request returns the real promise', await live, 'live');

  const card = tracked('/api/tasks/t1/modal');
  fetched.timers.fire();
  check('a user request past the delay shows the bar', fetched.shown, [true]);
  settle.resolve('card');
  check('a user request returns the real response', await card, 'card');
  check('the bar hides once the response arrives', fetched.shown, [true, false]);

  const failing = tracked({ url: 'https://pomb.example/api/tasks' });
  fetched.timers.fire();
  settle.reject(new Error('offline'));
  let message = '';
  try { await failing; } catch (error) { message = error.message; }
  check('a failed request still reaches the caller', message, 'offline');
  check('a failed request hides the bar', fetched.shown, [true, false, true, false]);

  check('upload text shows the name and whole percent', uploadProgressText('a.png', 0.426), 'a.png 43%');
  check('upload text clamps above the total', uploadProgressText('a.png', 1.5), 'a.png 100%');
  check('upload text clamps below zero', uploadProgressText('a.png', -1), 'a.png 0%');
  finish();
})();

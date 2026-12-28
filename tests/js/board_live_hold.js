const { check, finish } = require('./support/check.js');
const { slice, block } = require('./support/slice.js');

const settle = () => new Promise((resolve) => setImmediate(resolve));
const deferred = () => {
  const out = {};
  out.promise = new Promise((resolve, reject) => {
    out.resolve = resolve;
    out.reject = reject;
  });
  return out;
};

const makeClock = () => {
  const clock = { now: 0, timers: [], next: 1 };
  const add = (run, ms, every) => {
    const id = clock.next++;
    clock.timers.push({ id, run, at: clock.now + ms, every });
    return id;
  };
  const drop = (id) => {
    clock.timers = clock.timers.filter((t) => t.id !== id);
  };
  clock.setTimeout = (run, ms) => add(run, ms, 0);
  clock.setInterval = (run, ms) => add(run, ms, ms);
  clock.clearTimeout = drop;
  clock.clearInterval = drop;
  clock.advance = (ms) => {
    const end = clock.now + ms;
    for (;;) {
      const due = clock.timers.filter((t) => t.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!due) break;
      clock.now = due.at;
      if (due.every) due.at += due.every;
      else drop(due.id);
      due.run();
    }
    clock.now = end;
  };
  return clock;
};

const constants = slice('  const BOARD_LIVE_WAIT_SECS', '  const BoardLive = {');
const liveSrc = block('  const BoardLive = {', '\n  };\n');
const createSrc = block('  function createEpicThen(name, link) {');
const addSrc = block('  function addToEpic(taskId, epicId, hasParent, refresh) {');

const makeWorld = () => {
  const world = {
    clock: makeClock(),
    reloads: 0,
    modal: false,
    toasts: [],
    refreshed: [],
    loads: 0,
    post: deferred(),
    link: deferred(),
  };
  const window = {
    setTimeout: (...args) => world.clock.setTimeout(...args),
    clearTimeout: (id) => world.clock.clearTimeout(id),
    setInterval: (...args) => world.clock.setInterval(...args),
    clearInterval: (id) => world.clock.clearInterval(id),
    location: { reload: () => { world.reloads += 1; } },
  };
  const document = { querySelector: () => (world.modal ? {} : null) };
  const stubs = {
    window,
    document,
    dragging: false,
    postEpic: () => world.post.promise,
    epicLinkCall: () => world.link.promise,
    linkFailure: (err) => err.message,
    toast: (message) => { world.toasts.push(message); },
    BoardChrome: { loadEpics: () => { world.loads += 1; } },
  };
  const body = constants + liveSrc + '\n' + createSrc + addSrc + '\nreturn { BoardLive, createEpicThen, addToEpic };';
  const made = new Function(...Object.keys(stubs), body)(...Object.values(stubs));
  Object.assign(world, made);
  world.createWithLink = () => world.createEpicThen('Fresh', (epicId) => {
    world.addToEpic('c1', epicId, false, () => { world.refreshed.push('c1'); });
  });
  return world;
};

const run = async () => {
  let world = makeWorld();
  const limit = Number(/BOARD_LIVE_HOLD_LIMIT_MS = (\d+)/.exec(constants)[1]);
  const poll = Number(/BOARD_LIVE_IDLE_POLL_MS = (\d+)/.exec(constants)[1]);

  world.createWithLink();
  world.BoardLive.reloadWhenIdle();
  check('a reload planned while the epic POST is open waits', world.reloads, 0);
  world.post.resolve({ id: 'n1' });
  await settle();
  check('a reload planned across the POST still waits while the link request is open', [world.reloads, world.loads], [0, 1]);
  world.link.resolve({});
  await settle();
  check('the link answer fires the planned reload at once, with no timer advanced', [world.reloads, world.clock.now, world.refreshed], [1, 0, ['c1']]);
  check('the last release leaves no hold', world.BoardLive.holds, 0);

  world = makeWorld();
  world.createWithLink();
  world.BoardLive.reloadWhenIdle();
  world.post.resolve(null);
  await settle();
  check('a POST that gives no task fires the planned reload at once', [world.reloads, world.clock.now, world.BoardLive.holds], [1, 0, 0]);

  world = makeWorld();
  world.createWithLink();
  world.BoardLive.reloadWhenIdle();
  world.post.resolve({ id: 'n1' });
  await settle();
  world.link.reject(new Error('the link failed'));
  await settle();
  check('a failed link toasts and fires the planned reload at once', [world.toasts, world.reloads, world.clock.now], [['the link failed'], 1, 0]);

  world = makeWorld();
  world.createWithLink();
  world.BoardLive.reloadWhenIdle();
  world.clock.advance(limit - 1);
  check('a chain that never answers still holds just before the limit', [world.reloads, world.BoardLive.holds], [0, 1]);
  world.clock.advance(1);
  check('a chain that never answers stops holding at the limit and the reload fires', [world.reloads, world.BoardLive.holds], [1, 0]);
  world.post.resolve({ id: 'n1' });
  await settle();
  check('a late answer after the limit fires no second reload from the hold', world.reloads, 1);

  world = makeWorld();
  world.BoardLive.reloadWhenIdle();
  check('with no hold open a planned reload fires at once', world.reloads, 1);

  world = makeWorld();
  world.modal = true;
  world.BoardLive.reloadWhenIdle();
  world.clock.advance(poll * 3);
  check('an open modal still holds the reload', world.reloads, 0);
  world.modal = false;
  world.clock.advance(poll);
  check('a closed modal lets the reload fire on the next idle poll', world.reloads, 1);

  world = makeWorld();
  const first = world.BoardLive.hold();
  const second = world.BoardLive.hold();
  world.BoardLive.reloadWhenIdle();
  first();
  first();
  check('releasing one hold twice leaves the other holding', [world.BoardLive.holds, world.BoardLive.busy(), world.reloads], [1, true, 0]);
  second();
  check('releasing the last hold fires the planned reload at once', [world.BoardLive.holds, world.reloads, world.clock.now], [0, 1, 0]);

  world = makeWorld();
  world.modal = true;
  const held = world.BoardLive.hold();
  world.BoardLive.reloadWhenIdle();
  held();
  check('releasing the last hold keeps an open modal waiting', world.reloads, 0);

  finish();
};

run();

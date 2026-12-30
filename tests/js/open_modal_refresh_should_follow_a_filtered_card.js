const { boardEventPlan } = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');
const { slice } = require('./support/slice.js');
const { makeModalPage, loadModalRefresh, loadBoardLiveApply, settle } = require('./support/modal_page.js');

const screen = (panel) => ({ task: 't1', panel, fields: [{ id: 'modal-comment-input', value: '' }] });

const runLoop = async (events, cardColumns) => {
  const applied = [];
  const body = 'return ({' + slice('    loop(token)', '    apply(plan') + '});';
  const live = new Function('fetch', 'window', 'boardEventPlan', 'BOARD_LIVE_RETRY_MS', 'BOARD_LIVE_MAX_RETRY_MS', body)(
    () => Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve({ events, cursor: 'c2' }) }),
    { setTimeout: () => {} },
    boardEventPlan,
    1000,
    60000,
  );
  const token = { signal: {} };
  Object.assign(live, {
    abort: token,
    cursor: 'c1',
    delay: 1000,
    url: () => '/events',
    cardColumns: () => cardColumns,
    apply(plan, raw) {
      applied.push({ plan, raw });
      live.abort = null;
    },
  });
  live.loop(token);
  await settle();
  return applied;
};

const run = async () => {
  const page = makeModalPage();
  const modal = loadModalRefresh(page);
  const board = loadBoardLiveApply(modal);
  page.show(screen('Comments: 1 first note'));
  page.replies.t1 = screen('Comments: 2 first note, Pomb AI reply');
  const onPage = { t2: 'c2' };
  const events = [{ kind: 'comment_added', task_id: 't1', column_id: 'c1' }];

  const plan = boardEventPlan(events, onPage);
  check('the plan drops a card the filter hides', plan, { refresh: [], reload: false, insert: [], move: [], remove: [] });

  board.live.apply(plan, events);
  await settle();
  check('the hidden open card still fetches its modal once', page.fetched, ['/api/tasks/t1/modal']);
  check('the hidden open card redraws its panel', page.panel, 'Comments: 2 first note, Pomb AI reply');
  check('no board card is refreshed for it', board.boardRefreshes, []);

  page.fetched.length = 0;
  const twice = [{ kind: 'comment_added', task_id: 't1', column_id: 'c1' }, { kind: 'task_updated', task_id: 't1', column_id: 'c1' }];
  board.live.apply(boardEventPlan(twice, onPage), twice);
  await settle();
  check('two events for the open card fetch once', page.fetched, ['/api/tasks/t1/modal']);

  page.fetched.length = 0;
  page.replies.t1 = screen('Comments: 3 first note, Pomb AI reply, second reply');
  board.dragging = true;
  board.live.apply(plan, events);
  await settle();
  check('a drag in progress holds the refresh back', page.fetched, []);
  check('the held apply is rescheduled once', board.timers.length, 1);
  board.dragging = false;
  board.timers[0]();
  await settle();
  check('the rescheduled apply still refreshes the open card', page.fetched, ['/api/tasks/t1/modal']);
  check('the rescheduled apply redraws the panel', page.panel, 'Comments: 3 first note, Pomb AI reply, second reply');

  page.fetched.length = 0;
  const reloading = [{ kind: 'task_added', task_id: 't9', column_id: 'c1' }, { kind: 'comment_added', task_id: 't1', column_id: 'c1' }];
  board.live.apply({ ...boardEventPlan(reloading, onPage), reload: true }, reloading);
  await settle();
  check('a batch that reloads the board leaves the reload to the page', [board.reloaded, page.fetched], [true, []]);

  const held = page.holdReplies();
  page.replies.t1 = screen('Comments: 4 older reply');
  const older = modal.refreshOpenModal('t1');
  page.gate = undefined;
  page.replies.t1 = screen('Comments: 5 newer reply');
  const newer = modal.refreshOpenModal('t1');
  await newer;
  held.release();
  await older;
  check('an older reply that lands last does not overwrite the newer one', page.panel, 'Comments: 5 newer reply');

  const looped = await runLoop(events, onPage);
  check('the live loop applies the plan with the raw events beside it', looped, [{ plan, raw: events }]);

  check('apply hands the raw events to refreshOpenModal', slice('    apply(plan, events = [])', '    busy()').includes('refreshOpenModal(open)'), true);

  finish();
};

run();

const fs = require('fs');
const src = fs.readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const driver = require('./support/report_page_driver.js');
const { block, fn } = prelude.extractors(src);
const { LocalTime, ReportChart, ReportFile, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use(prelude.accountPrefs(1));
eval(fn('  function daysIntoWeek(d) {'));
eval(fn('  function refusalMessage(res) {'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
const pageSource = block('  var MonteCarloPage = (function () {');

const { check, finish } = require('./support/check.js');
const { reply, flush, createWorld, queryOf } = driver;

const SELECTS = ['mc-period', 'mc-target-column', 'mc-color', 'mc-label',
  'mc-count-column', 'mc-count-color', 'mc-count-label'];

const board = {
  columns: [{ id: 'todo', name: 'To do' }, { id: 'done', name: 'Done' }],
  users: [{ id: 'u1', username: 'ann' }],
  colors: [{ id: 'red', label: 'Red', value: '#f00' }],
  tasks: [
    { id: 'g', column_id: 'todo', color_id: 'red', labels: ['bug'] },
    { id: 'e', kind: 'epic', column_id: 'todo', labels: ['only-epic'] },
  ],
};

const reportFor = (query) => {
  const tasks = query.tasks;
  const count = tasks === 'board' ? 1 : Number(tasks);
  return {
    board_tasks: 7, matched: 7, board_count: 1, total: 6, basis: { from: '2026-10-01', counts: [0, 1, 1, 1, 1, 1, 1] },
    forecast: tasks === undefined ? null : {
      tasks: count, start: query.start || '2026-11-15', runs: 10000, seed: 0,
      percentiles: [95, 85, 70, 50].map((probability) => ({ probability, date: '2026-12-0' + (probability / 20 | 0) })),
      histogram: { first: '2026-12-01', buckets: [1, 2, 3, 4] },
    },
  };
};

const setup = () => {
  const world = createWorld({ data: board, selects: SELECTS });
  world.document.addEventListener = () => {};
  const held = { on: false, release: null };
  const gate = { deliver: null };
  world.exportData = () => new Promise((resolve) => {
    gate.deliver = () => resolve(reply(200, board));
  });
  world.report = (signal, url) => {
    const query = queryOf(url);
    const answer = reply(200, reportFor(query));
    if (held.on && 'tasks' in query) {
      return new Promise((resolve) => {
        held.release = () => resolve(answer);
      });
    }
    return Promise.resolve(answer);
  };
  ['30', '60', '90', '6m', '12m', 'custom'].forEach((value) => world.element('mc-period').options.push({ value, text: value }));
  world.element('mc-period').value = '30';
  SELECTS.filter((id) => id !== 'mc-period' && id !== 'mc-target-column')
    .forEach((id) => world.element(id).options.push({ value: '', text: 'Any' }));
  world.element('mc-count-mode-fixed').checked = true;
  world.element('mc-custom').hidden = true;
  world.element('mc-more-wrap').hidden = true;
  world.install();
  eval(pageSource + '\nMonteCarloPage;').init('b1', 'done');
  return {
    held,
    deliver: () => gate.deliver(),
    config: () => world.tools,
    el: world.element,
    runs: () => world.queries().filter((query) => 'tasks' in query).length,
    lastQuery: world.lastQuery,
  };
};

const saved = {
  period: '90', from: '2026-01-01', to: '2026-02-01', target: 'done', color: 'red', label: 'bug',
  start: '2026-12-01', mode: 'board', count: '7', countColumn: 'todo', countColor: 'red', countLabel: 'bug',
};
const legacy = Object.assign({ user: 'u1', countUser: 'u1' }, saved);

(async () => {
  const a = setup();
  a.deliver();
  await flush();
  check('report_breakdown_should_leave_epics_out: the Monte Carlo label lists hold no label only an epic holds',
    [a.el('mc-label').options.map((o) => o.value), a.el('mc-count-label').options.map((o) => o.value)],
    [['', 'bug'], ['', 'bug']]);
  a.config().applyFilters(saved);
  await flush();
  const got = a.config().getFilters();
  check('bookmark restores the form: values round trip', got, saved);
  check('bookmark restores the form: custom row stays hidden for a preset period', a.el('mc-custom').hidden, true);
  check('bookmark restores the form: the board count mode is checked', [a.el('mc-count-mode-board').checked, a.el('mc-count-mode-fixed').checked], [true, false]);
  check('bookmark restores the form: the start date turns into a date input', a.el('mc-start-date').type, 'date');
  check('bookmark restores the form: a basis filter opens the more options', [a.el('mc-more').checked, a.el('mc-more-wrap').hidden], [true, false]);
  check('bookmark restores the form: the forecast runs once', a.runs(), 1);
  check('bookmark restores the form: the forecast is shown', /Forecast to complete 1 task/.test(a.el('mc-headline').textContent), true);
  check('bookmark restores the form: the server is asked for the forecast', a.lastQuery(), {
    period: '90', target: 'done', color: 'red', label: 'bug', count_column: 'todo',
    count_color: 'red', count_label: 'bug', start: '2026-12-01', tasks: 'board',
  });
  check('bookmark restores the form: the board count comes from the server', a.el('mc-count-current').textContent, 1);

  a.config().applyFilters({ period: 'custom', from: '2026-03-01', to: '2026-03-09', mode: 'fixed', count: '3', start: 'Today' });
  check('bookmark restores the form: a custom period shows the date row', [a.el('mc-custom').hidden, a.el('mc-from').value], [false, '2026-03-01']);
  check('bookmark restores the form: the fixed count is set', [a.el('mc-count-fixed').value, a.el('mc-task-count').textContent], ['3', '3']);
  check('bookmark restores the form: a text start date reads Today', [a.el('mc-start-date').type, a.el('mc-start-date').value], ['text', 'Today']);

  a.config().applyFilters({ target: 'gone', color: 'nobody', period: '60' });
  check('a value naming a missing option is skipped', [a.el('mc-target-column').value, a.el('mc-color').value, a.el('mc-period').value], ['done', 'red', '60']);

  const d = setup();
  d.deliver();
  await flush();
  d.config().applyFilters(legacy);
  await flush();
  check('a bookmark saved with user and countUser restores its other filters', d.config().getFilters(), saved);
  check('a bookmark saved with user and countUser runs a forecast that asks for neither', [d.runs(), d.lastQuery()], [1, {
    period: '90', target: 'done', color: 'red', label: 'bug', count_column: 'todo',
    count_color: 'red', count_label: 'bug', start: '2026-12-01', tasks: 'board',
  }]);

  const b = setup();
  b.config().applyFilters(saved);
  check('values applied before the data wait: nothing runs', [b.runs(), b.el('mc-period').value], [0, '30']);
  b.deliver();
  await flush();
  check('values applied before the data arrive are applied once it does', b.config().getFilters(), saved);
  check('values applied before the data arrive run the forecast once', b.runs(), 1);

  const c = setup();
  c.deliver();
  await flush();
  c.held.on = true;
  c.config().applyFilters({ mode: 'fixed', count: '3' });
  await flush();
  c.el('mc-target-column').fire('change');
  await flush();
  c.held.on = false;
  c.held.release();
  await flush();
  check('a forecast reply older than a filter change draws nothing', c.el('mc-headline').textContent, '');

  finish();
})();

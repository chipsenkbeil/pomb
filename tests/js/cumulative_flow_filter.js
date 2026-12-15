// The cumulative flow page's controls, the query it sends and how it shows a refusal. The math
// behind the bands is checked against server goldens.
// Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/cumulative_flow_filter.js static/app.js
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const { reply, hangingReply, flush, createWorld, controlIds, tipOf } = require('./support/report_page_driver.js');
const { block } = prelude.extractors(src);
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use(prelude.accountPrefs(1));

const boardData = {
  columns: [
    { id: 'todo', name: 'To-do', former_names: [], is_done: false },
    { id: 'done', name: 'Done', former_names: [], is_done: true },
  ],
  users: [{ id: 'u1', username: 'ana' }],
  colors: [{ id: 'red', label: 'Red' }],
  tasks: [{ id: 'a', column_id: 'todo', labels: ['x', 'y', 'a,b'] }],
};
const world = createWorld({ data: boardData });
world.install();
const filter = world.filter();
const chart = world.element('cumulative-flow-chart');
const legend = world.element('cumulative-flow-legend');
const status = world.element('cumulative-flow-status');
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
eval(block('  var ReportTools = (function () {'));
eval(block('  var CumulativeFlowPage = (function () {'));

const { check, finish } = require('./support/check.js');

const body = (over) => Object.assign({
  value_type: 'count', matched: 1, board_tasks: 1, days: ['2026-10-01', '2026-10-02'],
  bands: [{ key: 'todo', name: 'To-do', counts: [1, 2] }],
}, over);
const lastQuery = () => world.lastQuery();
const ticks = () => [...chart.innerHTML.matchAll(/class="chart-tick">([A-Z][a-z]{2} \d+)<\/text>/g)].map((m) => m[1]);

const main = async () => {
  world.report = reply(200, body());
  CumulativeFlowPage.init('b1');
  await flush();

  const html = filter.innerHTML;
  check('period choices', filter.select('period').texts,
    ['Last 7 days', 'Last 30 days', 'This month', 'Last month', 'Custom absolute', 'Custom relative']);
  check('value types', filter.select('valueType').texts, ['Task count', 'Time estimate', 'Points']);
  check('the pickers show for their period only',
    [...html.matchAll(/data-when="period" data-when-value="(\w+)"/g)].map((m) => m[1]), ['absolute', 'absolute', 'relative']);
  check('the panel lists the shared task controls after the period',
    controlIds(html), ['valueType', 'period', 'from', 'to', 'days', 'user', 'color', 'labels', 'labelMode']);

  check('a picker starts hidden', filter.pickers().map((p) => p.hidden), [true, true, true]);
  filter.pick('period', 'absolute');
  check('choosing its period shows the picker', filter.pickers().map((p) => p.hidden), [false, false, true]);
  filter.pick('period', '7');
  check('choosing another period hides it again', filter.pickers().map((p) => p.hidden), [true, true, true]);

  check('a load with no filter sends a preset period',
    [world.requests.length, lastQuery()], [2, { value_type: 'count', period: '30', label_mode: 'and' }]);
  check('no label sends no list', 'labels' in lastQuery(), false);

  filter.pick('valueType', 'estimate');
  filter.pick('period', '30');
  await filter.reload();
  check('a preset period and no filter', lastQuery(), { value_type: 'estimate', period: '30', label_mode: 'and' });
  filter.pick('period', 'absolute');
  filter.pick('from', '2026-10-01');
  filter.pick('to', '2026-10-10');
  await filter.reload();
  check('an absolute period sends its days', lastQuery(),
    { value_type: 'estimate', period: 'custom', from: '2026-10-01', to: '2026-10-10', label_mode: 'and' });
  filter.pick('period', 'relative');
  filter.pick('days', '10');
  await filter.reload();
  check('a relative period sends its number of days', lastQuery(), { value_type: 'estimate', period: '10', label_mode: 'and' });

  filter.pick('user', 'unassigned');
  await filter.reload();
  check('unassigned becomes none', lastQuery().user, 'none');
  filter.pick('user', 'u1');
  await filter.reload();
  check('a user is passed as it is', lastQuery().user, 'u1');
  filter.pick('color', 'red');
  await filter.reload();
  check('a color is passed as it is', lastQuery().color, 'red');
  filter.toggle('labels', 'x');
  filter.toggle('labels', 'a,b');
  filter.pick('labelMode', 'or');
  await filter.reload();
  check('labels go as a JSON array with their mode', [lastQuery().labels, lastQuery().label_mode], ['["a,b","x"]', 'or']);

  world.report = reply(200, body({ value_type: 'points', matched: 2, board_tasks: 3 }));
  await filter.reload();
  check('the report keeps its totals', status.textContent, '2 points across 1 columns on the last day of the period.');
  check('the report days are local dates', ticks(), ['Oct 1']);
  chart.point(688, 100);
  check('the last report day is a local date', tipOf(chart.tip().innerHTML).title, '2 October 12:00 AM');

  check('the loader asks for the report with the zone and its query',
    /^\/api\/boards\/b1\/reports\/cumulative-flow\?tz=.*&value_type=estimate&period=10&/.test(world.requests[world.requests.length - 1]), true);

  world.report = hangingReply;
  await filter.reload();
  const first = world.lastSignal();
  world.report = reply(200, body());
  await filter.reload();
  check('a newer request aborts the one in flight', first.aborted, true);
  check('an aborted request shows nothing', /Could not load/.test(status.textContent), false);

  world.report = reply(400);
  await filter.reload();
  check('a refusal shows the period message', [status.textContent, chart.innerHTML, legend.innerHTML],
    ['Pick a valid period of at most 3 years that starts on or before today.', '', '']);

  world.report = reply(500);
  await filter.reload();
  check('another failure is reported', status.textContent, 'Could not load the report: HTTP 500');

  world.report = reply(200, body());
  await filter.reload();
  check('an answer is drawn', [chart.innerHTML.includes('<svg'), legend.innerHTML.includes('To-do')], [true, true]);
};

main().then(finish, (err) => {
  console.log('FAIL ' + err.stack);
  process.exit(1);
});

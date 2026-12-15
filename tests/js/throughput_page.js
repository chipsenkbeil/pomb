const src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const driver = require('./support/report_page_driver.js');
const { block, fn } = prelude.extractors(src);
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use(prelude.accountPrefs(1));
eval(fn('  function daysIntoWeek(d) {'));
eval(fn('  function refusalMessage(res) {'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
const pageSource = block('  var ThroughputPage = (function () {') + '\nThroughputPage;';
const loadPage = () => eval(pageSource);

const { check, finish } = require('./support/check.js');
const { reply, flush, createWorld, ticks, tipOf, count } = driver;

const data = {
  columns: [{ id: 'todo', name: 'To do' }, { id: 'shipped', name: 'Shipped', is_done: true }],
  users: [{ id: 'u1', username: 'ann' }],
  colors: [],
  tasks: [],
};
const starts = ['2026-10-05', '2026-10-12', '2026-10-19'];
const report = (over) => Object.assign({
  starts, values: [1, 3, 2], value_type: 'count', group: 'week', matched: 6, board_tasks: 9,
}, over);

const open = async (body) => {
  const world = createWorld({ data });
  world.install();
  world.report = body;
  loadPage().init('b1');
  await flush();
  return world;
};
const reload = (world) => world.filter().reload();

(async () => {
  let world = await open(reply(200, report()));
  const chart = world.element('throughput-chart');
  check('the page mounts its report tools on the chart', [world.tools.report, world.tools.chartId], ['throughput', 'throughput-chart']);
  check('the first request carries the defaults', world.queries(), [
    { value_type: 'count', target: 'shipped', group: 'week', owner: '', period: '12w', label_mode: 'and' },
  ]);
  check('the report is asked of the board by its id',
    world.reportUrls()[0].startsWith('/api/boards/b1/reports/throughput?tz='), true);
  check('one dot per bucket', count(chart.innerHTML, /class="chart-dot"/g), 3);
  check('each bucket start is a tick', ticks(chart.innerHTML).slice(6), ['Oct 5', 'Oct 12', 'Oct 19']);
  check('the axis names the value type', />Task count<\/text>/.test(chart.innerHTML), true);
  check('the tooltip names the bucket and its value', tipOf(chart.hoverPoint(1, 3)),
    { title: '12 October 12:00 AM', rows: [{ label: 'Task count', value: '3 tasks' }] });
  check('a single task reads in the singular', tipOf(chart.hoverPoint(0, 3)).rows[0].value, '1 task');
  check('the status gives the total', world.element('throughput-status').textContent, '6 tasks reached the target column in the period.');
  check('the export rows start with the group and the value type', world.tools.rows(),
    [['Week starting', 'Task count'], ['2026-10-05', 1], ['2026-10-12', 3], ['2026-10-19', 2]]);
  check('the controls offer the groups', world.filter().select('group').options.map((o) => o.value),
    ['day', 'week', '2w', '3w', '4w', 'month']);
  check('the target defaults to the done column', world.filter().select('target').value, 'shipped');

  const filter = world.filter();
  filter.pick('valueType', 'estimate');
  filter.pick('target', 'todo');
  filter.pick('group', 'month');
  filter.pick('user', 'u:u1');
  filter.pick('period', 'absolute');
  filter.pick('from', '2026-09-01');
  filter.pick('to', '2026-09-30');
  world.report = reply(200, report({ value_type: 'estimate', values: [1.5, 0, 2], group: 'month' }));
  await reload(world);
  check('the picked controls go in the query', world.queries()[1], {
    value_type: 'estimate', target: 'todo', group: 'month', owner: 'u:u1', period: 'custom', from: '2026-09-01',
    to: '2026-09-30', label_mode: 'and',
  });
  check('the estimate axis follows the report', />Time estimate \(hours\)<\/text>/.test(chart.innerHTML), true);
  check('the export rows follow the group', world.tools.rows()[0], ['Month starting', 'Time estimate']);

  filter.pick('period', 'relative');
  filter.pick('days', '10');
  await reload(world);
  check('a relative period sends its days back', world.queries()[2].period, '10');

  world.report = reply(200, report({ board_tasks: 0 }));
  await reload(world);
  check('an empty board says so', world.element('throughput-status').textContent, 'No tasks on this board.');
  world.report = reply(200, report({ matched: 0 }));
  await reload(world);
  check('a filter that matches nothing says so', world.element('throughput-status').textContent, 'No tasks match the filter.');

  world.report = reply(400, { message: 'ignored' });
  await reload(world);
  check('a refusal clears the chart and says why', [chart.innerHTML, world.element('throughput-status').textContent,
    world.tools.rows()], ['', 'Pick a valid period of at most ' + ReportRange.MAX_YEARS + ' years that starts on or before today.', []]);

  world.report = reply(500, { message: 'boom' });
  await reload(world);
  check('a server failure says the report could not load', world.element('throughput-status').textContent,
    'Could not load the report: HTTP 500');

  world = createWorld({ data });
  world.install();
  world.exportData = reply(500);
  loadPage().init('b1');
  await flush();
  check('a failed board load says so', world.element('throughput-status').textContent, 'Could not load task data: HTTP 500');

  finish();
})();

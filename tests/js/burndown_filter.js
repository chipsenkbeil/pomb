// The burndown page driven through init: its controls, the query it sends, the chart it draws from
// the report and how it shows a refusal. The math behind the counts and the projection is checked
// against server goldens.
// Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/burndown_filter.js static/app.js
const fs = require('fs');
const path = require('path');
const src = fs.readFileSync(process.argv[2], 'utf8');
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
const pageSource = block('  var BurndownPage = (function () {');
const loadPage = () => eval(pageSource + '\nBurndownPage;');

const { check, finish } = require('./support/check.js');
const { reply, flush, createWorld, ticks, tipOf } = driver;

const day = (offset) => {
  const d = new Date();
  d.setDate(d.getDate() + offset);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate());
};

const data = {
  columns: [
    { id: 'todo', name: 'To-do', former_names: [], is_done: false },
    { id: 'doing', name: 'Doing', former_names: [], is_done: false },
    { id: 'done', name: 'Finished', former_names: [], is_done: true },
  ],
  users: [{ id: 'u1', username: 'ann' }],
  colors: [{ id: 'red', label: 'Red' }],
  tasks: [{ id: 't1', labels: ['x', 'a,b'] }],
};

const report = (over) => Object.assign({ value_type: 'count', matched: 3, board_tasks: 4,
  days: ['2026-10-01', '2026-10-02', '2026-10-03'], counts: [2, 3, 2], projection: [] }, over);

const open = async (body) => {
  const world = createWorld({ data });
  world.install();
  world.report = body === undefined ? reply(200, report()) : body;
  loadPage().init('b1');
  await flush();
  return world;
};

const chartOf = (world) => world.element('burndown-chart');
const statusOf = (world) => world.element('burndown-status').textContent;
const reload = (world) => world.filter().reload();

(async () => {
  let world = await open();
  const filter = world.filter();
  check('the page mounts its report tools on the chart', [world.tools.report, world.tools.chartId], ['burndown', 'burndown-chart']);
  check('the page loads the report once with its defaults', world.queries(), [{
    value_type: 'count', target: 'done', start: isoDate(day(-30)), basis: '30', label_mode: 'and',
  }]);
  check('the report is asked of the board by its id with the zone',
    world.reportUrls()[0].startsWith('/api/boards/b1/reports/burndown?tz='), true);
  check('the default target is the done column', filter.select('target').value, 'done');
  check('the done column is found by flag, not name', filter.select('target').options[2].text, 'Finished');
  check('from columns default to every column', filter.checked('from'), ['todo', 'doing', 'done']);
  check('value types offered', filter.select('valueType').options.map((o) => o.text), ['Task count', 'Time estimate', 'Points']);
  check('the default start date is 30 days ago', filter.input('start').value, isoDate(day(-30)));
  check('basis choices', filter.select('basis').options.map((o) => o.value), ['7', '14', '21', '30', '60', '90', '120']);
  check('the default basis is 30 days', filter.select('basis').value, '30');

  filter.pick('valueType', 'estimate');
  filter.pick('target', 'doing');
  filter.pick('start', '2026-10-01');
  filter.pick('basis', '14');
  await reload(world);
  check('every column and no filter', world.queries()[1], {
    value_type: 'estimate', target: 'doing', start: '2026-10-01', basis: '14', label_mode: 'and',
  });

  filter.toggle('from', 'doing');
  await reload(world);
  check('a subset of columns is listed by id', world.queries()[2].columns, 'todo,done');
  filter.clearAll('from');
  await reload(world);
  check('no column at all is sent as an empty list', world.queries()[3].columns, '');
  filter.selectAll('from');
  await reload(world);
  check('every column again leaves the list out', 'columns' in world.queries()[4], false);

  filter.pick('user', 'unassigned');
  await reload(world);
  check('unassigned becomes none', world.queries()[5].user, 'none');
  filter.pick('user', 'u1');
  await reload(world);
  check('a user is passed as it is', world.queries()[6].user, 'u1');
  filter.pick('user', '');
  filter.pick('color', 'red');
  await reload(world);
  check('a color is passed as it is', [world.queries()[7].color, 'user' in world.queries()[7]], ['red', false]);
  filter.pick('color', '');
  filter.toggle('labels', 'a,b');
  filter.toggle('labels', 'x');
  filter.pick('labelMode', 'or');
  await reload(world);
  check('labels go as a JSON array with their mode', [world.queries()[8].labels, world.queries()[8].label_mode],
    ['["a,b","x"]', 'or']);
  filter.toggle('labels', 'a,b');
  await reload(world);
  check('one label goes alone', world.queries()[9].labels, '["x"]');

  world = await open(reply(200, report({ projection: [1, 0], days: ['2026-10-01', '2026-10-02', '2026-10-03', '2026-10-04', '2026-10-05'] })));
  check('the report keeps its counts and the day each is for',
    world.tools.rows().map((r) => [r[0], r[1]]),
    [['Date', 'Task count'], ['2026-10-01', 2], ['2026-10-02', 3], ['2026-10-03', 2], ['2026-10-04', ''], ['2026-10-05', '']]);
  check('the report days are local dates', world.tools.rows().slice(1).map((r) => r[0]),
    ['2026-10-01', '2026-10-02', '2026-10-03', '2026-10-04', '2026-10-05']);
  check('the projection follows the actual counts in the export rows', world.tools.rows().slice(1).map((r) => r[2]), ['', '', '', 1, 0]);
  check('the projection is drawn as a polyline', /<polyline[^>]*class="chart-projection"/.test(chartOf(world).innerHTML), true);
  check('the projected end date is labelled', ticks(chartOf(world).innerHTML).slice(-1)[0], 'Oct 5');
  check('the stylesheet dashes the projection line',
    /\.chart-projection\s*\{[^}]*stroke-dasharray:\s*6 4/.test(fs.readFileSync(path.join(__dirname, '../../static/style.css'), 'utf8')), true);
  check('the status gives the latest count', statusOf(world), '2 tasks remaining.');

  world = await open();
  check('no projection draws no projection line', /chart-projection/.test(chartOf(world).innerHTML), false);
  check('the count axis label', />Task count<\/text>/.test(chartOf(world).innerHTML), true);
  check('the count tooltip says tasks', tipOf(chartOf(world).hoverPoint(1, 3)).rows[0].label, 'Tasks remaining');

  world = await open(reply(200, report({ value_type: 'estimate' })));
  check('estimate axis label', />Time estimate \(hours\)<\/text>/.test(chartOf(world).innerHTML), true);
  check('estimate tooltip says hours', tipOf(chartOf(world).hoverPoint(1, 3)).rows[0].label, 'Hours remaining');
  check('the estimate status says hours', statusOf(world), '2 hours remaining.');

  world = await open(reply(200, report({ value_type: 'points' })));
  check('points axis label', />Points<\/text>/.test(chartOf(world).innerHTML), true);
  check('points tooltip says points', tipOf(chartOf(world).hoverPoint(1, 3)).rows[0].label, 'Points remaining');
  check('the points status says points', statusOf(world), '2 points remaining.');

  world = await open(reply(200, report({ board_tasks: 0 })));
  check('an empty board says so', statusOf(world), 'No tasks on this board.');
  world = await open(reply(200, report({ matched: 0 })));
  check('a filter that matches nothing says so', statusOf(world), 'No tasks match the filter.');
  world = await open(reply(200, report({ counts: [1], days: ['2026-10-01'] })));
  check('one task left reads in the singular', statusOf(world), '1 task remaining.');

  world = await open();
  world.filter().pick('start', '2999-01-01');
  world.report = reply(400, { message: 'start must be on or before today' });
  await reload(world);
  check('a refusal shows the server message', statusOf(world), 'start must be on or before today');
  check('a refusal clears the chart', chartOf(world).innerHTML, '');
  check('the refused query carries the start', world.queries().slice(-1)[0].start, '2999-01-01');

  world = await open(reply(500, { message: 'boom' }));
  check('a server failure says the report could not load', statusOf(world), 'Could not load the report: HTTP 500');

  world = createWorld({ data });
  world.install();
  world.exportData = reply(500);
  loadPage().init('b1');
  await flush();
  check('a failed board load says so', statusOf(world), 'Could not load task data: HTTP 500');

  finish();
})();

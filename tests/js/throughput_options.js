// The throughput page's controls, the query it sends and its tooltips, driven through init. The
// buckets themselves are checked against server goldens.
// Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/throughput_options.js static/app.js
const { block } = require('./support/slice.js');
const { flush, reply, createWorld, controlIds, count, tipOf } = require('./support/report_page_driver.js');
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use({ hour12: true, weekStart: 1 });

const closeIife = '\n  })();';
const sources = [
  block('  function refusalMessage(', '\n  }\n'),
  block('  var ReportBreakdown = (function () {', closeIife),
  block('  var ReportFilter = (function () {', closeIife),
  block('  var ReportFetch = (function () {', closeIife),
  block('  var ThroughputPage = (function () {', closeIife),
];

const start = async (data, report) => {
  const world = createWorld({ data });
  world.report = reply(200, report);
  world.install();
  eval(sources.join('\n'));
  ThroughputPage.init('b1');
  await flush();
  return world;
};

const { check, finish } = require('./support/check.js');

const data = {
  columns: [{ id: 'todo', name: 'To do', is_done: false }, { id: 'done', name: 'Done', is_done: true }],
  users: [{ id: 'u1', username: 'ana' }],
  colors: [],
  tasks: [
    { id: 'a', labels: ['x'], owner: { holder: { kind: 'human', id: 'u1' } } },
    { id: 'b', owner: { holder: { kind: 'agent', token_id: null, name: 'builder' } } },
    { id: 'c', owner: null },
  ],
};
const starts = ['2026-09-07', '2026-09-21', '2026-10-05'];
const report = (type, values, extra) => Object.assign({
  value_type: type, group: '2w', target: 'done', board_tasks: 3, matched: 3, starts, values,
}, extra);

const controlChecks = async () => {
  const filter = (await start(data, report('count', [1, 2, 3]))).filter();
  check('the panel offers every option in order', controlIds(filter.innerHTML),
    ['valueType', 'target', 'period', 'from', 'to', 'days', 'user', 'color', 'labels', 'labelMode', 'group']);
  check('the days control reads Days back and stops at 1095',
    [filter.input('days').label, filter.input('days').max], ['Days back', '1095']);
  check('target defaults to the done column', filter.select('target').value, 'done');
  check('period options', filter.select('period').values,
    ['12w', '24w', 'this-year', 'last-year', 'absolute', 'relative']);
  check('user options hold the owners', filter.select('user').values, ['', 'unassigned', 'u:u1', 'a:builder']);
  check('group options', filter.select('group').texts, ['Day', 'Week', '2 weeks', '3 weeks', '4 weeks', 'Month']);
};

const queryAfter = async (change) => {
  const world = await start(data, report('count', [1, 2, 3]));
  change(world.filter());
  await world.filter().reload();
  return world.lastQuery();
};

const requestChecks = async () => {
  const world = await start(data, report('count', [1, 2, 3]));
  check('the page asks the throughput report of the board', world.lastPath(), '/api/boards/b1/reports/throughput');
  const preset = (filter) => {
    filter.pick('valueType', 'estimate');
    filter.pick('group', '2w');
  };
  check('a preset period and no filter', await queryAfter(preset),
    { value_type: 'estimate', target: 'done', group: '2w', owner: '', period: '12w', label_mode: 'and' });
  const absolute = await queryAfter((filter) => {
    filter.pick('period', 'absolute');
    filter.pick('from', '2026-10-01');
    filter.pick('to', '2026-10-10');
  });
  check('an absolute period sends its days', [absolute.period, absolute.from, absolute.to], ['custom', '2026-10-01', '2026-10-10']);
  const relative = await queryAfter((filter) => {
    filter.pick('period', 'relative');
    filter.pick('days', '10');
  });
  check('a relative period sends its number of days', [relative.period, relative.from, relative.to], ['10', undefined, undefined]);
  const owners = [];
  for (const owner of ['u:u1', 'a:builder', 'unassigned']) {
    owners.push((await queryAfter((filter) => filter.pick('user', owner))).owner);
  }
  check('an owner goes through as chosen', owners, ['u:u1', 'a:builder', 'unassigned']);
  const labelled = await queryAfter((filter) => {
    filter.toggle('labels', 'x');
    filter.pick('labelMode', 'or');
  });
  check('labels go as a JSON array with their mode', [labelled.labels, labelled.label_mode], ['["x"]', 'or']);
};

const chartChecks = async () => {
  const estimate = await start(data, report('estimate', [6, 8, 1]));
  const host = estimate.element('throughput-chart');
  check('the report starts are local dates', [...host.innerHTML.matchAll(/class="chart-tick">([A-Z][a-z]{2} \d+)</g)].map((m) => m[1]),
    ['Sep 7', 'Sep 21', 'Oct 5']);
  check('the report plots one dot per start', count(host.innerHTML, /class="chart-dot"/g), 3);
  check('the axis names the report type', host.innerHTML.includes('>Time estimate (hours)</text>'), true);
  check('the crosshair line is drawn hidden', /<line class="chart-crosshair"[^>]*visibility="hidden"/.test(host.innerHTML), true);
  check('the chart creates its tooltip hidden', [host.tip().className, host.tip().hidden], ['chart-tip', true]);
  check('the status holds the total of the report type',
    estimate.element('throughput-status').textContent, '15 hours reached the target column in the period.');
  check('tooltip holds the date and the value', tipOf(host.hoverPoint(1, 3)),
    { title: '21 September 12:00 AM', rows: [{ label: 'Time estimate', value: '8 hours' }] });
  check('hovering shows the crosshair and the tooltip', [host.crosshair().visibility, host.tip().hidden], ['visible', false]);
  host.leave();
  check('leaving the plot hides the crosshair and the tooltip', [host.crosshair().visibility, host.tip().hidden], ['hidden', true]);
  const counted = await start(data, report('count', [3, 4, 1]));
  check('tooltip counts tasks', tipOf(counted.element('throughput-chart').hoverPoint(2, 3)),
    { title: '5 October 12:00 AM', rows: [{ label: 'Task count', value: '1 task' }] });
  check('the status counts the tasks', counted.element('throughput-status').textContent,
    '8 tasks reached the target column in the period.');
  check('the exported rows hold the group, the type and each start', counted.tools.rows(),
    [['2 weeks starting', 'Task count'], ['2026-09-07', 3], ['2026-09-21', 4], ['2026-10-05', 1]]);
  const empty = await start(data, report('count', [0, 0, 0], { board_tasks: 0, matched: 0 }));
  check('a board with no tasks says so', empty.element('throughput-status').textContent, 'No tasks on this board.');
  const none = await start(data, report('count', [0, 0, 0], { matched: 0 }));
  check('a filter nothing matches says so', none.element('throughput-status').textContent, 'No tasks match the filter.');
};

const refusalChecks = async () => {
  const world = await start(data, report('count', [1, 2, 3]));
  const filter = world.filter();
  world.report = reply(400, 'bad');
  await filter.reload();
  check('a refused filter clears the chart', world.element('throughput-chart').innerHTML, '');
  check('a refused filter says to pick a valid period', world.element('throughput-status').textContent.startsWith('Pick a valid period'), true);
  world.report = reply(500, 'boom');
  await filter.reload();
  check('a failed request says the report could not load', world.element('throughput-status').textContent,
    'Could not load the report: HTTP 500');
};

controlChecks().then(requestChecks).then(chartChecks).then(refusalChecks).then(finish);

process.env.TZ = 'UTC';
const { block } = require('./support/slice.js');
const { flush, reply, createWorld, controlIds, count, tipOf } = require('./support/report_page_driver.js');
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use({ hour12: false, weekStart: 1 });

const closeIife = '\n  })();';
const sources = [
  block('  function refusalMessage(', '\n  }\n'),
  block('  var ReportBreakdown = (function () {', closeIife),
  block('  var ReportFilter = (function () {', closeIife),
  block('  var ReportFetch = (function () {', closeIife),
  block('  var ThroughputPage = (function () {', closeIife),
  block('  var DueDatePage = (function () {', closeIife),
];

const start = async (data, report) => {
  const world = createWorld({ data });
  world.report = reply(200, report);
  world.install();
  eval(sources.join('\n'));
  DueDatePage.init('b1');
  await flush();
  return world;
};

const { check, finish } = require('./support/check.js');

const dueRow = { name: 'Ship', due_at: '2026-11-05T12:00:00.000Z', completed_at: null, status: 'overdue' };
const fiveGroups = [
  { start: '2026-10-26', due: 4, on_time: 50, overdue: 25 },
  { start: '2026-11-02', due: 0, on_time: null, overdue: null },
  { start: '2026-11-09', due: 2, on_time: 100, overdue: 0 },
  { start: '2026-11-16', due: 3, on_time: 0, overdue: 100 },
  { start: '2026-11-23', due: 1, on_time: null, overdue: null },
];
const dots = (html) => count(html, /class="chart-dot"/g);
const cells = (html, pattern) => [...html.matchAll(pattern)].map((m) => m.slice(1));

const controlChecks = async () => {
  const data = {
    columns: [{ id: 'todo', name: 'To do' }, { id: 'done', name: 'Done' }],
    users: [{ id: 'u1', username: 'ana' }],
    tasks: [{ labels: ['x'] }],
  };
  const filter = (await start(data, {})).filter();
  check('the controls run in the panel order', controlIds(filter.innerHTML),
    ['valueType', 'target', 'period', 'from', 'to', 'days', 'color', 'labels', 'labelMode', 'group']);
  check('the days control reads Days back and ahead and stops at 548',
    [filter.input('days').label, filter.input('days').max], ['Days back and ahead', '548']);
  const valueType = filter.select('valueType');
  check('the value type offers both percentages', [valueType.texts, valueType.value], [['On time %', 'Overdue %'], 'on_time']);
  const target = filter.select('target');
  check('the target offers any done column then each column',
    [target.values, target.texts, target.value], [['', 'todo', 'done'], ['Any done column', 'To do', 'Done'], '']);
  const group = filter.select('group');
  check('the group offers the throughput sizes', [group.values, group.value],
    [['day', 'week', '2w', '3w', '4w', 'month'], 'week']);
  const bare = await start({}, {});
  check('no columns leaves only any done column', bare.filter().select('target').values, ['']);
};

const requestChecks = async () => {
  const world = await start({ users: [{ id: 'u1', username: 'ana' }] }, {});
  const filter = world.filter();
  check('the first load asks the due date report of the board', world.lastPath(), '/api/boards/b1/reports/due-date');
  check('the first load sends the default group and period for any done column', world.lastQuery(),
    { group: 'week', period: '12w', label_mode: 'and' });
  filter.pick('group', 'month');
  filter.pick('target', 'done');
  filter.pick('labelMode', 'or');
  await filter.reload();
  check('the request carries the group, target, period and filters', world.lastQuery(),
    { group: 'month', target: 'done', period: '12w', label_mode: 'or' });
  filter.pick('group', 'week');
  filter.pick('target', '');
  filter.pick('labelMode', 'and');
  await filter.reload();
  check('any done column sends no target', world.lastQuery(), { group: 'week', period: '12w', label_mode: 'and' });
};

const rowChecks = async () => {
  const report = {
    rows: [
      { name: 'Ship', due_at: '2026-11-05T12:00:00.000Z', completed_at: '2026-11-05T11:00:00.000Z', status: 'on_time' },
      { name: '', due_at: '2026-11-05T12:00:00.000Z', completed_at: null, status: 'overdue' },
      { name: 'Later', due_at: '2026-11-05T12:00:00.000Z', completed_at: null, status: 'upcoming' },
      { name: 'Slow', due_at: '2026-11-05T12:00:00.000Z', completed_at: '2026-11-06T12:00:00.000Z', status: 'late' },
    ],
    groups: [],
  };
  const page = await start({}, report);
  const rows = cells(page.element('due-date-rows').innerHTML,
    /<tr><td>([^<]*)<\/td><td>([^<]*)<\/td><td>([^<]*)<\/td><td class="([^"]*)">([^<]*)<\/td><\/tr>/g);
  check('each status keeps its label', rows.map((r) => r[4]), ['On time', 'Overdue', 'Upcoming', 'Late']);
  check('each status keeps its class', rows.map((r) => r[3]),
    ['report-status-ontime', 'report-status-overdue', 'report-status-upcoming', 'report-status-late']);
  check('a task with no name reads as untitled', rows[1][0], '(untitled)');
  check('a task shows its due date and time', rows[0][1], 'Nov 5, 2026, 12:00');
  check('an open task shows a dash for its completion', rows[1][2], '—');
  check('a completed task shows its completion', [rows[0][2], rows[3][2]], ['Nov 5, 2026, 11:00', 'Nov 6, 2026, 12:00']);
  check('the summary counts each status',
    cells(page.element('due-date-summary').innerHTML, /<strong>(\d+)<\/strong><span class="([^"]*)">([^<]*)</g),
    [['1', 'report-status-ontime', 'On time'], ['1', 'report-status-late', 'Late'],
      ['1', 'report-status-overdue', 'Overdue'], ['1', 'report-status-upcoming', 'Upcoming']]);
  check('the status line counts the tasks on time', page.element('due-date-status').textContent,
    '1 of 4 tasks due in the period were on time.');
  check('a report with rows shows the table and the content', [
    page.element('due-date-table').hidden, page.element('due-date-content').hidden, page.element('due-date-empty').hidden,
  ], [false, false, true]);
};

const emptyChecks = async () => {
  const page = await start({}, {});
  check('no rows is an empty table', [page.element('due-date-rows').innerHTML, page.element('due-date-table').hidden], ['', true]);
  check('no groups is an empty list', [page.element('due-date-group-rows').innerHTML, page.element('due-date-groups').hidden], ['', true]);
  check('no rows shows the empty block and hides the content',
    [page.element('due-date-empty').hidden, page.element('due-date-content').hidden], [false, true]);
  check('no rows leaves the status line blank', page.element('due-date-status').textContent, '');
  check('no rows leaves the summary blank', page.element('due-date-summary').innerHTML, '');
};

const groupChecks = async () => {
  const report = {
    rows: [dueRow],
    groups: [
      { start: '2026-10-26', due: 4, on_time: 50, overdue: 33.33 },
      { start: '2026-11-02', due: 0, on_time: null, overdue: null },
    ],
  };
  const page = await start({}, report);
  const filter = page.filter();
  const rows = () => cells(page.element('due-date-group-rows').innerHTML, /<tr><td>([^<]*)<\/td><td>([^<]*)<\/td><td>([^<]*)<\/td><\/tr>/g);
  check('a group shows its start, its count and the on time percentage', rows(),
    [['2026-10-26', '4', '50%'], ['2026-11-02', '0', '—']]);
  check('the on time head names the column', page.element('due-date-value-head').textContent, 'On time');
  filter.pick('valueType', 'overdue');
  await filter.reload();
  check('a group shows the chosen percentage', rows(), [['2026-10-26', '4', '33.3%'], ['2026-11-02', '0', '—']]);
  check('the overdue head names the column', page.element('due-date-value-head').textContent, 'Overdue');
  check('the groups table is shown', page.element('due-date-groups').hidden, false);
};

const chartChecks = async () => {
  const page = await start({}, { rows: [dueRow], groups: fiveGroups });
  const filter = page.filter();
  const host = page.element('due-date-chart');
  const chart = () => host.innerHTML;
  check('one dot per group with a percentage', dots(chart()), 3);
  check('a null group splits the line in two', count(chart(), /<polyline/g), 1);
  check('the y axis runs from 0 to 100', [chart().includes('>0</text>'), chart().includes('>100</text>')], [true, true]);
  check('the crosshair line is drawn', chart().includes('chart-crosshair'), true);
  check('the start of each group is a tick', chart().includes('>Oct 26</text>') && chart().includes('>Nov 23</text>'), true);

  check('the chart creates its tooltip hidden', [host.tip().className, host.tip().hidden], ['chart-tip', true]);
  check('the crosshair starts with no position', host.crosshair(), {});
  check('the tooltip of the first group', tipOf(host.hoverPoint(0, 5)),
    { title: '26 October 00:00', rows: [{ label: 'On time %', value: '50%' }, { label: 'Tasks due', value: '4' }] });
  check('hovering shows the crosshair and the tooltip', [host.crosshair().visibility, host.tip().hidden], ['visible', false]);
  check('a group with no percentage shows a dash and its count', tipOf(host.hoverPoint(1, 5)),
    { title: '2 November 00:00', rows: [{ label: 'On time %', value: '—' }, { label: 'Tasks due', value: '0' }] });
  host.leave();
  check('leaving the plot hides the crosshair and the tooltip', [host.crosshair().visibility, host.tip().hidden], ['hidden', true]);

  filter.pick('valueType', 'overdue');
  await filter.reload();
  check('the other value type plots its own percentages', dots(chart()), 3);
  check('the axis names the chosen value type', chart().includes('>Overdue %</text>'), true);

  page.report = reply(200, { rows: [dueRow], groups: [{ start: '2026-10-26', due: 1, on_time: 100, overdue: 0 }] });
  filter.pick('valueType', 'on_time');
  await filter.reload();
  check('a single group draws a dot and no line', [dots(chart()), count(chart(), /<polyline/g)], [1, 0]);

  page.report = reply(200, { rows: [], groups: [] });
  await filter.reload();
  check('no row clears the chart', chart(), '');

  page.report = reply(200, { rows: [dueRow], groups: fiveGroups });
  await filter.reload();
  page.report = reply(400, { message: 'The period is too long.' });
  await filter.reload();
  check('a refused filter clears the chart', chart(), '');
  check('a refused filter shows the server message', page.element('due-date-status').textContent, 'The period is too long.');
  check('a refused filter hides the content and the empty block',
    [page.element('due-date-content').hidden, page.element('due-date-empty').hidden], [true, true]);
  check('a refused filter clears the summary', page.element('due-date-summary').innerHTML, '');

  page.report = reply(500, 'boom');
  await filter.reload();
  check('a failed request says the report could not load', page.element('due-date-status').textContent,
    'Could not load the report: HTTP 500');
};

controlChecks().then(requestChecks).then(rowChecks).then(emptyChecks).then(groupChecks).then(chartChecks).then(finish);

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
eval(block('  var ThroughputPage = (function () {'));
const sources = {
  throughput: block('  var ThroughputPage = (function () {') + '\nThroughputPage;',
  burndown: block('  var BurndownPage = (function () {') + '\nBurndownPage;',
  cycle: block('  var CycleLeadPage = (function () {') + '\nCycleLeadPage;',
  flow: block('  var CumulativeFlowPage = (function () {') + '\nCumulativeFlowPage;',
};
const loadPage = (name) => eval(sources[name]);
eval(fn('  function reportBackHref() {'));
eval(fn('  function reportEscapeHref() {'));
eval(fn('  function boardId() {'));
eval(fn('  function modalBoardId() {'));
const opened = [];
const openModal = (id) => opened.push(id);

const { check, finish } = require('./support/check.js');
const { reply, flush, createWorld, controlIds, ticks, titles, tipOf, count } = driver;

const SHORT = /^[A-Z][a-z]{2} \d{1,2}$/;
const LONG = /\d{1,2} [A-Z][a-z]+ \d{1,2}:\d{2} (AM|PM)$/;
const allShort = (svg) => ticks(svg).slice(6).every((t) => SHORT.test(t));

const data = {
  columns: [{ id: 'todo', name: 'To do' }, { id: 'shipped', name: 'Shipped', is_done: true }],
  users: [{ id: 'u1', username: 'ann' }],
  colors: [],
  tasks: [{ id: 't1', labels: ['x'] }],
};

const boot = async (name, report, id, extra = {}) => {
  const world = createWorld({ data: extra.data || data, series: extra.series || [] });
  world.install();
  world.report = reply(200, report);
  loadPage(name).init('b1');
  await flush();
  return { world, chart: world.element(id), status: world.element(id.replace(/-chart$/, '-status')) };
};

const week = [];
for (let i = 0; i < 12; i++) week.push(new Date(2026, 8, 7 + 7 * i));
const dayOf = (offset) => isoDate(new Date(2026, 9, 1 + offset));
const thirty = [];
for (let j = 0; j < 30; j++) thirty.push(dayOf(j));

const daysAgo = (n, h) => {
  const d = new Date();
  d.setDate(d.getDate() - n);
  d.setHours(h, 0, 0, 0);
  return d.toISOString();
};
const dots = (svg) => svg.match(/<circle[^>]*class="chart-task-dot"[^>]*>/g) || [];
const attr = (el, name) => {
  const m = new RegExp(' ' + name + '="([^"]*)"').exec(el);
  return m && m[1];
};
const dotElement = (el) => ({
  dataset: {
    taskId: attr(el, 'data-task-id'), name: attr(el, 'data-name'), from: attr(el, 'data-from'),
    to: attr(el, 'data-to'), days: attr(el, 'data-days'),
  },
});
const pageWith = (nodes) => {
  globalThis.document = { querySelector: (sel) => sel.split(', ').map((part) => nodes[part]).find(Boolean) || null };
};
const hideChecks = (name, chart, points) => {
  chart.hoverPoint(0, points);
  check(name + ' hovering shows the crosshair and the tooltip', [chart.crosshair().visibility, chart.tip().hidden], ['visible', false]);
  chart.hoverAway();
  check(name + ' a pointer outside the plot hides the crosshair and the tooltip',
    [chart.crosshair().visibility, chart.tip().hidden], ['hidden', true]);
  chart.hoverPoint(0, points);
  chart.leave();
  check(name + ' pointerleave hides the crosshair and the tooltip',
    [chart.crosshair().visibility, chart.tip().hidden], ['hidden', true]);
};

(async () => {
  check('short date', ReportChart.shortDate(new Date(2026, 9, 1)), 'Oct 1');
  check('short date, two-digit day', ReportChart.shortDate(new Date(2026, 0, 21)), 'Jan 21');
  check('long date at midnight', ReportChart.longDate(new Date(2026, 9, 21, 0, 0)), '21 October 12:00 AM');
  check('long date in the afternoon', ReportChart.longDate(new Date(2026, 9, 21, 15, 5)), '21 October 3:05 PM');
  check('long date at noon', ReportChart.longDate(new Date(2026, 9, 21, 12, 30)), '21 October 12:30 PM');
  check('day start drops the time', ReportChart.longDate(ReportChart.dayStart(new Date(2026, 9, 21, 23, 59, 59, 999))), '21 October 12:00 AM');

  const throughput = await boot('throughput', {
    starts: week.map(isoDate), values: week.map(() => 1), value_type: 'count', group: 'week', matched: 3, board_tasks: 3,
  }, 'throughput-chart');
  check('throughput axis labels use the short form', allShort(throughput.chart.innerHTML), true);
  check('throughput tooltips use the long form', LONG.test(tipOf(throughput.chart.hoverPoint(0, 12)).title), true);
  hideChecks('throughput', throughput.chart, 12);

  const burndown = await boot('burndown', {
    days: thirty, counts: thirty.map(() => 2), projection: [], value_type: 'count', matched: 3, board_tasks: 3,
  }, 'burndown-chart');
  check('burndown axis labels use the short form', allShort(burndown.chart.innerHTML), true);
  check('burndown tooltips use the long form at the day start', titles(burndown.chart.innerHTML)[0], '2 tasks remaining, 1 October 12:00 AM');
  const growing = await boot('burndown', {
    days: thirty, counts: thirty.map((_, k) => k), projection: [], value_type: 'count', matched: 3, board_tasks: 3,
  }, 'burndown-chart');
  check('burndown crosshair tooltip lists the remaining count', tipOf(growing.chart.hoverPoint(3, 30)),
    { title: '4 October 12:00 AM', rows: [{ label: 'Tasks remaining', value: '3' }] });
  check('burndown draws a hidden crosshair', /<line class="chart-crosshair"[^>]*visibility="hidden"/.test(burndown.chart.innerHTML), true);
  hideChecks('burndown', growing.chart, 30);

  const weeks = (span, n) => week.map((d) => ({ start: isoDate(d), span, n }));
  const flow = await boot('flow', {
    days: thirty, bands: [{ key: 'a', name: 'A', counts: thirty.map(() => 1) }, { key: 'b', name: 'B', counts: thirty.map(() => 2) }],
    value_type: 'count', matched: 3, board_tasks: 3,
  }, 'cumulative-flow-chart');
  check('cumulative flow axis labels use the short form', allShort(flow.chart.innerHTML), true);
  check('cumulative flow draws one band per column', count(flow.chart.innerHTML, /<path /g), 2);
  check('cumulative flow lists its columns in the legend', count(flow.world.element('cumulative-flow-legend').innerHTML, /data-band="/g), 2);
  check('cumulative flow status gives the last day total', flow.world.element('cumulative-flow-status').textContent,
    '3 tasks across 2 columns on the last day of the period.');
  flow.world.element('cumulative-flow-legend').fire('click', { target: { closest: () => ({ getAttribute: () => '0' }) } });
  check('clicking a legend item hides its band', [count(flow.chart.innerHTML, /<path /g),
    flow.world.element('cumulative-flow-legend').innerHTML.includes('data-band="0" aria-pressed="false"')], [1, true]);
  check('cumulative flow asks with its defaults', flow.world.queries(), [{ value_type: 'count', period: '30', label_mode: 'and' }]);
  flow.world.filter().pick('valueType', 'estimate');
  flow.world.filter().pick('period', 'last-month');
  await flow.world.filter().reload();
  check('cumulative flow asks again with the picked value type and period', flow.world.queries()[1],
    { value_type: 'estimate', period: 'last-month', label_mode: 'and' });

  const cyc = await boot('cycle', {
    completed: 1,
    weeks: weeks(18, 1),
    lines: [{ day: isoDate(week[0]), p50: 4, p85: 9, p95: 12 }, { day: isoDate(week[1]), p50: null, p85: null, p95: null }],
    tasks: [{ id: 't1', name: 'Fix login', from_at: daysAgo(20, 9), to_at: daysAgo(2, 9), span: 18 }],
  }, 'cycle-lead-chart', { series: ['metric', 'lines'] });
  const cycHtml = () => cyc.chart.innerHTML;
  check('cycle axis labels use the short form', allShort(cycHtml()), true);
  check('report weeks become local dates and keep their averages', cyc.world.tools.rows(),
    [['Week starting', 'Average days', 'Tasks']].concat(week.map((d) => [isoDate(d), 18, 1])));
  check('report lines keep their points, a null day included',
    [count(cycHtml(), /data-line="p50"/g), count(cycHtml(), /data-line-label="p95"[^>]*>95th 12 days</g)], [1, 1]);
  check('the status counts the tasks', cyc.status.textContent, '1 task reached the end point in the period.');
  check('the lines name starts at moving percentiles', cyc.world.element('cycle-lead-lines-name').textContent, 'Moving percentiles');
  const cycleDots = dots(cycHtml());
  check('the chart draws one dot per task', cycleDots.length, 1);
  check('a dot names the task', attr(cycleDots[0], 'data-name'), 'Fix login');
  check('a dot carries the task id for the click', attr(cycleDots[0], 'data-task-id'), 't1');
  check('a dot ends at the To point, the epoch milliseconds of the report', attr(cycleDots[0], 'data-to'),
    ReportChart.longDate(new Date(Date.parse(daysAgo(2, 9)))));
  check('a dot counts the days of the span', attr(cycleDots[0], 'data-days'), '18 days');
  check('a dot starts at the From point', attr(cycleDots[0], 'data-from'), ReportChart.longDate(new Date(daysAgo(20, 9))));

  const fixedTo = new Date(2026, 9, 5).toISOString();
  const beforeWeeks = new Date(2026, 8, 1).toISOString();
  const afterWeeks = new Date(2027, 0, 1).toISOString();
  const pairAt = (to) => [
    { id: 'a1', name: 'First', from_at: beforeWeeks, to_at: to, span: 18 },
    { id: 'a2', name: 'Second', from_at: beforeWeeks, to_at: to, span: 18 },
  ];
  const dotXs = async (tasks, weekRows) => {
    const page = await boot('cycle', { completed: tasks.length, weeks: weekRows || weeks(18, tasks.length), lines: [], tasks }, 'cycle-lead-chart');
    return dots(page.chart.innerHTML).map((d) => attr(d, 'cx'));
  };
  const twin = await boot('cycle', { completed: 2, weeks: weeks(18, 2), lines: [], tasks: pairAt(fixedTo) }, 'cycle-lead-chart');
  const twinDots = dots(twin.chart.innerHTML);
  const twinX = twinDots.map((d) => +attr(d, 'cx'));
  check('overlapping_task_dots_should_spread_apart', [twinDots.length, +(twinX[1] - twinX[0]).toFixed(1),
    attr(twinDots[0], 'cy') === attr(twinDots[1], 'cy'), attr(twinDots[0], 'data-task-id'), attr(twinDots[1], 'data-task-id')],
  [2, 7, true, 'a1', 'a2']);
  check('a pair of dots clear of both edges keeps its place, centred on the point of 4 weeks in',
    twinX, [237.8, 244.8]);
  check('a pair at the left edge moves inward as a whole', await dotXs(pairAt(beforeWeeks)), ['52.0', '59.0']);
  check('a pair at the right edge moves inward as a whole', await dotXs(pairAt(afterWeeks)), ['613.0', '620.0']);
  const crowd = [];
  for (let c = 0; c < 100; c++) crowd.push({ id: 'c' + c, name: 'Crowd ' + c, from_at: beforeWeeks, to_at: fixedTo, span: 18 });
  const crowdX = (await dotXs(crowd)).map(Number);
  check('a row of 100 spans the plot from edge to edge in even steps',
    [crowdX[0], crowdX[99], crowdX.every((v, k) => k === 0 || Math.abs(v - crowdX[k - 1] - 568 / 99) < 0.11)], [52, 620, true]);
  check('a pair on a one-week report spreads 7 px around the plot centre',
    await dotXs(pairAt(fixedTo), [{ start: isoDate(week[0]), span: 18, n: 2 }]), ['332.5', '339.5']);

  check('the cycle chart has no crosshair, its tooltip follows the dots', [/chart-crosshair/.test(cycHtml()), cyc.chart.tip()], [false, null]);

  const dotEvent = { target: { closest: () => dotElement(cycleDots[0]) }, clientX: 10, clientY: 10, key: 'Enter', preventDefault: () => {} };
  const host = cyc.chart;
  host.fire('pointerover', dotEvent);
  check('hovering a dot shows its name, From, To and Days', tipOf(host.tip().innerHTML),
    {
      title: 'Fix login',
      rows: [
        { label: 'From', value: ReportChart.longDate(new Date(daysAgo(20, 9))) },
        { label: 'To', value: ReportChart.longDate(new Date(daysAgo(2, 9))) },
        { label: 'Days', value: '18 days' },
      ],
    });
  check('hovering a dot shows the tooltip', host.tip().hidden, false);
  host.fire('pointerout', dotEvent);
  check('leaving a dot hides the tooltip', host.tip().hidden, true);
  host.fire('pointerover', { target: { closest: () => null }, clientX: 0, clientY: 0 });
  check('hovering the plot away from a dot shows nothing', host.tip().hidden, true);
  host.fire('click', dotEvent);
  host.fire('keydown', dotEvent);
  check('clicking or pressing Enter on a dot opens its task', opened, ['t1', 't1']);

  cyc.world.install();
  cyc.world.button('metric').click();
  check('hiding the metric series drops its line, dots and task dots',
    [/class="chart-line"/.test(cycHtml()), /class="chart-dot"/.test(cycHtml()), dots(cycHtml()).length], [false, false, 0]);
  check('hiding the metric series keeps the lines', /class="chart-trend"/.test(cycHtml()), true);
  check('hiding a series unpresses its button', cyc.world.button('metric').getAttribute('aria-pressed'), 'false');
  cyc.world.button('metric').click();
  check('showing the series again restores it', dots(cycHtml()).length, 1);
  cyc.world.button('lines').click();
  check('hiding the lines drops only the lines',
    [/class="chart-trend"/.test(cycHtml()), /class="chart-line"/.test(cycHtml()), dots(cycHtml()).length], [false, true, 1]);

  const filter = cyc.world.filter();
  check('the cycle controls run From, To, the lines, the window, the period and the task filters', controlIds(filter.innerHTML),
    ['spanFrom', 'spanTo', 'lines', 'window', 'period', 'from', 'to', 'days', 'color', 'labels', 'labelMode']);
  check('the cycle days control reads Days back and stops at 1095',
    [filter.input('days').label, filter.input('days').max], ['Days back', '1095']);
  check('From offers created, the first move and each column', filter.select('spanFrom').options,
    [{ value: 'created', text: 'Created' }, { value: 'first-move', text: 'First column move' },
      { value: 'todo', text: 'To do' }, { value: 'shipped', text: 'Shipped' }]);
  check('To offers any done column then each column', filter.select('spanTo').options,
    [{ value: 'done', text: 'Any done column' }, { value: 'todo', text: 'To do' }, { value: 'shipped', text: 'Shipped' }]);
  check('the defaults are created to any done column', [filter.select('spanFrom').value, filter.select('spanTo').value], ['created', 'done']);
  check('the first request carries the defaults', cyc.world.queries()[0],
    { span_from: 'created', span_to: 'done', lines: 'moving', window: '30', period: '12w', label_mode: 'and' });
  filter.pick('spanFrom', 'first-move');
  filter.pick('spanTo', 'shipped');
  filter.pick('lines', 'static');
  filter.pick('window', '45');
  filter.pick('period', '24w');
  filter.pick('labelMode', 'or');
  await filter.reload();
  check('the request carries both points, the period and the filters', cyc.world.queries()[1],
    { span_from: 'first-move', span_to: 'shipped', lines: 'static', window: '45', period: '24w', label_mode: 'or' });
  check('the lines name follows the picked lines', cyc.world.element('cycle-lead-lines-name').textContent, 'Static percentiles');

  const bare = await boot('cycle', { completed: 0, weeks: weeks(1, 0), lines: [], tasks: [] }, 'cycle-lead-chart', { data: {} });
  check('no columns leaves the fixed points', [bare.world.filter().select('spanFrom').options.length,
    bare.world.filter().select('spanTo').options.length], [2, 1]);
  check('a report with no task says none reached the end', bare.status.textContent, 'No task reached the end point in the period.');

  pageWith({ '.bshell-report .bshell-back': { getAttribute: () => '/b/abc' } });
  check('a report page escapes to its board', reportBackHref(), '/b/abc');
  pageWith({});
  check('another page has no report target', reportBackHref(), null);

  const backLink = { getAttribute: () => '/b/abc' };
  pageWith({ '.bshell-report .bshell-back': backLink });
  check('Esc on a report with no modal leaves for the board', reportEscapeHref(), '/b/abc');
  pageWith({ '.bshell-report .bshell-back': backLink, '#modal-root .task-modal': {} });
  check('Esc with the task modal open stays on the report', reportEscapeHref(), null);
  pageWith({ '.bshell-report .bshell-back': backLink, '#modal-root .task-modal-pending': {} });
  check('Esc with the loading dialog open stays on the report', reportEscapeHref(), null);
  pageWith({});
  check('Esc on another page does not navigate', reportEscapeHref(), null);

  const shellPage = { dataset: { boardId: 'abc' }, querySelector: (sel) => (sel === '.bshell-report' ? {} : null) };
  pageWith({ '.board-settings-page[data-board-id]': shellPage });
  check('a report page resolves its board for the modal', modalBoardId(), 'abc');
  const plainShell = { dataset: { boardId: 'abc' }, querySelector: () => null };
  pageWith({ '.board-settings-page[data-board-id]': plainShell });
  check('a non-report shell page has no modal board', modalBoardId(), null);
  pageWith({ '.board-wrap': { dataset: { boardId: 'xyz' } }, '.board-settings-page[data-board-id]': shellPage });
  check('the board page keeps its own board id', modalBoardId(), 'xyz');

  finish();
})();

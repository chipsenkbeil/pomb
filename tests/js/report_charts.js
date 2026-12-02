var src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const { block, fn } = prelude.extractors(src);
var currentDocument = { getElementById: function () { return null; }, querySelector: function () { return null; } };
var document = {
  getElementById: function () { return null; },
  createElement: function () { return { style: {}, offsetWidth: 100, hidden: false }; },
  querySelector: function (sel) { return currentDocument.querySelector(sel); },
};
globalThis.document = document;
const { ColumnHistory, LocalTime, ReportChart, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
const accountPrefs = prelude.accountPrefs(1);
LocalTime.use(accountPrefs);
const ReportFilter = { taskControls: () => [{ id: 'user' }, { id: 'color' }, { id: 'labels' }] };
const ReportFetch = {
  period: (values, absolute) => (values.period === absolute ? { period: 'custom' } : { period: values.period }),
  user: (value) => (value ? { user: value } : {}),
  filters: () => ({ label_mode: 'and' }),
};
eval(fn('  function daysIntoWeek(d) {'));
eval(block('  var ThroughputPage = (function () {'));
eval(block('  var BurndownPage = (function () {'));
eval(block('  var CycleLeadPage = (function () {'));
eval(block('  var CumulativeFlowPage = (function () {'));
eval(fn('  function reportBackHref() {'));
eval(fn('  function reportEscapeHref() {'));
eval(fn('  function boardId() {'));
eval(fn('  function modalBoardId() {'));

const { check, finish } = require('./support/check.js');
function ticks(svg) {
  var out = [];
  var re = /class="chart-tick">([^<]*)<\/text>/g, m;
  while ((m = re.exec(svg))) out.push(m[1]);
  return out;
}
function titles(svg) {
  var out = [];
  var re = /<title>([^<]*)<\/title>/g, m;
  while ((m = re.exec(svg))) out.push(m[1]);
  return out;
}
var SHORT = /^[A-Z][a-z]{2} \d{1,2}$/;
var LONG = /\d{1,2} [A-Z][a-z]+ \d{1,2}:\d{2} (AM|PM)$/;

check('short date', ReportChart.shortDate(new Date(2026, 9, 1)), 'Oct 1');
check('short date, two-digit day', ReportChart.shortDate(new Date(2026, 0, 21)), 'Jan 21');
check('long date at midnight', ReportChart.longDate(new Date(2026, 9, 21, 0, 0)), '21 October 12:00 AM');
check('long date in the afternoon', ReportChart.longDate(new Date(2026, 9, 21, 15, 5)), '21 October 3:05 PM');
check('long date at noon', ReportChart.longDate(new Date(2026, 9, 21, 12, 30)), '21 October 12:30 PM');
check('day start drops the time', ReportChart.longDate(ReportChart.dayStart(new Date(2026, 9, 21, 23, 59, 59, 999))), '21 October 12:00 AM');

var week = []; var ends = [];
for (var i = 0; i < 12; i++) week.push(new Date(2026, 8, 7 + 7 * i));
for (var j = 0; j < 30; j++) { var e = new Date(2026, 9, 1 + j, 23, 59, 59, 999); ends.push(e); }

var tpSeries = { starts: week, values: week.map(function () { return 1; }), type: 'count', group: 'week' };
var tp = ThroughputPage.chartSvg(tpSeries);
check('throughput axis labels use the short form', ticks(tp).slice(6).every(function (t) { return SHORT.test(t); }), true);
check('throughput tooltips use the long form', LONG.test(ThroughputPage.tipFor(tpSeries, 0).title), true);

var bd = BurndownPage.chartSvg({ ends: ends, counts: ends.map(function () { return 2; }) });
check('burndown axis labels use the short form', ticks(bd).slice(6).every(function (t) { return SHORT.test(t); }), true);
check('burndown tooltips use the long form at the day start', titles(bd)[0], '2 tasks remaining, 1 October 12:00 AM');
check('burndown crosshair tooltip lists the remaining count', BurndownPage.tipFor({ ends: ends, counts: ends.map(function (_, k) { return k; }) }, 3),
  { title: '4 October 12:00 AM', rows: [{ label: 'Tasks remaining', value: 3 }] });
check('burndown draws a hidden crosshair', /<line class="chart-crosshair"[^>]*visibility="hidden"/.test(bd), true);

var VIEW = { hidden: {} };
const cl = CycleLeadPage.chartSvg({ starts: week, avg: week.map(() => ({ span: 1, n: 1 })), lines: [] }, VIEW);
check('cycle axis labels use the short form', ticks(cl).slice(6).every(function (t) { return SHORT.test(t); }), true);

var cf = CumulativeFlowPage.chartSvg({ ends: ends, order: ['A'], counts: [ends.map(function () { return 1; })] });
check('cumulative flow axis labels use the short form', ticks(cf).slice(6).every(function (t) { return SHORT.test(t); }), true);

function daysAgo(n, h) {
  var d = new Date();
  d.setDate(d.getDate() - n);
  d.setHours(h, 0, 0, 0);
  return d.toISOString();
}
const dayText = (d) => {
  return d.getFullYear() + '-' + String(d.getMonth() + 1).padStart(2, '0') + '-' + String(d.getDate()).padStart(2, '0');
};
const cyc = CycleLeadPage.fromReport({
  completed: 1,
  weeks: week.map((d) => ({ start: dayText(d), span: 18, n: 1 })),
  lines: [{ day: dayText(week[0]), p50: 4, p85: 9, p95: 12 }, { day: dayText(week[1]), p50: null, p85: null, p95: null }],
  tasks: [
    { id: 't1', name: 'Fix login', from_at: daysAgo(20, 9), to_at: daysAgo(2, 9), span: 18 },
  ],
});
check('report weeks become local dates', cyc.starts, week);
check('report weeks keep their averages', cyc.avg[0], { span: 18, n: 1 });
check('report lines keep their points, a null day included', cyc.lines,
  [{ day: dayText(week[0]), p50: 4, p85: 9, p95: 12 }, { day: dayText(week[1]), p50: null, p85: null, p95: null }]);
check('report tasks carry epoch milliseconds', [cyc.tasks[0].fromAt, cyc.tasks[0].toAt],
  [Date.parse(daysAgo(20, 9)), Date.parse(daysAgo(2, 9))]);
function dots(svg) { return svg.match(/<circle[^>]*class="chart-task-dot"[^>]*>/g) || []; }
function attr(el, name) { var m = new RegExp(' ' + name + '="([^"]*)"').exec(el); return m && m[1]; }
var cycleDots = dots(CycleLeadPage.chartSvg(cyc, { hidden: {} }));
check('the chart draws one dot per task', cycleDots.length, 1);
check('a dot names the task', attr(cycleDots[0], 'data-name'), 'Fix login');
check('a dot carries the task id for the click', attr(cycleDots[0], 'data-task-id'), 't1');
check('a dot ends at the To point', attr(cycleDots[0], 'data-to'), ReportChart.longDate(new Date(daysAgo(2, 9))));
check('a dot counts the days of the span', attr(cycleDots[0], 'data-days'), '18 days');
check('a dot starts at the From point', attr(cycleDots[0], 'data-from'), ReportChart.longDate(new Date(daysAgo(20, 9))));

const twin = CycleLeadPage.fromReport({
  completed: 2,
  weeks: week.map((d) => ({ start: dayText(d), span: 18, n: 2 })),
  lines: [],
  tasks: [
    { id: 'a1', name: 'First', from_at: daysAgo(20, 9), to_at: daysAgo(2, 9), span: 18 },
    { id: 'a2', name: 'Second', from_at: daysAgo(20, 9), to_at: daysAgo(2, 9), span: 18 },
  ],
});
const twinDots = dots(CycleLeadPage.chartSvg(twin, { hidden: {} }));
const twinX = twinDots.map((d) => +attr(d, 'cx'));
check('overlapping_task_dots_should_spread_apart', [twinDots.length, +(twinX[1] - twinX[0]).toFixed(1),
  attr(twinDots[0], 'cy') === attr(twinDots[1], 'cy'), attr(twinDots[0], 'data-task-id'), attr(twinDots[1], 'data-task-id')],
[2, 7, true, 'a1', 'a2']);
check('a pair of dots stays centred on the point a lone dot takes', +((twinX[0] + twinX[1]) / 2).toFixed(1), +attr(cycleDots[0], 'cx'));

const spanControls = CycleLeadPage.controls({ columns: [{ id: 'todo', name: 'To do' }, { id: 'shipped', name: 'Shipped' }] }, new Date());
check('CycleLeadPage.controls runs From, To, the period and the task filters', spanControls.map((c) => c.id),
  ['spanFrom', 'spanTo', 'lines', 'window', 'period', 'from', 'to', 'days', 'user', 'color', 'labels']);
check('From offers created, the first move and each column', spanControls[0].options,
  [{ value: 'created', text: 'Created' }, { value: 'first-move', text: 'First column move' },
    { value: 'todo', text: 'To do' }, { value: 'shipped', text: 'Shipped' }]);
check('To offers any done column then each column', spanControls[1].options,
  [{ value: 'done', text: 'Any done column' }, { value: 'todo', text: 'To do' }, { value: 'shipped', text: 'Shipped' }]);
check('the defaults are created to any done column', [spanControls[0].value, spanControls[1].value], ['created', 'done']);
check('no columns leaves the fixed points', CycleLeadPage.controls({}, new Date()).slice(0, 2).map((c) => c.options.length), [2, 1]);
check('the request carries both points, the period and the filters',
  CycleLeadPage.reportParams({
    spanFrom: 'first-move', spanTo: 'review', lines: 'static', window: '45', period: '24w', user: 'u1',
  }),
  {
    span_from: 'first-move', span_to: 'review', lines: 'static', window: '45', period: '24w', user: 'u1',
    label_mode: 'and',
  });

var tipHandlers = {};
var tipBox = null;
var opened = [];
var tipHost = {
  querySelector: function () { return tipBox; },
  appendChild: function (el) { tipBox = el; },
  addEventListener: function (type, fn) { tipHandlers[type] = fn; },
  getBoundingClientRect: function () { return { left: 0, top: 0, width: 400, height: 200 }; },
};
ReportChart.attachDots(tipHost, '.chart-task-dot', function (id) { opened.push(id); });
var dotEl = { dataset: { taskId: 't1', name: 'Fix login', from: '1 October 9:00 AM', to: '9 October 9:00 AM', days: '8 days' } };
var dotEvent = { target: { closest: function () { return dotEl; } }, clientX: 10, clientY: 10, key: 'Enter', preventDefault: function () {} };
tipHandlers.pointerover(dotEvent);
check('hovering a dot shows its name, From, To and Days', tipBox.innerHTML.replace(/<[^>]*>/g, '|').replace(/\|+/g, '|'),
  '|Fix login|From|1 October 9:00 AM|To|9 October 9:00 AM|Days|8 days|');
check('hovering a dot shows the tooltip', tipBox.hidden, false);
tipHandlers.pointerout(dotEvent);
check('leaving a dot hides the tooltip', tipBox.hidden, true);
tipHandlers.pointerover({ target: { closest: function () { return null; } }, clientX: 0, clientY: 0 });
check('hovering the plot away from a dot shows nothing', tipBox.hidden, true);
tipHandlers.click(dotEvent);
tipHandlers.keydown(dotEvent);
check('clicking or pressing Enter on a dot opens its task', opened, ['t1', 't1']);

var hiddenSvg = CycleLeadPage.chartSvg(cyc, { hidden: { metric: true } });
check('hiding the metric series drops its line, dots and task dots',
  [/class="chart-line"/.test(hiddenSvg), /class="chart-dot"/.test(hiddenSvg), dots(hiddenSvg).length], [false, false, 0]);
check('hiding the metric series keeps the lines', /class="chart-trend"/.test(hiddenSvg), true);
var noLines = CycleLeadPage.chartSvg(cyc, { hidden: { lines: true } });
check('hiding the lines drops only the lines',
  [/class="chart-trend"/.test(noLines), /class="chart-line"/.test(noLines), dots(noLines).length], [false, true, 1]);
check('showing the series again restores it', dots(CycleLeadPage.chartSvg(cyc, { hidden: { metric: false } })).length, 1);

currentDocument = { querySelector: function (sel) {
  return sel === '.bshell-report .bshell-back' ? { getAttribute: function () { return '/b/abc'; } } : null;
} };
check('a report page escapes to its board', reportBackHref(), '/b/abc');
currentDocument = { querySelector: function () { return null; } };
check('another page has no report target', reportBackHref(), null);

function pageWith(nodes) {
  return { querySelector: function (sel) { return nodes[sel] || null; } };
}
var backLink = { getAttribute: function () { return '/b/abc'; } };
currentDocument = pageWith({ '.bshell-report .bshell-back': backLink });
check('Esc on a report with no modal leaves for the board', reportEscapeHref(), '/b/abc');
currentDocument = pageWith({ '.bshell-report .bshell-back': backLink, '#modal-root .task-modal': {} });
check('Esc with the task modal open stays on the report', reportEscapeHref(), null);
currentDocument = pageWith({});
check('Esc on another page does not navigate', reportEscapeHref(), null);

var shellPage = { dataset: { boardId: 'abc' }, querySelector: function (sel) { return sel === '.bshell-report' ? {} : null; } };
currentDocument = pageWith({ '.board-settings-page[data-board-id]': shellPage });
check('a report page resolves its board for the modal', modalBoardId(), 'abc');
var plainShell = { dataset: { boardId: 'abc' }, querySelector: function () { return null; } };
currentDocument = pageWith({ '.board-settings-page[data-board-id]': plainShell });
check('a non-report shell page has no modal board', modalBoardId(), null);
currentDocument = pageWith({ '.board-wrap': { dataset: { boardId: 'xyz' } }, '.board-settings-page[data-board-id]': shellPage });
check('the board page keeps its own board id', modalBoardId(), 'xyz');

finish();

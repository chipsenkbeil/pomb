var src = require('fs').readFileSync(process.argv[2], 'utf8');
var start = src.indexOf('  var DueDatePage = (function () {');
var end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('DueDatePage not found');
var DueDatePage;
var LocalTime = { clockOf: () => '10:00' };
var ReportRange = { roundTenth: (n) => Math.round(n * 10) / 10 };
const { ReportChart, escapeHtml } = require('../../static/pure.js');
const page = {};
const chartParts = { svg: null, tip: { innerHTML: '', hidden: true, style: {}, offsetWidth: 100 } };
const chartHost = {
  innerHTML: '',
  getBoundingClientRect: () => ({ left: 0, top: 0, width: 720, height: 300 }),
  appendChild: () => {},
  querySelector: (selector) => {
    if (selector === '.chart-tip') return chartParts.tip;
    const svg = {
      listeners: {},
      addEventListener: (name, fn) => { svg.listeners[name] = fn; },
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 720, height: 300 }),
      querySelector: () => ({ setAttribute: () => {} }),
    };
    chartParts.svg = svg;
    return svg;
  },
};
const document = {
  getElementById: (id) => {
    if (id === 'due-date-chart') return chartHost;
    if (!page[id]) page[id] = { innerHTML: '', textContent: '', hidden: false };
    return page[id];
  },
};
let report = { rows: [], groups: [] };
let apply = null;
let opened = null;
const filterOpened = new Promise((resolve) => { opened = resolve; });
const apiJson = () => Promise.resolve({ ok: true, json: () => Promise.resolve({ columns: [] }) });
var ThroughputPage = {
  periodControls: () => [{ id: 'period' }, { id: 'from' }, { id: 'to' }, { id: 'days' }],
  GROUPS: { day: { text: 'Day' }, week: { text: 'Week' } },
  PERIOD: { ABSOLUTE: 'absolute', RELATIVE: 'relative' },
};
var ReportFilter = {
  taskControls: () => [{ id: 'user' }, { id: 'color' }, { id: 'labels' }],
  open: (host, controls, onApply) => { apply = onApply; opened(); },
};
var ReportFetch = {
  loader: () => (params, handlers) => (report === null ? handlers.invalid('Bad filter.') : handlers.render(report)),
  period: (values, absolute) => (values.period === absolute ? { period: 'custom' } : { period: values.period }),
  user: (value) => (value ? { user: value } : {}),
  filters: () => ({ label_mode: 'and' }),
};
eval(src.slice(start, end));

const { check, finish } = require('./support/check.js');

var rows = DueDatePage.rowsOf({
  rows: [
    { name: 'Ship', due_at: '2026-11-05T12:00:00.000Z', completed_at: '2026-11-05T11:00:00.000Z', status: 'on_time' },
    { name: '', due_at: '2026-11-05T12:00:00.000Z', completed_at: null, status: 'overdue' },
    { name: 'Later', due_at: '2026-11-05T12:00:00.000Z', completed_at: null, status: 'upcoming' },
    { name: 'Slow', due_at: '2026-11-05T12:00:00.000Z', completed_at: '2026-11-06T12:00:00.000Z', status: 'late' },
  ],
});
check('each status keeps its label', rows.map((row) => row.status), ['On time', 'Overdue', 'Upcoming', 'Late']);
check('each status keeps its class', rows.map((row) => row.cls),
  ['report-status-ontime', 'report-status-overdue', 'report-status-upcoming', 'report-status-late']);
check('a task with no name reads as untitled', rows[1].name, '(untitled)');
check('an open task shows a dash for its completion', rows[1].doneText, '—');
check('a completed task shows its completion', rows[0].doneText.endsWith(', 10:00'), true);
check('no rows is an empty list', DueDatePage.rowsOf({}), []);

var data = { columns: [{ id: 'todo', name: 'To do' }, { id: 'done', name: 'Done' }] };
var controls = DueDatePage.controls(data, new Date());
check('the controls run in the panel order', controls.map((c) => c.id),
  ['valueType', 'target', 'period', 'from', 'to', 'days', 'user', 'color', 'labels', 'group']);
check('the value type offers both percentages', controls[0].options.map((o) => o.text), ['On time %', 'Overdue %']);
check('the target offers any done column then each column', controls[1].options,
  [{ value: '', text: 'Any done column' }, { value: 'todo', text: 'To do' }, { value: 'done', text: 'Done' }]);
check('the group offers the throughput sizes', controls[controls.length - 1].options.map((o) => o.value), ['day', 'week']);
check('no columns leaves only any done column', DueDatePage.controls({}, new Date())[1].options.length, 1);

check('the request carries the group, target, period and filters',
  DueDatePage.reportParams({ group: 'month', target: 'done', period: '12w', user: 'u1' }),
  { group: 'month', target: 'done', period: '12w', user: 'u1', label_mode: 'and' });
check('any done column sends no target',
  DueDatePage.reportParams({ group: 'week', target: '', period: '12w' }),
  { group: 'week', period: '12w', label_mode: 'and' });

var groups = DueDatePage.groupsOf({ groups: [
  { start: '2026-10-26', due: 4, on_time: 50, overdue: 33.33 },
  { start: '2026-11-02', due: 0, on_time: null, overdue: null },
] }, 'overdue');
check('a group shows the chosen percentage', groups.map((g) => g.valueText), ['33.3%', '—']);
check('a group keeps its start and count', groups.map((g) => [g.start, g.due]), [['2026-10-26', 4], ['2026-11-02', 0]]);
check('no groups is an empty list', DueDatePage.groupsOf({}, 'on_time'), []);

var template = require('fs').readFileSync(require('path').join(__dirname, '../../templates/due_date.html'), 'utf8');
check('the empty block says there is no data', template.includes('No data to display'), true);
check('the empty block hints at the filter', template.includes('Try adjusting the filter to include more data'), true);
const dueRow = { name: 'Ship', due_at: '2026-11-05T12:00:00.000Z', completed_at: null, status: 'overdue' };
const chart = () => chartHost.innerHTML;
const count = (text, pattern) => (text.match(pattern) || []).length;

DueDatePage.init('b1');
filterOpened.then(() => {
  report = {
    rows: [dueRow],
    groups: [
      { start: '2026-10-26', due: 4, on_time: 50, overdue: 25 },
      { start: '2026-11-02', due: 0, on_time: null, overdue: null },
      { start: '2026-11-09', due: 2, on_time: 100, overdue: 0 },
      { start: '2026-11-16', due: 3, on_time: 0, overdue: 100 },
      { start: '2026-11-23', due: 1, on_time: null, overdue: null },
    ],
  };
  apply({ valueType: 'on_time' });
  check('one dot per group with a percentage', count(chart(), /class="chart-dot"/g), 3);
  check('a null group splits the line in two', count(chart(), /<polyline/g), 1);
  check('the y axis runs from 0 to 100', [chart().includes('>0</text>'), chart().includes('>100</text>')], [true, true]);
  check('the crosshair line is drawn', chart().includes('chart-crosshair'), true);
  check('the start of each group is a tick', chart().includes('>Oct 26</text>') && chart().includes('>Nov 23</text>'), true);

  apply({ valueType: 'on_time' });
  const hover = (clientX) => {
    chartParts.svg.listeners.pointermove({ clientX, clientY: 100 });
    return chartParts.tip.innerHTML;
  };
  const tipOfFirst = hover(46);
  check('the tooltip names the group start', tipOfFirst.includes('26 October'), true);
  check('the tooltip gives the percentage and the tasks due',
    [tipOfFirst.includes('<strong>50%</strong>'), tipOfFirst.includes('Tasks due'), tipOfFirst.includes('<strong>4</strong>')],
    [true, true, true]);
  const tipOfNull = hover(206.5);
  check('a group with no percentage shows a dash and its count',
    [tipOfNull.includes('<strong>—</strong>'), tipOfNull.includes('<strong>0</strong>')], [true, true]);

  apply({ valueType: 'overdue' });
  check('the other value type plots its own percentages', count(chart(), /class="chart-dot"/g), 3);
  check('the axis names the chosen value type', chart().includes('>Overdue %</text>'), true);

  report = { rows: [dueRow], groups: [{ start: '2026-10-26', due: 1, on_time: 100, overdue: 0 }] };
  apply({ valueType: 'on_time' });
  check('a single group draws a dot and no line', [count(chart(), /class="chart-dot"/g), count(chart(), /<polyline/g)], [1, 0]);

  report = { rows: [], groups: [] };
  apply({ valueType: 'on_time' });
  check('no row clears the chart', chart(), '');

  report = { rows: [dueRow], groups: [{ start: '2026-10-26', due: 1, on_time: 100, overdue: 0 }] };
  apply({ valueType: 'on_time' });
  report = null;
  apply({ valueType: 'on_time' });
  check('a refused filter clears the chart', chart(), '');
  finish();
});

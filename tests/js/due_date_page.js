var src = require('fs').readFileSync(process.argv[2], 'utf8');
var start = src.indexOf('  var DueDatePage = (function () {');
var end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('DueDatePage not found');
var DueDatePage;
var LocalTime = { clockOf: () => '10:00' };
var ReportRange = { roundTenth: (n) => Math.round(n * 10) / 10 };
var ThroughputPage = {
  periodControls: () => [{ id: 'period' }, { id: 'from' }, { id: 'to' }, { id: 'days' }],
  GROUPS: { day: { text: 'Day' }, week: { text: 'Week' } },
  PERIOD: { ABSOLUTE: 'absolute', RELATIVE: 'relative' },
};
var ReportFilter = { taskControls: () => [{ id: 'user' }, { id: 'color' }, { id: 'labels' }] };
var ReportFetch = {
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
finish();

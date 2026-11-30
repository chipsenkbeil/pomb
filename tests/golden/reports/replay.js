// Frozen: golden.json is the output of this script on the app.js before the server took over; rerun it only against that file.
process.env.TZ = 'America/Chicago';
var fs = require('fs');
var src = fs.readFileSync(process.argv[2], 'utf8');
function block(start, end) {
  var from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  var to = src.indexOf(end, from) + end.length;
  return src.slice(from, to);
}
var document = { getElementById: function () { return null; } };
function escapeHtml(s) { return String(s); }
eval(block('  var ReportBreakdown = (function () {', '\n  })();'));
eval(block('    function estimateOf(t) {', '\n    }\n'));

if (new Date(2026, 10, 1, 12).getTimezoneOffset() !== 360 || new Date(2026, 6, 1, 12).getTimezoneOffset() !== 300) {
  throw new Error('the zone data does not know America/Chicago');
}

var fixture = {
  columns: [{ id: 'todo', name: 'To do' }, { id: 'doing', name: 'Doing' }, { id: 'done', name: 'Done' }],
  colors: [
    { id: 'red', value: 'red', label: 'Urgent', background_hex: '#ef4444' },
    { id: 'c1', value: 'custom1', label: '', background_hex: '#123456' },
    { id: 'blue', value: 'blue', label: '', background_hex: '#3b82f6' },
  ],
  users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bob' }],
  tasks: [
    { id: 't1', column_id: 'todo', color_id: 'red', labels: ['x', 'y'], member_ids: ['u1', 'u2'], responsible: { kind: 'member', id: 'u1' }, estimate_hours: 1.5, completed_at: null },
    { id: 't2', column_id: 'todo', color_id: null, labels: [], member_ids: [], responsible: null, estimate_hours: 0.1, completed_at: null },
    { id: 't3', column_id: 'doing', color_id: 'c1', labels: ['x'], member_ids: ['u2'], responsible: { kind: 'session', name: 'agent-1' }, estimate_hours: 0.2, completed_at: null },
    { id: 't4', column_id: 'doing', color_id: 'ghost', labels: ['y'], member_ids: ['u9'], responsible: { kind: 'member', id: 'u9' }, estimate_hours: null, completed_at: null },
    { id: 't5', column_id: 'doing', color_id: 'blue', labels: ['x'], member_ids: ['u1'], responsible: null, estimate_hours: -2, completed_at: null },
    { id: 't6', column_id: 'gone', color_id: 'red', labels: ['x'], member_ids: ['u1'], responsible: null, estimate_hours: 5, completed_at: null },
    { id: 'd1', column_id: 'done', color_id: 'red', labels: ['x'], member_ids: ['u1'], responsible: null, estimate_hours: 2, completed_at: '2026-10-28T04:59:59Z' },
    { id: 'd2', column_id: 'done', color_id: 'red', labels: ['x'], member_ids: ['u2'], responsible: null, estimate_hours: 3, completed_at: '2026-10-28T05:00:00Z' },
    { id: 'd3', column_id: 'done', color_id: 'blue', labels: ['y'], member_ids: [], responsible: null, estimate_hours: 0.7, completed_at: '2026-10-31T04:59:59Z' },
    { id: 'd4', column_id: 'done', color_id: 'blue', labels: [], member_ids: ['u1'], responsible: { kind: 'member', id: 'u1' }, estimate_hours: 1.1, completed_at: '2026-11-01T04:59:59Z' },
    { id: 'd5', column_id: 'done', color_id: 'c1', labels: ['x'], member_ids: ['u2'], responsible: null, estimate_hours: 0.3, completed_at: '2026-11-01T05:00:00Z' },
    { id: 'd6', column_id: 'done', color_id: 'red', labels: ['y'], member_ids: ['u1'], responsible: null, estimate_hours: 4, completed_at: '2026-11-02T05:30:00Z' },
    { id: 'd7', column_id: 'done', color_id: 'red', labels: [], member_ids: [], responsible: null, estimate_hours: 6, completed_at: '2026-11-02T06:00:00Z' },
    { id: 'd8', column_id: 'done', color_id: 'blue', labels: ['x'], member_ids: ['u2'], responsible: null, estimate_hours: 0.4, completed_at: '2026-11-04T05:59:59Z' },
    { id: 'd9', column_id: 'done', color_id: 'blue', labels: ['x'], member_ids: ['u2'], responsible: null, estimate_hours: 8, completed_at: '2026-11-04T06:00:00Z' },
    { id: 'd10', column_id: 'done', color_id: 'red', labels: [], member_ids: [], responsible: null, estimate_hours: 1, completed_at: 'sometime' },
    { id: 'd11', column_id: 'done', color_id: 'red', labels: ['y'], member_ids: ['u2'], responsible: null, estimate_hours: 2.5, completed_at: null },
    { id: 'm1', column_id: 'done', color_id: 'c1', labels: ['x'], member_ids: ['u1'], responsible: null, estimate_hours: 1.25, completed_at: '2026-03-06T05:59:59Z' },
    { id: 'm2', column_id: 'done', color_id: 'c1', labels: ['x'], member_ids: ['u1'], responsible: null, estimate_hours: 1.75, completed_at: '2026-03-06T06:00:00Z' },
    { id: 'm3', column_id: 'done', color_id: 'blue', labels: ['y'], member_ids: ['u2'], responsible: null, estimate_hours: 0.5, completed_at: '2026-03-09T04:59:59Z' },
    { id: 'm4', column_id: 'done', color_id: 'blue', labels: ['y'], member_ids: ['u2'], responsible: null, estimate_hours: 0.6, completed_at: '2026-03-09T05:00:00Z' },
  ],
};

var FALL = '2026-11-03T18:00:00Z';
var SPRING = '2026-03-12T15:00:00Z';
var GROUPS = ['total', 'color', 'label', 'responsible', 'user'];
var PERIODS = [
  { period: '7' },
  { period: '30' },
  { period: 'this-month' },
  { period: 'last-month' },
  { period: 'custom', from: '2026-11-01', to: '2026-11-01' },
  { period: 'custom', from: '2026-10-28', to: '2026-11-03' },
];
var FILTERS = [{ user: 'u2' }, { user: 'none' }, { color: 'none' }, { color: 'red' }, { label: 'x' }, { user: 'u1', label: 'y' }];

function withKeys(base, extra) { return Object.assign({}, base, extra); }

var specs = [];
GROUPS.forEach(function (group) { specs.push(['task-count', FALL, { group: group, period: '7' }]); });
PERIODS.forEach(function (period) {
  specs.push(['task-count', FALL, withKeys(period, { group: 'color' })]);
  specs.push(['task-count', FALL, withKeys(period, { group: 'total' })]);
});
FILTERS.forEach(function (filter) {
  specs.push(['task-count', FALL, withKeys(filter, { group: 'total', period: '30' })]);
  specs.push(['task-count', FALL, withKeys(filter, { group: 'label', period: '7' })]);
});
specs.push(['task-count', SPRING, { group: 'total', period: '7' }]);
specs.push(['task-count', SPRING, { group: 'total', period: 'custom', from: '2026-03-08', to: '2026-03-08' }]);
specs.push(['task-count', SPRING, { group: 'color', period: 'this-month' }]);
GROUPS.forEach(function (group) { specs.push(['time-estimate', FALL, { group: group, period: '7' }]); });
PERIODS.forEach(function (period) { specs.push(['time-estimate', FALL, withKeys(period, { group: 'total' })]); });
FILTERS.forEach(function (filter) { specs.push(['time-estimate', FALL, withKeys(filter, { group: 'color', period: '30' })]); });
specs.push(['time-estimate', SPRING, { group: 'user', period: '7' }]);
specs.push(['time-estimate', SPRING, { group: 'total', period: 'custom', from: '2026-03-08', to: '2026-03-08' }]);

function expected(report, now, query) {
  var opts = {
    group: query.group,
    range: ReportBreakdown.periodRange(query.period, query.from || '', query.to || '', new Date(now)),
    user: query.user || '',
    color: query.color || '',
    label: query.label || '',
  };
  var table = ReportBreakdown.build(fixture, opts, report === 'task-count' ? function () { return 1; } : estimateOf);
  return { columns: table.columns, rows: table.rows, matched: table.matched, total: table.total, group: table.group };
}

var lines = specs.map(function (spec) {
  return JSON.stringify({ report: spec[0], now: spec[1], query: spec[2], expected: expected(spec[0], spec[1], spec[2]) });
});
console.log('GOLDEN-BEGIN');
console.log('{"fixture":' + JSON.stringify(fixture) + ',');
console.log('"cases":[');
console.log(lines.join(',\n'));
console.log(']}');
console.log('GOLDEN-END');

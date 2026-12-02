// Frozen: burndown_golden.json is the output of this script on the app.js and pure.js before the server took over; rerun it only against those files.
process.env.TZ = 'America/Chicago';
var fs = require('fs');
var src = fs.readFileSync(process.argv[2], 'utf8');
function block(start, end) {
  var from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  var to = src.indexOf(end, from) + end.length;
  return src.slice(from, to);
}
var RealDate = Date;
var NOW = null;
Date = class extends RealDate {
  constructor(...args) {
    if (args.length === 0 && NOW !== null) super(NOW);
    else super(...args);
  }
  static now() {
    return NOW === null ? RealDate.now() : new RealDate(NOW).getTime();
  }
};
var page = {};
var document = {
  getElementById: function (id) {
    if (!page[id]) page[id] = { innerHTML: '', textContent: '', addEventListener: function () {} };
    return page[id];
  },
};
var pure = require('../../../static/pure.js');
var ColumnHistory = pure.ColumnHistory, ReportChart = pure.ReportChart, ReportRange = pure.ReportRange;
var ReportValue = pure.ReportValue, escapeHtml = pure.escapeHtml, isoDate = pure.isoDate, LocalTime = pure.LocalTime;
LocalTime.use({ hour12: true, weekStart: 0 });
eval(block('  function daysIntoWeek(d) {', '\n  }\n'));
eval(block('  var ReportBreakdown = (function () {', '\n  })();'));
eval(block('  var ReportFilter = (function () {', '\n  })();'));
eval(block('  var BurndownPage = (function () {', '\n  })();'));

if (new Date(2026, 10, 1, 12).getTimezoneOffset() !== 360 || new Date(2026, 6, 1, 12).getTimezoneOffset() !== 300) {
  throw new Error('the zone data does not know America/Chicago');
}

var fixture = require('./flow_fixture.js').fixture;
var FALL = '2026-11-03T18:00:00Z';
var SPRING = '2026-03-12T15:00:00Z';
var ALL = fixture.columns.map(function (c) { return c.id; });
var base = {
  valueType: 'count', target: 'done', from: ALL, start: '2026-10-01', basis: '30', user: '', color: '',
  labels: [], labelMode: 'and',
};
var specs = [];
function add(now, over) {
  specs.push([now, Object.assign({}, base, over)]);
}

add(FALL, {});
add(FALL, { start: '2026-09-01' });
add(FALL, { start: '2026-11-03' });
add(FALL, { start: '2026-11-04' });
add(FALL, { start: '2026-11-02', basis: '7' });
add(FALL, { start: '2026-10-20', basis: '7' });
add(FALL, { start: '2026-10-20', basis: '14' });
add(FALL, { start: '2026-10-20', basis: '60' });
add(FALL, { start: '2026-10-20', basis: '120' });
add(FALL, { start: '2026-10-20', basis: '' });
add(FALL, { valueType: 'estimate' });
add(FALL, { valueType: 'points' });
add(FALL, { valueType: 'estimate', basis: '90', start: '2026-08-15' });
add(FALL, { target: 'doing' });
add(FALL, { target: 'review' });
add(FALL, { target: 'todo' });
add(FALL, { target: 'gone' });
add(FALL, { target: 'nothing' });
add(FALL, { from: ['todo'] });
add(FALL, { from: ['doing', 'review'] });
add(FALL, { from: ['gone'] });
add(FALL, { from: ['todo', 'done'], target: 'review' });
add(FALL, { from: [] });
add(FALL, { user: 'unassigned' });
add(FALL, { user: 'u1' });
add(FALL, { user: 'u2', valueType: 'estimate' });
add(FALL, { color: 'red' });
add(FALL, { color: 'ghost' });
add(FALL, { labels: ['x'] });
add(FALL, { labels: ['x', 'y'] });
add(FALL, { labels: ['x', 'y'], labelMode: 'or', valueType: 'estimate' });
add(FALL, { start: '2023-11-03' });
add(FALL, { start: '2023-11-04' });
add(FALL, { start: '2023-11-05' });
add(FALL, { start: '' });
add(FALL, { start: 'later' });
add(SPRING, { start: '2026-03-01' });
add(SPRING, { start: '2026-03-06', basis: '7' });
add(SPRING, { start: '2026-02-01', valueType: 'estimate', basis: '30' });

function query(values) {
  var out = {
    tz: 'America/Chicago', value_type: values.valueType, target: values.target, start: values.start,
    basis: values.basis, label_mode: values.labelMode,
  };
  if (values.from.length !== ALL.length) out.columns = values.from.join(',');
  if (values.user) out.user = values.user === 'unassigned' ? 'none' : values.user;
  if (values.color) out.color = values.color;
  if (values.labels.length) out.labels = JSON.stringify(values.labels);
  return out;
}

function run(values, now) {
  var start = ReportBreakdown.parseDay(values.start);
  var today = new Date();
  var earliest = new Date(today.getFullYear(), today.getMonth(), today.getDate() - ReportRange.MAX_DAYS).getTime();
  if (start === null || start > today.getTime()) return null;
  if (start < earliest) return null;
  if (!values.from.length) return null;
  var columns = fixture.columns;
  var target = columns.filter(function (c) { return c.id === values.target; })[0];
  var tasks = ReportFilter.filterTasks(fixture.tasks, values);
  var series = BurndownPage.remainingByDay(tasks, {
    start: new Date(start),
    valueType: values.valueType,
    basis: parseInt(values.basis, 10),
    target: values.target,
    targetDone: !!(target && target.is_done),
    from: values.from.length === columns.length ? null : values.from,
    cols: ColumnHistory.lookup(fixture),
  });
  return {
    matched: tasks.length,
    days: { from: isoDate(series.ends[0]), last: isoDate(series.ends[series.ends.length - 1]), n: series.ends.length },
    counts: runs(series.counts),
    projection: { n: series.projection.length, every_tenth: sampled(series.projection) },
  };
}

function runs(values) {
  var out = [];
  values.forEach(function (value) {
    var last = out[out.length - 1];
    if (last && last[0] === value) last[1]++;
    else out.push([value, 1]);
  });
  return out;
}

function sampled(values) {
  var out = [];
  values.forEach(function (value, at) {
    if (at % 10 === 0 || at === values.length - 1) out.push([at, value]);
  });
  return out;
}

var lines = specs.map(function (spec) {
  NOW = new RealDate(spec[0]).getTime();
  var expected = run(spec[1], spec[0]);
  NOW = null;
  return JSON.stringify({ now: spec[0], query: query(spec[1]), expected: expected });
});
console.log('GOLDEN-BEGIN');
console.log('[');
console.log(lines.join(',\n'));
console.log(']');
console.log('GOLDEN-END');

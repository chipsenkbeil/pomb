// Frozen: throughput_golden.json is the output of this script on the app.js before the server took over; rerun it only against that file.
process.env.TZ = 'America/Chicago';
var fs = require('fs');
var src = fs.readFileSync(process.argv[2], 'utf8');
function block(start, end) {
  var from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  var to = src.indexOf(end, from) + end.length;
  return src.slice(from, to);
}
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
var accountPrefs = { hour12: true, weekStart: 0 };
LocalTime.use(accountPrefs);
eval(block('  function daysIntoWeek(d) {', '\n  }\n'));
eval(block('  var ReportBreakdown = (function () {', '\n  })();'));
eval(block('  var ReportFilter = (function () {', '\n  })();'));
eval(block('  var ThroughputPage = (function () {', '\n  })();'));

if (new Date(2026, 10, 1, 12).getTimezoneOffset() !== 360 || new Date(2026, 6, 1, 12).getTimezoneOffset() !== 300) {
  throw new Error('the zone data does not know America/Chicago');
}

var fixture = require('./flow_fixture.js').fixture;
var FALL = '2026-11-03T18:00:00Z';
var SPRING = '2026-03-12T15:00:00Z';
var base = {
  valueType: 'count', target: 'done', period: '12w', from: '', to: '', days: '84', user: '', color: '',
  labels: [], labelMode: 'and', group: 'week',
};
var specs = [];
function add(now, weekStart, over) {
  var values = Object.assign({}, base, over);
  specs.push([now, weekStart, values]);
}

['week', '2w', '3w', '4w', 'month'].forEach(function (group) { add(FALL, 0, { group: group }); });
add(FALL, 0, { group: 'day', period: 'relative', days: '21' });
add(FALL, 1, { group: 'week' });
add(FALL, 1, { group: '2w' });
add(FALL, 0, { period: '24w', group: '4w' });
add(FALL, 0, { period: 'this-year', group: 'month' });
add(FALL, 0, { period: 'last-year', group: 'month' });
add(FALL, 0, { period: 'absolute', from: '2026-09-07', to: '2026-10-18', group: 'week' });
add(FALL, 0, { period: 'absolute', from: '2026-10-01', to: '2026-12-31', group: '4w' });
add(FALL, 0, { period: 'relative', days: '10', group: 'day' });
add(FALL, 0, { period: 'absolute', from: '2026-10-18', to: '2026-09-07' });
add(FALL, 0, { period: 'absolute', from: '2020-01-01', to: '2026-10-01' });
add(FALL, 0, { period: 'absolute', from: '2026-12-01', to: '2026-12-10' });
add(FALL, 0, { period: 'absolute', from: '', to: '2026-12-10' });
add(FALL, 0, { period: 'relative', days: '0' });
add(FALL, 0, { period: 'relative', days: '1097' });
add(FALL, 0, { period: 'relative', days: '1096', group: 'month' });
add(FALL, 0, { valueType: 'estimate', group: '2w' });
add(FALL, 0, { valueType: 'points', group: '2w' });
add(FALL, 0, { target: 'todo', group: '4w' });
add(FALL, 0, { target: 'review', group: '4w' });
add(FALL, 0, { target: 'doing', group: '4w' });
add(FALL, 0, { target: 'gone', group: '4w' });
add(FALL, 0, { target: 'name:Legacy', group: '4w' });
add(FALL, 0, { target: 'name:Ready to Get', group: '4w' });
add(FALL, 0, { target: 'nothing', group: '4w' });
add(FALL, 0, { target: '', group: '4w' });
add(FALL, 0, { user: 'unassigned', group: '4w' });
add(FALL, 0, { user: 'u:u1', group: '4w' });
add(FALL, 0, { user: 'u:u2', group: '4w' });
add(FALL, 0, { user: 'a:builder', group: '4w' });
add(FALL, 0, { user: 'a:nobody', group: '4w' });
add(FALL, 0, { color: 'red', group: '4w' });
add(FALL, 0, { color: 'ghost', group: '4w' });
add(FALL, 0, { labels: ['x'], group: '4w' });
add(FALL, 0, { labels: ['x', 'y'], group: '4w' });
add(FALL, 0, { labels: ['x', 'y'], labelMode: 'or', group: '4w' });
add(FALL, 0, { labels: ['x'], color: 'blue', user: 'unassigned', valueType: 'estimate', group: '2w' });
add(SPRING, 0, { period: 'relative', days: '14', group: 'day' });
add(SPRING, 1, { period: 'relative', days: '14', group: 'day' });
add(SPRING, 0, { group: 'week' });
add(SPRING, 1, { group: 'month', period: 'this-year' });

function query(values) {
  var out = { tz: 'America/Chicago', value_type: values.valueType, target: values.target, group: values.group };
  if (values.period === 'absolute') {
    out.period = 'custom';
    out.from = values.from;
    out.to = values.to;
  } else if (values.period === 'relative') {
    out.period = values.days;
  } else {
    out.period = values.period;
  }
  if (values.user) out.owner = values.user;
  if (values.color) out.color = values.color;
  if (values.labels.length) out.labels = JSON.stringify(values.labels);
  out.label_mode = values.labelMode;
  return out;
}

var lines = specs.map(function (spec) {
  accountPrefs.weekStart = spec[1];
  var s = ThroughputPage.series(fixture, spec[2], new Date(spec[0]));
  var expected = s && { matched: s.matched, starts: s.starts.map(isoDate), values: s.values };
  return JSON.stringify({
    now: spec[0], week_start: spec[1] === 0 ? 'sunday' : 'monday', query: query(spec[2]), expected: expected,
  });
});
console.log('GOLDEN-BEGIN');
console.log('[');
console.log(lines.join(',\n'));
console.log(']');
console.log('GOLDEN-END');

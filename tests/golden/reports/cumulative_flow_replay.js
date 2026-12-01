// Frozen: cumulative_flow_golden.json is the output of this script on the app.js before the server took over; rerun it only against that file.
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
eval(block('  var CumulativeFlowPage = (function () {', '\n  })();'));

if (new Date(2026, 10, 1, 12).getTimezoneOffset() !== 360 || new Date(2026, 6, 1, 12).getTimezoneOffset() !== 300) {
  throw new Error('the zone data does not know America/Chicago');
}

var fixture = require('./flow_fixture.js').fixture;
var FALL = '2026-11-03T18:00:00Z';
var SPRING = '2026-03-12T15:00:00Z';
var base = {
  valueType: 'count', period: '30', from: '', to: '', days: '30', user: '', color: '', labels: [], labelMode: 'and',
};
var specs = [];
function add(now, over) {
  specs.push([now, Object.assign({}, base, over)]);
}

add(FALL, { period: '7' });
add(FALL, {});
add(FALL, { period: 'this-month' });
add(FALL, { period: 'last-month' });
add(FALL, { period: 'absolute', from: '2026-10-28', to: '2026-11-03' });
add(FALL, { period: 'absolute', from: '2026-11-01', to: '2026-12-31' });
add(FALL, { period: 'relative', days: '14' });
add(FALL, { period: 'relative', days: '1' });
add(FALL, { period: 'relative', days: '0' });
add(FALL, { period: 'relative', days: '1097' });
add(FALL, { period: 'absolute', from: '2026-10-10', to: '2026-10-01' });
add(FALL, { period: 'absolute', from: '', to: '2026-10-01' });
add(FALL, { period: 'absolute', from: '2020-01-01', to: '2026-10-01' });
add(FALL, { period: 'absolute', from: '2026-12-01', to: '2026-12-10' });
add(FALL, { period: 'absolute', from: '2026-08-01', to: '2026-08-10', valueType: 'estimate' });
add(FALL, { period: '14', valueType: 'estimate' });
add(FALL, { period: '14', valueType: 'points' });
add(FALL, { period: '14', user: 'u1' });
add(FALL, { period: '14', user: 'unassigned' });
add(FALL, { period: '14', color: 'red' });
add(FALL, { period: '14', color: 'ghost' });
add(FALL, { period: '14', labels: ['x'] });
add(FALL, { period: '14', labels: ['x', 'y'] });
add(FALL, { period: '14', labels: ['x', 'y'], labelMode: 'or' });
add(FALL, { period: '14', labels: ['nothing'], valueType: 'estimate' });
add(FALL, { period: 'absolute', from: '2026-09-01', to: '2026-10-31', user: 'u2', valueType: 'estimate' });
add(SPRING, { period: '7' });
add(SPRING, { period: 'absolute', from: '2026-03-07', to: '2026-03-09' });
add(SPRING, { period: 'this-month', valueType: 'estimate' });

function query(values) {
  var out = { tz: 'America/Chicago', value_type: values.valueType };
  if (values.period === 'absolute') {
    out.period = 'custom';
    out.from = values.from;
    out.to = values.to;
  } else if (values.period === 'relative') {
    out.period = values.days;
  } else {
    out.period = values.period;
  }
  if (values.user) out.user = values.user === 'unassigned' ? 'none' : values.user;
  if (values.color) out.color = values.color;
  if (values.labels.length) out.labels = JSON.stringify(values.labels);
  out.label_mode = values.labelMode;
  return out;
}

var lines = specs.map(function (spec) {
  var values = spec[1];
  var now = new Date(spec[0]);
  var range = CumulativeFlowPage.periodRange(values, now);
  var expected = null;
  if (range) {
    var tasks = ReportFilter.filterTasks(fixture.tasks, values);
    var s = CumulativeFlowPage.seriesByDay(fixture, tasks, range, values.valueType);
    expected = {
      matched: tasks.length,
      days: { from: isoDate(s.ends[0]), n: s.ends.length },
      bands: s.keys.map(function (key, i) { return { key: key, name: s.order[i], counts: s.counts[i] }; }),
    };
  }
  return JSON.stringify({ now: spec[0], query: query(values), expected: expected });
});
console.log('GOLDEN-BEGIN');
console.log('[');
console.log(lines.join(',\n'));
console.log(']');
console.log('GOLDEN-END');

// Frozen: monte_carlo_golden.json is the output of this script on the app.js and pure.js before the server took over; rerun it only against those files.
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
eval(block('  var MonteCarloPage = (function () {', '\n  })();').replace('PCTS: PCTS,', 'percentile: percentile, PCTS: PCTS,'));

if (new Date(2026, 10, 1, 12).getTimezoneOffset() !== 360 || new Date(2026, 6, 1, 12).getTimezoneOffset() !== 300) {
  throw new Error('the zone data does not know America/Chicago');
}

var fixture = require('./flow_fixture.js').fixture;
var FALL = '2026-11-03T18:00:00Z';
var SPRING = '2026-03-12T15:00:00Z';
var LATE_SUMMER = '2026-08-31T05:30:00Z';
var MARCH_END = '2026-03-31T12:00:00Z';
var SWITCH = '2026-11-01T08:00:00Z';
var base = {
  period: '30', from: '', to: '', target: 'done', user: '', color: '', label: '',
  countColumn: '', countUser: '', countColor: '', countLabel: '',
};
var specs = [];
function add(now, over) {
  specs.push([now, Object.assign({}, base, over)]);
}

add(FALL, {});
add(FALL, { period: '7' });
add(FALL, { period: '1' });
add(FALL, { period: '45' });
add(FALL, { period: '90' });
add(FALL, { period: '400' });
add(FALL, { period: '6m' });
add(FALL, { period: '12m' });
add(FALL, { period: 'custom', from: '2026-10-01', to: '2026-10-31' });
add(FALL, { period: 'custom', from: '2026-10-01', to: '2026-12-31' });
add(FALL, { period: 'custom', from: '2026-11-03', to: '2026-11-03' });
add(FALL, { period: 'custom', from: '2026-09-01', to: '2026-08-01' });
add(FALL, { period: 'custom', from: '2026-11-04', to: '2026-11-10' });
add(FALL, { period: 'custom', from: '2016-01-01', to: '2026-11-03' });
add(FALL, { period: 'custom', from: '2016-11-03', to: '2026-11-03' });
add(FALL, { period: 'custom', from: '', to: '2026-11-03' });
add(FALL, { period: 'custom', from: 'soon', to: '2026-11-03' });
add(FALL, { period: '60', target: 'doing' });
add(FALL, { period: '60', target: 'todo' });
add(FALL, { period: '60', user: 'u1' });
add(FALL, { period: '60', user: 'none' });
add(FALL, { period: '60', color: 'red' });
add(FALL, { period: '60', color: 'none' });
add(FALL, { period: '60', label: 'x' });
add(FALL, { period: '60', label: 'y', color: 'red' });
add(FALL, { period: '60', user: 'u2', label: 'y' });
add(FALL, { period: '60', color: 'ghost' });
add(FALL, { countColumn: 'todo' });
add(FALL, { countColumn: 'done' });
add(FALL, { countColumn: 'gone' });
add(FALL, { countUser: 'u1' });
add(FALL, { countUser: 'none' });
add(FALL, { countColor: 'red' });
add(FALL, { countColor: 'none' });
add(FALL, { countLabel: 'x' });
add(FALL, { countColumn: 'todo', countUser: 'none', countLabel: 'y' });
add(FALL, { countColumn: 'doing', countColor: 'c1' });
add(SPRING, { period: '30' });
add(SPRING, { period: '6m' });
add(SPRING, { period: '12m' });
add(SPRING, { period: 'custom', from: '2026-03-01', to: '2026-03-31' });
add(LATE_SUMMER, { period: '6m' });
add(LATE_SUMMER, { period: '12m' });
add(LATE_SUMMER, { period: '14' });
add(MARCH_END, { period: '6m' });
add(MARCH_END, { period: '12m' });
add(SWITCH, { period: '7' });
add(SWITCH, { period: '6m' });

function query(values) {
  var out = { tz: 'America/Chicago', period: values.period, target: values.target };
  if (values.period === 'custom') {
    out.from = values.from;
    out.to = values.to;
  }
  if (values.user) out.user = values.user;
  if (values.color) out.color = values.color;
  if (values.label) out.label = values.label;
  if (values.countColumn) out.count_column = values.countColumn;
  if (values.countUser) out.count_user = values.countUser;
  if (values.countColor) out.count_color = values.countColor;
  if (values.countLabel) out.count_label = values.countLabel;
  return out;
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

function run(values) {
  var range = MonteCarloPage.periodRange(values.period, values.from, values.to, new Date());
  if (!range) return null;
  var filter = { user: values.user, color: values.color, label: values.label };
  var tasks = fixture.tasks.filter(function (t) { return MonteCarloPage.taskMatches(t, filter); });
  var column = fixture.columns.filter(function (c) { return c.id === values.target; })[0];
  var series = MonteCarloPage.dailyThroughput(tasks, column ? column.name : '', range.start, range.days);
  var count = MonteCarloPage.boardCount(fixture.tasks, {
    column: values.countColumn, openOnly: true, user: values.countUser, color: values.countColor,
    label: values.countLabel,
  });
  return {
    matched: tasks.length,
    from: isoDate(series.starts[0]),
    n: series.counts.length,
    counts: runs(series.counts),
    board_count: count,
  };
}

var cases = specs.map(function (spec) {
  NOW = new RealDate(spec[0]).getTime();
  var expected = run(spec[1]);
  NOW = null;
  return JSON.stringify({ now: spec[0], query: query(spec[1]), expected: expected });
});

var lists = [
  ['2026-11-05'],
  ['2026-11-05', '2026-11-05', '2026-11-05'],
  ['2026-11-05', '2026-11-06', '2026-11-06', '2026-11-09', '2026-11-12'],
  ['2026-10-30', '2026-10-31', '2026-11-01', '2026-11-01', '2026-11-02', '2026-11-02', '2026-11-02', '2026-11-05'],
  ['2026-03-06', '2026-03-07', '2026-03-08', '2026-03-09', '2026-03-09', '2026-03-12', '2026-03-20'],
  ['2026-12-30', '2026-12-31', '2027-01-01', '2027-01-01', '2027-01-02', '2027-01-04', '2027-01-04', '2027-01-04',
    '2027-01-10', '2027-01-11', '2027-01-15', '2027-01-15', '2027-01-20', '2027-01-21', '2027-01-30', '2027-02-02',
    '2027-02-02', '2027-02-04', '2027-02-10', '2027-02-11'],
];
var picks = lists.map(function (days) {
  var sorted = days.map(function (day) {
    var p = day.split('-');
    return new Date(+p[0], +p[1] - 1, +p[2], 15).getTime();
  });
  var forecast = MonteCarloPage.bucketForecast(sorted);
  return JSON.stringify({
    days: days,
    percentiles: MonteCarloPage.PCTS.map(function (p) {
      return [p, isoDate(new Date(MonteCarloPage.percentile(sorted, p)))];
    }),
    histogram: { first: isoDate(new Date(forecast.first)), buckets: forecast.buckets },
  });
});

console.log('GOLDEN-BEGIN');
console.log('{"cases":[');
console.log(cases.join(',\n'));
console.log('],"picks":[');
console.log(picks.join(',\n'));
console.log(']}');
console.log('GOLDEN-END');

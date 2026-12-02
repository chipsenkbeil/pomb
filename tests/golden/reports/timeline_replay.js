// Frozen: timeline_golden.json is the output of this script on the app.js before the server took over; rerun it only against that file.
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
var document = {
  getElementById: function () { return null; },
  querySelectorAll: function () { return []; },
};
var TimelinePage;
eval(block('  const TimelinePage = (() => {', '\n  })();')
  .replace('const TimelinePage', 'TimelinePage')
  .replace('return { init, rangeOf,', 'return { collectBars, isoOf, init, rangeOf,'));

if (new Date(2026, 9, 15, 12).getTimezoneOffset() !== 300 || new Date(2026, 10, 3, 12).getTimezoneOffset() !== 360) {
  throw new Error('the zone data does not know America/Chicago');
}

var FALL = '2026-11-03T18:00:00Z';
var SPRING = '2026-03-12T15:00:00Z';
var columns = [{ id: 'todo', name: 'To do' }, { id: 'doing', name: 'Doing' }];

function task(id, name, columnId, start, end, due, colorId, kind) {
  return {
    id: id, name: name, column_id: columnId, timeline_start: start, timeline_end: end, due_at: due,
    color_id: colorId, kind: kind,
  };
}
var tasks = [
  task('t1', 'alpha', 'todo', '2026-11-01', '2026-11-05', '2026-11-04T02:00:00Z', 'red', 'task'),
  task('t2', 'beta', 'doing', '2026-11-01', '2026-11-05', null, null, 'task'),
  task('t3', 'gamma', 'todo', '2026-10-20', '2026-10-22', '2026-10-25T12:00:00Z', 'ghost', 'task'),
  task('t4', 'delta', 'gone', '2026-11-02', '2026-11-02', null, 'blue', 'task'),
  task('t5', 'epsilon', 'doing', '2027-03-01', '2027-03-10', '2027-03-20T12:00:00-06:00', null, 'task'),
  task('t6', 'zeta', 'todo', '2026-1-3', '2026-11-05', null, null, 'task'),
  task('t7', 'eta', 'todo', '2026-11-03', null, null, null, 'task'),
  task('t8', 'theta', 'todo', '2026-11-09', '2026-11-08', null, null, 'task'),
  task('t9', 'iota', 'doing', '2026-11-10', '2026-11-12', 'garbage', null, 'task'),
  task('t10', 'kappa', 'doing', '2026-11-10', '2026-11-12', '', null, 'task'),
  task('t11', 'lambda', 'todo', '2026-11-04', '2026-11-04', '2026-09-01T12:00:00Z', 'red', 'task'),
  task('t12', 'mu', 'todo', '2026-11-04', '2026-11-04', '2026-11-01T05:00:00Z', null, 'task'),
  task('t13', 'nu', 'todo', '2026-11-04', '2026-11-04', '2026-11-01T04:59:59Z', null, 'task'),
  task('t14', 'xi', 'todo', '2026-11-04', '2026-11-06', null, null, 'epic'),
  task('t15', 'omicron', 'todo', '2026-11-04', '2026-11-06', null, null, undefined),
  task('t16', 'pi', 'todo', null, null, null, null, 'task'),
  task('t17', 'rho', 'doing', '2026-11-04', '2026-11-04', null, 'blue', 'task'),
];
var specs = [
  [FALL, 0, tasks.length], [SPRING, 0, tasks.length], [FALL, 0, 0], [FALL, 4, 5],
  ['2026-11-01T04:59:59Z', 1, 2], ['2026-11-01T05:00:00Z', 1, 2],
  [FALL, 1, 2], [FALL, 2, 3],
];

var cases = specs.map(function (spec) {
  NOW = new RealDate(spec[0]).getTime();
  var cards = tasks.slice(spec[1], spec[2]).filter(function (t) { return t.kind !== 'epic'; });
  var bars = TimelinePage.collectBars({ columns: columns, tasks: cards });
  var today = Date.UTC(new Date().getFullYear(), new Date().getMonth(), new Date().getDate()) / 86400000;
  var range = TimelinePage.rangeOf(bars, today);
  var byId = {};
  tasks.forEach(function (t) { byId[t.id] = t; });
  var out = {
    now: spec[0],
    tasks: [spec[1], spec[2]],
    bars: bars.map(function (bar) {
      return [
        bar.id, bar.name, bar.column, TimelinePage.isoOf(bar.start), TimelinePage.isoOf(bar.end),
        bar.due === null ? null : TimelinePage.isoOf(bar.due), byId[bar.id].color_id || null,
      ];
    }),
    first: TimelinePage.isoOf(range.first),
    last: TimelinePage.isoOf(range.last),
  };
  NOW = null;
  return out;
});
console.log('GOLDEN-BEGIN');
console.log('{"columns":' + JSON.stringify(columns) + ',');
console.log('"tasks":' + JSON.stringify(tasks) + ',');
console.log('"cases":[');
console.log(cases.map(function (c) { return JSON.stringify(c); }).join(',\n'));
console.log(']}');
console.log('GOLDEN-END');

// Frozen: due_date_golden.json is the output of this script on the app.js and pure.js before the server took over; rerun it only against those files.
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
var document = { getElementById: function () { return null; } };
var pure = require('../../../static/pure.js');
var escapeHtml = pure.escapeHtml, LocalTime = pure.LocalTime;
LocalTime.use({ hour12: true, weekStart: 0 });
eval(block('  function parseDueAt(s) {', '\n  }\n'));
var DueDatePage;
eval(block('  var DueDatePage = (function () {', '\n  })();').replace('return { init: init };', 'return { classify: classify };'));

var FALL = '2026-11-03T18:00:00Z';
var LATER = '2026-12-31T00:00:00Z';

function task(id, name, dueAt, completedAt, dueDone) {
  return { id: id, name: name, due_at: dueAt, completed_at: completedAt, due_done: dueDone };
}
var tasks = [
  task('on_time', 'on_time', '2026-11-05T12:00:00Z', '2026-11-05T11:59:59.999Z', false),
  task('exact', 'exact', '2026-11-05T12:00:00Z', '2026-11-05T12:00:00Z', false),
  task('late', 'late', '2026-11-05T12:00:00Z', '2026-11-05T12:00:00.001Z', false),
  task('overdue', 'overdue', '2026-10-01T09:00:00Z', null, false),
  task('upcoming', 'upcoming', '2027-01-01T09:00:00Z', null, false),
  task('marked', 'marked', '2026-10-02T09:00:00Z', null, true),
  task('marked_done', 'marked_done', '2026-10-03T09:00:00Z', '2026-10-04T09:00:00Z', true),
  task('lowercase', 'lowercase', '2026-11-05t12:00:00z', null, false),
  task('spaced', 'spaced', '2026-11-05 12:00:00Z', null, false),
  task('offset', 'offset', '2026-11-05T12:00:00-06:00', null, false),
  task('bad_due', 'bad_due', 'soon', null, false),
  task('empty_due', 'empty_due', '', null, false),
  task('no_due', 'no_due', null, null, false),
  task('bad_done', 'bad_done', '2026-10-05T09:00:00Z', 'never', false),
  task('empty_done', 'empty_done', '2026-10-06T09:00:00Z', '', false),
  task('untitled', '', '2026-10-07T09:00:00Z', null, false),
  task('tie_b', 'tie_b', '2026-11-20T09:00:00Z', null, false),
  task('tie_a', 'tie_a', '2026-11-20T09:00:00Z', null, false),
  task('at_now', 'at_now', FALL, null, false),
  task('after_now', 'after_now', '2026-11-03T18:00:00.001Z', null, false),
  task('before_now', 'before_now', '2026-11-03T17:59:59.999Z', null, false),
  task('nonzero_zone', 'nonzero_zone', '2026-11-03T20:30:00+02:00', null, false),
];

var specs = [[FALL, 0, tasks.length], [LATER, 0, tasks.length], [FALL, 0, 0], [FALL, 10, 13]];
var STATUS = { 'On time': 'on_time', 'Late': 'late', 'Overdue': 'overdue', 'Upcoming': 'upcoming' };
var cases = specs.map(function (spec) {
  NOW = new RealDate(spec[0]).getTime();
  var rows = DueDatePage.classify(tasks.slice(spec[1], spec[2])).map(function (row) {
    var name = row.name === '(untitled)' ? '' : row.name;
    return [name, row.dueMs, STATUS[row.status], row.doneText !== '—'];
  });
  NOW = null;
  return { now: spec[0], tasks: [spec[1], spec[2]], rows: rows };
});
console.log('GOLDEN-BEGIN');
console.log('{"tasks":' + JSON.stringify(tasks) + ',');
console.log('"cases":[');
console.log(cases.map(function (c) { return JSON.stringify(c); }).join(',\n'));
console.log(']}');
console.log('GOLDEN-END');

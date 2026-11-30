// Frozen: its output is cycle_lead_golden.json, and it only runs against the browser math the server replaced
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
var accountPrefs = { hour12: true, weekStart: 0 };
function escapeHtml(s) { return String(s); }
var ReportChart = {};
eval(block('  function daysIntoWeek(d) {', '\n  }\n'));
eval(block('  var CycleLeadPage = (function () {', '\n  })();'));

if (new Date(2026, 10, 1, 12).getTimezoneOffset() !== 360 || new Date(2026, 6, 1, 12).getTimezoneOffset() !== 300) {
  throw new Error('the zone data does not know America/Chicago');
}

var RealDate = Date;
var clock = 0;
function FakeDate() {
  var args = Array.prototype.slice.call(arguments);
  if (args.length === 0) args = [clock];
  return new (Function.prototype.bind.apply(RealDate, [null].concat(args)))();
}
FakeDate.prototype = RealDate.prototype;
FakeDate.parse = RealDate.parse;
FakeDate.now = function () { return clock; };
Date = FakeDate;

function moved(at) { return { kind: 'moved', created_at: at }; }
var tasks = [
  { id: 'c1', name: 'Moved once', created_at: '2026-10-20T15:00:00Z', completed_at: '2026-11-02T15:00:00Z', history: [moved('2026-10-25T15:00:00Z')] },
  { id: 'c2', name: 'Never moved', created_at: '2026-10-01T12:00:00Z', completed_at: '2026-11-01T04:59:59Z', history: [] },
  { id: 'c3', name: 'Unordered moves', created_at: '2026-10-30T12:00:00Z', completed_at: '2026-11-01T05:00:00Z', history: [moved('2026-10-31T12:00:00Z'), moved('2026-10-30T18:00:00Z')] },
  { id: 'c4', name: 'Moved before creation', created_at: '2026-09-10T12:00:00Z', completed_at: '2026-09-20T12:00:00Z', history: [moved('2026-09-01T12:00:00Z')] },
  { id: 'c5', name: 'Done before created', created_at: '2026-10-10T12:00:00Z', completed_at: '2026-10-05T12:00:00Z', history: [] },
  { id: 'c6', name: 'Open', created_at: '2026-10-10T12:00:00Z', completed_at: null, history: [] },
  { id: 'c7', name: 'Empty completion', created_at: '2026-10-10T12:00:00Z', completed_at: '', history: [] },
  { id: 'c8', name: 'Too old', created_at: '2026-04-01T12:00:00Z', completed_at: '2026-05-01T12:00:00Z', history: [] },
  { id: 'c9', name: 'Bad creation', created_at: 'bad', completed_at: '2026-10-20T12:00:00Z', history: [] },
  { id: 'c10', name: 'Bad move', created_at: '2026-10-14T12:00:00Z', completed_at: '2026-10-18T12:00:00.250Z',
    history: [moved('nope'), { kind: 'created', created_at: '2026-10-15T12:00:00Z' }, moved('2026-10-16T12:00:00.500Z')] },
  { id: 'c11', name: 'First day of the window', created_at: '2026-08-01T12:00:00Z', completed_at: '2026-08-16T05:00:00Z', history: [] },
  { id: 'c12', name: 'Last second before the window', created_at: '2026-08-01T12:00:00Z', completed_at: '2026-08-16T04:59:59Z', history: [] },
  { id: 'c13', name: 'After now', created_at: '2026-11-01T12:00:00Z', completed_at: '2026-11-04T12:00:00Z', history: [moved('2026-11-02T12:00:00Z')] },
  { id: 'c14', name: 'Averaged a', created_at: '2026-10-21T12:00:00Z', completed_at: '2026-10-23T12:00:00Z', history: [moved('2026-10-22T08:00:00Z')] },
  { id: 'c15', name: 'Averaged b', created_at: '2026-10-21T00:00:00Z', completed_at: '2026-10-24T12:00:00Z', history: [moved('2026-10-22T00:00:00Z')] },
  { id: 'c16', name: 'Averaged c', created_at: '2026-10-20T07:00:00Z', completed_at: '2026-10-22T05:00:00Z', history: [moved('2026-10-21T01:00:00Z')] },
  { id: 'c17', name: 'Spring first hour', created_at: '2026-03-02T12:00:00Z', completed_at: '2026-03-08T07:00:00Z', history: [moved('2026-03-05T12:00:00Z')] },
  { id: 'c18', name: 'Spring last second', created_at: '2026-03-02T12:00:00Z', completed_at: '2026-03-08T05:59:59Z', history: [] },
  { id: 'c19', name: 'Spring after the change', created_at: '2026-03-08T09:00:00Z', completed_at: '2026-03-10T09:00:00Z', history: [moved('2026-03-09T09:00:00Z')] },
  { id: 'c20', name: 'Week of the edge', created_at: '2026-11-03T12:00:00Z', completed_at: '2026-11-08T05:59:59Z', history: [] },
];

var FALL = '2026-11-03T18:00:00Z';
var SPRING = '2026-03-12T15:00:00Z';
var EDGE_BEFORE = '2026-11-08T05:59:59Z';
var EDGE_AT = '2026-11-08T06:00:00Z';
var specs = [[FALL, 0], [FALL, 1], [SPRING, 0], [SPRING, 1], [EDGE_BEFORE, 0], [EDGE_AT, 0], [EDGE_BEFORE, 1], [EDGE_AT, 1]];

function day(d) {
  function pad(n) { return (n < 10 ? '0' : '') + n; }
  return d.getFullYear() + '-' + pad(d.getMonth() + 1) + '-' + pad(d.getDate());
}

function expected(now, weekStart) {
  clock = RealDate.parse(now);
  accountPrefs.weekStart = weekStart;
  var times = CycleLeadPage.computeTimes(tasks);
  var data = CycleLeadPage.bucketize(times);
  return {
    completed: times.length,
    weeks: data.starts.map(function (start, i) {
      return [day(start), data.avg[i].cycle, data.avg[i].lead, data.avg[i].n];
    }),
    tasks: data.tasks.map(function (t) {
      return [t.id, t.name, t.doneAt, t.fromAt.cycle, t.fromAt.lead, t.cycle, t.lead];
    }),
  };
}

var lines = specs.map(function (spec) {
  return JSON.stringify({ now: spec[0], week_start: spec[1] === 0 ? 'sunday' : 'monday', expected: expected(spec[0], spec[1]) });
});
console.log('GOLDEN-BEGIN');
console.log('{"tasks":' + JSON.stringify(tasks) + ',');
console.log('"cases":[');
console.log(lines.join(',\n'));
console.log(']}');
console.log('GOLDEN-END');

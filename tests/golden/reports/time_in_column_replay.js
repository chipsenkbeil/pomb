// Frozen: its output is time_in_column_golden.json, and it only runs against the browser math the server replaced
var fs = require('fs');
var src = fs.readFileSync(process.argv[2], 'utf8');
var start = src.indexOf('  var TimeInColumnPage = (function () {');
var end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('TimeInColumnPage not found');
var document = { getElementById: function () { return null; } };
function escapeHtml(s) { return String(s); }
const { ColumnHistory } = require('../../../static/pure.js');
eval(src.slice(start, end));

var MIN = 60000, HOUR = 60 * MIN, DAY = 24 * HOUR;
var NOW = Date.parse('2026-02-01T00:00:00Z');
function iso(ms) { return new Date(ms).toISOString(); }
function ev(kind, detail, col, ms) {
  return { kind: kind, detail: detail, column_id: col, created_at: typeof ms === 'string' ? ms : iso(ms) };
}

var columns = [
  { id: 'todo', name: 'To-do', former_names: [] },
  { id: 'rev', name: 'Reviewing', former_names: ['In Review'] },
  { id: 'back', name: 'Back to work', former_names: [] },
  { id: 'done', name: 'Done', former_names: [] },
];
function task(id, name, column, createdAt, extra, history) {
  return Object.assign({
    id: id, name: name, column_id: column, created_at: typeof createdAt === 'string' ? createdAt : iso(createdAt),
    color_id: null, labels: [], member_ids: [], history: history,
  }, extra);
}
var tasks = [
  task('a', 'A', 'done', NOW - 10 * DAY, { color_id: 'red', labels: ['bug'], member_ids: ['u1'] }, [
    ev('created', 'Task created in To-do', 'todo', NOW - 10 * DAY),
    ev('moved', 'Moved from To-do to In Review', null, NOW - 6 * DAY),
    ev('moved', 'Moved from In Review to Done', 'done', NOW - 4 * DAY - 3 * HOUR - 7 * MIN),
  ]),
  task('b', 'B', 'todo', NOW - 2 * DAY, {}, []),
  task('g', 'G', 'done', NOW - 6 * DAY, { labels: ['x'], member_ids: ['u2'] }, [
    ev('created', 'Task created in To-do', 'todo', NOW - 6 * DAY),
    ev('moved', 'Moved from To-do to Parked', 'parked', NOW - 4 * DAY),
    ev('moved', 'Moved from Parked to Done', 'done', NOW - DAY),
  ]),
  task('h', 'H', 'todo', NOW - 8 * DAY, { color_id: 'red' }, [
    ev('created', 'Task created in To-do', 'todo', NOW - 8 * DAY),
    ev('moved', 'Moved from To-do to Parked', 'parked', NOW - 5 * DAY),
    ev('moved', 'Moved from Parked to To-do', 'todo', NOW - 3 * DAY),
    ev('moved', 'Moved from To-do to Holding', 'parked', NOW - 2 * DAY),
    ev('moved', 'Moved from Holding to To-do', 'todo', NOW - DAY),
  ]),
  task('c', 'C', 'back', NOW - 3 * DAY, { labels: ['bug', 'x'] }, [
    ev('created', 'Task created in To-do', 'todo', NOW - 3 * DAY),
    ev('moved', 'Moved from To-do to Back to work', 'back', NOW - DAY),
  ]),
  task('d', 'D', 'done', NOW - 9 * DAY, { member_ids: ['u1', 'u2'] }, [
    ev('moved', 'Moved from Reviewing to Done', 'done', NOW - 2 * DAY),
    ev('created', 'Task created in To-do', 'todo', NOW - 9 * DAY),
    ev('moved', 'Moved from To-do to Reviewing', 'rev', NOW - 5 * DAY),
    ev('moved', 'Moved from Done to Reviewing', 'rev', 'not a date'),
    ev('moved', 'Moved from Reviewing to To-do', 'todo', NOW - 5 * DAY),
    ev('renamed', 'Renamed the task', null, NOW - 4 * DAY),
    ev('moved', 'Moved from To-do to Reviewing', 'rev', NOW + DAY),
  ]),
  task('e', 'E', 'rev', NOW - 7 * DAY, { color_id: 'blue', labels: ['bug'] }, [
    ev('created', 'Task created in Nowhere', null, NOW - 7 * DAY),
    ev('moved', 'Moved from Nowhere to Reviewing', null, NOW - 4 * DAY),
    ev('moved', 'Moved from Reviewing to Elsewhere', null, NOW - 2 * DAY),
    ev('created', 'Someone made this', 'todo', NOW - 7 * DAY),
  ]),
  task('f', 'F', 'todo', 'not a date', {}, []),
  task('k', 'K', 'todo', NOW + 3 * DAY, { member_ids: ['u2'], labels: ['x', 'bug'] }, []),
  task('m', 'M', 'rev', NOW - 12 * HOUR, { color_id: 'red' }, [
    ev('created', 'Task created in Reviewing', 'rev', NOW - 12 * HOUR),
    ev('moved', 'Moved from Reviewing to To-do', 'todo', NOW - 6 * HOUR),
  ]),
];
var data = { columns: columns, tasks: tasks };

var specs = [
  [NOW, { columns: null, periodDays: null, user: '', color: '', label: '' }],
  [NOW, { columns: ['rev'], periodDays: null, user: '', color: '', label: '' }],
  [NOW, { columns: ['todo', 'done'], periodDays: null, user: '', color: '', label: '' }],
  [NOW, { columns: null, periodDays: 1, user: '', color: '', label: '' }],
  [NOW, { columns: null, periodDays: 7, user: '', color: '', label: '' }],
  [NOW, { columns: null, periodDays: null, user: 'u1', color: '', label: '' }],
  [NOW, { columns: null, periodDays: null, user: '', color: 'red', label: '' }],
  [NOW, { columns: null, periodDays: null, user: '', color: 'none', label: '' }],
  [NOW, { columns: null, periodDays: null, user: '', color: '', label: 'bug' }],
  [NOW, { columns: null, periodDays: null, user: 'u2', color: '', label: 'x' }],
  [NOW, { columns: ['rev'], periodDays: 3, user: '', color: '', label: '' }],
  [NOW - 5 * DAY, { columns: null, periodDays: null, user: '', color: '', label: '' }],
  [NOW, { columns: null, periodDays: 2, user: '', color: '', label: 'bug' }],
];

function periodsOf(map) {
  var out = {};
  Object.keys(map).forEach(function (id) {
    out[id] = map[id].map(function (iv) { return [iv.start, iv.end, iv.open]; });
  });
  return out;
}

var boards = specs.map(function (spec) {
  var table = TimeInColumnPage.buildTable(data, spec[1], spec[0]);
  return {
    now: spec[0],
    opts: spec[1],
    expected: {
      columns: table.columns.map(function (c) { return [c.id, c.name]; }),
      rows: table.rows.map(function (r) { return [r.id, r.name, r.ms, periodsOf(r.periods)]; }),
    },
  };
});

var taskCases = tasks.map(function (t) {
  return {
    task: t.id,
    now: NOW,
    expected: TimeInColumnPage.taskRows(data, t, NOW).map(function (r) {
      return [r.id, r.name, r.ms, r.intervals.map(function (iv) { return [iv.start, iv.end, iv.open]; })];
    }),
  };
});

console.log('GOLDEN-BEGIN');
console.log('{"columns":' + JSON.stringify(columns) + ',');
console.log('"tasks":[');
console.log(tasks.map(function (t) { return JSON.stringify(t); }).join(',\n'));
console.log('],');
console.log('"boards":[');
console.log(boards.map(function (c) { return JSON.stringify(c); }).join(',\n'));
console.log('],');
console.log('"task_rows":[');
console.log(taskCases.map(function (c) { return JSON.stringify(c); }).join(',\n'));
console.log(']}');
console.log('GOLDEN-END');

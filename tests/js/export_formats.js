const shared = require('./support/slice.js');
const block = (start, close = '\n  })();') => shared.block(start, close);

eval(block('  var LinkKind = ').replace(/\n[\s\S]*/, ''));
eval(block('  function parseDueAt(s) {', '\n  }'));
let writtenExcel = '';
function Blob(parts) { this.text = parts.join(''); }
const URL = { createObjectURL: (blob) => { writtenExcel = blob.text; return 'blob:x'; }, revokeObjectURL: () => {} };
const document = {
  getElementById: () => null,
  createElement: () => ({ click: () => {}, remove: () => {} }),
  body: { appendChild: () => {} },
};
const apiJson = () => Promise.resolve({ ok: true, json: () => Promise.resolve([]) });
const escapeHtml = (s) => String(s);
const { ReportLanes, isoDate } = require('../../static/pure.js');
eval(block('  function saveBlob(filename, blob) {', '\n  }\n'));
eval(block('  function downloadExcel(filename, rows) {', '\n  }\n'));
eval(block('  var ExportPage = (function () {'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var BoardHistoryPage = (function () {'));

const { check, finish } = require('./support/check.js');

const localIso = (y, m, d, h, min) => new Date(y, m - 1, d, h, min, 0).toISOString();
const dataset = {
  board: { name: 'B' },
  task_url_template: '/open/{id}',
  columns: [{ id: 'todo', name: 'To do' }],
  swimlanes: [],
  colors: [],
  users: [],
  tasks: [],
};
const task = (extra) => Object.assign({ id: 't1', number: 'A-1', name: 'Plan', column_id: 'todo' }, extra);
const IDS = ExportPage.FIELD_GROUPS.map((g) => g.id);
const choices = { columns: ['todo'], fields: IDS, period: '', from: '', to: '', user: '', color: '', label: '' };
const recordOf = (extra, others) => {
  dataset.tasks = [task(extra)].concat(others || []);
  return ExportPage.recordsFor(dataset, choices, [], 'https://pomb.test')[0];
};

check('subtask_markers: one line per subtask with X for done and two spaces for open',
  recordOf({ subtasks: [{ name: 'Write', done: true }, { name: 'Test', done: false }, { name: 'Ship', done: true }] }).subtasks,
  '[X] Write\n[  ] Test\n[X] Ship');
check('subtask_markers: no subtasks is empty', recordOf({}).subtasks, '');

const other = { id: 't2', number: 'A-2', name: 'Build', column_id: 'todo' };
check('relations_and_grouping: one line per link named by the other task, or its id off the board',
  recordOf({
    links: [
      { kind: 'blocked_by', target_id: 't2' },
      { kind: 'related', target_id: 'gone-9' },
      { kind: 'parent', target_id: 't2' },
    ],
  }, [other]).relations,
  'Blocked by Build\nRelated to gone-9\nParent Build');
check('relations_and_grouping: no links is empty', recordOf({}).relations, '');
check('relations_and_grouping: the grouping date comes through, or is empty',
  [recordOf({ grouping_date: '2026-06-01' }).grouping_date, recordOf({}).grouping_date], ['2026-06-01', '']);

check('time_in_hours: minutes divide by 60 and round to two decimals',
  [90, 100, 1, 0, undefined].map((m) => recordOf({ total_minutes: m }).time_spent_hours), ['1.5', '1.67', '0.02', '0', '0']);
check('time_in_hours: the column is Time spent (h) and total_minutes is gone',
  [ExportPage.COLUMNS.filter((c) => c.key === 'time_spent_hours').map((c) => c.label),
    ExportPage.COLUMNS.some((c) => c.key === 'total_minutes'), 'total_minutes' in recordOf({ total_minutes: 5 }),
  ],
  [['Time spent (h)'], false, false]);

check('due_text: a due date reads as local time with AM or PM',
  [localIso(2026, 10, 30, 17, 0), localIso(2026, 10, 30, 9, 5), localIso(2026, 10, 30, 0, 30), localIso(2026, 10, 30, 12, 0)]
    .map((due_at) => recordOf({ due_at }).due_at),
  ['2026-10-30 05:00 PM', '2026-10-30 09:05 AM', '2026-10-30 12:30 AM', '2026-10-30 12:00 PM']);
check('due_text: a stored date with a space separator reads the same',
  recordOf({ due_at: '2026-10-30 17:00:00', due_done: true }).due_at, '2026-10-30 05:00 PM (Done)');
check('due_text: a done due date ends with (Done)',
  recordOf({ due_at: localIso(2026, 10, 30, 17, 0), due_done: true }).due_at, '2026-10-30 05:00 PM (Done)');
check('due_text: no due date is empty even when done', recordOf({ due_done: true }).due_at, '');
check('due_text: the Due done column and field are gone',
  [ExportPage.COLUMNS.some((c) => c.key === 'due_done'),
    ExportPage.FIELD_GROUPS.some((g) => g.keys.indexOf('due_done') !== -1),
    'due_done' in recordOf({ due_done: true }),
  ],
  [false, false, false]);

const full = recordOf({
  due_at: localIso(2026, 10, 30, 17, 0), due_done: true, total_minutes: 90, grouping_date: '2026-06-01',
  subtasks: [{ name: 'Write', done: true }, { name: 'Test', done: false }],
  links: [{ kind: 'blocked_by', target_id: 't2' }],
}, [other]);
const row = ExportPage.recordToRow(full, [], IDS);
const columns = ExportPage.COLUMNS.filter((c) => c.key !== 'fields');
check('formats_agree: the table row holds the record value for every column in order',
  row, columns.map((c) => full[c.key]));
check('formats_agree: the record keys are the column keys',
  Object.keys(full), columns.map((c) => c.key));
check('formats_agree: the shared record has the new value formats',
  [full.subtasks, full.relations, full.time_spent_hours, full.due_at, full.grouping_date],
  ['[X] Write\n[  ] Test', 'Blocked by Build', '1.5', '2026-10-30 05:00 PM (Done)', '2026-06-01']);
downloadExcel('log.xls', [['note', 'a  b\nc']]);
check('download_excel_should_keep_a_newline_and_doubled_spaces: the cell keeps the nbsp and the same-cell br',
  writtenExcel.match(/<td>a[\s\S]*?<\/td>/)[0],
  '<td>a &nbsp;b<br style="mso-data-placement:same-cell">c</td>');
finish();

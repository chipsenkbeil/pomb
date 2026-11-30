var src = require('fs').readFileSync(process.argv[2], 'utf8');
var start = src.indexOf('  var TimeInColumnPage = (function () {');
var end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('TimeInColumnPage not found');
var document = { getElementById: function () { return null; } };
function escapeHtml(s) { return String(s); }
var csvStart = src.indexOf('  function csvText(value) {');
var csvEnd = src.indexOf('  function downloadCsv(', csvStart);
if (csvStart < 0 || csvEnd < csvStart) throw new Error('csvText not found');
eval(src.slice(csvStart, csvEnd));
const { ColumnHistory, ReportFile } = require('../../static/pure.js');
eval(src.slice(start, end));

var MIN = 60000, HOUR = 60 * MIN, DAY = 24 * HOUR;
var NOW = Date.parse('2026-02-01T00:00:00Z');
function iso(ms) { return new Date(ms).toISOString(); }

const { check, finish } = require('./support/check.js');

const stay = (from, to, open) => {
  return { start: iso(from), end: iso(to), open: !!open, ms: to - from };
};
const REV_END = NOW - 4 * DAY - 3 * HOUR - 7 * MIN;
const aTodo = stay(NOW - 10 * DAY, NOW - 6 * DAY);
const aRev = stay(NOW - 6 * DAY, REV_END);
const aDone = stay(REV_END, NOW, true);
const bTodo = stay(NOW - 2 * DAY, NOW, true);
var columns = [
  { id: 'todo', name: 'To-do' },
  { id: 'rev', name: 'Reviewing' },
  { id: 'done', name: 'Done' },
];
const boardReport = {
  columns: columns,
  rows: [
    { id: 'a', name: 'A', ms: { todo: aTodo.ms, rev: aRev.ms, done: aDone.ms },
      periods: { todo: [aTodo], rev: [aRev], done: [aDone] } },
    { id: 'b', name: 'B', ms: { todo: bTodo.ms }, periods: { todo: [bTodo] } },
  ],
};

const t = TimeInColumnPage.fromBoardReport(boardReport);
check('columns come from the report', t.columns, columns);
check('row totals come from the report', t.rows.map((r) => r.ms),
  [{ todo: 4 * DAY, rev: 2 * DAY - 3 * HOUR - 7 * MIN, done: 4 * DAY + 3 * HOUR + 7 * MIN }, { todo: 2 * DAY }]);
check('board periods become epoch milliseconds', t.rows[0].periods.rev, [{ start: NOW - 6 * DAY, end: REV_END, open: false, ms: aRev.ms }]);
check('an open period stays open', t.rows[1].periods.todo.map((iv) => [iv.end, iv.open]), [[NOW, true]]);

const taskReport = {
  id: 'a', name: 'A',
  rows: [
    { id: 'todo', name: 'To-do', ms: aTodo.ms, intervals: [aTodo] },
    { id: 'rev', name: 'Reviewing', ms: aRev.ms, intervals: [aRev] },
    { id: 'done', name: 'Done', ms: aDone.ms, intervals: [aDone] },
  ],
};
const task = TimeInColumnPage.fromTaskReport(taskReport);
const ta = task.rows;
check('task report keeps its name', [task.id, task.name], ['a', 'A']);
check('task rows keep the order of the report', ta.map((r) => r.id), ['todo', 'rev', 'done']);
check('task row total', ta.map((r) => r.ms), [4 * DAY, 2 * DAY - 3 * HOUR - 7 * MIN, 4 * DAY + 3 * HOUR + 7 * MIN]);
check('task row intervals', ta[1].intervals.map((iv) => [iv.start, iv.end, iv.open]),
  [[NOW - 6 * DAY, REV_END, false]]);
check('current column interval is open and ends now', ta[2].intervals.map((iv) => [iv.end, iv.open]), [[NOW, true]]);

var ms = 27 * DAY + 3 * HOUR + 7 * MIN + 40000;
check('minutes', TimeInColumnPage.fmtDuration(ms, 'minutes'), '27d 03h 08m');
check('hours', TimeInColumnPage.fmtDuration(ms, 'hours'), '27d 03h');
check('days', TimeInColumnPage.fmtDuration(ms, 'days'), '27d');
check('zero minutes', TimeInColumnPage.fmtDuration(0, 'minutes'), '0m');

check('board human export', TimeInColumnPage.boardExportRows(t, 'human', 'minutes'),
  [['Task', 'To-do', 'Reviewing', 'Done'], ['A', '4d 00h 00m', '1d 20h 53m', '4d 03h 07m'], ['B', '2d 00h 00m', '0m', '0m']]);
check('board seconds export', TimeInColumnPage.boardExportRows(t, 'seconds', 'minutes').slice(1),
  [['A', 4 * DAY / 1000, (2 * DAY - 3 * HOUR - 7 * MIN) / 1000, (4 * DAY + 3 * HOUR + 7 * MIN) / 1000], ['B', 2 * DAY / 1000, 0, 0]]);
check('board periods export', TimeInColumnPage.boardExportRows(t, 'periods', 'minutes')[2],
  ['B', iso(NOW - 2 * DAY) + ' - ' + iso(NOW), '', '']);
const filtered = TimeInColumnPage.fromBoardReport({
  columns: [columns[1]],
  rows: [{ id: 'a', name: 'A', ms: { rev: aRev.ms }, periods: { rev: [aRev] } }],
});
check('export follows the columns the report names', TimeInColumnPage.boardExportRows(filtered, 'seconds', 'minutes'),
  [['Task', 'Reviewing'], ['A', (2 * DAY - 3 * HOUR - 7 * MIN) / 1000]]);
check('task export', TimeInColumnPage.taskExportRows(ta, 'seconds').slice(0, 2),
  [['Column', 'Time total seconds'], ['To-do', 4 * DAY / 1000]]);
check('task periods export', TimeInColumnPage.taskExportRows(ta, 'periods')[3],
  ['Done', iso(REV_END) + ' - ' + iso(NOW)]);

var csv = TimeInColumnPage.exportFile([['Task', 'a,"b"'], ['=cmd', 5]], 'csv', 'x');
check('csv name', csv.name, 'x.csv');
check('csv text', Buffer.from(csv.bytes).toString('utf8'), '﻿Task,"a,""b"""\r\n\'=cmd,5');

function crc32(buf) {
  var c = 0xFFFFFFFF;
  for (var i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (var k = 0; k < 8; k++) c = c & 1 ? 0xEDB88320 ^ (c >>> 1) : c >>> 1;
  }
  return (c ^ 0xFFFFFFFF) >>> 0;
}

function readZip(bytes) {
  var buf = Buffer.from(bytes);
  var eocd = buf.length - 22;
  if (buf.readUInt32LE(eocd) !== 0x06054b50) throw new Error('no end of central directory');
  var count = buf.readUInt16LE(eocd + 10);
  var at = buf.readUInt32LE(eocd + 16);
  var files = {};
  for (var i = 0; i < count; i++) {
    if (buf.readUInt32LE(at) !== 0x02014b50) throw new Error('bad central entry');
    var crc = buf.readUInt32LE(at + 16), size = buf.readUInt32LE(at + 24);
    var nameLen = buf.readUInt16LE(at + 28), local = buf.readUInt32LE(at + 42);
    var name = buf.slice(at + 46, at + 46 + nameLen).toString('utf8');
    if (buf.readUInt32LE(local) !== 0x04034b50) throw new Error('bad local header');
    var start = local + 30 + buf.readUInt16LE(local + 26) + buf.readUInt16LE(local + 28);
    var data = buf.slice(start, start + size);
    if (crc32(data) !== crc) throw new Error('crc mismatch ' + name);
    files[name] = data.toString('utf8');
    at += 46 + nameLen;
  }
  return files;
}
var x = TimeInColumnPage.exportFile([['Task', 'T<&>"1'], ['=cmd', 90]], 'xlsx', 'x');
check('xlsx name', x.name, 'x.xlsx');
var z = readZip(x.bytes);
check('xlsx parts', Object.keys(z).sort(),
  ['[Content_Types].xml', '_rels/.rels', 'xl/_rels/workbook.xml.rels', 'xl/workbook.xml', 'xl/worksheets/sheet1.xml']);
check('xlsx cells', z['xl/worksheets/sheet1.xml'].replace(/^.*<sheetData>|<\/sheetData>.*$/g, ''),
  '<row r="1"><c r="A1" t="inlineStr"><is><t xml:space="preserve">Task</t></is></c><c r="B1" t="inlineStr"><is><t xml:space="preserve">T&lt;&amp;&gt;&quot;1</t></is></c></row>' +
  '<row r="2"><c r="A2" t="inlineStr"><is><t xml:space="preserve">=cmd</t></is></c><c r="B2"><v>90</v></c></row>');

var big = readZip(TimeInColumnPage.exportFile([['x'.repeat(40000)]], 'xlsx', 'x').bytes);
check('xlsx cell is capped', big['xl/worksheets/sheet1.xml'].match(/<t [^>]*>(x+ \.\.\.)<\/t>/)[1].length, 32767);

check('option lists', [TimeInColumnPage.exportKindOptions(), TimeInColumnPage.exportFormatOptions()],
  ['<option value="human">Time human readable</option><option value="seconds">Time total seconds</option><option value="periods">Periods</option>',
    '<option value="xlsx">Excel</option><option value="csv">CSV</option>']);


var ticHost = { innerHTML: '' };
document.getElementById = function (id) { return id === 'tic-table' ? ticHost : null; };
TimeInColumnPage.render(t, 'minutes');
check('table rows carry their task id', (ticHost.innerHTML.match(/<tr class="tic-row" tabindex="0" data-task-id="[^"]*"/g) || []).length, 2);
check('table rows name the task they open', ticHost.innerHTML.indexOf('data-task-id="a"><th scope="row">A</th>') !== -1, true);

var listeners = {};
var opened = [];
TimeInColumnPage.attachRows({ addEventListener: function (type, fn) { listeners[type] = fn; } },
  function (id) { opened.push(id); });
var rowEl = { dataset: { taskId: 'a' } };
function rowEvent(row) {
  return { key: 'Enter', preventDefault: function () {}, target: { closest: function () { return row; } } };
}
listeners.click(rowEvent(rowEl));
listeners.keydown(rowEvent(rowEl));
listeners.click(rowEvent(null));
check('clicking a task row, or Enter on it, opens that task', opened, ['a', 'a']);

const { fn } = require('./support/report_prelude.js').extractors(src);
const requested = [];
const modalBody = {
  innerHTML: '',
  querySelector: () => ({ addEventListener: () => {}, value: '' }),
  querySelectorAll: () => [],
};
const modalTaskId = () => 'a';
const modalBoardId = () => 'b1';
const apiJson = (url, method) => {
  requested.push([method, url]);
  return Promise.resolve({ ok: true, json: () => Promise.resolve(taskReport) });
};
const accountPrefs = { hour12: false };
let modalSubviewOpen = false;
let modalDirty = false;
const toast = () => {};
const cssEscape = (text) => text;
document.querySelector = (selector) => (selector === '#modal-root .task-modal-body' ? modalBody : null);
eval(fn('  function openTaskTimeInColumn() {'));
openTaskTimeInColumn();
setImmediate(() => {
  check('task modal asks the server for one task only', requested,
    [['GET', '/api/boards/b1/reports/time-in-column?task=a']]);
  check('task modal shows the column totals the server sent', ['To-do', 'Reviewing', '4d 00h 00m', '1d 20h 53m']
    .map((text) => modalBody.innerHTML.indexOf(text) !== -1), [true, true, true, true]);
  check('task modal marks its sub-view open', [modalSubviewOpen, modalDirty], [true, true]);
  finish();
});

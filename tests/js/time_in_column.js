const src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const driver = require('./support/report_page_driver.js');
const { readZip } = require('./support/zip.js');
const { check, finish } = require('./support/check.js');
const { block, fn } = prelude.extractors(src);
const { ReportFile, ReportLanes, escapeHtml } = require('../../static/pure.js');
eval(fn('  function csvText(value) {'));
eval(fn('  function csvCell(v) {'));
eval(block('  var ReportFilter = (function () {'));
const ReportBreakdown = { zoneName: () => 'UTC' };
const opened = [];
const openModal = (id) => { opened.push(id); };
const pageSource = block('  var TimeInColumnPage = (function () {') + '\nTimeInColumnPage;';
const loadPage = () => eval(pageSource);
const TimeInColumnPage = loadPage();

const { reply, flush, createWorld } = driver;

const MIN = 60000, HOUR = 60 * MIN, DAY = 24 * HOUR;
const NOW = Date.parse('2026-02-01T00:00:00Z');
const iso = (ms) => new Date(ms).toISOString();

const stay = (from, to, open) => {
  return { start: iso(from), end: iso(to), open: !!open, ms: to - from };
};
const REV_END = NOW - 4 * DAY - 3 * HOUR - 7 * MIN;
const aTodo = stay(NOW - 10 * DAY, NOW - 6 * DAY);
const aRev = stay(NOW - 6 * DAY, REV_END);
const aDone = stay(REV_END, NOW, true);
const bTodo = stay(NOW - 2 * DAY, NOW, true);
const columns = [
  { id: 'todo', name: 'To-do' },
  { id: 'rev', name: 'Reviewing' },
  { id: 'done', name: 'Done' },
];
const boardReport = {
  columns,
  rows: [
    { id: 'a', name: 'A', ms: { todo: aTodo.ms, rev: aRev.ms, done: aDone.ms },
      periods: { todo: [aTodo], rev: [aRev], done: [aDone] } },
    { id: 'b', name: 'B', ms: { todo: bTodo.ms }, periods: { todo: [bTodo] } },
  ],
};
const data = {
  columns,
  users: [{ id: 'u1', username: 'ann' }],
  colors: [{ id: 'c1', label: 'Red', value: '#f00' }],
  tasks: [
    { id: 'a', labels: ['zeta', 'work'] },
    { id: 'e', kind: 'epic', labels: ['only-epic'] },
  ],
};
const SELECTS = ['tic-columns', 'tic-color', 'tic-label', 'tic-swimlane'];

const open = async (body, exportData) => {
  const world = createWorld({ data, selects: SELECTS });
  world.install();
  world.report = body;
  if (exportData) world.exportData = exportData;
  world.element('tic-period').value = 'all';
  world.element('tic-format').value = 'minutes';
  loadPage().init('b1');
  await flush();
  return world;
};

const cells = (html) => Array.from(html.matchAll(/<tr[^>]*>(.*?)<\/tr>/g),
  (row) => Array.from(row[1].matchAll(/<t[hd][^>]*>([^<]*)<\/t[hd]>/g), (cell) => cell[1]));

const sheetRows = (xml) => Array.from(xml.matchAll(/<row r="\d+">(.*?)<\/row>/g),
  (row) => Array.from(row[1].matchAll(/<c r="[A-Z]+\d+"[^>]*>(?:<is><t[^>]*>([^<]*)<\/t><\/is>|<v>([^<]*)<\/v>)<\/c>/g),
    (cell) => (cell[1] === undefined ? Number(cell[2]) : cell[1])));

const exportFile = async (world, kind, format) => {
  world.element('tic-export-kind').value = kind;
  world.element('tic-export-format').value = format;
  const before = world.saved.length;
  world.element('tic-export').fire('click', {});
  const file = world.saved[world.saved.length - 1];
  const bytes = Buffer.from(await file.blob.arrayBuffer());
  const saved = { name: file.name, count: world.saved.length - before };
  if (format === 'xlsx') return Object.assign(saved, { rows: sheetRows(readZip(bytes)['xl/worksheets/sheet1.xml']) });
  const text = bytes.toString('utf8');
  return Object.assign(saved, { bom: text[0], rows: text.slice(1).split('\r\n').map((line) => line.split(',')) });
};

const secondsOf = (ms) => ms / 1000;
const ROW_A = { todo: 4 * DAY, rev: 2 * DAY - 3 * HOUR - 7 * MIN, done: 4 * DAY + 3 * HOUR + 7 * MIN };

(async () => {
  const world = await open(reply(200, boardReport));
  const table = world.element('tic-table');
  check('time in column page: the first request asks the board report with the period',
    [world.reportUrls()[0].startsWith('/api/boards/b1/reports/time-in-column?tz='), world.queries()], [true, [{ period: 'all' }]]);
  check('time in column page: the filters list the board columns, colors and work labels',
    SELECTS.slice(0, 3).map((id) => world.element(id).options.map((o) => [o.value, o.textContent])), [
      [['todo', 'To-do'], ['rev', 'Reviewing'], ['done', 'Done']],
      [['none', 'No color'], ['c1', 'Red']],
      [['work', 'work'], ['zeta', 'zeta']],
    ]);
  check('time in column page: the table lists each task with the time in each column',
    cells(table.innerHTML), [
      ['Task', 'To-do', 'Reviewing', 'Done'],
      ['A', '4d 00h 00m', '1d 20h 53m', '4d 03h 07m'],
      ['B', '2d 00h 00m', '0m', '0m'],
    ]);
  check('time in column page: each table row carries the id of its task',
    Array.from(table.innerHTML.matchAll(/<tr class="tic-row" tabindex="0" data-task-id="([^"]*)"/g), (m) => m[1]), ['a', 'b']);
  check('time in column page: the status counts the tasks shown', world.element('tic-status').textContent, '2 tasks shown.');

  const rowFor = (id) => ({ dataset: { taskId: id } });
  const press = (type, key, row) => table.fire(type, {
    key,
    preventDefault: () => {},
    target: { closest: (selector) => (selector === 'tr[data-task-id]' ? row : null) },
  });
  press('click', '', rowFor('a'));
  press('keydown', 'Enter', rowFor('b'));
  press('keydown', 'Tab', rowFor('a'));
  press('click', '', null);
  check('time in column page: clicking a task row, or Enter on it, opens that task', opened, ['a', 'b']);

  const status = world.element('tic-status');
  world.element('tic-format').value = 'hours';
  world.element('tic-format').fire('change', {});
  await flush();
  check('time in column page: choosing a unit redraws the table in it', cells(table.innerHTML)[1], ['A', '4d 00h', '1d 21h', '4d 03h']);
  world.element('tic-format').value = 'minutes';

  world.element('tic-columns').options[1].selected = true;
  world.element('tic-color').value = 'c1';
  world.report = reply(200, {
    columns: [columns[1]],
    rows: [{ id: 'a', name: 'A', ms: { rev: aRev.ms }, periods: { rev: [aRev] } }],
  });
  world.element('tic-color').fire('change', {});
  await flush();
  check('time in column page: picked filters go in the request', world.queries()[world.queries().length - 1],
    { period: 'all', columns: 'rev', color: 'c1' });
  check('time in column page: a single task reads in the singular', status.textContent, '1 task shown.');
  const filtered = await exportFile(world, 'seconds', 'csv');
  check('time in column page: an export follows the columns the report names', filtered.rows,
    [['Task', 'Reviewing'], ['A', String(secondsOf(ROW_A.rev))]]);

  world.report = reply(200, boardReport);
  world.element('tic-columns').options[1].selected = false;
  world.element('tic-color').value = '';
  world.element('tic-period').fire('change', {});
  await flush();

  const human = await exportFile(world, 'human', 'csv');
  check('time in column page: a csv export holds the human times with a byte order mark', [human.name, human.count, human.bom, human.rows], [
    'time-in-column-human.csv', 1, '﻿', [
      ['Task', 'To-do', 'Reviewing', 'Done'],
      ['A', '4d 00h 00m', '1d 20h 53m', '4d 03h 07m'],
      ['B', '2d 00h 00m', '0m', '0m'],
    ],
  ]);

  const seconds = await exportFile(world, 'seconds', 'xlsx');
  check('time in column page: an xlsx export holds the seconds of each task', [seconds.name, seconds.count, seconds.rows], [
    'time-in-column-seconds.xlsx', 1, [
      ['Task', 'To-do', 'Reviewing', 'Done'],
      ['A', secondsOf(ROW_A.todo), secondsOf(ROW_A.rev), secondsOf(ROW_A.done)],
      ['B', secondsOf(2 * DAY), 0, 0],
    ],
  ]);

  const periods = await exportFile(world, 'periods', 'csv');
  check('time in column page: a periods export lists each stay with its start and end, open ones included',
    [periods.name, periods.rows.slice(1)], [
      'time-in-column-periods.csv', [
        ['A', iso(NOW - 10 * DAY) + ' - ' + iso(NOW - 6 * DAY), iso(NOW - 6 * DAY) + ' - ' + iso(REV_END), iso(REV_END) + ' - ' + iso(NOW)],
        ['B', iso(NOW - 2 * DAY) + ' - ' + iso(NOW), '', ''],
      ],
    ]);
  const periodsSheet = await exportFile(world, 'periods', 'xlsx');
  check('time in column page: a periods export in xlsx holds the same stays', periodsSheet.rows[2],
    ['B', iso(NOW - 2 * DAY) + ' - ' + iso(NOW), '', '']);
  check('time in column page: a load, a filter change and every export never ask for the user select',
    ['tic-user' in world.elements, world.queries().some((query) => 'user' in query)], [false, false]);

  world.report = reply(200, { columns, rows: [] });
  world.element('tic-period').fire('change', {});
  await flush();
  check('time in column page: an empty report says no tasks match', [table.innerHTML, status.textContent],
    ['<p class="settings-hint">No tasks match the filters.</p>', '0 tasks shown.']);

  world.report = reply(500, { message: 'boom' });
  world.element('tic-period').fire('change', {});
  await flush();
  check('time in column page: a failed report load says so', status.textContent, 'Could not load time in column data: HTTP 500');

  let release = null;
  const slow = new Promise((resolve) => { release = resolve; });
  world.report = () => slow;
  world.element('tic-period').fire('change', {});
  world.report = reply(200, { columns, rows: [boardReport.rows[1]] });
  world.element('tic-period').fire('change', {});
  await flush();
  release(reply(200, boardReport));
  await flush();
  check('time in column page: a reply that arrives after a newer request is dropped',
    [status.textContent, cells(table.innerHTML).length], ['1 task shown.', 2]);

  const broken = await open(reply(200, boardReport), reply(500));
  check('time in column page: a failed board load says so', broken.element('tic-status').textContent,
    'Could not load time in column data: HTTP 500');

  const taskReport = {
    id: 'a', name: 'A',
    rows: [
      { id: 'todo', name: 'To-do', ms: aTodo.ms, intervals: [aTodo] },
      { id: 'rev', name: 'Reviewing', ms: aRev.ms, intervals: [aRev] },
      { id: 'done', name: 'Done', ms: aDone.ms, intervals: [aDone] },
    ],
  };
  const ta = TimeInColumnPage.fromTaskReport(taskReport);
  check('time in column page: a task report keeps its id and name', [ta.id, ta.name], ['a', 'A']);
  check('time in column page: task rows keep the order of the report', ta.rows.map((r) => r.id), ['todo', 'rev', 'done']);
  check('time in column page: task rows keep their totals', ta.rows.map((r) => r.ms),
    [4 * DAY, 2 * DAY - 3 * HOUR - 7 * MIN, 4 * DAY + 3 * HOUR + 7 * MIN]);
  check('time in column page: task rows read their intervals as epoch milliseconds',
    ta.rows[1].intervals.map((iv) => [iv.start, iv.end, iv.open]), [[NOW - 6 * DAY, REV_END, false]]);
  check('time in column page: the current column interval is open and ends now',
    ta.rows[2].intervals.map((iv) => [iv.end, iv.open]), [[NOW, true]]);

  const ms = 27 * DAY + 3 * HOUR + 7 * MIN + 40000;
  check('time in column page: a duration in minutes rounds to the minute', TimeInColumnPage.fmtDuration(ms, 'minutes'), '27d 03h 08m');
  check('time in column page: a duration in hours drops the minutes', TimeInColumnPage.fmtDuration(ms, 'hours'), '27d 03h');
  check('time in column page: a duration in days drops the hours', TimeInColumnPage.fmtDuration(ms, 'days'), '27d');
  check('time in column page: a zero duration reads 0m', TimeInColumnPage.fmtDuration(0, 'minutes'), '0m');

  const rows = ta.rows;
  check('time in column page: a task seconds export lists each column total',
    TimeInColumnPage.taskExportRows(rows, 'seconds').slice(0, 2), [['Column', 'Time total seconds'], ['To-do', 4 * DAY / 1000]]);
  check('time in column page: a task periods export lists each stay',
    TimeInColumnPage.taskExportRows(rows, 'periods')[3], ['Done', iso(REV_END) + ' - ' + iso(NOW)]);

  const csv = TimeInColumnPage.exportFile([['Task', 'a,"b"'], ['=cmd', 5]], 'csv', 'x');
  check('time in column page: a csv file takes its stem and quotes its cells', csv.name, 'x.csv');
  check('time in column page: a csv file guards a formula cell and quotes a comma', Buffer.from(csv.bytes).toString('utf8'), '﻿Task,"a,""b"""\r\n\'=cmd,5');

  const x = TimeInColumnPage.exportFile([['Task', 'T<&>"1'], ['=cmd', 90]], 'xlsx', 'x');
  check('time in column page: an xlsx file takes its stem', x.name, 'x.xlsx');
  const z = readZip(x.bytes);
  check('time in column page: an xlsx file holds the workbook parts', Object.keys(z).sort(),
    ['[Content_Types].xml', '_rels/.rels', 'xl/_rels/workbook.xml.rels', 'xl/workbook.xml', 'xl/worksheets/sheet1.xml']);
  check('time in column page: an xlsx file escapes its text and keeps numbers numeric', z['xl/worksheets/sheet1.xml'].replace(/^.*<sheetData>|<\/sheetData>.*$/g, ''),
    '<row r="1"><c r="A1" t="inlineStr"><is><t xml:space="preserve">Task</t></is></c><c r="B1" t="inlineStr"><is><t xml:space="preserve">T&lt;&amp;&gt;&quot;1</t></is></c></row>' +
    '<row r="2"><c r="A2" t="inlineStr"><is><t xml:space="preserve">=cmd</t></is></c><c r="B2"><v>90</v></c></row>');

  const big = readZip(TimeInColumnPage.exportFile([['x'.repeat(40000)]], 'xlsx', 'x').bytes);
  check('time in column page: an xlsx cell is capped in length', big['xl/worksheets/sheet1.xml'].match(/<t [^>]*>(x+ \.\.\.)<\/t>/)[1].length, 32767);

  check('time in column page: the export pickers list the kinds and the formats', [TimeInColumnPage.exportKindOptions(), TimeInColumnPage.exportFormatOptions()],
    ['<option value="human">Time human readable</option><option value="seconds">Time total seconds</option><option value="periods">Periods</option>',
      '<option value="xlsx">Excel</option><option value="csv">CSV</option>']);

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
  globalThis.document.querySelector = (selector) => (selector === '#modal-root .task-modal-body' ? modalBody : null);
  eval(fn('  function openTaskTimeInColumn() {'));
  openTaskTimeInColumn();
  await flush();
  check('task modal asks the server for one task only', requested,
    [['GET', '/api/boards/b1/reports/time-in-column?task=a']]);
  check('task modal shows the column totals the server sent', ['To-do', 'Reviewing', '4d 00h 00m', '1d 20h 53m']
    .map((text) => modalBody.innerHTML.indexOf(text) !== -1), [true, true, true, true]);
  check('task modal marks its sub-view open', [modalSubviewOpen, modalDirty], [true, true]);
  finish();
})();

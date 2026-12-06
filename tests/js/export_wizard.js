const fs = require('fs');
const src = fs.readFileSync(process.argv[2], 'utf8');
const block = (start) => {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  const to = src.indexOf('\n  })();', from) + '\n  })();'.length;
  return src.slice(from, to);
};

let elements = {};
let formatButtons = [];
let saved = [];
let lastBlob = null;
let dataset = null;
let exportStatus = 200;

const makeElement = (id) => {
  const el = {
    id, hidden: false, value: '', checked: false, textContent: '', children: [], handlers: {},
    addEventListener: (type, fn) => { el.handlers[type] = fn; },
    appendChild: (child) => { el.children.push(child); return child; },
    querySelectorAll: () => {
      const found = [];
      const walk = (node) => node.children.forEach((c) => {
        if (c.type === 'checkbox') found.push(c);
        walk(c);
      });
      walk(el);
      return found;
    },
    getAttribute: () => el.format,
    click: () => { saved.push({ name: el.download, blob: el.blob }); },
    remove: () => {},
  };
  return el;
};
const document = {
  getElementById: (id) => {
    if (!/^ex(-|port-status)/.test(id) || /^ex-(swimlane|group)$/.test(id)) return null;
    if (!elements[id]) elements[id] = makeElement(id);
    return elements[id];
  },
  createElement: () => {
    const el = makeElement('');
    Object.defineProperty(el, 'href', { set: () => { el.blob = lastBlob; }, get: () => 'blob:x' });
    return el;
  },
  createTextNode: (text) => ({ children: [], text }),
  querySelectorAll: () => formatButtons,
  body: { appendChild: (node) => node },
};
const escapeHtml = (s) => String(s);
const csvCell = (v) => {
  const s = String(v);
  return /[",\n\r]/.test(s) ? '"' + s.replace(/"/g, '""') + '"' : s;
};
function Blob(parts, opts) { this.text = parts.join(''); this.type = opts.type; }
const URL = {
  createObjectURL: (blob) => { lastBlob = blob; return 'blob:x'; },
  revokeObjectURL: () => {},
};
const apiJson = (path) => {
  const isData = /export-data/.test(path);
  const status = isData ? exportStatus : 200;
  return Promise.resolve({
    ok: status === 200, status, json: () => Promise.resolve(isData ? dataset : []),
  });
};

const { ReportLanes, isoDate } = require('../../static/pure.js');
eval(block('  var ExportPage = (function () {'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var BoardHistoryPage = (function () {'));

const { check, finish } = require('./support/check.js');

const NOW = new Date(2026, 5, 15, 12, 0, 0);
const at = (y, m, d) => new Date(y, m, d, 9, 0, 0).toISOString();
const baseTasks = () => [
  { id: 't1', number: 'A-1', name: 'Plan', column_id: 'todo', member_ids: ['u1'], color_id: 'red', labels: ['api'] },
  { id: 't2', number: 'A-2', name: 'Build', column_id: 'doing', member_ids: ['u2'], labels: ['ui', 'api'] },
  { id: 't3', number: 'A-3', name: 'Ship old', column_id: 'done', member_ids: ['u1'], completed_at: at(2026, 3, 2) },
  { id: 't4', number: 'A-4', name: 'Ship june', column_id: 'done', member_ids: ['u2'], color_id: 'red', labels: ['ui'], completed_at: at(2026, 5, 10) },
  { id: 't5', number: 'A-5', name: 'Ship may', column_id: 'done', completed_at: at(2026, 4, 20) },
];
dataset = {
  board: { name: 'My Board' },
  columns: [{ id: 'todo', name: 'To do' }, { id: 'doing', name: 'Doing' }, { id: 'done', name: 'Done' }],
  swimlanes: [],
  colors: [{ id: 'red', value: '#f00', label: 'Urgent' }],
  users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bob' }],
  tasks: baseTasks(),
};
const ALL = ['todo', 'doing', 'done'];
const choose = (extra) => Object.assign({ columns: ALL, period: '', from: '', to: '', user: '', color: '', label: '' }, extra);
const ids = (choices) => ExportPage.selectTasks(dataset, choices, NOW).map((t) => t.id);

check('selectTasks keeps everything for the defaults', ids(choose({})), ['t1', 't2', 't3', 't4', 't5']);
check('selectTasks keeps only the ticked columns', ids(choose({ columns: ['todo', 'done'] })), ['t1', 't3', 't4', 't5']);
check('selectTasks with no column keeps nothing', ids(choose({ columns: [] })), []);
check('selectTasks this month limits Done tasks and keeps open tasks', ids(choose({ period: 'this-month' })), ['t1', 't2', 't4']);
check('selectTasks last month', ids(choose({ period: 'last-month' })), ['t1', 't2', 't5']);
check('selectTasks last 7 days', ids(choose({ period: '7' })), ['t1', 't2', 't4']);
check('selectTasks last 3 days drops a task done five days ago', ids(choose({ period: '3' })), ['t1', 't2']);
check('selectTasks custom range includes both end days', ids(choose({ period: 'custom', from: '2026-04-20', to: '2026-06-10' })), ['t1', 't2', 't4', 't5']);
check('selectTasks custom range stops after the to day', ids(choose({ period: 'custom', from: '2026-04-20', to: '2026-06-09' })), ['t1', 't2', 't5']);
check('selectTasks by user', ids(choose({ user: 'u1' })), ['t1', 't3']);
check('selectTasks by unassigned user', ids(choose({ user: ReportBreakdown.NONE })), ['t5']);
check('selectTasks by color', ids(choose({ color: 'red' })), ['t1', 't4']);
check('selectTasks by label', ids(choose({ label: 'ui' })), ['t2', 't4']);
check('selectTasks combines the filters', ids(choose({ columns: ['done'], period: 'this-month', user: 'u2', color: 'red', label: 'ui' })), ['t4']);

const records = ExportPage.recordsFor(dataset, choose({ columns: ['todo', 'doing'], label: 'api' }), []);
check('recordsFor maps the kept tasks to records',
  records.map((r) => [r.number, r.name, r.column, r.color, r.members, r.labels]),
  [['A-1', 'Plan', 'To do', 'Urgent', 'ann', 'api'], ['A-2', 'Build', 'Doing', '', 'bob', 'ui, api']]);
check('recordsFor on no match is empty', ExportPage.recordsFor(dataset, choose({ columns: [] }), []), []);

const wizard = ExportPage.createWizard(choose({}));
check('the wizard starts on the columns step', [wizard.step, wizard.open], ['columns', false]);
wizard.show();
wizard.choices.columns = [];
check('next on step 1 refuses with no column',
  [wizard.next(), wizard.step], ['Pick at least one column.', 'columns']);
wizard.choices.columns = ['doing'];
wizard.choices.label = 'ui';
check('next moves to the filters step', [wizard.next(), wizard.step], ['', 'filters']);
wizard.previous();
check('previous keeps the choices', [wizard.step, wizard.choices.columns, wizard.choices.label], ['columns', ['doing'], 'ui']);
wizard.next();
wizard.cancel();
check('cancel closes and keeps the choices', [wizard.open, wizard.choices.columns, wizard.choices.label], [false, ['doing'], 'ui']);
wizard.show();
check('reopening starts on the columns step with the choices', [wizard.open, wizard.step, wizard.choices.columns], [true, 'columns', ['doing']]);
const defaults = choose({});
const fresh = ExportPage.createWizard(defaults);
fresh.choices.columns.pop();
check('the wizard does not change the defaults it was given', defaults.columns, ALL);

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const el = (id) => elements[id];
const press = async (id) => {
  el(id).handlers.click();
  await settle();
};
const boxes = () => el('ex-columns').querySelectorAll();
const tick = (wanted) => boxes().forEach((b) => { b.checked = wanted.indexOf(b.value) !== -1; });

const session = async (format, status) => {
  saved = [];
  elements = {};
  exportStatus = status || 200;
  const button = makeElement('');
  button.format = format;
  formatButtons = [button];
  eval(block('  var ExportPage = (function () {'));
  ExportPage.init('b1');
  button.handlers.click();
  await settle();
};

const runFormat = async (format, columns, label) => {
  await session(format);
  tick(columns);
  await press('ex-next');
  el('ex-label').value = label;
  await press('ex-download');
  return saved.map((s) => ({ name: s.name, text: s.blob.text }));
};

(async () => {
  await session('json');
  check('the columns step lists every column ticked at first',
    [boxes().map((b) => b.value), boxes().map((b) => b.checked)], [ALL, [true, true, true]]);
  check('the wizard opens on the columns step',
    [el('ex-wizard').hidden, el('ex-step-columns').hidden, el('ex-step-filters').hidden, el('ex-next').hidden, el('ex-download').hidden],
    [false, false, true, false, true]);

  tick([]);
  await press('ex-next');
  check('next with no column shows the message and stays on step 1',
    [el('ex-error').textContent, el('ex-error').hidden, el('ex-step-columns').hidden, saved.length],
    ['Pick at least one column.', false, false, 0]);
  await press('ex-select-all');
  check('select all ticks every column', boxes().map((b) => b.checked), [true, true, true]);
  await press('ex-clear-all');
  check('clear all unticks every column', boxes().map((b) => b.checked), [false, false, false]);

  tick(['doing']);
  await press('ex-next');
  check('next shows the filters step with Previous and Download',
    [el('ex-error').hidden, el('ex-step-columns').hidden, el('ex-step-filters').hidden, el('ex-back').hidden, el('ex-download').hidden, el('ex-next').hidden],
    [true, true, false, false, false, true]);
  el('ex-period').value = 'custom';
  el('ex-period').handlers.change();
  check('the custom period shows its dates', el('ex-custom').hidden, false);
  el('ex-label').value = 'ui';
  await press('ex-back');
  check('previous goes back to the columns step', [el('ex-step-columns').hidden, el('ex-step-filters').hidden], [false, true]);
  await press('ex-next');
  await press('ex-cancel');
  check('cancel hides the wizard and saves nothing', [el('ex-wizard').hidden, saved.length], [true, 0]);
  elements['ex-columns'].children.forEach((l) => l.children[0].checked = false);
  formatButtons[0].handlers.click();
  await settle();
  check('reopening restores the columns and filters',
    [el('ex-wizard').hidden, el('ex-step-columns').hidden, boxes().map((b) => b.checked), el('ex-label').value, el('ex-period').value, el('ex-custom').hidden],
    [false, false, [false, true, false], 'ui', 'custom', false]);

  const columnsOnly = {};
  const filterOnly = {};
  for (const format of ['excel', 'csv', 'xml', 'json']) {
    columnsOnly[format] = await runFormat(format, ['doing', 'done'], '');
    filterOnly[format] = await runFormat(format, ALL, 'ui');
  }
  const names = (files) => files.map((f) => f.name);
  check('each format writes one file', Object.keys(columnsOnly).map((f) => columnsOnly[f].length), [1, 1, 1, 1]);
  check('file names', Object.keys(columnsOnly).map((f) => names(columnsOnly[f])),
    [['My-Board-export.xls'], ['My-Board-export.csv'], ['My-Board-export.xml'], ['My-Board-export.json']]);
  const numbers = (set) => ({
    json: JSON.parse(set.json[0].text).tasks.map((t) => t.number),
    csv: set.csv[0].text.split('\r\n').slice(1).map((line) => line.split(',')[0]),
    xml: (set.xml[0].text.match(/<number>[^<]*<\/number>/g) || []).map((m) => m.replace(/<\/?number>/g, '')),
    excel: (set.excel[0].text.match(/<tr><td>[^<]*<\/td>/g) || []).slice(1).map((m) => m.replace(/<\/?t[rd]>/g, '')),
  });
  const same = (rows) => ({ json: rows, csv: rows, xml: rows, excel: rows });
  check('only the ticked columns land in every format', numbers(columnsOnly), same(['A-2', 'A-3', 'A-4', 'A-5']));
  check('only the filter lands in every format', numbers(filterOnly), same(['A-2', 'A-4']));
  check('the csv header names the columns', columnsOnly.csv[0].text.split('\r\n')[0].replace(/^﻿/, '').split(',').slice(0, 4),
    ['Number', 'Task', 'Description', 'Column']);

  const withFilters = async (fields) => {
    await session('json');
    tick(ALL);
    await press('ex-next');
    Object.keys(fields).forEach((id) => { el(id).value = fields[id]; });
    await press('ex-download');
    return JSON.parse(saved[0].blob.text).tasks.map((t) => t.number);
  };
  check('the User select filters the file', await withFilters({ 'ex-user': 'u2' }), ['A-2', 'A-4']);
  check('the Color select filters the file', await withFilters({ 'ex-color': 'red' }), ['A-1', 'A-4']);
  check('a custom Period for Done filters the file',
    await withFilters({ 'ex-period': 'custom', 'ex-from': '2026-06-11', 'ex-to': '2026-06-30' }), ['A-1', 'A-2']);

  await session('json');
  tick(ALL);
  await press('ex-next');
  const shown = () => ['ex-user', 'ex-color', 'ex-from', 'ex-to'].map((id) => el(id).value);
  el('ex-user').value = 'u2';
  el('ex-color').value = 'red';
  el('ex-from').value = '2026-06-01';
  el('ex-to').value = '2026-06-30';
  await press('ex-cancel');
  ['ex-user', 'ex-color', 'ex-from', 'ex-to'].forEach((id) => { el(id).value = 'wiped'; });
  formatButtons[0].handlers.click();
  await settle();
  check('reopening restores user, color and the custom dates', shown(), ['u2', 'red', '2026-06-01', '2026-06-30']);

  await session('json');
  tick(ALL);
  await press('ex-next');
  dataset.tasks = baseTasks().concat([{ id: 't6', number: 'A-6', name: 'Late', column_id: 'todo' }]);
  await press('ex-download');
  check('download reads the board again', JSON.parse(saved[0].blob.text).tasks.map((t) => t.number),
    ['A-1', 'A-2', 'A-3', 'A-4', 'A-5', 'A-6']);
  check('the status counts the exported tasks', el('export-status').textContent, 'Exported 6 tasks.');
  check('the wizard closes after the download', el('ex-wizard').hidden, true);
  dataset.tasks = baseTasks();

  await session('csv', 500);
  check('a failed load shows the status and keeps the wizard closed',
    [el('export-status').textContent, 'ex-wizard' in elements, 'ex-columns' in elements], ['Export failed: HTTP 500', false, false]);
  exportStatus = 200;
  formatButtons[0].handlers.click();
  await settle();
  check('the next click loads again', [el('ex-wizard').hidden, boxes().length], [false, 3]);

  await session('csv');
  tick(ALL);
  await press('ex-next');
  exportStatus = 500;
  await press('ex-download');
  check('a failed download shows the status and saves nothing', [el('export-status').textContent, saved.length], ['Export failed: HTTP 500', 0]);
  finish();
})();

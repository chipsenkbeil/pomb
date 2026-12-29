const shared = require('./support/slice.js');
const block = (start, close = '\n  })();') => shared.block(start, close);

let elements = {};
let formatButtons = [];
let saved = [];
let lastBlob = null;
let dataset = null;
let exportStatus = 200;
let dataLoads = 0;
let fieldDefs = [];
const window = { location: { origin: 'https://pomb.test' } };
const PHRASES = {
  related: 'Relates to', blocked_by: 'Depends on', blocks: 'Required by', parent: 'Part of', child: 'Umbrella of',
};

const makeElement = (id) => {
  const el = {
    id, hidden: false, value: '', checked: false, textContent: '', children: [], handlers: {},
    addEventListener: (type, fn) => { el.handlers[type] = fn; },
    appendChild: (child) => { el.children.push(child); return child; },
    replaceChildren: (...nodes) => { el.children = nodes; },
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
    if (!elements[id]) {
      elements[id] = makeElement(id);
      if (/^ex-(color|label)$/.test(id)) elements[id].children.push({ value: '', textContent: 'Any' });
    }
    return elements[id];
  },
  createElement: () => {
    const el = makeElement('');
    Object.defineProperty(el, 'href', { set: () => { el.blob = lastBlob; }, get: () => 'blob:x' });
    return el;
  },
  createTextNode: (text) => ({ children: [], text }),
  querySelectorAll: () => formatButtons,
  querySelector: (selector) => (selector === '[data-relation-phrases]'
    ? { getAttribute: () => JSON.stringify(PHRASES) } : null),
  body: { appendChild: (node) => node },
};
const confirms = [];
const showConfirmDialog = (title, message, okLabel, onConfirm) => { confirms.push({ title, message, okLabel, onConfirm }); };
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
let templates = [];
let templateCalls = [];
let templateFailure = null;
const templateReply = (path, method, data) => {
  const encoded = (/export-templates\/([^/]+)$/.exec(path) || [])[1];
  const id = encoded && decodeURIComponent(encoded);
  templateCalls.push({ path, method, data });
  if (templateFailure) return Promise.resolve({ ok: false, status: 400, json: () => Promise.resolve({ message: templateFailure }) });
  let body;
  if (method === 'POST') {
    templates.push({ id: 'tpl' + (templates.length + 1), name: data.name, choices: JSON.parse(JSON.stringify(data.choices)) });
    body = templates[templates.length - 1];
  } else if (method === 'PATCH') {
    templates.filter((t) => t.id === id)[0].name = data.name;
    body = templates.filter((t) => t.id === id)[0];
  } else if (method === 'DELETE') {
    templates = templates.filter((t) => t.id !== id);
  } else {
    body = { templates: templates.slice() };
  }
  const wire = body === undefined ? undefined : JSON.stringify(body);
  return Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve(wire && JSON.parse(wire)) });
};
const apiJson = (path, method, data) => {
  if (/export-templates/.test(path)) return templateReply(path, method, data);
  const isData = /export-data/.test(path);
  if (isData) dataLoads += 1;
  const status = isData ? exportStatus : 200;
  return Promise.resolve({
    ok: status === 200, status, json: () => Promise.resolve(isData ? dataset : fieldDefs),
  });
};

const { ReportLanes, isoDate } = require('../../static/pure.js');
eval(block('  var LinkKind = ').replace(/\n[\s\S]*/, ''));
eval(block('  const RelationPhrases = (() => {').replace('const RelationPhrases', 'var RelationPhrases'));
eval(block('  function parseDueAt(s) {', '\n  }'));
eval(block('  function saveBlob(filename, blob) {', '\n  }\n'));
eval(block('  function downloadExcel(filename, rows) {', '\n  }\n'));
eval(block('  var ExportPage = (function () {'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var BoardHistoryPage = (function () {'));

const { check, finish } = require('./support/check.js');

const NOW = new Date(2026, 5, 15, 12, 0, 0);
const at = (y, m, d) => new Date(y, m, d, 9, 0, 0).toISOString();
const baseTasks = () => [
  {
    id: 't1', number: 'A-1', name: 'Plan', column_id: 'todo', color_id: 'red', labels: ['api'],
    attachments: [{ name: 'a.png' }, { name: 'b.pdf' }],
    links: [{ kind: 'blocked_by', target_id: 't2' }, { kind: 'related', target_id: 'gone-9' }],
    grouping_date: '2026-06-01',
    total_minutes: 90, pomodori_completed: 3, interruptions: 1,
  },
  {
    id: 't2', number: 'A-2', name: 'Build', column_id: 'doing', labels: ['ui', 'api'],
    links: [{ kind: 'blocks', target_id: 't1' }],
  },
  { id: 't3', number: 'A-3', name: 'Ship old', column_id: 'done', completed_at: at(2026, 3, 2) },
  { id: 't4', number: 'A-4', name: 'Ship june', column_id: 'done', color_id: 'red', labels: ['ui'], completed_at: at(2026, 5, 10) },
  { id: 't5', number: 'A-5', name: 'Ship may', column_id: 'done', completed_at: at(2026, 4, 20) },
];
dataset = {
  board: { name: 'My Board' },
  task_url_template: '/open/{id}',
  columns: [{ id: 'todo', name: 'To do' }, { id: 'doing', name: 'Doing' }, { id: 'done', name: 'Done' }],
  swimlanes: [],
  colors: [{ id: 'red', value: '#f00', label: 'Urgent' }],
  tasks: baseTasks(),
};
const ALL = ['todo', 'doing', 'done'];
const OPTIONAL_IDS = ['timeline', 'comments', 'attachments', 'created', 'url'];
const OTHER_IDS = ['name', 'column', 'estimate', 'description', 'color', 'spent', 'labels', 'due', 'subtasks', 'relations', 'grouping'];
const GROUP_KEYS = {
  name: ['number', 'name'],
  column: ['column', 'swimlane', 'column_entered_at'],
  estimate: ['estimate_hours', 'points'],
  description: ['description'],
  color: ['color', 'size'],
  spent: ['time_spent_hours', 'pomodori_completed', 'interruptions'],
  labels: ['labels'],
  due: ['due_at'],
  subtasks: ['subtasks'],
  relations: ['relations'],
  grouping: ['grouping_date'],
  timeline: ['timeline_start', 'timeline_end'],
  comments: ['comments'],
  attachments: ['attachments'],
  created: ['created_at', 'completed_at'],
  url: ['url'],
};
const RECORD_KEYS = [
  'number', 'name', 'description', 'column', 'swimlane', 'color', 'labels', 'timeline_start', 'timeline_end', 'due_at',
  'estimate_hours', 'points', 'size', 'time_spent_hours', 'pomodori_completed', 'interruptions', 'created_at',
  'completed_at', 'column_entered_at', 'subtasks', 'comments', 'attachments', 'relations', 'grouping_date', 'url',
];

const RealDate = Date;
const ECMA_DATE = /^\d{4}(-\d{2}(-\d{2})?)?(T\d{2}:\d{2}(:\d{2}(\.\d{3})?)?(Z|[+-]\d{2}:\d{2})?)?$/;
Date = class extends RealDate {
  constructor(...args) {
    const lone = args.length === 1 && typeof args[0] === 'string';
    super(...(lone && !ECMA_DATE.test(args[0]) ? [NaN] : args.length ? args : [NOW.getTime()]));
  }
  static now() { return NOW.getTime(); }
};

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

const fieldBoxes = () => el('ex-fields').querySelectorAll();
const tickFields = (wanted) => fieldBoxes().forEach((b) => { b.checked = wanted.indexOf(b.value) !== -1; });

const runFormat = async (format, columns, label, fields) => {
  await session(format);
  tick(columns);
  await press('ex-next');
  el('ex-label').value = label;
  await press('ex-next');
  if (fields) tickFields(fields);
  await press('ex-next');
  await press('ex-download');
  return saved.map((s) => ({ name: s.name, text: s.blob.text }));
};

const exportJson = async (columns, filters, fields) => {
  await session('json');
  tick(columns);
  await press('ex-next');
  Object.keys(filters || {}).forEach((key) => { el('ex-' + key).value = filters[key]; });
  await press('ex-next');
  if (fields) tickFields(fields);
  await press('ex-next');
  await press('ex-download');
  return JSON.parse(saved[0].blob.text).tasks;
};
const numbersOf = async (columns, filters) => (await exportJson(columns, filters)).map((t) => t.number);
const title = () => el('ex-title').textContent;

(async () => {
  const epic = { id: 't6', number: 'A-6', name: 'Epic', kind: 'epic', column_id: 'todo', labels: ['only-epic'] };
  dataset = Object.assign({}, dataset, { tasks: baseTasks().concat([epic]) });
  await session('json');
  check('export_page_should_keep_epic_labels: the Export page lists a label only an epic holds',
    el('ex-label').children.map((option) => option.value), ['', 'api', 'only-epic', 'ui']);
  dataset = Object.assign({}, dataset, { tasks: baseTasks() });

  check('the file keeps everything for the defaults', await numbersOf(ALL), ['A-1', 'A-2', 'A-3', 'A-4', 'A-5']);
  check('the file keeps only the ticked columns', await numbersOf(['todo', 'done']), ['A-1', 'A-3', 'A-4', 'A-5']);
  check('this month limits Done tasks and keeps open tasks',
    await numbersOf(ALL, { period: 'this-month' }), ['A-1', 'A-2', 'A-4']);
  check('last month', await numbersOf(ALL, { period: 'last-month' }), ['A-1', 'A-2', 'A-5']);
  check('last 7 days', await numbersOf(ALL, { period: '7' }), ['A-1', 'A-2', 'A-4']);
  check('last 30 days drops a task done before the window', await numbersOf(ALL, { period: '30' }), ['A-1', 'A-2', 'A-4', 'A-5']);
  check('a custom range includes both end days',
    await numbersOf(ALL, { period: 'custom', from: '2026-04-20', to: '2026-06-10' }), ['A-1', 'A-2', 'A-4', 'A-5']);
  check('a custom range stops after the to day',
    await numbersOf(ALL, { period: 'custom', from: '2026-04-20', to: '2026-06-09' }), ['A-1', 'A-2', 'A-5']);
  check('by color', await numbersOf(ALL, { color: 'red' }), ['A-1', 'A-4']);
  check('by label', await numbersOf(ALL, { label: 'ui' }), ['A-2', 'A-4']);
  check('the filters combine',
    await numbersOf(['done'], { period: 'this-month', color: 'red', label: 'ui' }), ['A-4']);
  check('a filter nothing matches exports an empty file', [await numbersOf(['doing'], { color: 'red' }), el('export-status').textContent],
    [[], 'Exported 0 tasks.']);

  const kept = await exportJson(['todo', 'doing'], { label: 'api' }, ['name', 'column', 'color', 'labels']);
  check('the kept tasks map to records',
    kept.map((r) => [r.number, r.name, r.column, r.color, r.labels]),
    [['A-1', 'Plan', 'To do', 'Urgent', 'api'], ['A-2', 'Build', 'Doing', '', 'ui, api']]);
  const rich = await exportJson(['todo', 'doing'], {}, OTHER_IDS.concat(OPTIONAL_IDS));
  check('a record carries no members or responsible key', rich.map((r) => ['members' in r, 'responsible' in r]), [[false, false], [false, false]]);
  check('attachments join their file names', [rich[0].attachments, rich[1].attachments], ['a.png, b.pdf', '']);
  check('export_relations_should_read_the_server_phrases: each line names the other task, or its id when it is not on the board',
    [rich[0].relations, rich[1].relations], ['Depends on Build\nRelates to gone-9', 'Required by Plan']);
  check('the grouping date and the task address come through',
    [rich[0].grouping_date, rich[1].grouping_date, rich[0].url], ['2026-06-01', '', 'https://pomb.test/open/t1']);
  check('the chosen groups alone shape the record',
    await exportJson(['todo'], {}, ['name', 'url']), [{ number: 'A-1', name: 'Plan', url: 'https://pomb.test/open/t1' }]);

  const groupKeys = {};
  for (const group of OTHER_IDS.concat(OPTIONAL_IDS)) {
    groupKeys[group] = Object.keys((await exportJson(['todo'], {}, [group]))[0]);
  }
  check('each field group keeps its own keys in record order', groupKeys, GROUP_KEYS);
  check('every export column belongs to exactly one field group',
    [].concat(...Object.keys(groupKeys).map((group) => groupKeys[group])).sort(), RECORD_KEYS.slice().sort());

  await session('json');
  check('the wizard opens on the columns step', [title(), el('ex-wizard').hidden], ['Export tasks (columns)', false]);
  tick([]);
  await press('ex-next');
  check('next on the first step refuses with no column', [title(), el('ex-error').textContent], ['Export tasks (columns)', 'Pick at least one column.']);
  tick(['doing']);
  await press('ex-next');
  check('next moves to the filters step', title(), 'Export tasks (filters)');
  el('ex-label').value = 'ui';
  await press('ex-next');
  check('next moves to the fields step', title(), 'Export tasks (fields)');
  await press('ex-next');
  check('next moves to the finish step', title(), 'Export tasks (finish)');
  await press('ex-next');
  check('next on the last step stays there', title(), 'Export tasks (finish)');
  await press('ex-back');
  check('previous goes back one step', title(), 'Export tasks (fields)');
  await press('ex-back');
  await press('ex-back');
  check('previous keeps the choices', [title(), boxes().map((b) => b.checked), el('ex-label').value], ['Export tasks (columns)', [false, true, false], 'ui']);
  await press('ex-back');
  check('previous on the first step stays there', title(), 'Export tasks (columns)');
  await press('ex-cancel');
  formatButtons[0].handlers.click();
  await settle();
  check('reopening starts on the columns step with the choices',
    [el('ex-wizard').hidden, title(), boxes().map((b) => b.checked), el('ex-label').value],
    [false, 'Export tasks (columns)', [false, true, false], 'ui']);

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
    [el('ex-error').hidden, el('ex-step-columns').hidden, el('ex-step-filters').hidden, el('ex-step-fields').hidden, el('ex-back').hidden, el('ex-download').hidden, el('ex-next').hidden],
    [true, true, false, true, false, true, false]);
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
    await press('ex-next');
    await press('ex-next');
    await press('ex-download');
    return JSON.parse(saved[0].blob.text).tasks.map((t) => t.number);
  };
  check('the Color select filters the file', await withFilters({ 'ex-color': 'red' }), ['A-1', 'A-4']);
  check('a custom Period for Done filters the file',
    await withFilters({ 'ex-period': 'custom', 'ex-from': '2026-06-11', 'ex-to': '2026-06-30' }), ['A-1', 'A-2']);

  await session('json');
  tick(ALL);
  await press('ex-next');
  const shown = () => ['ex-color', 'ex-from', 'ex-to'].map((id) => el(id).value);
  el('ex-color').value = 'red';
  el('ex-from').value = '2026-06-01';
  el('ex-to').value = '2026-06-30';
  await press('ex-cancel');
  ['ex-color', 'ex-from', 'ex-to'].forEach((id) => { el(id).value = 'wiped'; });
  formatButtons[0].handlers.click();
  await settle();
  check('reopening restores color and the custom dates', shown(), ['red', '2026-06-01', '2026-06-30']);

  await session('json');
  tick(ALL);
  await press('ex-next');
  await press('ex-next');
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
  await press('ex-next');
  await press('ex-next');
  exportStatus = 500;
  await press('ex-download');
  check('a failed download shows the status and saves nothing', [el('export-status').textContent, saved.length], ['Export failed: HTTP 500', 0]);
  exportStatus = 200;

  await session('json');
  tick(ALL);
  await press('ex-next');
  await press('ex-next');
  check('optional_groups_listed: the fields step lists the six optional groups after the others, unticked',
    [fieldBoxes().map((b) => b.value), fieldBoxes().map((b) => b.checked)],
    [OTHER_IDS.concat(OPTIONAL_IDS), OTHER_IDS.map(() => true).concat(OPTIONAL_IDS.map(() => false))]);
  check('the field groups list the step 3 choices in order, the optional ones last',
    el('ex-fields').children.map((label) => label.children[1].text.trim()), [
      'Name', 'Column', 'Time estimate', 'Description', 'Color', 'Time spent', 'Labels', 'Due dates', 'Subtasks',
      'Relations', 'Grouping date', 'Timeline', 'Comments', 'Attachments', 'Created timestamp', 'Task URL']);
  check('the fields step shows its panel with Previous and Next',
    [el('ex-step-fields').hidden, el('ex-step-filters').hidden, el('ex-back').hidden, el('ex-download').hidden, el('ex-next').hidden],
    [false, true, false, true, false]);
  await press('ex-fields-clear-all');
  check('clear all unticks every field', fieldBoxes().some((b) => b.checked), false);
  await press('ex-next');
  await press('ex-download');
  check('download with no field shows the message and saves nothing',
    [el('ex-error').textContent, el('ex-error').hidden, saved.length, el('ex-wizard').hidden], ['Pick at least one field.', false, 0, false]);
  await press('ex-back');
  await press('ex-fields-select-all');
  check('select all ticks every field', fieldBoxes().every((b) => b.checked), true);
  tickFields(['name']);
  await press('ex-next');
  await press('ex-back');
  await press('ex-next');
  check('going back and forward keeps the fields', fieldBoxes().filter((b) => b.checked).map((b) => b.value), ['name']);
  check('the finish step shows Download file and Save as template',
    [el('ex-step-finish').hidden, el('ex-step-fields').hidden, el('ex-download').hidden, el('ex-save-template').hidden, el('ex-next').hidden],
    [false, true, false, false, true]);
  await press('ex-download');
  check('download after a field is ticked saves the file and clears the message', [saved.length, el('ex-error').hidden], [1, true]);

  const chosen = ['name', 'spent'];
  const keys = ['number', 'name', 'time_spent_hours', 'pomodori_completed', 'interruptions'];
  const labels = ['Number', 'Task', 'Time spent (h)', 'Pomodoros', 'Interruptions'];
  const only = {};
  for (const format of ['excel', 'csv', 'xml', 'json']) only[format] = (await runFormat(format, ALL, '', chosen))[0].text;
  check('json holds only the chosen fields', JSON.parse(only.json).tasks.map((t) => Object.keys(t)), [keys, keys, keys, keys, keys]);
  const csvLines = only.csv.replace(/^﻿/, '').split('\r\n');
  check('csv holds only the chosen fields', [csvLines[0].split(','), csvLines[1].split(',')], [labels, ['A-1', 'Plan', '1.5', '3', '1']]);
  const cells = (row) => (row.match(/<td>[^<]*<\/td>/g) || []).map((m) => m.replace(/<\/?td>/g, ''));
  const excelRows = only.excel.match(/<tr>.*?<\/tr>/g);
  check('excel holds only the chosen fields', [cells(excelRows[0]), cells(excelRows[1])], [labels, ['A-1', 'Plan', '1.5', '3', '1']]);
  check('xml holds only the chosen fields',
    only.xml.match(/<task>[\s\S]*?<\/task>/)[0].match(/<(\w+)>/g).slice(1).map((m) => m.replace(/[<>]/g, '')), keys);

  const urls = JSON.parse((await runFormat('json', ['todo'], '', ['url']))[0].text).tasks;
  check('the task address is the page origin and the served template with the id', urls, [{ url: 'https://pomb.test/open/t1' }]);
  const people = JSON.parse((await runFormat('json', ['todo', 'doing'], '', ['relations', 'attachments', 'grouping']))[0].text).tasks;
  check('the new groups reach the file',
    people.map((t) => [t.relations, t.attachments, t.grouping_date]),
    [['Depends on Build\nRelates to gone-9', 'a.png, b.pdf', '2026-06-01'], ['Required by Plan', '', '']]);

  dataset.tasks[0].comments = [{ author: 'ann', body: 'Looks good' }, { author: 'bob', body: 'Ship it\nnow' }];
  dataset.tasks[0].timeline_start = '2026-06-01';
  dataset.tasks[0].created_at = '2026-05-30T09:00:00Z';
  const optionalKeys = ['timeline_start', 'timeline_end', 'comments', 'attachments', 'created_at', 'completed_at', 'url'];
  const defaultTask = JSON.parse((await runFormat('json', ['todo'], ''))[0].text).tasks[0];
  check('default_leaves_optional_out: the default export holds none of the five',
    [defaultTask.name, optionalKeys.filter((key) => key in defaultTask)], ['Plan', []]);
  const optionalTask = JSON.parse((await runFormat('json', ['todo'], '', OPTIONAL_IDS))[0].text).tasks[0];
  check('comments_as_text: every optional group reaches the export when ticked, with its value',
    [Object.keys(optionalTask).sort(), optionalTask.timeline_start, optionalTask.created_at, optionalTask.attachments],
    [optionalKeys.slice().sort(), '2026-06-01', '2026-05-30T09:00:00Z', 'a.png, b.pdf']);
  const commentCell = 'ann: Looks good\nbob: Ship it\nnow';
  check('comments_as_text: json writes each comment as author and body on its own line',
    JSON.parse((await runFormat('json', ['todo'], '', ['comments']))[0].text).tasks.map((t) => t.comments), [commentCell]);
  check('comments_as_text: csv quotes the comment lines',
    (await runFormat('csv', ['todo'], '', ['comments']))[0].text.replace(/^﻿/, '').split('\r\n').slice(0, 2).join('|'),
    'Comments|"' + commentCell + '"');
  check('comments_as_text: a task with no comment has an empty cell',
    JSON.parse((await runFormat('json', ['doing'], '', ['comments']))[0].text).tasks.map((t) => t.comments), ['']);
  dataset.tasks[1].comments = [{ author: 'bob', body: '' }];
  check('comments_as_text: a comment with an empty body keeps its author',
    JSON.parse((await runFormat('json', ['doing'], '', ['comments']))[0].text).tasks.map((t) => t.comments), ['bob: ']);
  dataset.tasks = baseTasks();

  dataset.tasks[0].subtasks = [{ name: 'Write', done: true }, { name: 'Test', done: false }];
  dataset.tasks[0].due_at = new Date(2026, 9, 30, 17, 0, 0).toISOString();
  dataset.tasks[0].due_done = true;
  const multi = ['subtasks', 'relations', 'spent', 'due'];
  const wire = {};
  for (const format of ['excel', 'csv', 'xml', 'json']) wire[format] = (await runFormat(format, ['todo'], '', multi))[0].text;
  const subtasksCell = '[X] Write\n[  ] Test';
  const br = '<br style="mso-data-placement:same-cell">';
  const dueCell ='2026-10-30 05:00 PM (Done)';
  check('formats_agree: json carries the multi-line, hours and due values',
    JSON.parse(wire.json).tasks.map((t) => [t.subtasks, t.relations, t.time_spent_hours, t.due_at]),
    [[subtasksCell, 'Depends on Build\nRelates to gone-9', '1.5', dueCell]]);
  check('formats_agree: csv quotes the multi-line cells',
    wire.csv.split('\r\n')[1], dueCell + ',1.5,3,1,"[X] Write\n[  ] Test","Depends on Build\nRelates to gone-9"');
  check('formats_agree: excel breaks the lines inside the cell',
    wire.excel.match(/<tr>.*?<\/tr>/gs)[1],
    '<tr><td>' + dueCell + '</td><td>1.5</td><td>3</td><td>1</td><td>[X] Write' + br + '[ &nbsp;] Test</td><td>Depends on Build' + br
      + 'Relates to gone-9</td></tr>');
  check('formats_agree: xml carries the same values',
    [wire.xml.includes('<subtasks>' + subtasksCell + '</subtasks>'), wire.xml.includes('<time_spent_hours>1.5</time_spent_hours>'),
      wire.xml.includes('<due_at>' + dueCell + '</due_at>')], [true, true, true]);
  dataset.tasks = baseTasks();

  const ALL_GROUPS = OTHER_IDS.concat(OPTIONAL_IDS);
  const taskOf = (extra) => Object.assign({ id: 't1', number: 'A-1', name: 'Plan', column_id: 'todo' }, extra);
  const recordOf = async (extra, others) => {
    const board = dataset;
    dataset = Object.assign({}, board, { columns: [{ id: 'todo', name: 'To do' }], tasks: [taskOf(extra)].concat(others || []) });
    const tasks = await exportJson(['todo'], {}, ALL_GROUPS);
    dataset = board;
    return tasks[0];
  };
  const localIso = (y, m, d, h, min) => new Date(y, m - 1, d, h, min, 0).toISOString();
  check('subtask_markers: one line per subtask with X for done and two spaces for open',
    (await recordOf({ subtasks: [{ name: 'Write', done: true }, { name: 'Test', done: false }, { name: 'Ship', done: true }] })).subtasks,
    '[X] Write\n[  ] Test\n[X] Ship');
  check('subtask_markers: no subtasks is empty', (await recordOf({})).subtasks, '');

  const build = { id: 't2', number: 'A-2', name: 'Build', column_id: 'todo' };
  check('relations_and_grouping: one line per link named by the other task, or its id off the board',
    (await recordOf({
      links: [
        { kind: 'blocked_by', target_id: 't2' },
        { kind: 'related', target_id: 'gone-9' },
        { kind: 'parent', target_id: 't2' },
        { kind: 'child', target_id: 't2' },
        { kind: 'blocks', target_id: 't2' },
      ],
    }, [build])).relations,
    'Depends on Build\nRelates to gone-9\nPart of Build\nUmbrella of Build\nRequired by Build');
  check('relations_and_grouping: no links is empty', (await recordOf({})).relations, '');
  check('relations_and_grouping: the grouping date comes through, or is empty',
    [(await recordOf({ grouping_date: '2026-06-01' })).grouping_date, (await recordOf({})).grouping_date], ['2026-06-01', '']);

  const hours = [];
  for (const m of [90, 100, 1, 0, undefined]) hours.push((await recordOf({ total_minutes: m })).time_spent_hours);
  check('time_in_hours: minutes divide by 60 and round to two decimals', hours, ['1.5', '1.67', '0.02', '0', '0']);
  const withMinutes = await recordOf({ total_minutes: 5 });
  const hoursCsv = (await runFormat('csv', ['todo'], '', ['spent']))[0].text.replace(/^﻿/, '').split('\r\n')[0];
  check('time_in_hours: the column is Time spent (h) and total_minutes is gone',
    [hoursCsv.split(',')[0], 'total_minutes' in withMinutes], ['Time spent (h)', false]);

  const dues = [];
  for (const due_at of [localIso(2026, 10, 30, 17, 0), localIso(2026, 10, 30, 9, 5), localIso(2026, 10, 30, 0, 30), localIso(2026, 10, 30, 12, 0)]) {
    dues.push((await recordOf({ due_at })).due_at);
  }
  check('due_text: a due date reads as local time with AM or PM', dues,
    ['2026-10-30 05:00 PM', '2026-10-30 09:05 AM', '2026-10-30 12:30 AM', '2026-10-30 12:00 PM']);
  check('due_text: a stored date with a space separator reads the same',
    (await recordOf({ due_at: '2026-10-30 17:00:00', due_done: true })).due_at, '2026-10-30 05:00 PM (Done)');
  check('due_text_should_read_lowercase_t_and_z: a stored date with a lowercase t and z reads the same',
    (await recordOf({ due_at: localIso(2026, 10, 30, 17, 0).toLowerCase() })).due_at, '2026-10-30 05:00 PM');
  check('strict_date_should_read_only_the_ecma_format: the test Date refuses the forms parseDueAt rewrites',
    [
      '2026-10-30 17:00:00', '2026-10-30t17:00:00', '2026-10-30T17:00:00z',
      '2026-10-30', '2026-10-30T17:00:00', '2026-10-30T17:00:00.000Z', '2026-10-30T17:00:00+01:00',
    ].map((s) => Number.isNaN(new Date(s).getTime())),
    [true, true, true, false, false, false, false]);
  check('due_text: a done due date ends with (Done)',
    (await recordOf({ due_at: localIso(2026, 10, 30, 17, 0), due_done: true })).due_at, '2026-10-30 05:00 PM (Done)');
  check('due_text: no due date is empty even when done', (await recordOf({ due_done: true })).due_at, '');
  const dueCsv = (await runFormat('csv', ['todo'], '', ['due']))[0].text.replace(/^﻿/, '').split('\r\n')[0];
  check('due_text: the due column is the only Due date column', dueCsv, 'Due date');
  const fullTask = {
    due_at: localIso(2026, 10, 30, 17, 0), due_done: true, total_minutes: 90, grouping_date: '2026-06-01',
    subtasks: [{ name: 'Write', done: true }, { name: 'Test', done: false }],
    links: [{ kind: 'blocked_by', target_id: 't2' }],
  };
  const full = await recordOf(fullTask, [build]);
  const csvOf = async (fields) => {
    const board = dataset;
    dataset = Object.assign({}, board, { columns: [{ id: 'todo', name: 'To do' }], tasks: [taskOf(fullTask), build] });
    const text = (await runFormat('csv', ['todo'], '', fields))[0].text;
    dataset = board;
    return text.replace(/^﻿/, '').split('\r\n');
  };
  const wholeCsv = await csvOf(ALL_GROUPS);
  const csvCellOf = (v) => (/[",\n\r]/.test(v) ? '"' + v.replace(/"/g, '""') + '"' : v);
  check('formats_agree: the table row holds the record value for every column in order',
    wholeCsv[1], RECORD_KEYS.map((key) => csvCellOf(full[key])).join(','));
  check('formats_agree: the record keys are the column keys', Object.keys(full), RECORD_KEYS);
  check('due_text: the Due done column and field are gone',
    [wholeCsv[0].indexOf('Due done'), 'due_done' in full, el('ex-fields').children.some((l) => l.children[0].value === 'due_done')],
    [-1, false, false]);
  check('formats_agree: the shared record has the new value formats',
    [full.subtasks, full.relations, full.time_spent_hours, full.due_at, full.grouping_date],
    ['[X] Write\n[  ] Test', 'Depends on Build', '1.5', '2026-10-30 05:00 PM (Done)', '2026-06-01']);
  const spaced = await recordOf({ description: 'a  b\nc' });
  dataset.tasks = baseTasks();
  dataset.tasks[0].description = 'a  b\nc';
  const excelCells = (await runFormat('excel', ['todo'], '', ['description']))[0].text.match(/<td>a[\s\S]*?<\/td>/)[0];
  check('download_excel_should_keep_a_newline_and_doubled_spaces: the cell keeps the nbsp and the same-cell br',
    [spaced.description, excelCells], ['a  b\nc', '<td>a &nbsp;b<br style="mso-data-placement:same-cell">c</td>']);
  dataset.tasks = baseTasks();

  fieldDefs = [{ kind: 'table', key: 'k', label: 'Specs' }, { kind: 'text', key: 'x', label: 'Other' }];
  dataset.tasks = baseTasks();
  dataset.tasks[0].fields = { k: [{ a: '1' }] };
  await session('csv');
  tick(ALL);
  await press('ex-next');
  await press('ex-next');
  check('a board with table fields lists the custom fields group last of the groups that are not optional',
    [fieldBoxes().map((b) => b.value).slice(OTHER_IDS.length, OTHER_IDS.length + 1), fieldBoxes().slice(0, OTHER_IDS.length + 1).every((b) => b.checked)],
    [['fields'], true]);
  tickFields(['fields']);
  await press('ex-next');
  await press('ex-download');
  const custom = saved[0].blob.text.replace(/^﻿/, '').split('\r\n');
  check('only the custom fields group leaves the table field columns', [custom[0], custom[1]], ['Specs', '"[{""a"":""1""}]"']);
  const plainCsv = (await runFormat('csv', ALL, '', ['name']))[0].text.replace(/^﻿/, '').split('\r\n');
  check('a board with table fields leaves them out of the csv when custom fields is unticked',
    [plainCsv[0], plainCsv[1]], ['Number,Task', 'A-1,Plan']);
  const plainExcel = (await runFormat('excel', ALL, '', ['name']))[0].text.match(/<tr>.*?<\/tr>/g);
  check('a board with table fields leaves them out of the excel file when custom fields is unticked',
    [cells(plainExcel[0]), cells(plainExcel[1])], [['Number', 'Task'], ['A-1', 'Plan']]);
  fieldDefs = [];
  dataset.tasks = baseTasks();

  templates = [{ id: 'old', name: 'Old', choices: { columns: ['todo', 'gone'], filters: { period: '7' }, fields: ['name', 'removed'] } }];
  templateCalls = [];
  await session('json');
  const options = () => el('ex-template').children.map((o) => [o.value, o.textContent]);
  check('the Template select lists the saved templates after No template',
    [options(), el('ex-template-rename').hidden, el('ex-template-delete').hidden], [[['', 'No template'], ['old', 'Old']], true, true]);
  tick(['doing', 'done']);
  await press('ex-next');
  el('ex-period').value = '30';
  el('ex-label').value = 'ui';
  await press('ex-next');
  tickFields(['name', 'url']);
  await press('ex-next');
  document.getElementById('ex-save-name').value = 'Weekly';
  await press('ex-save-template');
  check('ExportPage.saveTemplate from Save as template posts the choices the wizard shows',
    templateCalls.filter((c) => c.method === 'POST').map((c) => c.data), [{
      name: 'Weekly',
      choices: {
        columns: ['doing', 'done'],
        filters: { period: '30', from: '', to: '', color: '', label: 'ui' },
        fields: ['name', 'url'],
      },
    }]);
  check('the saved template joins the select and is chosen',
    [options(), el('ex-template').value, el('ex-template-rename').hidden, el('ex-save-name').value, el('export-status').textContent],
    [[['', 'No template'], ['old', 'Old'], ['tpl2', 'Weekly']], 'tpl2', false, '', 'Saved template Weekly.']);
  check('the dialog confirms the save', el('ex-template-note').textContent, 'Saved template Weekly.');

  templateFailure = 'Name is required';
  await press('ex-save-template');
  check('a failed save shows its message in the status and the dialog',
    [el('export-status').textContent, el('ex-error').textContent, el('ex-error').hidden, el('ex-template-note').textContent],
    ['Template failed: Name is required', 'Name is required', false, '']);
  templateFailure = null;
  const posts = () => templateCalls.filter((c) => c.method === 'POST').length;
  const before = posts();
  tickFields([]);
  await press('ex-save-template');
  check('Save as template with no field shows the message and posts nothing',
    [el('ex-error').textContent, posts() - before], ['Pick at least one field.', 0]);

  await press('ex-cancel');
  formatButtons[0].handlers.click();
  await settle();
  tick([]);
  el('ex-template').value = 'tpl2';
  el('ex-template').handlers.change();
  check('choosing a template fills the columns and the filters',
    [boxes().map((b) => b.checked), el('ex-period').value, el('ex-label').value, el('ex-template-name').value],
    [[false, true, true], '30', 'ui', 'Weekly']);
  await press('ex-next');
  await press('ex-next');
  check('choosing a template fills the fields', fieldBoxes().filter((b) => b.checked).map((b) => b.value), ['name', 'url']);
  await press('ex-back');
  await press('ex-back');
  el('ex-template').value = 'old';
  el('ex-template').handlers.change();
  check('a column the board no longer has is dropped and an absent filter is cleared',
    [boxes().map((b) => b.checked), el('ex-period').value, el('ex-label').value], [[true, false, false], '7', '']);

  el('ex-template').value = 'tpl2';
  el('ex-template').handlers.change();
  el('ex-template-name').value = 'Monthly';
  await press('ex-template-rename');
  check('Rename patches the chosen template and the select shows the new name',
    [templateCalls.filter((c) => c.method === 'PATCH').map((c) => [c.path, c.data]), options()[2], el('ex-template').value, el('export-status').textContent],
    [[['/api/boards/b1/export-templates/tpl2', { name: 'Monthly' }]], ['tpl2', 'Monthly'], 'tpl2', 'Renamed template Monthly.']);
  check('export_wizard_should_confirm_a_rename_in_the_dialog: the dialog note reads the rename message',
    el('ex-template-note').textContent, 'Renamed template Monthly.');
  await press('ex-template-delete');
  check('export_wizard_should_ask_before_deleting_a_template: the shared confirm names the template and no DELETE is sent',
    [confirms.length, confirms[0].title, confirms[0].message, confirms[0].okLabel, templateCalls.filter((c) => c.method === 'DELETE').length],
    [1, 'Delete template', 'Delete the template "Monthly"? This cannot be undone.', 'Delete', 0]);
  check('export_wizard_should_ask_before_deleting_a_template: dropping the confirm keeps the template listed and chosen',
    [options()[2], el('ex-template').value, el('ex-template-delete').hidden], [['tpl2', 'Monthly'], 'tpl2', false]);
  await press('ex-template-delete');
  el('ex-template').value = 'old';
  el('ex-template').handlers.change();
  confirms[1].onConfirm();
  await settle();
  check('export_wizard_should_delete_the_named_template_once_confirmed: one DELETE on the id the confirm named',
    [confirms[1].message, templateCalls.filter((c) => c.method === 'DELETE').map((c) => c.path)],
    ['Delete the template "Monthly"? This cannot be undone.', ['/api/boards/b1/export-templates/tpl2']]);
  check('export_wizard_should_confirm_a_delete_in_the_dialog: the note replaces the rename message and the status line says the same',
    [el('ex-template-note').textContent, el('export-status').textContent], ['Deleted template Monthly.', 'Deleted template Monthly.']);
  check('Delete removes the chosen template and clears the choice',
    [templateCalls.filter((c) => c.method === 'DELETE').map((c) => c.path), options(), el('ex-template').value, el('ex-template-delete').hidden, el('ex-template-name').value],
    [['/api/boards/b1/export-templates/tpl2'], [['', 'No template'], ['old', 'Old']], '', true, '']);
  templateFailure = 'Not yours';
  el('ex-template').value = 'old';
  el('ex-template').handlers.change();
  await press('ex-template-delete');
  confirms[confirms.length - 1].onConfirm();
  await settle();
  check('export_wizard_should_keep_a_refused_template_after_the_confirm: the template stays and the message shows',
    [options().length, el('export-status').textContent, el('ex-error').textContent, el('ex-error').hidden],
    [2, 'Template failed: Not yours', 'Not yours', false]);
  templateFailure = null;
  templates = [
    { id: 'x y/z', name: 'Spaced', choices: {} },
    {
      id: 'full',
      name: 'Full',
      choices: {
        columns: ['done', 'gone', 'todo'],
        filters: { period: 'custom', from: '2026-06-01', to: '2026-06-30', color: 'red', label: 'api' },
        fields: ['spent', 'name', 'removed'],
      },
    },
    { id: 'bad', name: 'Bad', choices: null },
  ];
  templateFailure = 'Name is required';
  await session('json');
  check('a template list that fails to load shows its message and still opens the wizard',
    [el('export-status').textContent, el('ex-error').textContent, el('ex-error').hidden, el('ex-wizard').hidden],
    ['Template failed: Name is required', 'Name is required', false, false]);
  templateFailure = null;
  await press('ex-cancel');
  formatButtons[0].handlers.click();
  await settle();
  check('the list loads again on the next open', options(), [['', 'No template'], ['x y/z', 'Spaced'], ['full', 'Full'], ['bad', 'Bad']]);
  el('ex-template').value = 'full';
  el('ex-template').handlers.change();
  check('a template sets every choice and drops a column the board no longer has',
    [boxes().map((b) => b.checked), el('ex-period').value, el('ex-from').value, el('ex-to').value, el('ex-color').value,
      el('ex-label').value, el('ex-custom').hidden],
    [[true, false, true], 'custom', '2026-06-01', '2026-06-30', 'red', 'api', false]);
  await press('ex-next');
  await press('ex-next');
  check('a template ticks its fields and drops one that is no longer a group',
    fieldBoxes().filter((b) => b.checked).map((b) => b.value), ['name', 'spent']);
  await press('ex-back');
  await press('ex-back');
  el('ex-template').value = 'bad';
  el('ex-template').handlers.change();
  check('an unreadable template keeps no choice', [boxes().map((b) => b.checked), el('ex-period').value, el('ex-label').value], [[false, false, false], '', '']);
  check('an unreadable template keeps no field', fieldBoxes().some((b) => b.checked), false);
  el('ex-template').value = 'x y/z';
  el('ex-template').handlers.change();
  templateFailure = 'Name is required';
  el('ex-template-name').value = '';
  await press('ex-template-rename');
  check('a failed rename keeps the name and shows its message',
    [options()[1], el('export-status').textContent, el('ex-error').textContent], [['x y/z', 'Spaced'], 'Template failed: Name is required', 'Name is required']);
  templateFailure = null;
  el('ex-template-name').value = 'Spaced 2';
  await press('ex-template-rename');
  await press('ex-template-delete');
  confirms[confirms.length - 1].onConfirm();
  await settle();
  check('rename and delete encode the template id in the path',
    templateCalls.slice(-2).map((c) => [c.method, c.path]),
    [['PATCH', '/api/boards/b1/export-templates/x%20y%2Fz'], ['DELETE', '/api/boards/b1/export-templates/x%20y%2Fz']]);
  templates = [];

  const reopen = async () => {
    await press('ex-cancel');
    formatButtons[0].handlers.click();
    await settle();
  };
  const board = dataset;

  await session('json');
  tick(ALL);
  await press('ex-next');
  el('ex-period').value = 'custom';
  const attempt = async (from, to) => {
    el('ex-from').value = from;
    el('ex-to').value = to;
    await press('ex-next');
    const result = [title(), el('ex-error').textContent];
    if (el('ex-step-fields').hidden === false) await press('ex-back');
    return result;
  };
  check('a custom range with From after To shows To date is before From date and stays on the filters step',
    [await attempt('2026-06-10', '2026-06-01'), saved.length], [['Export tasks (filters)', 'To date is before From date.'], 0]);
  check('equal dates and one empty date still pass the filters step',
    [await attempt('2026-06-10', '2026-06-10'), await attempt('2026-06-10', ''), await attempt('', '2026-06-01')],
    [['Export tasks (fields)', ''], ['Export tasks (fields)', ''], ['Export tasks (fields)', '']]);
  el('ex-period').value = '7';
  check('a reversed date pair does not block a period that is not custom',
    await attempt('2026-06-10', '2026-06-01'), ['Export tasks (fields)', '']);

  await session('csv');
  tick(ALL);
  await press('ex-next');
  await press('ex-next');
  await press('ex-next');
  exportStatus = 500;
  await press('ex-download');
  check('export_wizard_should_show_a_failed_download_in_the_dialog: the dialog and the status carry the same text and the wizard stays open',
    [el('ex-error').textContent, el('ex-error').hidden, el('export-status').textContent, el('ex-wizard').hidden, saved.length],
    ['Export failed: HTTP 500', false, 'Export failed: HTTP 500', false, 0]);
  exportStatus = 200;

  await session('json');
  tick(['doing']);
  dataset = Object.assign({}, board, { columns: [{ id: 'todo', name: 'To do' }, { id: 'done', name: 'Done' }, { id: 'review', name: 'Review' }] });
  await reopen();
  check('export_wizard_should_list_the_board_columns_on_each_open: a new column is ticked, a deleted one is gone and the others keep their ticks',
    [boxes().map((b) => b.value), boxes().map((b) => b.checked)], [['todo', 'done', 'review'], [false, false, true]]);
  dataset = board;

  fieldDefs = [];
  await session('json');
  tick(ALL);
  await press('ex-next');
  await press('ex-next');
  tickFields(['name', 'spent']);
  fieldDefs = [{ kind: 'table', key: 'k', label: 'Specs' }];
  dataset = Object.assign({}, board, { tasks: baseTasks().map((t) => Object.assign({ fields: { k: [{ a: '1' }] } }, t)) });
  await reopen();
  await press('ex-next');
  await press('ex-next');
  const groupIds = OTHER_IDS.concat(['fields'], OPTIONAL_IDS);
  check('export_wizard_should_offer_a_table_field_added_after_the_first_open: Custom fields is ticked and the other groups keep their ticks',
    [fieldBoxes().map((b) => b.value), fieldBoxes().map((b) => b.checked)],
    [groupIds, groupIds.map((id) => ['name', 'spent', 'fields'].indexOf(id) !== -1)]);
  await press('ex-next');
  await press('ex-download');
  check('export_wizard_should_offer_a_table_field_added_after_the_first_open: the next download carries that field',
    JSON.parse(saved[0].blob.text).tasks[0].fields, { k: [{ a: '1' }] });
  fieldDefs = [];
  dataset = board;

  await session('json');
  dataset = Object.assign({}, board, { tasks: baseTasks().concat([{ id: 't6', number: 'A-6', name: 'Late', column_id: 'todo', labels: ['new'] }]) });
  await reopen();
  const loadsBefore = dataLoads;
  await reopen();
  check('one export-data load serves each open', dataLoads - loadsBefore, 1);
  check('export_wizard_should_offer_a_label_added_after_the_first_open: the label shows once and both selects keep their Any option',
    [el('ex-label').children.map((o) => o.value), el('ex-color').children.map((o) => o.value)],
    [['', 'api', 'new', 'ui'], ['', 'none', 'red']]);
  dataset = board;

  await session('json');
  tick(ALL);
  await press('ex-next');
  el('ex-color').value = 'red';
  el('ex-label').value = 'ui';
  await reopen();
  check('export_wizard_should_restore_a_chosen_filter_only_while_the_board_offers_it: a chosen color and label the board still offers stay chosen',
    [el('ex-color').value, el('ex-label').value], ['red', 'ui']);
  dataset = Object.assign({}, board, { colors: [], tasks: [{ id: 't1', number: 'A-1', name: 'Plan', column_id: 'todo' }] });
  await reopen();
  check('export_wizard_should_restore_a_chosen_filter_only_while_the_board_offers_it: a color and label the board lost show Any',
    [el('ex-color').value, el('ex-label').value], ['', '']);
  await press('ex-next');
  await press('ex-next');
  await press('ex-next');
  await press('ex-download');
  check('export_wizard_should_restore_a_chosen_filter_only_while_the_board_offers_it: the next download is not filtered by the lost values',
    JSON.parse(saved[0].blob.text).tasks.map((t) => t.number), ['A-1']);
  dataset = board;

  await session('json');
  await press('ex-cancel');
  exportStatus = 500;
  formatButtons[0].handlers.click();
  await settle();
  check('a load that fails on a reopen keeps the wizard closed with the status message',
    [el('export-status').textContent, el('ex-wizard').hidden], ['Export failed: HTTP 500', true]);
  exportStatus = 200;
  finish();
})();

const fs = require('fs');
const src = fs.readFileSync(process.argv[2], 'utf8');
const block = (start, close = '\n  })();') => {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  const to = src.indexOf(close, from) + close.length;
  return src.slice(from, to);
};

let elements = {};
let formatButtons = [];
let saved = [];
let lastBlob = null;
let dataset = null;
let exportStatus = 200;
let fieldDefs = [];
const window = { location: { origin: 'https://pomb.test' } };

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
  const status = isData ? exportStatus : 200;
  return Promise.resolve({
    ok: status === 200, status, json: () => Promise.resolve(isData ? dataset : fieldDefs),
  });
};

const { ReportLanes, isoDate } = require('../../static/pure.js');
eval(block('  var LinkKind = ').replace(/\n[\s\S]*/, ''));
eval(block('  function parseDueAt(s) {', '\n  }'));
eval(block('  var ExportPage = (function () {'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var BoardHistoryPage = (function () {'));

const { check, finish } = require('./support/check.js');

const NOW = new Date(2026, 5, 15, 12, 0, 0);
const at = (y, m, d) => new Date(y, m, d, 9, 0, 0).toISOString();
const baseTasks = () => [
  {
    id: 't1', number: 'A-1', name: 'Plan', column_id: 'todo', member_ids: ['u1'], color_id: 'red', labels: ['api'],
    responsible: { kind: 'member', id: 'u1' },
    attachments: [{ name: 'a.png' }, { name: 'b.pdf' }],
    links: [{ kind: 'blocked_by', target_id: 't2' }, { kind: 'related', target_id: 'gone-9' }],
    grouping_date: '2026-06-01',
    total_minutes: 90, pomodori_completed: 3, interruptions: 1,
  },
  {
    id: 't2', number: 'A-2', name: 'Build', column_id: 'doing', member_ids: ['u2'], labels: ['ui', 'api'],
    responsible: { kind: 'session', name: 'agent-1' },
  },
  { id: 't3', number: 'A-3', name: 'Ship old', column_id: 'done', member_ids: ['u1'], completed_at: at(2026, 3, 2) },
  { id: 't4', number: 'A-4', name: 'Ship june', column_id: 'done', member_ids: ['u2'], color_id: 'red', labels: ['ui'], completed_at: at(2026, 5, 10) },
  { id: 't5', number: 'A-5', name: 'Ship may', column_id: 'done', completed_at: at(2026, 4, 20) },
];
dataset = {
  board: { name: 'My Board' },
  task_url_template: '/open/{id}',
  columns: [{ id: 'todo', name: 'To do' }, { id: 'doing', name: 'Doing' }, { id: 'done', name: 'Done' }],
  swimlanes: [],
  colors: [{ id: 'red', value: '#f00', label: 'Urgent' }],
  users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bob' }],
  tasks: baseTasks(),
};
const ALL = ['todo', 'doing', 'done'];
const GROUP_IDS = ExportPage.FIELD_GROUPS.map((g) => g.id);
const OPTIONAL_IDS = ['responsible', 'timeline', 'comments', 'attachments', 'created', 'url'];
const OTHER_IDS = GROUP_IDS.filter((id) => id !== 'fields' && OPTIONAL_IDS.indexOf(id) === -1);
const choose = (extra) => Object.assign(
  { columns: ALL, fields: GROUP_IDS, period: '', from: '', to: '', user: '', color: '', label: '' }, extra);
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

const covered = [].concat(...ExportPage.FIELD_GROUPS.map((g) => g.keys)).sort();
check('every export column belongs to exactly one field group',
  covered, ExportPage.COLUMNS.map((c) => c.key).concat(['fields']).sort());
check('the field groups list the step 3 choices in order', ExportPage.FIELD_GROUPS.map((g) => g.label), [
  'Name', 'Column', 'Time estimate', 'Description', 'Color', 'Responsible', 'Members', 'Time spent', 'Labels',
  'Timeline', 'Due dates', 'Subtasks', 'Comments', 'Attachments', 'Relations', 'Grouping date',
  'Created timestamp', 'Task URL', 'Custom fields']);

const rich = ExportPage.recordsFor(dataset, choose({ columns: ['todo', 'doing'] }), [], 'https://pomb.test');
check('a member is responsible by name and a session by its own name', rich.map((r) => r.responsible), ['ann', 'agent-1']);
check('attachments join their file names', [rich[0].attachments, rich[1].attachments], ['a.png, b.pdf', '']);
check('relations name the other task, or its id when it is not on the board',
  [rich[0].relations, rich[1].relations], ['Blocked by Build\nRelated to gone-9', '']);
check('the grouping date and the task address come through',
  [rich[0].grouping_date, rich[1].grouping_date, rich[0].url], ['2026-06-01', '', 'https://pomb.test/open/t1']);
check('a task with no responsible actor has an empty one',
  ExportPage.recordsFor(dataset, choose({ columns: ['done'] }), [], '').map((r) => r.responsible), ['', '', '']);

const sample = { number: 'A-1', name: 'Plan', column: 'To do', time_spent_hours: '9', pomodori_completed: '1', fields: { t: [] }, url: 'u' };
check('projectRecord keeps the keys of the chosen groups in record order',
  Object.keys(ExportPage.projectRecord(sample, ['spent', 'name'])), ['number', 'name', 'time_spent_hours', 'pomodori_completed']);
check('projectRecord keeps custom fields only for the custom group',
  [Object.keys(ExportPage.projectRecord(sample, ['fields'])), Object.keys(ExportPage.projectRecord(sample, ['url']))], [['fields'], ['url']]);
check('projectRecord with no group keeps nothing', ExportPage.projectRecord(sample, []), {});
check('recordsFor applies the chosen groups',
  ExportPage.recordsFor(dataset, choose({ columns: ['todo'], fields: ['name', 'url'] }), [], 'https://pomb.test'),
  [{ number: 'A-1', name: 'Plan', url: 'https://pomb.test/open/t1' }]);

const wizard = ExportPage.createWizard(choose({}));
check('the wizard starts on the columns step', [wizard.step, wizard.open], ['columns', false]);
wizard.show();
wizard.choices.columns = [];
check('next on step 1 refuses with no column',
  [wizard.next(), wizard.step], ['Pick at least one column.', 'columns']);
wizard.choices.columns = ['doing'];
wizard.choices.label = 'ui';
check('next moves to the filters step', [wizard.next(), wizard.step], ['', 'filters']);
check('next moves to the fields step', [wizard.next(), wizard.step], ['', 'fields']);
check('next moves to the finish step', [wizard.next(), wizard.step], ['', 'finish']);
check('next on the last step stays there', [wizard.next(), wizard.step], ['', 'finish']);
wizard.previous();
check('previous goes back one step', wizard.step, 'fields');
wizard.previous();
wizard.previous();
check('previous keeps the choices', [wizard.step, wizard.choices.columns, wizard.choices.label], ['columns', ['doing'], 'ui']);
wizard.previous();
check('previous on the first step stays there', wizard.step, 'columns');
wizard.next();
wizard.next();
check('the fields default to every group', wizard.choices.fields, GROUP_IDS);
check('finish accepts the default fields', wizard.finish(), '');
wizard.choices.fields = [];
check('finish refuses with no field', wizard.finish(), 'Pick at least one field.');
wizard.choices.fields = ['name'];
check('finish accepts one field', wizard.finish(), '');
wizard.cancel();
check('cancel closes and keeps the choices', [wizard.open, wizard.choices.columns, wizard.choices.label], [false, ['doing'], 'ui']);
wizard.show();
check('reopening starts on the columns step with the choices', [wizard.open, wizard.step, wizard.choices.columns], [true, 'columns', ['doing']]);
const defaults = choose({});
const fresh = ExportPage.createWizard(defaults);
fresh.choices.columns.pop();
fresh.choices.fields.pop();
check('the wizard does not change the defaults it was given', [defaults.columns, defaults.fields], [ALL, GROUP_IDS]);
check('default_leaves_optional_out: a wizard given no fields defaults to the groups that are not optional',
  ExportPage.createWizard({ columns: ALL }).choices.fields, OTHER_IDS.concat('fields'));
check('the six optional groups are the ones marked optional',
  ExportPage.FIELD_GROUPS.filter((g) => g.optional).map((g) => g.id), OPTIONAL_IDS);

const shaped = ExportPage.createWizard(choose({
  columns: ['todo', 'doing'], fields: ['name', 'url'], period: '30', user: 'u1', color: 'red', label: 'ui',
}));
const stored = ExportPage.templateChoices(shaped);
check('ExportPage.templateChoices holds the columns, filters and fields the wizard shows', stored, {
  columns: ['todo', 'doing'],
  filters: { period: '30', from: '', to: '', user: 'u1', color: 'red', label: 'ui' },
  fields: ['name', 'url'],
});
stored.columns.pop();
stored.fields.pop();
check('ExportPage.templateChoices hands out copies of the lists', [shaped.choices.columns, shaped.choices.fields], [['todo', 'doing'], ['name', 'url']]);

const target = ExportPage.createWizard(choose({}));
ExportPage.applyTemplate(target, {
  columns: ['done', 'gone', 'todo'],
  filters: { period: 'custom', from: '2026-06-01', to: '2026-06-30', user: 'u2', color: 'red', label: 'api' },
  fields: ['spent', 'name', 'removed'],
});
check('ExportPage.applyTemplate sets every choice and drops a column the board no longer has', [
  target.choices.columns, target.choices.fields, target.choices.period, target.choices.from, target.choices.to,
  target.choices.user, target.choices.color, target.choices.label,
], [['done', 'todo'], ['spent', 'name'], 'custom', '2026-06-01', '2026-06-30', 'u2', 'red', 'api']);
ExportPage.applyTemplate(target, { columns: ['doing'], fields: ['url'] });
check('ExportPage.applyTemplate clears a filter the template does not hold',
  [target.choices.columns, target.choices.period, target.choices.user, target.choices.label], [['doing'], '', '', '']);
ExportPage.applyTemplate(target, null);
check('ExportPage.applyTemplate on an unreadable template keeps no choice',
  [target.choices.columns, target.choices.fields, target.choices.period], [[], [], '']);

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
  const people = JSON.parse((await runFormat('json', ['todo', 'doing'], '', ['responsible', 'relations', 'attachments', 'grouping']))[0].text).tasks;
  check('the new groups reach the file',
    people.map((t) => [t.responsible, t.relations, t.attachments, t.grouping_date]),
    [['ann', 'Blocked by Build\nRelated to gone-9', 'a.png, b.pdf', '2026-06-01'], ['agent-1', '', '', '']]);

  dataset.tasks[0].comments = [{ author: 'ann', body: 'Looks good' }, { author: 'bob', body: 'Ship it\nnow' }];
  dataset.tasks[0].timeline_start = '2026-06-01';
  dataset.tasks[0].created_at = '2026-05-30T09:00:00Z';
  const optionalKeys = ['responsible', 'timeline_start', 'timeline_end', 'comments', 'attachments', 'created_at', 'completed_at', 'url'];
  const defaultTask = JSON.parse((await runFormat('json', ['todo'], ''))[0].text).tasks[0];
  check('default_leaves_optional_out: the default export holds none of the six',
    [defaultTask.name, optionalKeys.filter((key) => key in defaultTask)], ['Plan', []]);
  const optionalTask = JSON.parse((await runFormat('json', ['todo'], '', OPTIONAL_IDS))[0].text).tasks[0];
  check('comments_as_text: every optional group reaches the export when ticked, with its value',
    [Object.keys(optionalTask).sort(), optionalTask.timeline_start, optionalTask.created_at, optionalTask.responsible, optionalTask.attachments],
    [optionalKeys.slice().sort(), '2026-06-01', '2026-05-30T09:00:00Z', 'ann', 'a.png, b.pdf']);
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
    [[subtasksCell, 'Blocked by Build\nRelated to gone-9', '1.5', dueCell]]);
  check('formats_agree: csv quotes the multi-line cells',
    wire.csv.split('\r\n')[1], dueCell + ',1.5,3,1,"[X] Write\n[  ] Test","Blocked by Build\nRelated to gone-9"');
  check('formats_agree: excel breaks the lines inside the cell',
    wire.excel.match(/<tr>.*?<\/tr>/gs)[1],
    '<tr><td>' + dueCell + '</td><td>1.5</td><td>3</td><td>1</td><td>[X] Write' + br + '[ &nbsp;] Test</td><td>Blocked by Build' + br
      + 'Related to gone-9</td></tr>');
  check('formats_agree: xml carries the same values',
    [wire.xml.includes('<subtasks>' + subtasksCell + '</subtasks>'), wire.xml.includes('<time_spent_hours>1.5</time_spent_hours>'),
      wire.xml.includes('<due_at>' + dueCell + '</due_at>')], [true, true, true]);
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

  const made = await ExportPage.saveTemplate('b1', 'Weekly', stored);
  const lastCall = () => templateCalls[templateCalls.length - 1];
  check('ExportPage.saveTemplate posts the name and choices to the board',
    [lastCall().method, lastCall().path, lastCall().data], ['POST', '/api/boards/b1/export-templates', { name: 'Weekly', choices: stored }]);
  check('ExportPage.saveTemplate answers the stored template', [made.id, made.name], ['tpl1', 'Weekly']);
  const renamed = await ExportPage.renameTemplate('b1', made.id, 'Monthly');
  check('ExportPage.renameTemplate patches only the name of that template',
    [lastCall().method, lastCall().path, lastCall().data], ['PATCH', '/api/boards/b1/export-templates/tpl1', { name: 'Monthly' }]);
  check('ExportPage.renameTemplate answers the renamed template', renamed.name, 'Monthly');
  check('ExportPage.loadTemplates lists the saved templates', (await ExportPage.loadTemplates('b1')).map((t) => t.name), ['Monthly']);
  await ExportPage.deleteTemplate('b1', made.id);
  check('ExportPage.deleteTemplate deletes that template',
    [lastCall().method, lastCall().path], ['DELETE', '/api/boards/b1/export-templates/tpl1']);
  check('ExportPage.loadTemplates lists none after the delete', await ExportPage.loadTemplates('b1'), []);
  templateFailure = 'Name is required';
  const outcomes = [];
  for (const call of [
    () => ExportPage.saveTemplate('b1', '', stored),
    () => ExportPage.renameTemplate('b1', 'tpl9', ''),
    () => ExportPage.deleteTemplate('b1', 'tpl9'),
    () => ExportPage.loadTemplates('b1'),
  ]) outcomes.push(await call().then(() => 'ok', (err) => err.message));
  check('ExportPage.saveTemplate and the other calls reject with the server message', outcomes, Array(4).fill('Name is required'));
  templateFailure = null;

  templates = [{ id: 'old', name: 'Old', choices: { columns: ['todo', 'gone'], filters: { period: '7' }, fields: ['name', 'removed'] } }];
  templateCalls = [];
  await session('json');
  const options = () => el('ex-template').children.map((o) => [o.value, o.textContent]);
  check('the Template select lists the saved templates after No template',
    [options(), el('ex-template-rename').hidden, el('ex-template-delete').hidden], [[['', 'No template'], ['old', 'Old']], true, true]);
  tick(['doing', 'done']);
  await press('ex-next');
  el('ex-period').value = '30';
  el('ex-user').value = 'u2';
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
        filters: { period: '30', from: '', to: '', user: 'u2', color: '', label: 'ui' },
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
    [boxes().map((b) => b.checked), el('ex-period').value, el('ex-user').value, el('ex-label').value, el('ex-template-name').value],
    [[false, true, true], '30', 'u2', 'ui', 'Weekly']);
  await press('ex-next');
  await press('ex-next');
  check('choosing a template fills the fields', fieldBoxes().filter((b) => b.checked).map((b) => b.value), ['name', 'url']);
  await press('ex-back');
  await press('ex-back');
  el('ex-template').value = 'old';
  el('ex-template').handlers.change();
  check('a column the board no longer has is dropped and an absent filter is cleared',
    [boxes().map((b) => b.checked), el('ex-period').value, el('ex-user').value, el('ex-label').value], [[true, false, false], '7', '', '']);

  el('ex-template').value = 'tpl2';
  el('ex-template').handlers.change();
  el('ex-template-name').value = 'Monthly';
  await press('ex-template-rename');
  check('Rename patches the chosen template and the select shows the new name',
    [templateCalls.filter((c) => c.method === 'PATCH').map((c) => [c.path, c.data]), options()[2], el('ex-template').value, el('export-status').textContent],
    [[['/api/boards/b1/export-templates/tpl2', { name: 'Monthly' }]], ['tpl2', 'Monthly'], 'tpl2', 'Renamed template Monthly.']);
  await press('ex-template-delete');
  check('Delete removes the chosen template and clears the choice',
    [templateCalls.filter((c) => c.method === 'DELETE').map((c) => c.path), options(), el('ex-template').value, el('ex-template-delete').hidden, el('ex-template-name').value],
    [['/api/boards/b1/export-templates/tpl2'], [['', 'No template'], ['old', 'Old']], '', true, '']);
  templateFailure = 'Not yours';
  el('ex-template').value = 'old';
  el('ex-template').handlers.change();
  await press('ex-template-delete');
  check('a failed delete keeps the template and shows its message',
    [options().length, el('export-status').textContent, el('ex-error').textContent, el('ex-error').hidden],
    [2, 'Template failed: Not yours', 'Not yours', false]);
  templateFailure = null;
  templates = [{ id: 'x y/z', name: 'Spaced', choices: {} }];
  await ExportPage.renameTemplate('b1', 'x y/z', 'Spaced 2');
  await ExportPage.deleteTemplate('b1', 'x y/z');
  check('ExportPage.renameTemplate and deleteTemplate encode the template id in the path',
    templateCalls.slice(-2).map((c) => c.path), Array(2).fill('/api/boards/b1/export-templates/x%20y%2Fz'));
  finish();
})();

const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) {
    console.log('FAIL not found in app.js: ' + from);
    process.exit(1);
  }
  return src.slice(start, end);
};

const makeEl = (tag) => {
  const el = {
    tag: tag,
    children: [],
    handlers: {},
    attrs: {},
    value: '',
    className: '',
    text: '',
    appendChild(child) { el.children.push(child); return child; },
    addEventListener(type, fn) { el.handlers[type] = fn; },
    setAttribute(name, value) { el.attrs[name] = value; },
    focus() {},
    click() { el.handlers.click(); },
  };
  Object.defineProperty(el, 'textContent', {
    get() { return el.text; },
    set(value) { el.text = value; el.children = []; },
  });
  return el;
};
const find = (el, pred) => {
  if (pred(el)) return el;
  for (const child of el.children) {
    const hit = find(child, pred);
    if (hit) return hit;
  }
  return null;
};
const named = (cls) => (el) => (el.className || '').split(' ').includes(cls);
const settle = () => new Promise((resolve) => setImmediate(resolve));

const document = { createElement: makeEl };
const taskId = 't1';
const wrap = makeEl('div');
const toasts = [];
const toast = (text) => { toasts.push(text); };
const subtaskRow = () => makeEl('div');
const updateSubtaskCount = () => {};
let modalDirty = false;
const requests = [];
let reply = null;
const api = (url, method, body) => {
  requests.push({ url, method, body });
  return reply();
};
const json = (status, body) => Promise.resolve({
  ok: status === 200,
  status: status,
  json: () => Promise.resolve(body),
});
let dialog = null;
const openSubtaskDialog = () => {
  dialog = { body: makeEl('div'), actions: makeEl('div'), cancel: makeEl('button'), close() {} };
  return dialog;
};

const saved = [
  { id: 'a', name: 'Release', subtasks: ['tag', 'ship'] },
  { id: 'b', name: 'Bug', subtasks: ['repro'] },
];
const fetch = () => json(200, { subtask_templates: saved });

eval(slice('function editedTemplates(', 'function saveSubtaskTemplate'));
eval(slice('function addFromSubtaskTemplate', 'function deleteAllSubtasks'));

const { check, finish } = require('./support/check.js');

check(
  'template_edit_renames: the name changes and the id stays',
  editedTemplates(saved, 'a', '  Launch  ', 'tag\nship'),
  [{ id: 'a', name: 'Launch', subtasks: ['tag', 'ship'] }, saved[1]],
);
check(
  'template_edit_renames: keeping the own name is not a duplicate',
  editedTemplates(saved, 'b', 'Bug', 'repro'),
  [saved[0], { id: 'b', name: 'Bug', subtasks: ['repro'] }],
);
check(
  'template_edit_names: lines are trimmed and blank lines dropped',
  editedTemplates(saved, 'b', 'Bug', ' one \n\n   \ntwo\n'),
  [saved[0], { id: 'b', name: 'Bug', subtasks: ['one', 'two'] }],
);
check(
  'template_edit_refuses_blank: a blank name is refused',
  editedTemplates(saved, 'a', '   ', 'tag'),
  null,
);
check(
  'template_edit_refuses_blank: an empty name list is refused',
  editedTemplates(saved, 'a', 'Release', ' \n\n'),
  null,
);
check(
  'template_edit_refuses_duplicate: a name another template holds is refused',
  editedTemplates(saved, 'a', 'Bug', 'tag'),
  null,
);
check(
  'editing leaves the input list unchanged',
  saved,
  [
    { id: 'a', name: 'Release', subtasks: ['tag', 'ship'] },
    { id: 'b', name: 'Bug', subtasks: ['repro'] },
  ],
);

const rows = (list) => list.children.map((row) => row.children[0].textContent);
const open = async () => {
  addFromSubtaskTemplate();
  await settle();
  return find(dialog.body, named('tm-template-list'));
};
const editRow = (list, index) => list.children[index].children[1];
const form = (list) => ({
  name: list.children[0].children[1],
  names: list.children[1].children[1],
  actions: list.children[2],
});

(async () => {
  let list = await open();
  check('the picker lists the saved templates', rows(list), ['Release (2 subtasks)', 'Bug (1 subtask)']);
  check('each row has an Edit button between pick and Delete', list.children[0].children.map((b) => b.textContent), [
    'Release (2 subtasks)', 'Edit', 'Delete',
  ]);
  check('the Edit button names its template', editRow(list, 0).attrs['aria-label'], 'Edit template Release');

  editRow(list, 0).click();
  let f = form(list);
  check('the form holds the name', f.name.value, 'Release');
  check('the form holds the subtask names one per line', f.names.value, 'tag\nship');

  f.actions.children[1].click();
  check('Back returns to the list', rows(list), ['Release (2 subtasks)', 'Bug (1 subtask)']);

  editRow(list, 0).click();
  f = form(list);
  f.name.value = 'Launch';
  f.names.value = 'tag\n\nship\nannounce';
  const stored = [
    { id: 'a', name: 'Launch', subtasks: ['tag', 'ship', 'announce'] },
    saved[1],
  ];
  reply = () => json(200, { subtask_templates: stored });
  f.actions.children[0].click();
  await settle();
  check('Save sends the whole list through the settings write', requests, [
    { url: '/api/settings', method: 'PUT', body: { subtask_templates: stored } },
  ]);
  check('the picker shows the saved template at once', rows(list), ['Launch (3 subtasks)', 'Bug (1 subtask)']);
  check('a saved edit toasts nothing', toasts, []);

  requests.length = 0;
  editRow(list, 1).click();
  f = form(list);
  f.name.value = 'Launch';
  f.actions.children[0].click();
  await settle();
  check('template_edit_refuses_duplicate: the form sends no request for a taken name', requests, []);
  check('template_edit_refuses_duplicate: the form toasts the refusal', toasts, [
    'Give the template a name nobody else uses and at least one subtask.',
  ]);

  toasts.length = 0;
  f.name.value = 'Bug';
  f.names.value = '\n';
  f.actions.children[0].click();
  await settle();
  check('template_edit_refuses_blank: an empty name list sends no request', requests, []);

  f.names.value = 'repro\nfix';
  reply = () => json(500, null);
  f.actions.children[0].click();
  await settle();
  check('a refused save toasts and keeps the form', [toasts.length, toasts[toasts.length - 1]], [
    2, 'Could not save the template.',
  ]);

  reply = () => Promise.reject(new Error('offline'));
  f.actions.children[0].click();
  await settle();
  check('a failed request toasts', toasts[toasts.length - 1], 'Could not save the template.');
  check('a failed save leaves the form open', find(list, (el) => el.tag === 'textarea') !== null, true);

  finish();
})();

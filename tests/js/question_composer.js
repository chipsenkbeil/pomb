const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

const { check, finish } = require('./support/check.js');

const calls = [];
const toasts = [];
const locks = [];
let refreshed = 0;
let modalDirty = false;
let reply = { ok: true };
const refusal = (message) => ({ ok: false, text: () => Promise.resolve(JSON.stringify({ message })) });
let failure = null;
let taskId = 'task-1';
const modalTaskId = () => taskId;
const errorMessage = (text) => JSON.parse(text).message;
const refreshModal = () => { refreshed++; };
const toast = (message) => { toasts.push(message); };
const lockQuestion = (block, locked) => { locks.push(locked); };
const api = (path, method, body) => {
  calls.push({ path, method, body });
  return failure ? Promise.reject(failure) : Promise.resolve(reply);
};

const { questionComposeClick, questionComposeSubmitEvent, readQuestion } = eval(
  '(() => {' + slice('  const QUESTION_MIN_CHOICES =', '  const lockQuestion =') +
  'return { questionComposeClick, questionComposeSubmitEvent, readQuestion };})()');

const makeRow = (form) => {
  const row = {
    label: { value: '' },
    column: { value: '' },
    mark: { checked: false },
    closest: (sel) => (sel === '[data-qc-form]' ? form : sel === '[data-qc-row]' ? row : null),
    remove: () => { form.rows.splice(form.rows.indexOf(row), 1); },
    querySelector: (sel) => ({
      '[data-qc-label]': row.label,
      '[data-qc-column]': row.column,
      '[data-qc-recommended]': row.mark,
    })[sel],
  };
  return row;
};

const makeForm = () => {
  const form = {
    rows: [],
    hidden: true,
    text: { value: '', focused: 0, focus() { this.focused++; } },
    why: { value: '' },
    addressee: { value: 'owner' },
  };
  const template = {
    content: { firstElementChild: { cloneNode: () => makeRow(form) } },
  };
  const choices = { appendChild: (row) => { form.rows.push(row); } };
  const parts = {
    '[data-qc-text]': form.text,
    '[data-qc-why]': form.why,
    '[data-qc-addressee]': form.addressee,
    '[data-qc-template]': template,
    '[data-qc-choices]': choices,
  };
  form.querySelector = (sel) => parts[sel];
  form.querySelectorAll = (sel) => (sel === '[data-qc-row]' ? form.rows.slice() : []);
  form.closest = (sel) => (sel === '[data-qc-form]' ? form : null);
  return form;
};

const control = (attr, form, row) => {
  const el = {
    attrs: {},
    parentNode: { querySelector: (sel) => (sel === '[data-qc-form]' ? form : null) },
    setAttribute(name, value) { this.attrs[name] = value; },
    closest: (sel) => (sel === attr ? el : sel === '[data-qc-form]' ? form : sel === '[data-qc-row]' ? row : null),
  };
  return el;
};

const fill = (form, text, labels, why) => {
  form.text.value = text;
  form.why.value = why;
  labels.forEach((label, index) => { form.rows[index].label.value = label; });
};
const settle = () => new Promise((resolve) => setImmediate(resolve));

(async () => {
  const form = makeForm();
  const toggle = control('[data-qc-toggle]', form);
  check('question_composer: the toggle click is handled', questionComposeClick(toggle), true);
  check('question_composer: the toggle shows the form', form.hidden, false);
  check('question_composer: the toggle marks itself expanded', toggle.attrs['aria-expanded'], 'true');
  check('question_composer: the open form holds two choice rows', form.rows.length, 2);
  check('question_composer: the open form recommends the first choice', form.rows.map((r) => r.mark.checked), [true, false]);
  check('question_composer: the open form focuses the question text', form.text.focused, 1);
  questionComposeClick(toggle);
  check('question_composer: a second toggle click hides the form', [form.hidden, toggle.attrs['aria-expanded']], [true, 'false']);
  check('question_composer: a second toggle click keeps the rows', form.rows.length, 2);

  const add = control('[data-qc-add]', form);
  for (let i = 0; i < 12; i++) questionComposeClick(add);
  check('question_composer: choice rows stop at ten', form.rows.length, 10);
  const remove = (index) => questionComposeClick(control('[data-qc-remove]', form, form.rows[index]));
  while (form.rows.length > 2) remove(1);
  check('question_composer: choice rows stop at two', form.rows.length, 2);
  remove(0);
  check('question_composer: the last two rows stay', form.rows.length, 2);

  form.rows[0].mark.checked = false;
  form.rows[1].mark.checked = true;
  questionComposeClick(add);
  remove(1);
  check('question_composer: removing the recommended row recommends the first again', form.rows.map((r) => r.mark.checked), [true, false]);

  check('question_composer: a click elsewhere is not handled', questionComposeClick({ closest: () => null }), false);

  fill(form, '  Ship it now?  ', ['  Ship  ', 'Wait'], '  Untested rollback  ');
  form.rows[0].column.value = 'col-9';
  form.rows[0].mark.checked = false;
  form.rows[1].mark.checked = true;
  form.addressee.value = 'bob';
  check('question_composer: the question reads its parts trimmed, with the column only when picked', readQuestion(form), {
    question: {
      text: 'Ship it now?',
      choices: [{ label: 'Ship', column_id: 'col-9' }, { label: 'Wait' }],
      recommended: 2,
      why: 'Untested rollback',
      addressee: 'bob',
    },
  });

  let prevented = 0;
  const submit = () => questionComposeSubmitEvent({ target: form, preventDefault: () => { prevented++; } });
  submit();
  check('question_composer: a submit stops the page reload', prevented, 1);
  check('question_composer: the submit posts the question to the comment route', calls[0], {
    path: '/api/tasks/task-1/comments',
    method: 'POST',
    body: {
      question: {
        text: 'Ship it now?',
        choices: [{ label: 'Ship', column_id: 'col-9' }, { label: 'Wait' }],
        recommended: 2,
        why: 'Untested rollback',
        addressee: 'bob',
      },
    },
  });
  check('question_composer: the post locks the form', locks, [true]);
  await settle();
  check('question_composer: a posted question reloads the modal', refreshed, 1);
  check('question_composer: a posted question reloads the board on close', modalDirty, true);

  fill(form, 'Ship it now?', ['Ship', '   '], 'Why');
  form.rows.forEach((row, index) => { row.mark.checked = index === 0; });
  submit();
  check('question_composer: one non-blank choice posts nothing', calls.length, 1);
  check('question_composer: one non-blank choice shows a toast', toasts, ['Give the question at least two choices.']);
  fill(form, '   ', ['Ship', 'Wait'], 'Why');
  submit();
  check('question_composer: blank question text posts nothing', calls.length, 1);
  check('question_composer: blank question text shows a toast', toasts[1], 'Write the question first.');
  fill(form, 'Ship it now?', ['Ship', 'Wait'], '  ');
  submit();
  check('question_composer: a blank reason posts nothing', calls.length, 1);
  check('question_composer: a blank reason shows a toast', toasts[2], 'Say why you are asking.');
  check('question_composer: a refused form locks nothing', locks, [true]);

  questionComposeClick(add);
  fill(form, 'Ship it now?', ['', 'Wait', 'Maybe'], 'Why');
  form.rows.forEach((row, index) => { row.mark.checked = index === 2; });
  const kept = readQuestion(form).question;
  check('question_composer: a blank row is dropped from the choices', kept.choices, [{ label: 'Wait' }, { label: 'Maybe' }]);
  check('question_composer: the recommended number counts the kept choices', kept.recommended, 2);
  form.rows.forEach((row, index) => { row.mark.checked = index === 0; });
  check('question_composer: a blank row marked recommended is refused', readQuestion(form).error, 'Recommend a choice that has a label.');
  remove(2);

  fill(form, 'Ship it now?', ['Ship', 'Wait'], 'Why');
  reply = refusal('the board has no Blocked column');
  modalDirty = false;
  submit();
  await settle();
  check('question_composer: a refused post shows the server reason', toasts[3], 'the board has no Blocked column');
  check('question_composer: a refused post leaves the board alone', modalDirty, false);
  check('question_composer: a refused post unlocks the form for a retry', locks, [true, true, false]);
  check('question_composer: a refused post does not reload the modal', refreshed, 1);

  failure = new Error('offline');
  submit();
  await settle();
  check('question_composer: a failed request shows a toast', toasts[4], 'offline');
  check('question_composer: a failed request unlocks the form for a retry', locks.slice(-1), [false]);

  taskId = null;
  submit();
  check('question_composer: a submit with no open card posts nothing', calls.length, 3);

  check('question_composer: a submit event elsewhere is left alone', questionComposeSubmitEvent({ target: { closest: () => null }, preventDefault: () => { prevented++; } }), undefined);
  check('question_composer: a submit event elsewhere does not stop the page', prevented, 7);

  check('question_composer: the click handler tries the composer click', src.includes('if (questionComposeClick(e.target)) return;'), true);
  check('question_composer: the document listens for the composer submit', src.includes("document.addEventListener('submit', questionComposeSubmitEvent);"), true);

  finish();
})();

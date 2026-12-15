var src = require('fs').readFileSync(process.argv[2], 'utf8');
const { block } = require('./support/slice.js');
const elements = {};
const document = {
  getElementById: (id) => {
    if (!elements[id]) elements[id] = { value: '', textContent: '', hidden: true, focus() {} };
    return elements[id];
  },
};
const calls = [];
const replies = [];
const toasts = [];
const alerts = [];
let saved = 0;
let modalDirty = false;
const api = (path, method, body) => {
  calls.push({ path, method, body });
  return Promise.resolve(replies.shift());
};
const toast = (message) => { toasts.push(message); };
const showAlertDialog = (message) => { alerts.push(message); };
const showConfirmDialog = () => {};
const modalTaskId = () => null;
const openModal = () => {};
const renderMonthGrid = () => {};
eval(block('  function parseDueAt(s) {'));
eval(block('  var TimelineDialog = (function () {', '\n  })();'));

const { check, finish } = require('./support/check.js');

const RealDate = Date;
let today = new RealDate(2026, 9, 31, 12);
globalThis.Date = class extends RealDate {
  constructor(...args) {
    if (args.length === 0) super(today.getTime());
    else super(...args);
  }
};

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

const openDialog = async (detail, now) => {
  today = now || new RealDate(2026, 9, 31, 12);
  calls.length = 0;
  replies.length = 0;
  replies.push({ ok: true, json: () => Promise.resolve(detail) });
  TimelineDialog.open('t1', () => { saved += 1; });
  await tick();
  check('timeline dialog: opening loads the task once', calls, [{ path: '/api/tasks/t1', method: 'GET' }]);
  calls.length = 0;
  toasts.length = 0;
  alerts.length = 0;
  saved = 0;
};

const fields = () => [elements['tl-start'].value, elements['tl-end'].value];

const typeInto = (which, value) => {
  elements[which === 'end' ? 'tl-end' : 'tl-start'].value = value;
  TimelineDialog.fieldChanged(which);
};

const saveRange = async (start, end) => {
  typeInto('start', start);
  typeInto('end', end);
  replies.push({ ok: true });
  TimelineDialog.save();
  await tick();
};

const cases = [];
const testCase = (fn) => cases.push(fn);

testCase(async () => {
  await openDialog({ due_at: '2026-11-05T09:00:00' });
  check('timeline dialog: a task with a future due date runs from today to it',
    fields(), ['2026-10-31', '2026-11-05']);
  check('timeline dialog: a task with no timeline opens as an add dialog',
    [elements['tl-title'].textContent, elements['tl-add'].textContent, elements['tl-delete'].hidden,
      elements['timeline-dialog'].hidden], ['Add timeline for task', 'Add', true, false]);
});

testCase(async () => {
  await openDialog({ due_at: '2026-10-31T18:00:00' });
  check('timeline dialog: a task due today runs from today to today',
    fields(), ['2026-10-31', '2026-10-31']);
});

testCase(async () => {
  await openDialog({ due_at: null });
  check('timeline dialog: a task with no due date runs a week from today',
    fields(), ['2026-10-31', '2026-11-07']);
});

testCase(async () => {
  await openDialog({ due_at: '2026-10-01T09:00:00' });
  check('timeline dialog: a past due date falls back to a week from today',
    fields(), ['2026-10-31', '2026-11-07']);
});

testCase(async () => {
  await openDialog({}, new RealDate(2026, 11, 28, 12));
  check('timeline dialog: the week crosses a year end', fields(), ['2026-12-28', '2027-01-04']);
});

testCase(async () => {
  await openDialog({ timeline_start: '2026-11-02', timeline_end: '2026-11-09', due_at: '2026-11-30T09:00:00' });
  check('timeline dialog: a saved timeline opens as an edit dialog on its own range',
    [fields(), elements['tl-title'].textContent, elements['tl-add'].textContent, elements['tl-delete'].hidden],
    [['2026-11-02', '2026-11-09'], 'Edit timeline', 'Update', false]);
});

testCase(async () => {
  await openDialog({});
  await saveRange('2026-11-07', '2026-10-31');
  check('timeline dialog: an end before the start is refused',
    [alerts, calls.length, saved], [['The end date cannot be before the start date'], 0, 0]);
});

testCase(async () => {
  await openDialog({});
  await saveRange('2026-10-31', '2026-10-31');
  check('timeline dialog: an end on the start is allowed',
    [alerts, calls, toasts, saved],
    [[], [{ path: '/api/tasks/t1', method: 'PATCH', body: { timeline_start: '2026-10-31', timeline_end: '2026-10-31' } }],
      ['Timeline added.'], 1]);
});

testCase(async () => {
  await openDialog({});
  await saveRange('2026-10-31', '2026-11-07');
  check('timeline dialog: an end after the start is allowed',
    [alerts, calls.map((c) => c.body)], [[], [{ timeline_start: '2026-10-31', timeline_end: '2026-11-07' }]]);
});

testCase(async () => {
  await openDialog({});
  typeInto('start', '2026-02-30');
  check('timeline dialog: a start that is not a date is put back',
    elements['tl-start'].value, '2026-10-31');
  typeInto('end', '');
  check('timeline dialog: an end left empty is put back', elements['tl-end'].value, '2026-11-07');
  replies.push({ ok: true });
  TimelineDialog.save();
  await tick();
  check('timeline dialog: a put-back field saves the earlier range',
    [alerts, calls.map((c) => c.body)], [[], [{ timeline_start: '2026-10-31', timeline_end: '2026-11-07' }]]);
});

check('timeline dialog: the export wizard lists both Timeline columns',
  [src.indexOf("'Timeline start'") > -1, src.indexOf("'Timeline end'") > -1], [true, true]);
check('timeline dialog: the export wizard fills both Timeline columns',
  [src.indexOf('timeline_start: t.timeline_start') > -1, src.indexOf('timeline_end: t.timeline_end') > -1],
  [true, true]);

cases.reduce((chain, fn) => chain.then(fn), Promise.resolve()).then(() => {
  finish();
});

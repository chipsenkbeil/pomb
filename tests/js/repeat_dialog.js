const { check, finish } = require('./support/check.js');
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const helpersFrom = src.indexOf('  const REPEAT_KIND = Object.freeze(');
const helpersTo = src.indexOf('\n  function mdContinueList', helpersFrom);
const dialogFrom = src.indexOf('  var DueDateDialog = {');
const dialogTo = src.indexOf('\n  };\n', dialogFrom) + '\n  };\n'.length;
if (helpersFrom < 0 || helpersTo < 0 || dialogFrom < 0) throw new Error('repeat code not found');

let REPEAT_KIND;
let REPEAT_WEEKDAYS;
eval(src.slice(helpersFrom, helpersTo).replace(/^ {2}const (\w+) =/gm, '  $1 ='));
eval(src.slice(dialogFrom, dialogTo));
const { DAILY, WEEKLY, MONTHLY, YEARLY } = REPEAT_KIND;
const [MON, TUE, WED, THU, FRI, SAT, SUN] = REPEAT_WEEKDAYS;

function element(extra) {
  const el = {
    dataset: {},
    hidden: false,
    value: '',
    checked: false,
    textContent: '',
    options: [],
    isConnected: true,
    classes: {},
    attrs: {},
    classList: { toggle: (name, on) => { el.classes[name] = on; } },
    setAttribute: (name, value) => { el.attrs[name] = value; },
    appendChild: (child) => { el.options.push(child); },
    querySelector: (selector) => {
      const m = /value="([^"]*)"/.exec(selector);
      return el.options.find((o) => o.value === m[1]) || null;
    },
    closest: () => el,
  };
  Object.defineProperty(el, 'innerHTML', { set: () => { el.options = []; }, get: () => '' });
  return Object.assign(el, extra);
}

const ids = {};
['rp-interval', 'rp-end', 'rp-column', 'rp-weekdays', 'repeat-dialog', 'dd-repeat-summary',
  'dd-column', 'dd-date', 'dd-time'].forEach((id) => { ids[id] = element(); });
ids['dd-date'].value = '2027-01-05';
ids['dd-time'].value = '09:30';
const repeatRow = element();
const tabs = Object.values(REPEAT_KIND).map((kind) => element({ dataset: { repeatKind: kind } }));
const boxes = REPEAT_WEEKDAYS.map((day) => element({ value: day }));
const headers = [
  element({ dataset: { columnName: 'Todo' }, attrs: { 'data-column-id': 'c1' } }),
  element({ dataset: { columnName: 'Doing' }, attrs: { 'data-column-id': 'c2' } }),
];
headers.forEach((th) => { th.getAttribute = (name) => th.attrs[name]; });

const document = {
  getElementById: (id) => ids[id],
  querySelector: (selector) => (selector === '.dd-repeat-row' ? repeatRow : null),
  querySelectorAll: (selector) => {
    if (selector === '.repeat-tab') return tabs;
    if (selector === 'input[name="rp-weekday"]') return boxes;
    if (selector === '.columnHeader[data-column-id]') return headers;
    return [];
  },
  createElement: () => element(),
};
const cssEscape = (s) => s;
let reportBoard = null;
const modalBoardId = () => reportBoard;
const fetchJson = () => Promise.resolve([{ id: 'r1', name: 'Backlog' }, { id: 'r2', name: 'Shipped' }]);
const toast = () => {};
const base = { interval: 1, weekdays: [], endDate: '', startColumnId: '' };
const form = (extra) => Object.assign({}, base, extra);
const KINDS = Object.values(REPEAT_KIND);

KINDS.forEach((kind) => {
  check('four tabs build each kind ' + kind,
    repeatFormToSchedule(form({ kind, interval: 3, endDate: '2027-01-31', startColumnId: 'c1' })),
    { kind, interval: 3, weekdays: [], end_date: '2027-01-31', start_column_id: 'c1' });
});
check('four tabs build each kind as the wire strings', KINDS, ['daily', 'weekly', 'monthly', 'yearly']);
check('a blank end date and column leave as null',
  repeatFormToSchedule(form({ kind: DAILY })),
  { kind: DAILY, interval: 1, weekdays: [], end_date: null, start_column_id: null });
check('the interval is clamped from 1 to 99 and floored',
  [0, 150, 'x', '7', 2.7].map((n) => repeatFormToSchedule(form({ kind: DAILY, interval: n })).interval),
  [1, 99, 1, 7, 2]);

check('weekday checkboxes build weekdays in week order',
  repeatFormToSchedule(form({ kind: WEEKLY, weekdays: [SUN, WED, MON] })).weekdays,
  [MON, WED, SUN]);
check('weekday checkboxes build weekdays as mon to sun', REPEAT_WEEKDAYS,
  ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun']);
KINDS.filter((kind) => kind !== WEEKLY).forEach((kind) => {
  check('weekday checkboxes build weekdays only on the weekly tab, not ' + kind,
    repeatFormToSchedule(form({ kind, weekdays: [MON, FRI] })).weekdays, []);
});
check('weekday checkboxes build weekdays that drop a name outside mon to sun',
  repeatFormToSchedule(form({ kind: WEEKLY, weekdays: [MON, 'xyz'] })).weekdays, [MON]);

const stored = { kind: WEEKLY, interval: 2, weekdays: [TUE, THU], end_date: '2027-03-01', start_column_id: 'c2' };
check('saved schedule fills the form again', scheduleToRepeatForm(stored),
  { kind: WEEKLY, interval: 2, weekdays: [TUE, THU], endDate: '2027-03-01', startColumnId: 'c2' });
check('saved schedule fills the form again and builds back unchanged',
  repeatFormToSchedule(scheduleToRepeatForm(stored)), stored);
check('saved schedule fills the form again from nothing with weekly defaults', scheduleToRepeatForm(null),
  { kind: WEEKLY, interval: 1, weekdays: [], endDate: '', startColumnId: '' });
check('saved schedule fills the form again with null end and column',
  scheduleToRepeatForm({ kind: MONTHLY, interval: 1, weekdays: [], end_date: null, start_column_id: null }),
  { kind: MONTHLY, interval: 1, weekdays: [], endDate: '', startColumnId: '' });

check('no schedule says it does not repeat', repeatSummary(null), 'Does not repeat');
check('a daily schedule reads every day',
  repeatSummary({ kind: DAILY, interval: 1, weekdays: [], end_date: null }), 'Every day');
check('a weekly schedule names its days and interval', repeatSummary(stored),
  'Every 2 weeks on Tue, Thu until 2027-03-01');
check('a weekly schedule with no days reads every week',
  repeatSummary({ kind: WEEKLY, interval: 1, weekdays: [], end_date: null }), 'Every week');
check('a monthly schedule counts its interval',
  repeatSummary({ kind: MONTHLY, interval: 3, weekdays: [], end_date: null }), 'Every 3 months');
check('a yearly schedule reads every year',
  repeatSummary({ kind: YEARLY, interval: 1, weekdays: [], end_date: null }), 'Every year');
check('a fractional interval reads floored',
  repeatSummary(repeatFormToSchedule(form({ kind: MONTHLY, interval: 3.9 }))), 'Every 3 months');

const patchRepeat = () => DueDateDialog.collect().due_repeat;

DueDateDialog.setRepeat(stored);
check('the dialog sends the saved schedule as due_repeat', patchRepeat(), stored);
check('the dialog shows the saved schedule in its summary', ids['dd-repeat-summary'].textContent,
  'Every 2 weeks on Tue, Thu until 2027-03-01');

DueDateDialog.openRepeat();
check('reopening the dialog fills the interval', ids['rp-interval'].value, '2');
check('reopening the dialog lists intervals 1 to 99', ids['rp-interval'].options.length, 99);
check('reopening the dialog fills the end date', ids['rp-end'].value, '2027-03-01');
check('reopening the dialog ticks the saved weekdays',
  boxes.filter((b) => b.checked).map((b) => b.value), [TUE, THU]);
check('reopening the dialog selects the saved start column', ids['rp-column'].value, 'c2');
check('reopening the dialog offers the own column and each board column',
  ids['rp-column'].options.map((o) => o.value), ['', 'c1', 'c2']);
check('reopening the dialog opens the saved tab',
  tabs.filter((t) => t.classes['repeat-tab--on']).map((t) => t.dataset.repeatKind), [WEEKLY]);
check('reopening the dialog shows the weekdays on the weekly tab', ids['rp-weekdays'].hidden, false);
check('reopening the dialog is shown', ids['repeat-dialog'].hidden, false);

DueDateDialog.showRepeatTab(MONTHLY);
check('another tab hides the weekdays', ids['rp-weekdays'].hidden, true);
ids['rp-interval'].value = '5';
ids['rp-end'].value = '';
ids['rp-column'].value = '';
DueDateDialog.doneRepeat();
check('Done keeps the form as the schedule, with the weekdays dropped off the monthly tab', patchRepeat(),
  { kind: MONTHLY, interval: 5, weekdays: [], end_date: null, start_column_id: null });
check('Done closes the Repeat dialog', ids['repeat-dialog'].hidden, true);

DueDateDialog.setRepeat(null);
DueDateDialog.openRepeat();
check('reopening with no schedule clears the end date', ids['rp-end'].value, '');
check('reopening with no schedule clears the weekdays', boxes.some((b) => b.checked), false);
check('reopening with no schedule opens the weekly tab',
  tabs.filter((t) => t.classes['repeat-tab--on']).map((t) => t.dataset.repeatKind), [WEEKLY]);

DueDateDialog.setRepeat(stored);
DueDateDialog.removeRepeat();
check('Remove sends no schedule', patchRepeat(), null);
check('Remove resets the summary', ids['dd-repeat-summary'].textContent, 'Does not repeat');
check('Remove closes the Repeat dialog', ids['repeat-dialog'].hidden, true);

DueDateDialog.setSubtaskMode(true);
check('a subtask hides the repeat row', repeatRow.hidden, true);
DueDateDialog.setSubtaskMode(false);
check('a task shows the repeat row', repeatRow.hidden, false);

const boardHeaders = headers.splice(0);
reportBoard = 'b1';
DueDateDialog.taskId = 't1';
DueDateDialog.fillRepeatColumns('r2');
check('a report page lists only the own column until the board columns load',
  ids['rp-column'].options.map((o) => o.value), ['', 'r2']);
Promise.resolve().then(() => Promise.resolve()).then(() => {
  check('a report page lists the board columns once they load',
    ids['rp-column'].options.map((o) => o.value), ['', 'r1', 'r2']);
  check('a report page keeps the saved start column selected', ids['rp-column'].value, 'r2');
  headers.push(...boardHeaders);
  finish();
});

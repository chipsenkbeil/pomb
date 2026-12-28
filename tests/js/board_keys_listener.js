const { slice } = require('./support/slice.js');

const listeners = [];
const clicks = [];
const calls = [];
const els = {};
const addButtons = [];
let panelOpen = false;
let modalOpen = false;

const makeAdd = (columnId) => {
  const header = { children: [], appendChild(c) { this.children.push(c); c.parent = this; } };
  return {
    columnId: columnId,
    header: header,
    click: () => { clicks.push(columnId); },
    closest: () => header,
  };
}
for (let c = 1; c <= 3; c++) addButtons.push(makeAdd('col' + c));

const document = {
  addEventListener: (type, fn, capture) => { listeners.push({ type: type, fn: fn, capture: !!capture }); },
  createElement: () => {
    return { className: '', textContent: '', remove() { this.parent.children.splice(this.parent.children.indexOf(this), 1); } };
  },
  querySelectorAll: (sel) => /columnHeader-add/.test(sel) ? addButtons : [],
  querySelector: (sel) => {
    const open = (/filter-panel/.test(sel) && panelOpen) || (/task-modal|data-tm-menu/.test(sel) && modalOpen);
    return open ? { click: () => { calls.push('modal-reports'); } } : null;
  },
  getElementById: (id) => els[id] || null,
  activeElement: null,
};
const openReportsMenu = () => { calls.push('reports-menu'); };
const BoardChrome = eval('({' + slice('    showAllMembers: function () {', '    openReports: function') + '})');
const TimerUI = eval('({' + slice('    selecting: false,', '    // Point the timer at a task') + '})');
TimerUI.closePopup = () => { calls.push('close'); };
TimerUI.selectTask = (id) => { calls.push('select:' + id); };
eval(slice('  var columnKeyHints = [];', '  // ---------- Task extras'));
const self = TimerUI;
eval(slice("      document.addEventListener('click', function (e) {\n        if (!self.selecting)", '      // the panel stays open beside a task modal'));

const listener = (type, capture) => {
  const found = listeners.filter((l) => l.type === type && l.capture === capture);
  if (!found.length) { console.log('FAIL no ' + type + ' listener'); process.exit(1); }
  return found[found.length - 1].fn;
}
const keydown = listener('keydown', false);
const click = listener('click', true);

const { check, finish } = require('./support/check.js');
const press = (k, shift) => {
  const event = { key: k, shiftKey: !!shift, prevented: false, target: null, preventDefault() { this.prevented = true; } };
  keydown(event);
  return event.prevented;
}
const hintTexts = () => {
  return addButtons.map((a) => a.header.children.map((h) => h.textContent))
    .filter((t) => t.length).map((t) => t[0]);
}

check('a shows the column hints', (press('a'), hintTexts()), ['1', '2', '3']);
press('Shift', true);
check('Shift alone keeps the hints', hintTexts(), ['1', '2', '3']);
const modifierHints = ['Control', 'Alt', 'Meta'].map((k) => (press(k), hintTexts().length));
check('a lone Control, Alt or Meta keeps the hints', modifierHints, [3, 3, 3]);
press('x');
check('a non-digit key clears the hints', hintTexts(), []);

press('a');
press('2');
check('a digit opens the add dialog for that column', [clicks, hintTexts()], [['col2'], []]);

clicks.length = 0;
press('a');
press('7');
check('a digit past the last column opens nothing', [clicks, hintTexts()], [[], []]);

const picked = { dataset: { taskId: 'task-9' } };
const event = {
  stopped: false,
  prevented: false,
  target: { closest: (sel) => sel === '.task-card' ? picked : null },
  preventDefault() { this.prevented = true; },
  stopPropagation() { this.stopped = true; },
};
click(event);
check('a click outside select mode is left alone', [calls, event.prevented, event.stopped], [[], false, false]);

els['timer-select-pill'] = { hidden: true };
calls.length = 0;
press('T', true);
check('Shift+T enters select mode', [TimerUI.selecting, els['timer-select-pill'].hidden, calls], [true, false, ['close']]);

calls.length = 0;
const miss = { target: { closest: () => null }, preventDefault() { throw new Error('prevented'); }, stopPropagation() {} };
click(miss);
check('a click off a card picks nothing', [TimerUI.selecting, calls], [true, []]);

click(event);
check('the click on a card picks it and stops the event', [calls, event.prevented, event.stopped], [['select:task-9'], true, true]);

const pickKey = listener('keydown', true);
const cardTarget = { classList: { contains: (c) => c === 'task-card' }, dataset: { taskId: 'task-7' } };
const cancelTarget = { classList: { contains: () => false }, dataset: {} };
const keyEvent = (key, target) => ({
  key,
  target,
  stopped: false,
  prevented: false,
  preventDefault() { this.prevented = true; },
  stopPropagation() { this.stopped = true; },
});

calls.length = 0;
const enter = keyEvent('Enter', cardTarget);
pickKey(enter);
check('Enter on a focused card should pick it in select mode', [calls, enter.prevented, enter.stopped], [['select:task-7'], true, true]);

calls.length = 0;
const untouched = [
  keyEvent('Enter', cardTarget),
  keyEvent(' ', cardTarget),
  keyEvent('Enter', cancelTarget),
  keyEvent('Enter', { dataset: {} }),
];
TimerUI.selecting = false;
pickKey(untouched[0]);
TimerUI.selecting = true;
untouched.slice(1).forEach(pickKey);
check(
  'Other keys and targets should leave select mode alone',
  [calls, untouched.map((e) => [e.prevented, e.stopped]), TimerUI.selecting],
  [[], [[false, false], [false, false], [false, false], [false, false]], true],
);

const select = { value: '', events: [], dispatchEvent(e) { this.events.push(e.type); } };
els['f-user'] = select;
select.value = 'u1';
check('U prevents the default', press('u'), true);
check('U sets the member select to all and dispatches change', [select.value, select.events], ['all', ['change']]);

calls.length = 0;
const shortcutsDialog = { hidden: true };
els['shortcuts-dialog'] = shortcutsDialog;
panelOpen = true;
const panelReportsKeys = [press('p'), press('?')];
check('panel_blocks_reports_key: P and ? do nothing while the filter panel is open', [panelReportsKeys, calls, shortcutsDialog.hidden], [[false, false], [], true]);
panelOpen = false;
press('p');
press('?');
check('panel_closed_reports_key_works: P and ? work again once the filter panel closes', [calls, shortcutsDialog.hidden], [['reports-menu'], false]);

calls.length = 0;
shortcutsDialog.hidden = true;
panelOpen = true;
modalOpen = true;
press('p');
press('?');
check('a task modal keeps P and ? working beside the open filter panel', [calls, shortcutsDialog.hidden], [['modal-reports'], false]);

finish();

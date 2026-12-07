var src = require('fs').readFileSync(process.argv[2], 'utf8');
const { fn } = require('./support/report_prelude.js').extractors(src);
eval(fn('  function parseDueAt(s) {'));
const dateMatchesFrom = src.indexOf('    DUE_CHOICE: Object.freeze({');
const dateMatchesEnd = src.indexOf('\n    },\n', src.indexOf('    dateMatches: function (value, dueAt, dueDone, at) {')) + '\n    },\n'.length;
if (dateMatchesFrom < 0 || dateMatchesEnd < dateMatchesFrom) throw new Error('dateMatches not found');
const BoardChrome = eval('({' + src.slice(dateMatchesFrom, dateMatchesEnd) + '})');
var start = src.indexOf('  const TimelinePage = (() => {');
var end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('TimelinePage not found');
var TimelinePage;
eval(src.slice(start, end).replace('const TimelinePage', 'TimelinePage'));

const { check, finish } = require('./support/check.js');

var day = TimelinePage.isoDay('2026-11-03');
check('a bad date has no day', TimelinePage.isoDay('2026-1-3'), null);
check('days count up by one', TimelinePage.isoDay('2026-11-04') - day, 1);
check('days count across a clock change', TimelinePage.isoDay('2026-11-02') - TimelinePage.isoDay('2026-10-31'), 2);
var swatches = [
  { dataset: { id: 'red', bg: '#f00', border: '#a00' } },
  { dataset: { id: 'blue', bg: '#00f', border: '#00a', default: 'true' } },
];
const fakeNode = (value) => {
  const classes = new Set();
  return {
    value,
    hidden: false,
    classes,
    classList: { toggle: (name, on) => (on ? classes.add(name) : classes.delete(name)) },
  };
};
const boxes = [{ value: 'urgent', checked: false }, { value: 'bug', checked: false }];
const nodes = {
  'tlp-f-column': fakeNode(''),
  'tlp-f-user': fakeNode(''),
  'tlp-f-color': fakeNode(''),
  'tlp-f-due': fakeNode('all'),
  'tlp-filter-btn': fakeNode(''),
  'tlp-filter-reset': fakeNode(''),
};
var document = {
  getElementById: (id) => nodes[id] || null,
  querySelectorAll: (selector) => (selector === '#tlp-f-labels input' ? boxes : swatches),
};
var drawn = TimelinePage.barsOf({
  bars: [
    { id: 'c', name: 'b', column: null, start: '2026-11-02', end: '2026-11-03', due: null, color_id: 'red' },
    { id: 'b', name: 'b', column: 'Doing', start: '2026-11-01', end: '2026-11-05', due: '2026-11-04', color_id: 'ghost' },
    { id: 'a', name: 'a', column: 'Doing', start: '2026-11-01', end: '2026-11-05', due: null, color_id: null },
  ],
});
check('bars sort by start, end and then name', drawn.map((entry) => entry.id), ['a', 'b', 'c']);
check('a bar with no column reads empty', drawn[2].column, '');
check('a due day becomes a day number', drawn[1].due, TimelinePage.isoDay('2026-11-04'));
check('no due day stays null', drawn[0].due, null);
check('a known color is kept', drawn[2].color, { background: '#f00', border: '#a00' });
check('an unknown color falls back to the default', drawn[1].color, { background: '#00f', border: '#00a' });
check('no report is no bars', TimelinePage.barsOf({}), []);
var bar = { start: day, end: day + 3 };
check('a move shifts both ends', TimelinePage.shifted(bar, 'move', 2), { start: day + 2, end: day + 5 });
check('an end resize moves the end', TimelinePage.shifted(bar, 'end', 2), { start: day, end: day + 5 });
check('a start resize moves the start', TimelinePage.shifted(bar, 'start', -2), { start: day - 2, end: day + 3 });
check('the end stops at the start', TimelinePage.shifted(bar, 'end', -9), { start: day, end: day });
check('the start stops at the end', TimelinePage.shifted(bar, 'start', 9), { start: day + 3, end: day + 3 });
check('a day writes as an ISO date', TimelinePage.isoOf(day + 28), '2026-12-01');
check('zoom stops at 30', TimelinePage.clampZoom(10), 30);
check('zoom stops at 80', TimelinePage.clampZoom(200), 80);
check('zoom keeps a value between', TimelinePage.clampZoom('55'), 55);
check('zoom falls back on junk', TimelinePage.clampZoom('x'), 30);
check('epics stay off the timeline',
  TimelinePage.cardsOf([{ id: 'a', kind: 'task' }, { id: 'e', kind: 'epic' }, { id: 'b' }]).map((task) => task.id),
  ['a', 'b']);
check('no tasks is an empty list', TimelinePage.cardsOf(undefined), []);

const now = new Date(2026, 10, 15, 12, 0, 0);
const dueIn = (days, hour = 9) => new Date(2026, 10, 15 + days, hour, 0, 0).toISOString();
const all = { column: '', user: '', color: '', due: 'all', labels: [] };
const choose = (change) => Object.assign({}, all, change);
const ids = (tasks, values) => tasks.filter((task) => TimelinePage.matchesFilter(task, values, now)).map((task) => task.id);
const cards = [
  { id: 'a', column_id: 'todo', color_id: 'red', labels: ['urgent', 'bug'], due_at: dueIn(0, 18), owner: { holder: { kind: 'human', id: 'u1' } } },
  { id: 'b', column_id: 'doing', color_id: null, labels: ['bug'], due_at: dueIn(1), owner: { holder: { kind: 'agent', name: 'bot', token_id: 't1' } } },
  { id: 'c', column_id: 'todo', color_id: 'blue', labels: [], due_at: dueIn(-3), due_done: true, owner: null },
  { id: 'd', column_id: 'doing', color_id: 'red', due_at: null },
  { id: 'e', column_id: 'done', color_id: 'blue', labels: ['urgent'], due_at: dueIn(60) },
  { id: 'f', column_id: 'doing', color_id: 'red', labels: [], due_at: dueIn(0, 9), owner: { holder: { kind: 'human', id: 'u2' } } },
  { id: 'g', column_id: 'done', color_id: 'blue', labels: [], due_at: dueIn(40) },
];
check('no choice keeps every card', ids(cards, all), ['a', 'b', 'c', 'd', 'e', 'f', 'g']);
check('a column keeps its cards', ids(cards, choose({ column: 'doing' })), ['b', 'd', 'f']);
check('a human owner keeps that member', ids(cards, choose({ user: 'u:u1' })), ['a']);
check('an agent owner keeps that agent', ids(cards, choose({ user: 'a:bot' })), ['b']);
check('a human id never matches an agent name', ids(cards, choose({ user: 'u:bot' })), []);
check('unassigned keeps the cards with no owner', ids(cards, choose({ user: 'unassigned' })), ['c', 'd', 'e', 'g']);
check('a color keeps its cards', ids(cards, choose({ color: 'red' })), ['a', 'd', 'f']);
check('no color keeps the uncolored', ids(cards, choose({ color: 'none' })), ['b']);
check('no due date keeps the undated', ids(cards, choose({ due: 'none' })), ['d']);
check('a range hides the undated', ids(cards, choose({ due: '90' })), ['a', 'b', 'e', 'f', 'g']);
check('overdue keeps an unfinished card past its time', ids(cards, choose({ due: 'overdue' })), ['f']);
check('overdue skips a card marked done', ids([cards[2]], choose({ due: 'overdue' })), []);
check('due today keeps today by its date', ids(cards, choose({ due: 'today' })), ['a', 'f']);
check('due tomorrow keeps tomorrow', ids(cards, choose({ due: 'tomorrow' })), ['b']);
check('due in 7 days keeps today through the seventh', ids(cards, choose({ due: '7' })), ['a', 'b', 'f']);
check('this month keeps the current month', ids(cards, choose({ due: 'this-month' })), ['a', 'b', 'c', 'f']);
check('this year keeps the current year', ids(cards, choose({ due: 'this-year' })), ['a', 'b', 'c', 'f', 'g']);
const barsFor = ['a', 'b', 'c', 'x'].map((id) => ({ id }));
const narrowed = TimelinePage.narrow(cards, barsFor, choose({ column: 'todo' }), now);
check('a filter narrows the Tasks list', narrowed.tasks.map((task) => task.id), ['a', 'c']);
check('a filter narrows the bars', narrowed.bars.map((bar) => bar.id), ['a', 'c']);
check('no filter keeps every bar', TimelinePage.narrow(cards, barsFor, all, now).bars, barsFor);
check('a filter that hides every bar says so', TimelinePage.statusText(0, 4), 'No tasks match the filter.');
check('an empty timeline has no status', TimelinePage.statusText(0, 0), '');
check('one bar reads as one task', TimelinePage.statusText(1, 4), '1 task on the timeline.');
check('two bars read as tasks', TimelinePage.statusText(2, 4), '2 tasks on the timeline.');
check('labels keep a card holding every chosen label', ids(cards, choose({ labels: ['urgent', 'bug'] })), ['a']);
check('one label keeps every card holding it', ids(cards, choose({ labels: ['bug'] })), ['a', 'b']);
check('every choice must pass together', ids(cards, choose({ column: 'doing', color: 'red', due: 'today' })), ['f']);

const lit = () => nodes['tlp-filter-btn'].classes.has('tlp-filter-lit');
const setChoice = {
  column: () => { nodes['tlp-f-column'].value = 'todo'; },
  user: () => { nodes['tlp-f-user'].value = 'unassigned'; },
  color: () => { nodes['tlp-f-color'].value = 'red'; },
  due: () => { nodes['tlp-f-due'].value = 'overdue'; },
  labels: () => { boxes[0].checked = true; },
};
TimelinePage.filterChanged();
check('with no choice the funnel stays plain', lit(), false);
check('with no choice Reset filter stays hidden', nodes['tlp-filter-reset'].hidden, true);
Object.keys(setChoice).forEach((key) => {
  TimelinePage.resetFilter();
  setChoice[key]();
  TimelinePage.filterChanged();
  check(`a ${key} choice lights the funnel`, lit(), true);
  check(`a ${key} choice shows Reset filter`, nodes['tlp-filter-reset'].hidden, false);
});
Object.keys(setChoice).forEach((key) => setChoice[key]());
TimelinePage.filterChanged();
TimelinePage.resetFilter();
check('Reset filter clears the column', nodes['tlp-f-column'].value, '');
check('Reset filter clears the user', nodes['tlp-f-user'].value, '');
check('Reset filter clears the color', nodes['tlp-f-color'].value, '');
check('Reset filter clears the due date', nodes['tlp-f-due'].value, 'all');
check('Reset filter clears the labels', boxes.map((box) => box.checked), [false, false]);
check('Reset filter puts the funnel out', lit(), false);
check('Reset filter hides itself', nodes['tlp-filter-reset'].hidden, true);
finish();

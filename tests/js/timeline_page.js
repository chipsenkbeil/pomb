var src = require('fs').readFileSync(process.argv[2], 'utf8');
const { block, fn } = require('./support/report_prelude.js').extractors(src);
const { ReportLanes, escapeHtml } = require('../../static/pure.js');
eval(fn('  function parseDueAt(s) {'));
eval(block('  var ReportFilter = (function () {'));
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
  const listeners = {};
  return {
    value,
    hidden: false,
    classes,
    listeners,
    style: {},
    dataset: {},
    replaceChildren: () => {},
    classList: { toggle: (name, on) => (on ? classes.add(name) : classes.delete(name)), add: (name) => classes.add(name) },
    addEventListener: (type, handler) => { listeners[type] = handler; },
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
const documentListeners = {};
var document = {
  addEventListener: (type, handler) => { documentListeners[type] = handler; },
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
const barIds = new Set(drawn.map((entry) => entry.id));
check('pale_with_bar: a task the report drew a bar for is pale', TimelinePage.hasBar({ id: 'a' }, barIds), true);
check('not_pale_without_dates: a task with no bar is not pale', TimelinePage.hasBar({ id: 'z' }, barIds), false);
check('not_pale_without_dates: no bars at all pales nothing', TimelinePage.hasBar({ id: 'a' }, new Set()), false);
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

const store = [];
const calls = [];
const toasts = [];
const failing = new Set();
const endpointFrom = src.indexOf('    function endpoint(boardId, id) {');
if (endpointFrom < 0) throw new Error('ReportTools.endpoint not found');
const realEndpoint = eval('(' + src.slice(endpointFrom, src.indexOf('\n    }\n', endpointFrom) + '\n    }'.length) + ')');
const toast = (message) => { toasts.push(message); };
const ReportBreakdown = { zoneName: () => 'UTC' };
const localToday = new Date();
const todayDay = TimelinePage.isoDay([
  localToday.getFullYear(),
  String(localToday.getMonth() + 1).padStart(2, '0'),
  String(localToday.getDate()).padStart(2, '0'),
].join('-'));
const FRAME_RADIUS_DAYS = 20;
const exportData = {
  columns: [{ id: 'todo', name: 'To do' }],
  tasks: [
    { id: 'a', name: 'Has a bar', column_id: 'todo', labels: ['ship'] },
    { id: 'b', name: 'Has no bar', column_id: 'todo' },
    { id: 'e', name: 'An epic', kind: 'epic', column_id: 'todo', labels: ['only-epic', 'ship'] },
  ],
};
const timelineReport = {
  first: TimelinePage.isoOf(todayDay - FRAME_RADIUS_DAYS),
  last: TimelinePage.isoOf(todayDay + FRAME_RADIUS_DAYS),
  bars: [{ id: 'a', name: 'Has a bar', column: 'To do', start: TimelinePage.isoOf(todayDay), end: TimelinePage.isoOf(todayDay + 1), due: null, color_id: null }],
};
const apiJson = (url) => Promise.resolve({
  ok: true,
  status: 200,
  json: () => Promise.resolve(url.includes('/reports/timeline') ? timelineReport : exportData),
});
const ReportTools = {
  endpoint: realEndpoint,
  send: (method, url, body) => {
    calls.push({ method, url, body });
    if (failing.has(method)) return Promise.reject(new Error(`${method} refused`));
    if (method === 'POST') store.push(Object.assign({ id: `n${store.length}`, own: true }, body));
    if (method === 'DELETE') store.splice(store.findIndex((entry) => url.endsWith(`/${entry.id}`)), 1);
    return Promise.resolve({ GET: { bookmarks: store.slice() }, POST: {}, DELETE: null }[method]);
  },
};
const fakeElement = () => {
  const element = fakeNode('');
  element.children = [];
  element.className = '';
  element.append = (...added) => { element.children.push(...added); };
  element.replaceChildren = (...added) => { element.children = added; };
  element.setAttribute = (name, value) => { element[name] = value; };
  element.focus = () => { element.focused = true; };
  return element;
};
document.createElement = fakeElement;
[
  'tlp-canvas', 'tlp-zoom', 'tlp-centre', 'tlp-filter-panel', 'tlp-status', 'tlp-f-labels', 'tlp-empty',
  'tlp-scroll', 'tlp-centre-menu', 'tlp-centre-today', 'tlp-centre-select', 'tlp-centre-date',
  'tlp-bookmarks-toggle', 'tlp-bookmark-save', 'tlp-bookmarks-count', 'tlp-bookmarks-list',
  'tlp-list', 'tlp-search', 'tlp-panel-toggle', 'tlp-panel-body',
].forEach((id) => { nodes[id] = fakeElement(); });
nodes['tlp-scroll'].scrollLeft = 0;
nodes['tlp-scroll'].clientWidth = 600;
nodes['tlp-centre-menu'].hidden = true;
nodes['tlp-centre-date'].hidden = true;
nodes['tlp-bookmarks-body'] = fakeElement();
nodes['tlp-bookmarks-body'].hidden = true;
nodes['tlp-bookmark-name'] = fakeElement();
nodes['tlp-bookmark-name'].focus = () => { nodes['tlp-bookmark-name'].focused = true; };
const tick = () => new Promise((resolve) => setImmediate(resolve));
const fire = (id, type, event = {}) => nodes[id].listeners[type](event);
const rows = () => nodes['tlp-bookmarks-list'].children;
const buttonsOf = (row) => row.children;

const template = require('fs').readFileSync(require('path').join(require('path').dirname(process.argv[2]), '..', 'templates', 'timeline.html'), 'utf8');
check('the page template starts the Bookmarks body hidden', /<div id="tlp-bookmarks-body" hidden>/.test(template), true);

const bookmarkTests = async () => {
  store.push(
    { id: 'x1', own: false, report: 'burndown', name: 'Elsewhere', filters: {} },
    { id: 'm1', own: true, report: 'timeline', name: 'Mine', filters: { column: 'doing', color: 'red', labels: ['bug', 7] } },
    { id: 's1', own: false, report: 'timeline', name: 'Shared', filters: { due: 'overdue' } },
  );
  TimelinePage.init('b1');
  await tick();
  const panelRows = nodes['tlp-list'].children[0].children[1].children.map((item) => item.children[0]);
  check('the Tasks list shows every task', panelRows.map((row) => row.textContent), ['Has a bar', 'Has no bar']);
  check('report_filter_should_leave_epics_out: the Timeline label list holds no label only an epic holds',
    nodes['tlp-f-labels'].children.map((row) => row.children[0].value), ['ship']);
  check('pale_with_bar: a list row for a task with a bar is pale', panelRows[0].classes.has('tlp-row-pale'), true);
  check('not_pale_without_dates: a list row for a task with no bar is not pale', panelRows[1].classes.has('tlp-row-pale'), false);
  check('rows_not_draggable: every list row is not draggable', panelRows.map((row) => row.draggable), [false, false]);
  check('the drawer lists only timeline bookmarks', rows().map((row) => buttonsOf(row)[0].textContent), ['Mine', 'Shared']);
  check('the drawer counts only timeline bookmarks', nodes['tlp-bookmarks-count'].textContent, '2');
  check('the drawer loads from the board bookmark route', calls[0], { method: 'GET', url: '/api/boards/b1/report-bookmarks', body: undefined });
  check('a bookmark of another member has no delete button', buttonsOf(rows()[1]).length, 1);
  check('an own bookmark has a delete button', buttonsOf(rows()[0]).length, 2);

  check('the body starts hidden', nodes['tlp-bookmarks-body'].hidden, true);
  fire('tlp-bookmarks-toggle', 'click');
  check('the toggle opens the body', nodes['tlp-bookmarks-body'].hidden, false);
  check('the toggle reports it open', nodes['tlp-bookmarks-toggle']['aria-expanded'], 'true');
  fire('tlp-bookmarks-toggle', 'click');
  check('the toggle closes the body', nodes['tlp-bookmarks-body'].hidden, true);

  buttonsOf(rows()[0])[0].listeners.click();
  check('applying sets the column', nodes['tlp-f-column'].value, 'doing');
  check('applying sets the color', nodes['tlp-f-color'].value, 'red');
  check('applying leaves an unsaved choice empty', nodes['tlp-f-user'].value, '');
  check('applying drops a due value it did not save', nodes['tlp-f-due'].value, 'all');
  check('applying ticks the saved labels and no junk', boxes.map((box) => box.checked), [false, true]);
  check('applying lights the funnel', lit(), true);
  buttonsOf(rows()[1])[0].listeners.click();
  check('applying another bookmark replaces the first', [nodes['tlp-f-column'].value, nodes['tlp-f-due'].value], ['', 'overdue']);
  check('applying another bookmark clears the old labels', boxes.map((box) => box.checked), [false, false]);

  const before = calls.length;
  nodes['tlp-bookmark-name'].value = '   ';
  fire('tlp-bookmark-save', 'click');
  await tick();
  check('a blank name saves nothing', calls.length, before);
  check('a blank name focuses the field', nodes['tlp-bookmark-name'].focused, true);

  nodes['tlp-f-column'].value = 'todo';
  nodes['tlp-f-due'].value = '7';
  boxes[0].checked = true;
  nodes['tlp-bookmark-name'].value = ' Soon ';
  fire('tlp-bookmark-save', 'click');
  await tick();
  check('saving posts the panel values under the timeline report', calls.find((call) => call.method === 'POST').body, {
    report: 'timeline',
    name: 'Soon',
    filters: { column: 'todo', user: '', color: '', due: '7', labels: ['urgent'] },
  });
  check('saving clears the name field', nodes['tlp-bookmark-name'].value, '');
  check('saving reloads the list', rows().map((row) => buttonsOf(row)[0].textContent), ['Mine', 'Shared', 'Soon']);

  nodes['tlp-bookmark-name'].value = 'Entered';
  fire('tlp-bookmark-name', 'keydown', { key: 'Enter', preventDefault: () => {} });
  await tick();
  check('Enter in the name field saves too', store.map((entry) => entry.name).includes('Entered'), true);

  buttonsOf(rows()[0])[1].listeners.click();
  await tick();
  check('deleting calls the bookmark route', calls.find((call) => call.method === 'DELETE').url, '/api/boards/b1/report-bookmarks/m1');
  check('deleting drops the row', rows().map((row) => buttonsOf(row)[0].textContent), ['Shared', 'Soon', 'Entered']);
  check('deleting leaves the other reports alone', store.some((entry) => entry.id === 'x1'), true);
  check('no call raised a toast', toasts, []);

  const shown = () => rows().map((row) => buttonsOf(row)[0].textContent);
  const listed = shown();
  failing.add('GET');
  await TimelinePage.Bookmarks.load();
  check('a failed load says so', toasts, ['Could not load the bookmarks.']);
  check('a failed load keeps the list', shown(), listed);
  failing.clear();
  toasts.length = 0;

  failing.add('POST');
  nodes['tlp-bookmark-name'].value = 'Refused';
  fire('tlp-bookmark-save', 'click');
  await tick();
  check('a failed save names the refusal', toasts, ['POST refused']);
  check('a failed save keeps the typed name', nodes['tlp-bookmark-name'].value, 'Refused');
  check('a failed save keeps the list', shown(), listed);
  failing.clear();
  toasts.length = 0;

  failing.add('DELETE');
  buttonsOf(rows()[1])[1].listeners.click();
  await tick();
  check('a failed delete names the refusal', toasts, ['DELETE refused']);
  check('a failed delete keeps the list', shown(), listed);
};

const grownPadTests = () => {
  const frame = { first: day, last: day + 30 };
  const none = { before: 0, after: 0 };
  check('a day inside the frame grows nothing', TimelinePage.grownPad(none, frame, day + 15, 10), none);
  check('a day past the end grows the end', TimelinePage.grownPad(none, frame, day + 100, 60), { before: 0, after: 130 });
  check('a day before the start grows the start', TimelinePage.grownPad(none, frame, day - 100, 60), { before: 160, after: 0 });
  check('the margin counts toward the growth', TimelinePage.grownPad(none, frame, day + 30, 60), { before: 30, after: 60 });
  check('a part day rounds up to a whole day', TimelinePage.grownPad(none, frame, day + 30.5, 0), { before: 0, after: 1 });
  check('growing one end keeps the other', TimelinePage.grownPad({ before: 5, after: 7 }, frame, day + 100, 60), { before: 5, after: 130 });
  check('a pad never shrinks', TimelinePage.grownPad({ before: 300, after: 200 }, frame, day + 15, 10), { before: 300, after: 200 });
  check('growing leaves the old pad as it was', none, { before: 0, after: 0 });
};

const centreTests = async () => {
  await tick();
  const EDGE_DAYS = TimelinePage.EDGE_MARGIN_DAYS;
  const FRAME_DAYS = 2 * FRAME_RADIUS_DAYS + 1;
  const START_PAD = EDGE_DAYS - FRAME_RADIUS_DAYS;
  const scroll = nodes['tlp-scroll'];
  const canvas = nodes['tlp-canvas'];
  const menu = nodes['tlp-centre-menu'];
  const input = nodes['tlp-centre-date'];
  const widthOf = () => parseFloat(canvas.style.width);
  const DAY_PX = TimelinePage.MIN_ZOOM;
  const pickDate = (iso) => {
    input.value = iso;
    fire('tlp-centre-date', 'change');
  };
  TimelinePage.resetFilter();
  check('the load reports no error', nodes['tlp-status'].textContent, '1 task on the timeline.');
  check('the first load centres on today', TimelinePage.centreDay(), todayDay);
  check('the first load pads both ends by the margin', widthOf(), (FRAME_DAYS + 2 * START_PAD) * DAY_PX);
  check('the menu starts closed', menu.hidden, true);

  fire('tlp-centre', 'click');
  check('the Centre control opens the menu', menu.hidden, false);
  check('the Centre control reports the menu open', nodes['tlp-centre']['aria-expanded'], 'true');
  fire('tlp-centre', 'click');
  check('the Centre control closes the menu again', menu.hidden, true);
  check('the Centre control reports the menu closed', nodes['tlp-centre']['aria-expanded'], 'false');

  fire('tlp-centre', 'click');
  check('the date input starts hidden', input.hidden, true);
  let picked = false;
  input.showPicker = () => { picked = true; };
  fire('tlp-centre-select', 'click');
  check('Select date shows the date input', input.hidden, false);
  check('Select date focuses the date input', input.focused, true);
  check('Select date opens the browser calendar', picked, true);
  check('Select date keeps the menu open', menu.hidden, false);

  const before = widthOf();
  pickDate('');
  check('an empty date moves nothing', [widthOf(), TimelinePage.centreDay(), menu.hidden], [before, todayDay, false]);

  pickDate(TimelinePage.isoOf(todayDay + TimelinePage.MAX_PICK_DAYS + 1));
  check('a date past the pick limit moves nothing', [widthOf(), TimelinePage.centreDay(), menu.hidden], [before, todayDay, false]);
  pickDate('0002-01-01');
  check('a year far in the past moves nothing', [widthOf(), TimelinePage.centreDay(), menu.hidden], [before, todayDay, false]);

  const far = todayDay + 200;
  pickDate(TimelinePage.isoOf(far));
  check('a date past the frame is centred', TimelinePage.centreDay(), far);
  check('a date past the frame adds days to the end', widthOf(), (FRAME_DAYS + START_PAD + 200 + START_PAD) * DAY_PX);
  check('choosing a date closes the menu', menu.hidden, true);
  check('choosing a date empties the input', [input.value, input.hidden], ['', true]);

  const early = todayDay - 300;
  fire('tlp-centre', 'click');
  fire('tlp-centre-select', 'click');
  pickDate(TimelinePage.isoOf(early));
  check('a date before the frame is centred', TimelinePage.centreDay(), early);
  check('a date before the frame adds days to the start', widthOf(), (FRAME_DAYS + 300 + START_PAD + 200 + START_PAD) * DAY_PX);

  fire('tlp-centre', 'click');
  fire('tlp-centre-today', 'click');
  check('Today centres on today', TimelinePage.centreDay(), todayDay);
  check('Today closes the menu', menu.hidden, true);

  fire('tlp-centre', 'click');
  fire('tlp-centre-menu', 'keydown', { key: 'Enter' });
  check('another key leaves the menu open', menu.hidden, false);
  fire('tlp-centre-menu', 'keydown', { key: 'Escape' });
  check('Escape closes the menu', menu.hidden, true);
  check('Escape returns focus to the Centre control', nodes['tlp-centre'].focused, true);

  fire('tlp-centre', 'click');
  documentListeners.click({ target: { closest: () => ({}) } });
  check('a click inside the menu area keeps it open', menu.hidden, false);
  documentListeners.click({ target: { closest: () => null } });
  check('a click outside closes the menu', menu.hidden, true);

  const settled = widthOf();
  scroll.scrollLeft = (settled - scroll.clientWidth) / 2;
  fire('tlp-scroll', 'scroll');
  check('scrolling mid ruler grows nothing', widthOf(), settled);

  scroll.scrollLeft = 0;
  const leftCentre = TimelinePage.centreDay();
  fire('tlp-scroll', 'scroll');
  check('reaching the left edge adds days to the start', widthOf(), settled + EDGE_DAYS * DAY_PX);
  check('growing the start keeps the centre day', TimelinePage.centreDay(), leftCentre);
  check('growing the start shifts the scroll by the added days', scroll.scrollLeft, EDGE_DAYS * DAY_PX);

  scroll.scrollLeft = widthOf() - scroll.clientWidth;
  const rightCentre = TimelinePage.centreDay();
  const grownWidth = widthOf();
  fire('tlp-scroll', 'scroll');
  check('reaching the right edge adds days to the end', widthOf(), grownWidth + (EDGE_DAYS + 1) * DAY_PX);
  check('growing the end keeps the centre day', TimelinePage.centreDay(), rightCentre);

  const zoomCentre = TimelinePage.centreDay();
  fire('tlp-zoom', 'input', { target: { value: '60' } });
  check('zooming keeps the centre day', TimelinePage.centreDay(), zoomCentre);
};

bookmarkTests().then(grownPadTests).then(centreTests).then(finish, (error) => { throw error; });

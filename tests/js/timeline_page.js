var src = require('fs').readFileSync(process.argv[2], 'utf8');
const { block, fn } = require('./support/report_prelude.js').extractors(src);
const { ReportLanes, escapeHtml } = require('../../static/pure.js');
eval(fn('  function parseDueAt(s) {'));
eval(block('  var ReportFilter = (function () {'));
const dateMatchesFrom = src.indexOf('    DUE_CHOICE: Object.freeze({');
const dateMatchesEnd = src.indexOf('\n    },\n', src.indexOf('    dateMatches: function (value, dueAt, dueDone, at) {')) + '\n    },\n'.length;
if (dateMatchesFrom < 0 || dateMatchesEnd < dateMatchesFrom) throw new Error('dateMatches not found');
const BoardChrome = eval('({' + src.slice(dateMatchesFrom, dateMatchesEnd) + '})');
const timelinePageSrc = require('./support/slice.js').block('  const TimelinePage = (() => {', '\n  })();');
const endpointFrom = src.indexOf('    function endpoint(boardId, id) {');
if (endpointFrom < 0) throw new Error('ReportTools.endpoint not found');
const realEndpoint = eval('(' + src.slice(endpointFrom, src.indexOf('\n    }\n', endpointFrom) + '\n    }'.length) + ')');

const { check, finish } = require('./support/check.js');

const RealDate = Date;
const DAY_MS = 86400000;
const NOW_MS = new RealDate(2026, 10, 15, 12, 0, 0).getTime();
const dayOf = (iso) => {
  const [year, month, date] = iso.split('-').map(Number);
  return RealDate.UTC(year, month - 1, date) / DAY_MS;
};
const TODAY = dayOf('2026-11-15');
const isoAt = (offset) => new RealDate((TODAY + offset) * DAY_MS).toISOString().slice(0, 10);
const dueIn = (days, hour = 9) => new RealDate(2026, 10, 15 + days, hour, 0, 0).toISOString();

const DAY_PX = 30;
const MAX_ZOOM_PX = 80;
const EDGE_DAYS = 60;
const MAX_PICK_DAYS = 3660;
const FRAME_RADIUS_DAYS = 20;
const FRAME_DAYS = 2 * FRAME_RADIUS_DAYS + 1;
const START_PAD_DAYS = EDGE_DAYS - FRAME_RADIUS_DAYS;

const swatches = [
  { dataset: { id: 'red', bg: '#f00', border: '#a00' } },
  { dataset: { id: 'blue', bg: '#00f', border: '#00a', default: 'true' } },
];
const PAGE_IDS = [
  'tlp-canvas', 'tlp-zoom', 'tlp-centre', 'tlp-filter-panel', 'tlp-status', 'tlp-f-labels', 'tlp-empty',
  'tlp-scroll', 'tlp-centre-menu', 'tlp-centre-today', 'tlp-centre-select', 'tlp-centre-date',
  'tlp-bookmarks-toggle', 'tlp-bookmark-save', 'tlp-bookmarks-count', 'tlp-bookmarks-list',
  'tlp-bookmarks-body', 'tlp-bookmark-name', 'tlp-list', 'tlp-search', 'tlp-panel-toggle', 'tlp-panel-body',
  'tlp-f-column', 'tlp-f-user', 'tlp-f-color', 'tlp-f-due', 'tlp-filter-btn', 'tlp-filter-reset',
];

const makeElement = () => {
  const classes = new Set();
  const listeners = {};
  const element = {
    value: '',
    hidden: false,
    classes,
    listeners,
    style: {},
    dataset: {},
    children: [],
    className: '',
    offsetLeft: 0,
    offsetWidth: 0,
    append: (...added) => { element.children.push(...added); },
    replaceChildren: (...added) => { element.children = added; },
    setAttribute: (name, value) => { element[name] = value; },
    focus: () => { element.focused = true; },
    setPointerCapture: () => {},
    classList: { toggle: (name, on) => (on ? classes.add(name) : classes.delete(name)), add: (name) => classes.add(name) },
    addEventListener: (type, handler) => { listeners[type] = handler; },
  };
  return element;
};

const tick = () => new Promise((resolve) => setImmediate(resolve));

const startPage = async ({ exportData, report, writes = false, bookmarks = [] }) => {
  const Date = class extends RealDate {
    constructor(...args) {
      super(...(args.length ? args : [NOW_MS]));
    }
  };
  const nodes = Object.fromEntries(PAGE_IDS.map((id) => [id, makeElement()]));
  nodes['tlp-f-due'].value = 'all';
  nodes['tlp-scroll'].scrollLeft = 0;
  nodes['tlp-scroll'].clientWidth = 600;
  nodes['tlp-filter-panel'].hidden = true;
  nodes['tlp-centre-menu'].hidden = true;
  nodes['tlp-centre-date'].hidden = true;
  nodes['tlp-bookmarks-body'].hidden = true;
  nodes['tlp-canvas'].dataset.writes = String(writes);
  nodes['tlp-canvas'].querySelector = () => null;

  const documentListeners = {};
  const document = {
    addEventListener: (type, handler) => { documentListeners[type] = handler; },
    getElementById: (id) => nodes[id] || null,
    createElement: () => makeElement(),
    querySelectorAll: (selector) => (selector === '#tlp-f-labels input'
      ? nodes['tlp-f-labels'].children.map((row) => row.children[0])
      : swatches),
  };

  const store = bookmarks.slice();
  const calls = [];
  const toasts = [];
  const patches = [];
  const failing = new Set();
  const toast = (message) => { toasts.push(message); };
  const CSS = { escape: (value) => value };
  const ReportBreakdown = { zoneName: () => 'UTC' };
  const apiJson = (url) => Promise.resolve({
    ok: true,
    status: 200,
    json: () => Promise.resolve(url.includes('/reports/timeline') ? report : exportData),
  });
  const api = (url, method, body) => {
    patches.push({ url, method, body });
    return Promise.resolve({ ok: !failing.has(method) });
  };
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

  let TimelinePage;
  eval(timelinePageSrc.replace('const TimelinePage', 'TimelinePage'));
  TimelinePage.init('b1');
  await tick();
  return {
    page: TimelinePage,
    nodes,
    calls,
    toasts,
    patches,
    failing,
    store,
    documentListeners,
    fire: (id, type, event = {}) => nodes[id].listeners[type](event),
  };
};

const walk = (node) => (node.children || []).flatMap((child) => [child, ...walk(child)]);
const drawn = (ctx, className) => walk(ctx.nodes['tlp-canvas']).filter((node) => node.className === className);
const barNodes = (ctx) => drawn(ctx, 'tlp-bar');
const barNamed = (ctx, id) => barNodes(ctx).find((node) => node.dataset.taskId === id);
const barIds = (ctx) => barNodes(ctx).map((node) => node.dataset.taskId);
const rowNodes = (ctx) => walk(ctx.nodes['tlp-list']).filter((node) => node.className === 'tlp-row');
const listedIds = (ctx) => rowNodes(ctx).map((row) => row.dataset.taskId).sort();
const statusOf = (ctx) => ctx.nodes['tlp-status'].textContent;
const px = (value) => parseFloat(value);
const widthOf = (ctx) => px(ctx.nodes['tlp-canvas'].style.width);
const dayCellWidth = (ctx) => px(ctx.nodes['tlp-canvas'].children[1].children[0].style.width);
const centreOffset = (ctx) => {
  const scroll = ctx.nodes['tlp-scroll'];
  const line = drawn(ctx, 'tlp-today')[0];
  const offset = (scroll.scrollLeft + scroll.clientWidth / 2 - px(line.style.left) - 1) / dayCellWidth(ctx);
  return Math.round(offset * 1000) / 1000;
};
const lit = (ctx) => ctx.nodes['tlp-filter-btn'].classes.has('tlp-filter-lit');

const report = (bars) => ({ first: isoAt(-FRAME_RADIUS_DAYS), last: isoAt(FRAME_RADIUS_DAYS), bars });
const barAt = (id, name, start, end, extra = {}) => ({
  id, name, column: '', start: isoAt(start), end: isoAt(end), due: null, color_id: null, ...extra,
});

const rulerTests = async () => {
  const ctx = await startPage({
    exportData: { columns: [], tasks: [] },
    report: {
      first: '2026-10-25',
      last: '2026-11-10',
      bars: [
        { id: 'c', name: 'b', column: null, start: '2026-11-02', end: '2026-11-03', due: null, color_id: 'red' },
        { id: 'b', name: 'b', column: 'Doing', start: '2026-11-01', end: '2026-11-05', due: '2026-11-04', color_id: 'ghost' },
        { id: 'a', name: 'a', column: 'Doing', start: '2026-11-01', end: '2026-11-05', due: null, color_id: null },
        { id: 'e', name: 'e', column: '', start: '2026-10-31', end: '2026-11-02', due: '2026-1-4', color_id: null },
      ],
    },
  });
  const [e, a, b, c] = barNodes(ctx);
  const left = (node) => px(node.style.left);
  check('bars sort by start, end and then name', barIds(ctx), ['e', 'a', 'b', 'c']);
  check('bars sort by start, end and then name (the rows follow)', barNodes(ctx).map((node) => px(node.style.top)), [0, 28, 56, 84]);
  check('a bar with no column reads empty', [c.title, c.children.length], ['b', 1]);
  check('a bar with a column names it', [a.title, a.children[1].textContent], ['a (Doing)', 'Doing']);
  check('days count up by one', [left(a) - left(e), left(c) - left(a)], [DAY_PX, DAY_PX]);
  check('days count across a clock change', [px(e.style.width), px(a.style.width), px(c.style.width)], [90, 150, 60]);
  const dots = drawn(ctx, 'tlp-due');
  check('a due day draws one dot and a bad or missing due draws none', dots.length, 1);
  check('a due day becomes a day number', [px(dots[0].style.left) - left(b), px(dots[0].style.top), dots[0].title], [3 * DAY_PX + DAY_PX / 2, 2 * 28 + 14, 'Due Nov 4']);
  check('a known color is kept', [c.style.background, c.style.borderColor], ['#f00', '#a00']);
  check('an unknown color falls back to the default', [b.style.background, b.style.borderColor], ['#00f', '#00a']);
  check('no color falls back to the default', [a.style.background, e.style.background], ['#00f', '#00f']);
  check('a read only timeline draws no handles', barNodes(ctx).map((node) => node.children.length), [1, 2, 2, 1]);

  const none = await startPage({ exportData: { columns: [{ id: 'todo', name: 'To do' }] }, report: report([]) });
  check('no report is no bars', [barIds(none), statusOf(none), none.nodes['tlp-empty'].hidden], [[], '', false]);
  check('no tasks is an empty list', rowNodes(none), []);
};

const listTests = async () => {
  const data = {
    columns: [{ id: 'todo', name: 'To do' }],
    tasks: [
      { id: 'a', name: 'Has a bar', column_id: 'todo', labels: ['ship'] },
      { id: 'b', name: 'Has no bar', column_id: 'todo' },
      { id: 'e', name: 'An epic', kind: 'epic', column_id: 'todo', labels: ['only-epic', 'ship'] },
    ],
  };
  const ctx = await startPage({ exportData: data, report: report([barAt('a', 'Has a bar', 0, 1)]) });
  const rows = rowNodes(ctx);
  check('epics stay off the timeline', rows.map((row) => row.textContent), ['Has a bar', 'Has no bar']);
  check('report_filter_should_leave_epics_out: the Timeline label list holds no label only an epic holds',
    ctx.nodes['tlp-f-labels'].children.map((row) => row.children[0].value), ['ship']);
  check('pale_with_bar: a list row for a task with a bar is pale', rows[0].classes.has('tlp-row-pale'), true);
  check('not_pale_without_dates: a list row for a task with no bar is not pale', rows[1].classes.has('tlp-row-pale'), false);
  check('rows_not_draggable: every list row is not draggable', rows.map((row) => row.draggable), [false, false]);

  const barless = await startPage({ exportData: data, report: report([]) });
  check('not_pale_without_dates: no bars at all pales nothing', rowNodes(barless).map((row) => row.classes.has('tlp-row-pale')), [false, false]);
};

const filterTests = async () => {
  const cards = [
    { id: 'a', column_id: 'todo', color_id: 'red', labels: ['urgent', 'bug'], due_at: dueIn(0, 18), owner: { holder: { kind: 'human', id: 'u1' } } },
    { id: 'b', column_id: 'doing', color_id: null, labels: ['bug'], due_at: dueIn(1), owner: { holder: { kind: 'agent', name: 'bot', token_id: 't1' } } },
    { id: 'c', column_id: 'todo', color_id: 'blue', labels: [], due_at: dueIn(-3), due_done: true, owner: null },
    { id: 'd', column_id: 'doing', color_id: 'red', due_at: null },
    { id: 'e', column_id: 'done', color_id: 'blue', labels: ['urgent'], due_at: dueIn(60) },
    { id: 'f', column_id: 'doing', color_id: 'red', labels: [], due_at: dueIn(0, 9), owner: { holder: { kind: 'human', id: 'u2' } } },
    { id: 'g', column_id: 'done', color_id: 'blue', labels: [], due_at: dueIn(40) },
  ].map((card) => ({ name: `Card ${card.id}`, ...card }));
  const ctx = await startPage({
    exportData: {
      columns: [{ id: 'todo', name: 'To do' }, { id: 'doing', name: 'Doing' }, { id: 'done', name: 'Done' }],
      users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bo' }],
      tasks: cards,
    },
    report: report(['a', 'b', 'c', 'x'].map((id, index) => barAt(id, `Bar ${id}`, 2 * index, 2 * index + 1))),
  });
  const labelBoxes = () => ctx.nodes['tlp-f-labels'].children.map((row) => row.children[0]);
  const choose = (change = {}) => {
    const values = { column: '', user: '', color: '', due: 'all', labels: [], ...change };
    ctx.nodes['tlp-f-column'].value = values.column;
    ctx.nodes['tlp-f-user'].value = values.user;
    ctx.nodes['tlp-f-color'].value = values.color;
    ctx.nodes['tlp-f-due'].value = values.due;
    labelBoxes().forEach((box) => { box.checked = values.labels.includes(box.value); });
    ctx.fire('tlp-filter-panel', 'change');
  };
  const kept = (change) => {
    choose(change);
    return listedIds(ctx);
  };
  check('the filter labels list every label the cards hold', labelBoxes().map((box) => box.value), ['bug', 'urgent']);
  check('no choice keeps every card', kept(), ['a', 'b', 'c', 'd', 'e', 'f', 'g']);
  check('a column keeps its cards', kept({ column: 'doing' }), ['b', 'd', 'f']);
  check('a human owner keeps that member', kept({ user: 'u:u1' }), ['a']);
  check('an agent owner keeps that agent', kept({ user: 'a:bot' }), ['b']);
  check('a human id never matches an agent name', kept({ user: 'u:bot' }), []);
  check('unassigned keeps the cards with no owner', kept({ user: 'unassigned' }), ['c', 'd', 'e', 'g']);
  check('a color keeps its cards', kept({ color: 'red' }), ['a', 'd', 'f']);
  check('no color keeps the uncolored', kept({ color: 'none' }), ['b']);
  check('no due date keeps the undated', kept({ due: 'none' }), ['d']);
  check('a range hides the undated', kept({ due: '90' }), ['a', 'b', 'e', 'f', 'g']);
  check('overdue keeps an unfinished card past its time', kept({ due: 'overdue' }), ['f']);
  check('due today keeps today by its date', kept({ due: 'today' }), ['a', 'f']);
  check('due tomorrow keeps tomorrow', kept({ due: 'tomorrow' }), ['b']);
  check('due in 7 days keeps today through the seventh', kept({ due: '7' }), ['a', 'b', 'f']);
  check('this month keeps the current month', kept({ due: 'this-month' }), ['a', 'b', 'c', 'f']);
  check('this year keeps the current year', kept({ due: 'this-year' }), ['a', 'b', 'c', 'f', 'g']);
  check('labels keep a card holding every chosen label', kept({ labels: ['urgent', 'bug'] }), ['a']);
  check('one label keeps every card holding it', kept({ labels: ['bug'] }), ['a', 'b']);
  check('every choice must pass together', kept({ column: 'doing', color: 'red', due: 'today' }), ['f']);

  choose({ due: 'overdue' });
  check('overdue skips a card marked done', listedIds(ctx).includes('c'), false);

  choose();
  check('no filter keeps every bar', barIds(ctx), ['a', 'b', 'c', 'x']);
  check('no filter reads as every task', statusOf(ctx), '4 tasks on the timeline.');
  choose({ column: 'todo' });
  check('a filter narrows the Tasks list', listedIds(ctx), ['a', 'c']);
  check('a filter narrows the bars', barIds(ctx), ['a', 'c']);
  check('two bars read as tasks', statusOf(ctx), '2 tasks on the timeline.');
  choose({ user: 'a:bot' });
  check('one bar reads as one task', statusOf(ctx), '1 task on the timeline.');
  choose({ column: 'nowhere' });
  check('a filter that hides every bar says so', [barIds(ctx), statusOf(ctx)], [[], 'No tasks match the filter.']);

  const setChoice = {
    column: { column: 'todo' },
    user: { user: 'unassigned' },
    color: { color: 'red' },
    due: { due: 'overdue' },
    labels: { labels: ['urgent'] },
  };
  const resetLink = () => ctx.fire('tlp-filter-reset', 'click', { preventDefault: () => {} });
  choose();
  check('with no choice the funnel stays plain', lit(ctx), false);
  check('with no choice Reset filter stays hidden', ctx.nodes['tlp-filter-reset'].hidden, true);
  Object.entries(setChoice).forEach(([key, change]) => {
    resetLink();
    choose(change);
    check(`a ${key} choice lights the funnel`, lit(ctx), true);
    check(`a ${key} choice shows Reset filter`, ctx.nodes['tlp-filter-reset'].hidden, false);
  });
  choose(Object.assign({}, ...Object.values(setChoice)));
  resetLink();
  check('Reset filter clears the column', ctx.nodes['tlp-f-column'].value, '');
  check('Reset filter clears the user', ctx.nodes['tlp-f-user'].value, '');
  check('Reset filter clears the color', ctx.nodes['tlp-f-color'].value, '');
  check('Reset filter clears the due date', ctx.nodes['tlp-f-due'].value, 'all');
  check('Reset filter clears the labels', labelBoxes().map((box) => box.checked), [false, false]);
  check('Reset filter puts the funnel out', lit(ctx), false);
  check('Reset filter hides itself', ctx.nodes['tlp-filter-reset'].hidden, true);
  check('Reset filter brings every card back', [listedIds(ctx).length, barIds(ctx)], [7, ['a', 'b', 'c', 'x']]);

  check('the filter panel starts closed', ctx.nodes['tlp-filter-panel'].hidden, true);
  ctx.fire('tlp-filter-btn', 'click');
  check('the funnel opens the filter panel', [ctx.nodes['tlp-filter-panel'].hidden, ctx.nodes['tlp-filter-btn']['aria-expanded']], [false, 'true']);
  ctx.fire('tlp-filter-btn', 'click');
  check('the funnel closes the filter panel', [ctx.nodes['tlp-filter-panel'].hidden, ctx.nodes['tlp-filter-btn']['aria-expanded']], [true, 'false']);
};

const bookmarkTests = async () => {
  const ctx = await startPage({
    exportData: { columns: [{ id: 'todo', name: 'To do' }], tasks: [] },
    report: report([]),
    bookmarks: [
      { id: 'x1', own: false, report: 'burndown', name: 'Elsewhere', filters: {} },
      { id: 'm1', own: true, report: 'timeline', name: 'Mine', filters: { column: 'doing', color: 'red', labels: ['bug', 7] } },
      { id: 's1', own: false, report: 'timeline', name: 'Shared', filters: { due: 'overdue' } },
    ],
  });
  const { nodes, calls, toasts, failing, store, fire } = ctx;
  const rows = () => nodes['tlp-bookmarks-list'].children;
  const buttonsOf = (row) => row.children;
  const shown = () => rows().map((row) => buttonsOf(row)[0].textContent);
  const boxes = [{ value: 'urgent', checked: false }, { value: 'bug', checked: false }];
  nodes['tlp-f-labels'].children = boxes.map((box) => ({ children: [box] }));
  const template = require('fs').readFileSync(require('path').join(require('path').dirname(process.argv[2]), '..', 'templates', 'timeline.html'), 'utf8');
  check('the page template starts the Bookmarks body hidden', /<div id="tlp-bookmarks-body" hidden>/.test(template), true);

  check('the drawer lists only timeline bookmarks', shown(), ['Mine', 'Shared']);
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
  check('applying lights the funnel', lit(ctx), true);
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
  check('saving reloads the list', shown(), ['Mine', 'Shared', 'Soon']);

  nodes['tlp-bookmark-name'].value = 'Entered';
  fire('tlp-bookmark-name', 'keydown', { key: 'Enter', preventDefault: () => {} });
  await tick();
  check('Enter in the name field saves too', store.map((entry) => entry.name).includes('Entered'), true);

  buttonsOf(rows()[0])[1].listeners.click();
  await tick();
  check('deleting calls the bookmark route', calls.find((call) => call.method === 'DELETE').url, '/api/boards/b1/report-bookmarks/m1');
  check('deleting drops the row', shown(), ['Shared', 'Soon', 'Entered']);
  check('deleting leaves the other reports alone', store.some((entry) => entry.id === 'x1'), true);
  check('no call raised a toast', toasts, []);

  const listed = shown();
  failing.add('GET');
  nodes['tlp-bookmark-name'].value = 'Unseen';
  fire('tlp-bookmark-save', 'click');
  await tick();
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

const dragTests = async () => {
  const ctx = await startPage({
    exportData: { columns: [], tasks: [] },
    report: report([barAt('a', 'a', 0, 3), barAt('s', 's', 10, 10)]),
    writes: true,
  });
  const patch = async (action) => {
    ctx.patches.length = 0;
    await action();
    await tick();
    return ctx.patches.map((entry) => [entry.url, entry.method, entry.body.timeline_start, entry.body.timeline_end]);
  };
  const dragged = (id, edge, days) => patch(async () => {
    const bar = barNamed(ctx, id);
    const handle = edge === 'move' ? null : bar.children.find((child) => child.dataset.edge === edge);
    const target = { closest: (selector) => ({ '.tlp-bar': bar, '.tlp-handle': handle })[selector] || null };
    ctx.fire('tlp-canvas', 'pointerdown', { target, button: 0, clientX: 100, pointerId: 1 });
    ctx.fire('tlp-canvas', 'pointermove', { clientX: 100 + days * DAY_PX });
    ctx.fire('tlp-canvas', 'pointerup', {});
  });
  const keyed = (id, key, extra = {}) => patch(async () => {
    const bar = barNamed(ctx, id);
    ctx.fire('tlp-canvas', 'keydown', { target: { closest: () => bar }, key, shiftKey: false, altKey: false, preventDefault: () => {}, ...extra });
  });
  const saved = (id, start, end) => [[`/api/tasks/${id}`, 'PATCH', isoAt(start), isoAt(end)]];

  check('a writable timeline draws a handle at each edge',
    barNamed(ctx, 'a').children.slice(1).map((handle) => handle.dataset.edge), ['start', 'end']);
  check('a move shifts both ends', await dragged('a', 'move', 2), saved('a', 2, 5));
  check('an end resize moves the end', await dragged('a', 'end', 2), saved('a', 0, 5));
  check('a start resize moves the start', await dragged('a', 'start', -2), saved('a', -2, 3));
  check('the end stops at the start', await dragged('a', 'end', -9), saved('a', 0, 0));
  check('the start stops at the end', await dragged('a', 'start', 9), saved('a', 3, 3));
  check('a drag of no days saves nothing', await dragged('a', 'move', 0), []);
  check('an arrow key moves the bar one day', await keyed('a', 'ArrowRight'), saved('a', 1, 4));
  check('shift and an arrow key resizes the end', await keyed('a', 'ArrowLeft', { shiftKey: true }), saved('a', 0, 2));
  check('shift, alt and an arrow key resizes the start', await keyed('a', 'ArrowRight', { shiftKey: true, altKey: true }), saved('a', 1, 3));
  check('a one day bar keeps its end from passing its start', await keyed('s', 'ArrowLeft', { shiftKey: true }), saved('s', 10, 10));
  check('a one day bar keeps its start from passing its end', await keyed('s', 'ArrowRight', { shiftKey: true, altKey: true }), saved('s', 10, 10));
  check('a saved drag raises no toast', ctx.toasts, []);

  ctx.failing.add('PATCH');
  await dragged('a', 'move', 1);
  check('a refused save says so', ctx.toasts, ['Could not save the timeline.']);
};

const centreTests = async () => {
  const ctx = await startPage({
    exportData: { columns: [{ id: 'todo', name: 'To do' }], tasks: [{ id: 'a', name: 'Has a bar', column_id: 'todo' }] },
    report: report([barAt('a', 'Has a bar', 0, 1, { column: 'To do' })]),
  });
  const { nodes, fire } = ctx;
  const scroll = nodes['tlp-scroll'];
  const menu = nodes['tlp-centre-menu'];
  const input = nodes['tlp-centre-date'];
  const pickDate = (iso) => {
    input.value = iso;
    fire('tlp-centre-date', 'change');
  };
  check('the load reports no error', statusOf(ctx), '1 task on the timeline.');
  check('the first load centres on today', centreOffset(ctx), 0);
  check('the first load pads both ends by the margin', widthOf(ctx), (FRAME_DAYS + 2 * START_PAD_DAYS) * DAY_PX);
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

  const before = widthOf(ctx);
  pickDate('');
  check('an empty date moves nothing', [widthOf(ctx), centreOffset(ctx), menu.hidden], [before, 0, false]);
  pickDate(isoAt(MAX_PICK_DAYS + 1));
  check('a date past the pick limit moves nothing', [widthOf(ctx), centreOffset(ctx), menu.hidden], [before, 0, false]);
  pickDate('0002-01-01');
  check('a year far in the past moves nothing', [widthOf(ctx), centreOffset(ctx), menu.hidden], [before, 0, false]);
  pickDate(isoAt(0));
  check('a day inside the frame grows nothing', [widthOf(ctx), centreOffset(ctx)], [before, 0]);

  fire('tlp-centre', 'click');
  fire('tlp-centre-select', 'click');
  pickDate(isoAt(200));
  check('a date past the frame is centred', centreOffset(ctx), 200);
  check('a date past the frame adds days to the end', widthOf(ctx), (FRAME_DAYS + START_PAD_DAYS + 200 + START_PAD_DAYS) * DAY_PX);
  check('choosing a date closes the menu', menu.hidden, true);
  check('choosing a date empties the input', [input.value, input.hidden], ['', true]);

  fire('tlp-centre', 'click');
  fire('tlp-centre-select', 'click');
  pickDate(isoAt(-300));
  check('a date before the frame is centred', centreOffset(ctx), -300);
  check('a date before the frame adds days to the start', widthOf(ctx),
    (FRAME_DAYS + 300 + START_PAD_DAYS + 200 + START_PAD_DAYS) * DAY_PX);

  fire('tlp-centre', 'click');
  fire('tlp-centre-today', 'click');
  check('Today centres on today', centreOffset(ctx), 0);
  check('Today closes the menu', menu.hidden, true);
  check('a pad never shrinks', widthOf(ctx), (FRAME_DAYS + 300 + START_PAD_DAYS + 200 + START_PAD_DAYS) * DAY_PX);

  fire('tlp-centre', 'click');
  fire('tlp-centre-menu', 'keydown', { key: 'Enter' });
  check('another key leaves the menu open', menu.hidden, false);
  fire('tlp-centre-menu', 'keydown', { key: 'Escape' });
  check('Escape closes the menu', menu.hidden, true);
  check('Escape returns focus to the Centre control', nodes['tlp-centre'].focused, true);

  fire('tlp-centre', 'click');
  ctx.documentListeners.click({ target: { closest: () => ({}) } });
  check('a click inside the menu area keeps it open', menu.hidden, false);
  ctx.documentListeners.click({ target: { closest: () => null } });
  check('a click outside closes the menu', menu.hidden, true);

  const settled = widthOf(ctx);
  scroll.scrollLeft = (settled - scroll.clientWidth) / 2;
  fire('tlp-scroll', 'scroll');
  check('scrolling mid ruler grows nothing', widthOf(ctx), settled);

  scroll.scrollLeft = 0;
  const leftCentre = centreOffset(ctx);
  fire('tlp-scroll', 'scroll');
  check('reaching the left edge adds days to the start', widthOf(ctx), settled + EDGE_DAYS * DAY_PX);
  check('growing the start keeps the centre day', centreOffset(ctx), leftCentre);
  check('growing the start shifts the scroll by the added days', scroll.scrollLeft, EDGE_DAYS * DAY_PX);

  scroll.scrollLeft = 1;
  const afterLeft = widthOf(ctx);
  fire('tlp-scroll', 'scroll');
  check('a part day at the edge rounds the growth up', widthOf(ctx), afterLeft + EDGE_DAYS * DAY_PX);

  scroll.scrollLeft = widthOf(ctx) - scroll.clientWidth;
  const rightCentre = centreOffset(ctx);
  const grownWidth = widthOf(ctx);
  fire('tlp-scroll', 'scroll');
  check('reaching the right edge adds days to the end', widthOf(ctx), grownWidth + (EDGE_DAYS + 1) * DAY_PX);
  check('growing the end keeps the centre day', centreOffset(ctx), rightCentre);

  const zoomCentre = centreOffset(ctx);
  const zoomTo = (value) => {
    fire('tlp-zoom', 'input', { target: { value } });
    return dayCellWidth(ctx);
  };
  check('zoom keeps a value between', zoomTo('55'), 55);
  check('zooming keeps the centre day', centreOffset(ctx), zoomCentre);
  check('zoom falls back on junk', zoomTo('x'), DAY_PX);
  check('zoom stops at 80', zoomTo('200'), MAX_ZOOM_PX);
  check('zoom stops at 30', zoomTo('10'), DAY_PX);
};

const exposeTests = async () => {
  const ctx = await startPage({ exportData: { columns: [], tasks: [] }, report: report([]) });
  check('TimelinePage_should_expose_only_init', Object.keys(ctx.page), ['init']);
};

exposeTests()
  .then(rulerTests)
  .then(listTests)
  .then(filterTests)
  .then(bookmarkTests)
  .then(dragTests)
  .then(centreTests)
  .then(finish, (error) => { throw error; });

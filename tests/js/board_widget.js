const src = require('fs').readFileSync(process.argv[2], 'utf8');
const start = src.indexOf('  const DashboardBoardWidget = (() => {');
const end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('DashboardBoardWidget not found');
let DashboardBoardWidget;

const descendants = (node) => node.children.flatMap((child) => [child, ...descendants(child)]);
const makeNode = (tag) => {
  const node = {
    tag,
    className: '',
    textContent: '',
    value: '',
    checked: false,
    hidden: false,
    disabled: false,
    open: false,
    title: '',
    dataset: {},
    style: {},
    children: [],
    listeners: {},
    attrs: {},
    setAttribute: (name, value) => { node.attrs[name] = value; },
    classList: { add: (name) => { node.className = `${node.className} ${name}`.trim(); } },
    append: (...kids) => { node.children.push(...kids); },
    replaceChildren: (...kids) => { node.children = kids; },
    addEventListener: (type, fn) => { node.listeners[type] = fn; },
    querySelectorAll: () => descendants(node).filter((child) => child.tag === 'input' && child.checked),
    focus: () => {},
  };
  return node;
};
const nodes = {};
const tileBody = makeNode('div');
const tile = {
  dataset: {
    widgetId: 'w1',
    widgetName: 'Sprint',
    widgetRows: '2',
    widgetCols: '3',
    widgetBoard: 'b',
    widgetColumns: 'todo,done',
    widgetSwimlane: 'main',
    widgetDescription: '',
    widgetMember: '',
    widgetColor: '',
    widgetLabel: '',
    widgetDisplay: '{"mode":"board","columns":{}}',
  },
  querySelector: () => tileBody,
};
const calls = [];
let reloads = 0;
const lanes = [
  { id: 'main', name: 'Main', archived: false },
  { id: 'side', name: 'Side', archived: false },
  { id: 'old', name: 'Old', archived: true },
];
const replies = {};
const document = {
  getElementById: (id) => {
    nodes[id] = nodes[id] || makeNode('div');
    return nodes[id];
  },
  createElement: makeNode,
  querySelectorAll: (selector) => (selector.includes('data-widget-kind') ? [tile] : []),
  addEventListener: () => {},
};
const window = { location: { reload: () => { reloads++; } } };
const fetch = (url, options = {}) => {
  calls.push({ url, method: options.method || 'GET', body: options.body });
  return Promise.resolve({
    ok: true,
    status: 200,
    json: () => Promise.resolve(replies[url]),
    text: () => Promise.resolve('{}'),
  });
};
const apiJson = (url) => fetch(url);
eval(src.slice(start, end).replace('const DashboardBoardWidget', 'DashboardBoardWidget'));

const { check, finish } = require('./support/check.js');

const data = {
  board: { id: 'b', main_swimlane_id: 'main' },
  columns: [
    { id: 'todo', name: 'To do', display: { description: 'show', labels: 'show', subtasks: 'show', due_dates: 'overdue' } },
    { id: 'doing', name: 'Doing', display: { description: 'hide', labels: 'hide', subtasks: 'unfinished', due_dates: 'show' } },
    { id: 'done', name: 'Done', display: {} },
  ],
  colors: [
    { id: 'red', bg: '#f00', border: '#a00', is_default: false },
    { id: 'blue', bg: '#00f', border: '#00a', is_default: true },
  ],
  tasks: [
    {
      id: 't3',
      name: 'Third',
      column_id: 'todo',
      swimlane_id: 'main',
      position: 3,
      color_id: 'red',
      member_ids: ['u1'],
      labels: ['bug'],
      description: 'Ship',
      subtasks: [{ name: 's1', done: true }, { name: 's2', done: false }],
      due_at: '2020-01-02T12:00:00Z',
    },
    { id: 't1', name: 'First', column_id: 'todo', swimlane_id: null, position: 1, color_id: 'ghost', member_ids: [], labels: [] },
    { id: 't2', name: 'Second', column_id: 'todo', swimlane_id: 'main', position: 2, color_id: null, member_ids: ['u2'], labels: ['bug', 'ui'] },
    { id: 'o1', name: 'Other lane', column_id: 'todo', swimlane_id: 'side', position: 0, color_id: 'red', member_ids: ['u1'], labels: ['ui'] },
    { id: 'd1', name: 'Done card', column_id: 'done', swimlane_id: 'side', position: 1, color_id: 'red', member_ids: [] },
    { id: 'g1', name: 'Doing card', column_id: 'doing', swimlane_id: 'main', position: 1, color_id: 'red', member_ids: ['u1', 'u2'], labels: ['bug'] },
  ],
  users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bo' }],
};
const ids = (columns) => columns.map((column) => column.id);
const cardIds = (columns) => columns.map((column) => column.cards.map((card) => card.id));
const { widgetColumns, problems, save } = DashboardBoardWidget;

const picked = widgetColumns(data, { column_ids: ['done', 'todo'], swimlane_id: 'main' });
check('widget_shows_chosen_columns_in_order', ids(picked), ['todo', 'done']);
check('widget_shows_chosen_columns_in_order (names)', picked.map((column) => column.name), ['To do', 'Done']);
check('widget_shows_chosen_columns_in_order (a column the board lost)',
  ids(widgetColumns(data, { column_ids: ['gone', 'doing'], swimlane_id: 'main' })), ['doing']);

check('widget_shows_only_the_chosen_swimlane', cardIds(widgetColumns(data, { column_ids: ['todo', 'done'], swimlane_id: 'side' })),
  [['o1'], ['d1']]);
check('widget_shows_only_the_chosen_swimlane (position order and the main lane for no lane)',
  cardIds(widgetColumns(data, { column_ids: ['todo', 'done'], swimlane_id: 'main' })), [['t1', 't2', 't3'], []]);
check('widget_shows_only_the_chosen_swimlane (another lane)',
  cardIds(widgetColumns(data, { column_ids: ['todo'], swimlane_id: 'none' })), [[]]);

const colours = widgetColumns(data, { column_ids: ['todo'], swimlane_id: 'main' })[0].cards;
check('widget_cards_keep_the_board_colours', colours[2].color, { background: '#f00', border: '#a00' });
check('widget_cards_keep_the_board_colours (an unknown colour falls back to the default)',
  colours[0].color, { background: '#00f', border: '#00a' });
check('widget_cards_keep_the_board_colours (no colour falls back to the default)',
  colours[1].color, { background: '#00f', border: '#00a' });
check('widget_cards_keep_the_board_colours (no default colour leaves it plain)',
  widgetColumns({ ...data, colors: [data.colors[0]] }, { column_ids: ['todo'], swimlane_id: 'main' })[0].cards[0].color, null);

const shown = (filter, lane = 'main') => cardIds(widgetColumns(data, { column_ids: ['todo', 'done'], swimlane_id: lane, filter }));
const kept = (filter) => ['main', 'side'].flatMap((lane) => widgetColumns(data,
  { column_ids: ['todo', 'doing', 'done'], swimlane_id: lane, filter })
  .flatMap((column) => column.cards.map((card) => card.id))).sort();

check('edit_tab_filters_by_user (no filter keeps every card)', shown(undefined), [['t1', 't2', 't3'], []]);
check('edit_tab_filters_by_user (empty conditions keep every card)', shown({ member: '', color_id: '', label: '' }),
  [['t1', 't2', 't3'], []]);
check('edit_tab_filters_by_user (a member keeps the cards that hold them)', kept({ member: 'u1' }), ['g1', 'o1', 't3']);
check('edit_tab_filters_by_user (the tile shows only that member)', shown({ member: 'u2' }), [['t2'], []]);
check('edit_tab_filters_by_user (a card with two members shows under each)', kept({ member: 'u2' }), ['g1', 't2']);
check('edit_tab_filters_by_user (a member no card holds keeps none)', shown({ member: 'ghost' }), [[], []]);

check('unassigned_filter_keeps_cards_without_members', kept({ member: 'unassigned' }), ['d1', 't1']);
check('unassigned_filter_keeps_cards_without_members (a card with members is dropped)',
  shown({ member: 'unassigned' }), [['t1'], []]);
check('unassigned_filter_keeps_cards_without_members (in the other lane)',
  shown({ member: 'unassigned' }, 'side'), [[], ['d1']]);
check('unassigned_filter_keeps_cards_without_members (a card with no member list)',
  cardIds(widgetColumns({
    ...data,
    tasks: [
      { id: 'x', name: 'X', column_id: 'todo', swimlane_id: 'main', position: 1 },
      { id: 'y', name: 'Y', column_id: 'todo', swimlane_id: 'main', position: 2, member_ids: ['u1'] },
    ],
  }, { column_ids: ['todo'], swimlane_id: 'main', filter: { member: 'unassigned' } })), [['x']]);

check('edit_tab_filters_by_color_and_label (a color keeps the cards of that color)', shown({ color_id: 'red' }), [['t3'], []]);
check('edit_tab_filters_by_color_and_label (the default color keeps the cards painted with it)',
  shown({ color_id: 'blue' }), [['t1', 't2'], []]);
check('edit_tab_filters_by_color_and_label (a label keeps the cards that carry it)', shown({ label: 'bug' }), [['t2', 't3'], []]);
check('edit_tab_filters_by_color_and_label (a label on one card only)', shown({ label: 'ui' }), [['t2'], []]);
check('edit_tab_filters_by_color_and_label (a label no card carries keeps none)', shown({ label: 'nope' }), [[], []]);
check('edit_tab_filters_by_color_and_label (color and label both hold)', shown({ color_id: 'red', label: 'bug' }), [['t3'], []]);
check('edit_tab_filters_by_color_and_label (color and label must both hold)', shown({ color_id: 'blue', label: 'ui' }), [['t2'], []]);
check('edit_tab_filters_by_color_and_label (user, color and label all hold)',
  shown({ member: 'u2', color_id: 'blue', label: 'bug' }), [['t2'], []]);
check('edit_tab_filters_by_color_and_label (a user that fails drops the card)',
  shown({ member: 'u1', color_id: 'blue', label: 'bug' }), [[], []]);

const DAY = 86400000;
const content = {
  description: 'Write it',
  labels: ['bug', 'ui'],
  subtasks: [
    { name: 'a', done: true },
    { name: 'b', done: false },
    { name: 'c', done: false },
    { name: 'd', done: false },
  ],
};
const dues = { old: '2020-01-02T12:00:00Z', soon: new Date(Date.now() + 3 * DAY).toISOString(), far: '2999-01-01T12:00:00Z' };
const displayColumns = {
  todo: { description: 'show', labels: 'show', subtasks: 'next_2', due_dates: 'overdue' },
  doing: { description: 'hide', labels: 'hide', subtasks: 'unfinished', due_dates: 'show' },
  done: {},
  all: { description: 'show', labels: 'hide', subtasks: 'show', due_dates: 'active_7d' },
  odd: { description: 'maybe', labels: '', subtasks: 'next_6', due_dates: 'whenever' },
};
const rich = {
  board: { id: 'b', main_swimlane_id: 'main' },
  colors: [],
  columns: Object.entries(displayColumns).map(([id, display]) => ({ id, name: id, display })),
  tasks: Object.keys(displayColumns).flatMap((column) => Object.entries(dues).map(([when, due], position) => ({
    ...content,
    id: `${column}-${when}`,
    name: `${column} ${when}`,
    column_id: column,
    swimlane_id: 'main',
    position,
    due_at: due,
  }))),
};
const parts = (card) => ({
  description: card.description,
  labels: card.labels,
  subtasks: card.subtasks.map((subtask) => subtask.name),
  due: card.due,
});
const richShown = (display) => Object.fromEntries(widgetColumns(rich,
  { column_ids: Object.keys(displayColumns), swimlane_id: 'main', display })
  .map((column) => [column.id, column.cards.map(parts)]));
const dayOf = (iso) => new Date(iso).toLocaleDateString('en-US', { month: 'short', day: '2-digit' });
const soon = dayOf(dues.soon);
const unset = { description: '', labels: [], subtasks: [], due: '' };
const week = [{ ...unset, due: 'Jan 02' }, { ...unset, due: soon }, unset];
const onBoard = {
  todo: [
    { description: 'Write it', labels: ['bug', 'ui'], subtasks: ['b', 'c'], due: 'Jan 02' },
    { description: 'Write it', labels: ['bug', 'ui'], subtasks: ['b', 'c'], due: '' },
    { description: 'Write it', labels: ['bug', 'ui'], subtasks: ['b', 'c'], due: '' },
  ],
  doing: [
    { description: '', labels: [], subtasks: ['b', 'c', 'd'], due: 'Jan 02' },
    { description: '', labels: [], subtasks: ['b', 'c', 'd'], due: soon },
    { description: '', labels: [], subtasks: ['b', 'c', 'd'], due: 'Jan 01' },
  ],
  done: week,
  all: week.map((card) => ({ ...card, description: 'Write it', subtasks: ['a', 'b', 'c', 'd'] })),
  odd: week,
};

check('task_display_follows_the_board_by_default (no display follows the board)', richShown(undefined), onBoard);
check('task_display_follows_the_board_by_default (the board mode follows the board)',
  richShown({ mode: 'board', columns: {} }), onBoard);
check('task_display_follows_the_board_by_default (the board mode ignores a stray custom choice)',
  richShown({ mode: 'board', columns: { todo: displayColumns.doing } }), onBoard);
check('task_display_follows_the_board_by_default (custom mode with no choice follows the board)',
  richShown({ mode: 'custom', columns: {} }), onBoard);

const customTodo = { description: 'hide', labels: 'hide', subtasks: 'show', due_dates: 'show' };
const everything = [
  { description: '', labels: [], subtasks: ['a', 'b', 'c', 'd'], due: 'Jan 02' },
  { description: '', labels: [], subtasks: ['a', 'b', 'c', 'd'], due: soon },
  { description: '', labels: [], subtasks: ['a', 'b', 'c', 'd'], due: 'Jan 01' },
];
const custom = richShown({ mode: 'custom', columns: { todo: customTodo } });
check('custom_display_changes_only_that_column (the chosen column follows the choice)', custom.todo, everything);
check('custom_display_changes_only_that_column (the other columns keep the board settings)',
  { ...custom, todo: null }, { ...onBoard, todo: null });
check('custom_display_changes_only_that_column (a choice for one column reaches no other)',
  richShown({ mode: 'custom', columns: { done: customTodo } }), { ...onBoard, done: everything });
check('custom_display_changes_only_that_column (two columns take their own choices)',
  richShown({ mode: 'custom', columns: { todo: customTodo, doing: displayColumns.todo } }),
  { ...onBoard, todo: everything, doing: onBoard.todo });
check('custom_display_changes_only_that_column (a choice the board does not offer reads as unset)',
  richShown({ mode: 'custom', columns: { todo: { description: 'show' } } }).todo[0],
  { description: 'Write it', labels: [], subtasks: [], due: 'Jan 02' });

const COLUMN = { field: 'column', message: 'You must select at least one column' };
const SWIMLANE = { field: 'swimlane', message: 'You must select a swimlane' };
const body = { board_id: 'b', column_ids: ['todo'], swimlane_id: 'main', name: 'Sprint', rows: 2, cols: 3 };
const attempt = (pick) => {
  const sent = [];
  const found = save(pick, (request) => sent.push(request));
  return { found, sent };
};
check('widget_needs_a_column_and_a_swimlane (no column)', problems({ ...body, column_ids: [] }), [COLUMN]);
check('widget_needs_a_column_and_a_swimlane (no swimlane)', problems({ ...body, swimlane_id: '' }), [SWIMLANE]);
check('widget_needs_a_column_and_a_swimlane (neither)', problems({ ...body, column_ids: [], swimlane_id: '' }), [COLUMN, SWIMLANE]);
check('widget_needs_a_column_and_a_swimlane (both given)', problems(body), []);
check('widget_needs_a_column_and_a_swimlane (nothing is saved without a column)',
  attempt({ ...body, column_ids: [] }), { found: [COLUMN], sent: [] });
check('widget_needs_a_column_and_a_swimlane (nothing is saved without a swimlane)',
  attempt({ ...body, swimlane_id: '' }), { found: [SWIMLANE], sent: [] });
check('widget_needs_a_column_and_a_swimlane (nothing is saved with neither)',
  attempt({ ...body, column_ids: [], swimlane_id: '' }), { found: [COLUMN, SWIMLANE], sent: [] });
check('widget_needs_a_column_and_a_swimlane (a full pick saves one board widget)', attempt(body), {
  found: [],
  sent: [{
    kind: 'board',
    name: 'Sprint',
    rows: 2,
    cols: 3,
    board_id: 'b',
    column_ids: ['todo'],
    swimlane_id: 'main',
  }],
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const node = (id) => document.getElementById(id);
const hit = (map) => ({ target: { closest: (selector) => map[selector] || null } });
const texts = (parent) => parent.children.map((child) => child.textContent);

(async () => {
  node('dashboard-page').dataset.dashboardId = 'd 1';
  replies['/api/boards'] = [{ id: 'b', name: 'Work' }];
  replies['/api/boards/b/export-data'] = { ...data, swimlanes: lanes };
  replies['/api/boards/b/colors'] = data.colors;
  replies['/api/boards/b/labels'] = ['bug', 'ui', 'zeta'];
  DashboardBoardWidget.init();
  await settle();
  const strip = tileBody.children[0];
  check('widget_shows_chosen_columns_in_order (the tile draws the columns)',
    strip.children.map((column) => column.children[0].textContent), ['To do', 'Done']);
  check('widget_shows_only_the_chosen_swimlane (the tile draws the cards)',
    strip.children.map((column) => texts(column.children[1])), [['First', 'Second', 'Third'], []]);
  check('widget_cards_keep_the_board_colours (the tile paints the chips)',
    strip.children[0].children[1].children.map((chip) => chip.style.background), ['#00f', '#00f', '#f00']);
  check('task_display_follows_the_board_by_default (the tile draws what the column shows)',
    strip.children[0].children[1].children.map((chip) => texts(chip)),
    [[], ['bug, ui'], ['Ship', 'bug', 's1', 's2', 'Jan 02']]);
  check('task_display_follows_the_board_by_default (the tile marks a finished subtask)',
    strip.children[0].children[1].children[2].children.map((extra) => extra.className),
    ['dbw-card-extra dbw-card-description', 'dbw-card-extra', 'dbw-card-extra dbw-subtask-done', 'dbw-card-extra', 'dbw-card-extra']);

  calls.length = 0;
  node('widget-type-dialog').listeners.click(hit({ '[data-widget-kind="board"]': {} }));
  await settle();
  check('the Board widget closes the type dialog and opens its own',
    [node('widget-type-dialog').hidden, node('board-widget-dialog').hidden, node('bw-title').textContent],
    [true, false, 'Add board widget']);
  check('the Board select lists the boards', node('bw-board').children.map((option) => option.textContent), ['Select board', 'Work']);
  node('bw-board').value = 'b';
  node('bw-board').listeners.change({ target: node('bw-board') });
  await settle();
  check('picking a board fills its columns', node('bw-columns').children.map((label) => label.children[1].textContent),
    ['To do', 'Doing', 'Done']);
  check('picking a board fills its unarchived swimlanes', node('bw-swimlane').children.map((option) => option.textContent),
    ['Select swimlane', 'Main', 'Side']);

  calls.length = 0;
  node('bw-name').value = 'Mine';
  const event = { preventDefault: () => {} };
  node('bw-form').listeners.submit(event);
  await settle();
  check('widget_needs_a_column_and_a_swimlane (the form saves nothing and shows both errors)',
    [
      calls.length,
      node('bw-column-error').textContent,
      node('bw-column-error').hidden,
      node('bw-swimlane-error').textContent,
      node('bw-swimlane-error').hidden,
    ],
    [0, 'You must select at least one column', false, 'You must select a swimlane', false]);
  node('bw-columns').children[2].children[0].checked = true;
  node('bw-swimlane').value = 'side';
  node('bw-rows').value = '1';
  node('bw-cols').value = '4';
  node('bw-form').listeners.submit(event);
  await settle();
  check('a valid form posts one board widget and reloads', [calls, reloads], [[{
    url: '/api/dashboards/d%201/widgets',
    method: 'POST',
    body: JSON.stringify({
      kind: 'board',
      name: 'Mine',
      rows: 1,
      cols: 4,
      board_id: 'b',
      column_ids: ['done'],
      swimlane_id: 'side',
    }),
  }], 1]);

  calls.length = 0;
  Object.assign(tile.dataset, {
    widgetDescription: 'Sprint cards',
    widgetMember: 'u1',
    widgetColor: 'red',
    widgetLabel: 'bug',
    widgetDisplay: JSON.stringify({
      mode: 'custom',
      columns: { todo: { description: 'show', labels: 'hide', subtasks: 'next_3', due_dates: 'overdue' } },
    }),
  });
  const menu = { open: true };
  const item = {
    dataset: { dashAct: 'edit-board-widget' },
    closest: (selector) => ({ '.dashboard-tile-menu': menu, '[data-widget-id]': tile })[selector],
  };
  node('dashboard-grid').listeners.click(hit({ '.dashboard-tile-menu [data-dash-act]': item }));
  await settle();
  check('Edit opens the dialog on the widget without the board picker',
    [menu.open, node('bw-title').textContent, node('bw-pick').hidden, node('bw-name').value, node('bw-description').value,
      node('bw-rows').value, node('bw-cols').value],
    [false, 'Edit board widget', true, 'Sprint', 'Sprint cards', '2', '3']);
  check('Edit shows the description field and the Filter and Task display tabs',
    [node('bw-description-field').hidden, node('bw-tab-filter').hidden, node('bw-tab-display').hidden], [false, false, false]);
  const tabs = ['general', 'swimlanes', 'columns', 'filter', 'display'];
  const panelsHidden = () => tabs.map((name) => node(`bw-panel-${name}`).hidden);
  check('the dialog has General, Swimlanes, Columns, Filter and Task display tabs (General shows first)',
    panelsHidden(), [false, true, true, true, true]);
  const tabNames = [];
  ['swimlanes', 'columns', 'filter', 'display', 'general'].forEach((name) => {
    node('bw-tabs').listeners.click(hit({ '[data-bw-tab]': { dataset: { bwTab: name } } }));
    tabNames.push([name, panelsHidden(), node(`bw-tab-${name}`).attrs['aria-selected']]);
  });
  check('the dialog has General, Swimlanes, Columns, Filter and Task display tabs (each tab shows its own panel)', tabNames, [
    ['swimlanes', [true, false, true, true, true], 'true'],
    ['columns', [true, true, false, true, true], 'true'],
    ['filter', [true, true, true, false, true], 'true'],
    ['display', [true, true, true, true, false], 'true'],
    ['general', [false, true, true, true, true], 'true'],
  ]);
  check('the dialog has General, Swimlanes, Columns, Filter and Task display tabs (the other tabs are not selected)',
    ['swimlanes', 'columns', 'filter', 'display'].map((name) => node(`bw-tab-${name}`).attrs['aria-selected']),
    ['false', 'false', 'false', 'false']);
  check('Edit checks the widget columns and picks its swimlane',
    [node('bw-columns').children.map((label) => label.children[0].checked), node('bw-swimlane').value],
    [[true, false, true], 'main']);
  check('Edit fills the Filter tab from the board and picks the saved conditions', [
    node('bw-filter-member').children.map((option) => option.textContent),
    node('bw-filter-color').children.map((option) => option.value),
    node('bw-filter-label').children.map((option) => option.textContent),
    [node('bw-filter-member').value, node('bw-filter-color').value, node('bw-filter-label').value],
  ], [
    ['All users', 'Unassigned', 'ann', 'bo'],
    ['', 'red', 'blue'],
    ['All labels', 'bug', 'ui', 'zeta'],
    ['u1', 'red', 'bug'],
  ]);
  const rowChoices = () => node('bw-display-rows').children.map((row) => row.children.slice(1).map((label) => label.children[1].value));
  check('Edit fills the Task display tab with the widget choice, then the board settings for the other columns', [
    node('bw-display-mode').value,
    node('bw-display-rows').hidden,
    node('bw-display-rows').children.map((row) => row.children[0].textContent),
    node('bw-display-rows').children.map((row) => row.hidden),
    rowChoices(),
  ], [
    'custom',
    false,
    ['To do', 'Doing', 'Done'],
    [false, true, false],
    [['show', 'hide', 'next_3', 'overdue'], ['hide', 'hide', 'unfinished', 'show'], ['hide', 'hide', 'hide', 'active_7d']],
  ]);
  check('Edit offers description and labels as show or hide, and the subtasks and due dates the column dialog offers', [
    node('bw-display-rows').children[0].children.slice(1).map((label) => label.children[0].textContent),
    node('bw-display-rows').children[0].children.slice(1).map((label) => label.children[1].children.map((option) => option.value)),
  ], [
    ['Description', 'Labels', 'Subtasks', 'Due dates'],
    [
      ['show', 'hide'],
      ['show', 'hide'],
      ['hide', 'next_1', 'next_2', 'next_3', 'next_4', 'next_5', 'unfinished', 'show'],
      ['overdue', 'active_7d', 'show'],
    ],
  ]);
  node('bw-columns').children[1].children[0].checked = true;
  node('bw-columns').listeners.change();
  check('Task display shows a row for each picked column',
    node('bw-display-rows').children.map((row) => row.hidden), [false, false, false]);
  node('bw-columns').children[1].children[0].checked = false;
  node('bw-columns').listeners.change();
  node('bw-display-mode').value = 'board';
  node('bw-display-mode').listeners.change();
  check('Task display hides the rows for the board mode', node('bw-display-rows').hidden, true);
  node('bw-display-mode').value = 'custom';
  node('bw-display-mode').listeners.change();
  check('Task display shows the rows for the custom mode', node('bw-display-rows').hidden, false);
  node('bw-display-rows').children[2].children[1].children[1].value = 'show';
  node('bw-form').listeners.submit(event);
  await settle();
  check('Edit saves the name, description, size, columns, swimlane, filter and display in one patch', [calls, reloads], [[{
    url: '/api/dashboards/d%201/widgets/w1',
    method: 'PATCH',
    body: JSON.stringify({
      name: 'Sprint',
      description: 'Sprint cards',
      rows: 2,
      cols: 3,
      column_ids: ['todo', 'done'],
      swimlane_id: 'main',
      filter: { member: 'u1', color_id: 'red', label: 'bug' },
      display: {
        mode: 'custom',
        columns: {
          todo: { description: 'show', labels: 'hide', subtasks: 'next_3', due_dates: 'overdue' },
          done: { description: 'show', labels: 'hide', subtasks: 'hide', due_dates: 'active_7d' },
        },
      },
    }),
  }], 2]);

  calls.length = 0;
  node('bw-columns').children.forEach((label) => { label.children[0].checked = false; });
  node('bw-form').listeners.submit(event);
  await settle();
  check('Edit saves nothing without a column and shows the Columns tab',
    [calls.length, node('bw-column-error').textContent, node('bw-panel-columns').hidden, node('bw-panel-general').hidden],
    [0, 'You must select at least one column', false, true]);

  node('bw-columns').children[1].children[0].checked = true;
  node('bw-swimlane').value = '';
  node('bw-filter-member').value = '';
  node('bw-filter-color').value = '';
  node('bw-filter-label').value = '';
  node('bw-form').listeners.submit(event);
  await settle();
  check('Edit saves nothing without a swimlane and shows the Swimlanes tab',
    [calls.length, node('bw-swimlane-error').textContent, node('bw-panel-swimlanes').hidden],
    [0, 'You must select a swimlane', false]);
  node('bw-swimlane').value = 'side';
  node('bw-form').listeners.submit(event);
  await settle();
  check('Edit clears a filter whose select went back to All, and sends the display of the picked columns only',
    JSON.parse(calls[0].body),
    {
      name: 'Sprint',
      description: 'Sprint cards',
      rows: 2,
      cols: 3,
      column_ids: ['doing'],
      swimlane_id: 'side',
      filter: { member: null, color_id: null, label: null },
      display: {
        mode: 'custom',
        columns: { doing: { description: 'hide', labels: 'hide', subtasks: 'unfinished', due_dates: 'show' } },
      },
    });

  calls.length = 0;
  node('bw-display-mode').value = 'board';
  node('bw-form').listeners.submit(event);
  await settle();
  check('Edit sends the board mode with no column choice', JSON.parse(calls[0].body).display, { mode: 'board', columns: {} });

  tile.dataset.widgetSwimlane = 'old';
  node('dashboard-grid').listeners.click(hit({ '.dashboard-tile-menu [data-dash-act]': item }));
  await settle();
  check('Edit keeps the widget swimlane in the list when it is archived',
    [node('bw-swimlane').children.map((option) => option.textContent), node('bw-swimlane').value],
    [['Select swimlane', 'Main', 'Side', 'Old'], 'old']);
  tile.dataset.widgetSwimlane = 'main';

  node('widget-type-dialog').listeners.click(hit({ '[data-widget-kind="board"]': {} }));
  await settle();
  check('the Add dialog hides the description, the Filter and Task display tabs and shows the board picker',
    [
      node('bw-title').textContent,
      node('bw-pick').hidden,
      node('bw-description-field').hidden,
      node('bw-tab-filter').hidden,
      node('bw-tab-display').hidden,
    ],
    ['Add board widget', false, true, true, true]);
  finish();
})();

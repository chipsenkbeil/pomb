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
  columns: [{ id: 'todo', name: 'To do' }, { id: 'doing', name: 'Doing' }, { id: 'done', name: 'Done' }],
  colors: [
    { id: 'red', bg: '#f00', border: '#a00', is_default: false },
    { id: 'blue', bg: '#00f', border: '#00a', is_default: true },
  ],
  tasks: [
    { id: 't3', name: 'Third', column_id: 'todo', swimlane_id: 'main', position: 3, color_id: 'red' },
    { id: 't1', name: 'First', column_id: 'todo', swimlane_id: null, position: 1, color_id: 'ghost' },
    { id: 't2', name: 'Second', column_id: 'todo', swimlane_id: 'main', position: 2, color_id: null },
    { id: 'o1', name: 'Other lane', column_id: 'todo', swimlane_id: 'side', position: 0, color_id: 'red' },
    { id: 'd1', name: 'Done card', column_id: 'done', swimlane_id: 'side', position: 1, color_id: 'red' },
    { id: 'g1', name: 'Doing card', column_id: 'doing', swimlane_id: 'main', position: 1, color_id: 'red' },
  ],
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
  DashboardBoardWidget.init();
  await settle();
  const strip = tileBody.children[0];
  check('widget_shows_chosen_columns_in_order (the tile draws the columns)',
    strip.children.map((column) => column.children[0].textContent), ['To do', 'Done']);
  check('widget_shows_only_the_chosen_swimlane (the tile draws the cards)',
    strip.children.map((column) => texts(column.children[1])), [['First', 'Second', 'Third'], []]);
  check('widget_cards_keep_the_board_colours (the tile paints the chips)',
    strip.children[0].children[1].children.map((chip) => chip.style.background), ['#00f', '#00f', '#f00']);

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
  const menu = { open: true };
  const item = {
    dataset: { dashAct: 'edit-board-widget' },
    closest: (selector) => ({ '.dashboard-tile-menu': menu, '[data-widget-id]': tile })[selector],
  };
  node('dashboard-grid').listeners.click(hit({ '.dashboard-tile-menu [data-dash-act]': item }));
  check('Edit opens the dialog on the widget without the board pickers',
    [menu.open, node('bw-title').textContent, node('bw-pick').hidden, node('bw-name').value, node('bw-rows').value, node('bw-cols').value],
    [false, 'Edit board widget', true, 'Sprint', '2', '3']);
  node('bw-form').listeners.submit(event);
  await settle();
  check('Save on an edit patches only the name and the size', calls, [{
    url: '/api/dashboards/d%201/widgets/w1',
    method: 'PATCH',
    body: '{"name":"Sprint","rows":2,"cols":3}',
  }]);
  finish();
})();

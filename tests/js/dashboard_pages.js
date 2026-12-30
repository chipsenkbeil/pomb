const src = require('fs').readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const { check, finish } = require('./support/check.js');

const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) throw new Error(`${from} not found`);
  return src.slice(start, end);
};

const listeners = {};
const elements = {};
const element = (id) => {
  if (!elements[id]) {
    elements[id] = {
      id,
      value: '',
      disabled: false,
      hidden: false,
      textContent: '',
      dataset: {},
      attributes: {},
      elements: { name: { value: '' } },
      setAttribute: (name, value) => { elements[id].attributes[name] = value; },
      selectionStart: 0,
      selectionEnd: 0,
      classes: {},
      classList: { toggle: (name, on) => { elements[id].classes[name] = on; } },
      children: [],
      querySelectorAll: () => elements[id].children,
      appendChild: (child) => {
        elements[id].children = elements[id].children.filter((kept) => kept !== child).concat(child);
      },
      focus: () => { elements[id].focused = true; },
      setSelectionRange: (start, end) => { elements[id].range = [start, end]; },
      addEventListener: (type, fn) => {
        const key = `${id}:${type}`;
        const earlier = listeners[key];
        listeners[key] = earlier ? (...args) => { earlier(...args); fn(...args); } : fn;
      },
    };
  }
  return elements[id];
};
let typePicked = '';
const parsed = {};
const document = {
  createElement: () => {
    const holder = { content: {} };
    Object.defineProperty(holder, 'innerHTML', {
      set: (html) => { holder.content.firstElementChild = parsed[html]; },
    });
    return holder;
  },
  getElementById: (id) => (id === 'nb-copy-radio' ? null : element(id)),
  querySelector: (selector) => (selector.includes('nb-type') && typePicked ? { value: typePicked } : null),
  querySelectorAll: (selector) => (selector.includes('nb-type')
    ? [{ addEventListener: (type, fn) => { listeners[`type:${type}`] = fn; } }]
    : []),
  addEventListener: (type, fn) => { listeners[`document:${type}`] = fn; },
};
const { markdownToolbarEdit } = require('../../static/pure.js');
let reloads = 0;
const sortables = [];
class FakeSortable {
  constructor(grid, options) {
    this.grid = grid;
    this.options = { ...options };
    sortables.push(this);
  }

  option(name, value) { this.options[name] = value; }
}
const drawn = [];
const window = {
  location: { href: '', reload: () => { reloads++; } },
  WipGuard: { run: (send) => send(false), withForce: (p) => p },
  Sortable: FakeSortable,
  DashboardBoardWidget: { draw: (tile) => { drawn.push(tile.dataset.widgetId); } },
};

const makeTile = (id, rows, cols) => {
  const tile = {
    dataset: { widgetId: id, widgetName: `Name ${id}`, widgetRows: String(rows), widgetCols: String(cols) },
    className: `dashboard-tile dashboard-tile-c${cols} dashboard-tile-r${rows}`,
    selects: {},
    querySelector: (selector) => tile.selects[selector.match(/"(\w+)"/)[1]],
    replaceWith: (fresh) => {
      element('dashboard-grid').children = element('dashboard-grid').children.map((kept) => (kept === tile ? fresh : kept));
    },
    remove: () => {
      element('dashboard-grid').children = element('dashboard-grid').children.filter((kept) => kept !== tile);
    },
  };
  ['rows', 'cols'].forEach((axis) => {
    const select = { dataset: { dashSize: axis }, value: '' };
    select.closest = (selector) => ({ '[data-widget-id]': tile, '[data-dash-size]': select })[selector] || null;
    tile.selects[axis] = select;
  });
  return tile;
};
const tileA = makeTile('w-a', 2, 3);
const tileB = makeTile('w-b', 1, 1);
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

let calls = [];
let reply = { ok: true, status: 200, json: () => Promise.resolve({}), text: () => Promise.resolve('') };
let tileReply = { ok: true, status: 200, text: () => Promise.resolve('') };
let heldOrder = null;
global.fetch = (url, options) => {
  calls.push({ url, method: options.method, body: options.body });
  if (heldOrder && options.method === 'PUT') return heldOrder;
  return Promise.resolve(url.endsWith('/tile') ? tileReply : reply);
};
const tileHtml = (html, tile) => {
  parsed[html] = tile;
  tileReply = { ok: true, status: 200, text: () => Promise.resolve(html) };
};
const confirms = [];
const confirmThen = (title, message, label, action) => confirms.push({ title, message, label, action });

const pages = {};
eval(slice('  const WIDGET_TAB = ',"  document.querySelectorAll('[data-page]')"));
eval(slice('  const WIZARD_STEP = ', '  function wireTokenCreatedDialog(')
  + slice('  const NAME_MAX_CHARS = ', "  pages['new-board-templates']"));
pages['new-board']();
element('dashboard-grid').children = [tileA, tileB];
element('dashboard-edit-bar').hidden = true;
pages['dashboard']();
element('dashboard-settings').dataset = { dashboardId: 'd 1', dashboardName: 'Sprint' };
pages['dashboard-settings']();

const event = { stopPropagation: () => {}, preventDefault: () => {}, target: element('dashboard-name-form') };

(async () => {
  // The gear menu and the Edit layout bar
  element('dashboard-gear-menu').hidden = true;
  element('dashboard-edit-bar').hidden = true;
  listeners['dashboard-gear-btn:click'](event);
  check('the gear opens the menu', element('dashboard-gear-menu').hidden, false);
  check('the gear marks the menu expanded', element('dashboard-gear-btn').attributes['aria-expanded'], 'true');
  listeners['document:click']();
  check('a click elsewhere closes the menu', element('dashboard-gear-menu').hidden, true);
  listeners['dashboard-gear-btn:click'](event);
  listeners['dashboard-edit-layout:click']();
  check('Edit layout closes the menu', element('dashboard-gear-menu').hidden, true);
  check('Edit layout opens the bar', element('dashboard-edit-bar').hidden, false);
  listeners['dashboard-edit-done:click']();
  check('Done closes the bar', element('dashboard-edit-bar').hidden, true);

  // Add widget opens the type dialog, and the Markdown widget opens an empty form
  const hit = (map) => ({ target: { closest: (selector) => map[selector] || null } });
  element('dashboard-page').dataset = { dashboardId: 'd 1' };
  element('widget-type-dialog').hidden = true;
  element('widget-dialog').hidden = true;
  listeners['dashboard-gear-btn:click'](event);
  listeners['dashboard-gear-menu:click'](hit({ '[data-dash-act="add-widget"]': {} }));
  check('Add widget closes the menu', element('dashboard-gear-menu').hidden, true);
  check('Add widget opens the type dialog', element('widget-type-dialog').hidden, false);
  listeners['widget-type-dialog:click'](hit({ '[data-widget-kind="markdown"]': {} }));
  check('the Markdown widget closes the type dialog', element('widget-type-dialog').hidden, true);
  check('the Markdown widget opens the form', element('widget-dialog').hidden, false);
  check('a new widget starts empty', [element('widget-name').value, element('widget-text').value], ['', '']);
  check('a new widget titles the dialog', element('widget-dialog-title').textContent, 'Add markdown widget');

  // The toolbar edits the text through the shared function, and Help toggles the hint
  element('widget-text').value = 'a word b';
  element('widget-text').selectionStart = 2;
  element('widget-text').selectionEnd = 6;
  listeners['widget-tools:click'](hit({ '[data-widget-tool]': { dataset: { widgetTool: 'bold' } } }));
  check('the toolbar wraps the selection', [element('widget-text').value, element('widget-text').range], ['a **word** b', [4, 8]]);
  element('widget-help').hidden = true;
  listeners['widget-tools:click'](hit({ '[data-widget-tool]': { dataset: { widgetTool: 'help' } } }));
  check('Help shows the hint', element('widget-help').hidden, false);

  // Preview posts the text and shows the html, or the reason it cannot
  calls = [];
  reply = { ok: true, status: 200, text: () => Promise.resolve('<p>shown</p>') };
  listeners['widget-dialog:click'](hit({ '[data-widget-tab]': { dataset: { widgetTab: 'preview' } } }));
  await settle();
  check('Preview posts the text', calls, [{ url: '/api/markdown/preview', method: 'POST', body: '{"description":"a **word** b"}' }]);
  check('Preview shows the html', [element('widget-preview').innerHTML, element('widget-preview').hidden, element('widget-text').hidden], ['<p>shown</p>', false, true]);
  reply = { ok: false, status: 400, text: () => Promise.resolve('') };
  listeners['widget-dialog:click'](hit({ '[data-widget-tab]': { dataset: { widgetTab: 'preview' } } }));
  await settle();
  check('Preview names an over-long text', element('widget-preview').textContent, 'The text is too long to preview');
  reply = { ok: false, status: 500, text: () => Promise.resolve('') };
  listeners['widget-dialog:click'](hit({ '[data-widget-tab]': { dataset: { widgetTab: 'preview' } } }));
  await settle();
  check('Preview names a failed load', element('widget-preview').textContent, 'The preview could not be loaded');
  element('widget-text').value = '  ';
  calls = [];
  listeners['widget-dialog:click'](hit({ '[data-widget-tab]': { dataset: { widgetTab: 'preview' } } }));
  check('Preview of blank text posts nothing', [calls.length, element('widget-preview').textContent], [0, 'Nothing to preview']);
  element('widget-text').value = 'a **word** b';
  listeners['widget-dialog:click'](hit({ '[data-widget-tab]': { dataset: { widgetTab: 'write' } } }));
  check('Write shows the field again', [element('widget-text').hidden, element('widget-preview').hidden], [false, true]);

  // Save posts a new widget and places its tile, and shows the reason when refused
  calls = [];
  element('widget-name').value = 'Links';
  element('widget-rows').value = '3';
  element('widget-cols').value = '4';
  const tileN = makeTile('w-new', 3, 4);
  tileHtml('HTML-NEW', tileN);
  reply = { ok: true, status: 200, json: () => Promise.resolve({ id: 'w-new' }), text: () => Promise.resolve('{}') };
  listeners['widget-form:submit'](event);
  await settle();
  check('Save posts the new widget and fetches its tile', calls, [{
    url: '/api/dashboards/d%201/widgets',
    method: 'POST',
    body: '{"name":"Links","rows":3,"cols":4,"text":"a **word** b","kind":"markdown"}',
  }, { url: '/api/dashboards/d%201/widgets/w-new/tile', method: undefined, body: undefined }]);
  check('markdown_widget_save_should_place_the_tile_without_reload',
    [element('dashboard-grid').children.map((tile) => tile.dataset.widgetId), reloads, element('dashboard-empty').hidden],
    [['w-a', 'w-b', 'w-new'], 0, true]);
  check('a placed tile shows its sizes', [tileN.selects.rows.value, tileN.selects.cols.value], ['3', '4']);
  check('markdown_widget_save_should_reset_the_dialog_and_enable_save',
    [element('widget-dialog').hidden, element('widget-name').value, element('widget-text').value, element('widget-save').disabled],
    [true, '', '', false]);
  reply = { ok: false, status: 409, text: () => Promise.resolve('{"message":"a dashboard holds at most 30 widgets"}') };
  listeners['widget-form:submit'](event);
  await settle();
  check('a refused save shows the reason', element('widget-error').textContent, 'Could not save the widget: a dashboard holds at most 30 widgets');
  check('a refused save shows the error', [element('widget-error').hidden, reloads], [false, 0]);
  check('a refused save frees the button', element('widget-save').disabled, false);

  // Edit fills the form from the tile and Save patches that widget, then swaps its tile
  tileN.dataset = { widgetId: 'w-new', widgetName: 'Notes', widgetText: 'text', widgetRows: '1', widgetCols: '2' };
  listeners['dashboard-grid:click'](hit({
    '[data-dash-act="edit-widget"]': {},
    '[data-widget-id]': tileN,
  }));
  check('Edit fills the form', [element('widget-name').value, element('widget-text').value, element('widget-rows').value, element('widget-cols').value, element('widget-dialog-title').textContent], ['Notes', 'text', '1', '2', 'Edit markdown widget']);
  calls = [];
  const swapped = makeTile('w-new', 1, 2);
  tileHtml('HTML-SWAP', swapped);
  reply = { ok: true, status: 200, text: () => Promise.resolve('{}') };
  listeners['widget-form:submit'](event);
  await settle();
  check('Save patches the edited widget', calls, [{
    url: '/api/dashboards/d%201/widgets/w-new',
    method: 'PATCH',
    body: '{"name":"Notes","rows":1,"cols":2,"text":"text"}',
  }, { url: '/api/dashboards/d%201/widgets/w-new/tile', method: undefined, body: undefined }]);
  check('markdown_widget_save_should_swap_an_existing_tile_without_reload',
    [element('dashboard-grid').children.map((tile) => tile === swapped), reloads], [[false, false, true], 0]);

  // A board tile that is placed is drawn, and a tile fetch that fails after a good save reloads
  const boardTile = makeTile('w-board', 2, 2);
  boardTile.dataset.widgetKind = 'board';
  tileHtml('HTML-BOARD', boardTile);
  await window.DashboardTiles.place('w-board');
  check('a placed board tile is drawn and shows its sizes', [drawn, boardTile.selects.rows.value], [['w-board'], '2']);
  element('dashboard-grid').children = [];
  element('dashboard-empty').hidden = false;
  await window.DashboardTiles.place('w-board');
  check('the first placed tile hides the empty note', element('dashboard-empty').hidden, true);
  tileReply = { ok: false, status: 500, text: () => Promise.resolve('boom') };
  reply = { ok: true, status: 200, json: () => Promise.resolve({ id: 'w-x' }), text: () => Promise.resolve('{}') };
  listeners['widget-form:submit'](event);
  await settle();
  check('widget_save_should_reload_when_the_tile_fetch_fails', reloads, 1);
  reloads = 0;
  element('dashboard-grid').children = [tileA, tileB];
  calls = [];

  // Edit layout shows the tile controls, starts at the stored sizes and turns dragging on
  check('dragging starts off', sortables[0].options.disabled, true);
  check('the grid drags by the title bar', [sortables[0].grid.id, sortables[0].options.handle], ['dashboard-grid', '[data-dash-handle]']);
  check('the title bar buttons and selects do not start a drag', [sortables[0].options.filter, sortables[0].options.preventOnFilter], ['button, select', false]);
  check('the selects start at the stored size', [tileA.selects.rows.value, tileA.selects.cols.value], ['2', '3']);
  listeners['dashboard-edit-layout:click']();
  check('Edit layout marks the page', element('dashboard-page').classes['dashboard-editing'], true);
  check('Edit layout turns dragging on', sortables[0].options.disabled, false);
  element('widget-type-dialog').hidden = true;
  listeners['dashboard-edit-bar:click'](hit({ '[data-dash-act="add-widget"]': {} }));
  check('Add widget in the bar opens the type dialog', element('widget-type-dialog').hidden, false);
  element('widget-type-dialog').hidden = true;

  // A drop saves the DOM order and holds dragging until the save ends
  reply = { ok: true, status: 200, text: () => Promise.resolve('') };
  element('dashboard-grid').children = [tileB, tileA];
  sortables[0].options.onEnd();
  check('a drop puts the DOM order', calls, [{ url: '/api/dashboards/d%201/layout', method: 'PUT', body: '{"order":["w-b","w-a"]}' }]);
  check('dragging waits for the save', sortables[0].options.disabled, true);
  await settle();
  check('dragging comes back after the save', sortables[0].options.disabled, false);
  calls = [];
  sortables[0].options.onEnd();
  check('a drop in the same place saves nothing', calls.length, 0);

  // A refused save puts the tiles back in the saved order and shows the reason
  element('dashboard-grid').children = [tileA, tileB];
  reply = { ok: false, status: 400, text: () => Promise.resolve('{"message":"order must name each widget of the dashboard once"}') };
  sortables[0].options.onEnd();
  await settle();
  check('a refused save restores the order', element('dashboard-grid').children.map((tile) => tile.dataset.widgetId), ['w-b', 'w-a']);
  check('a refused save shows the reason', element('dashboard-layout-error').textContent,
    'Could not save the order: order must name each widget of the dashboard once');
  check('a refused save shows the error', element('dashboard-layout-error').hidden, false);

  // A size choice patches that field, then resizes the tile
  calls = [];
  reply = { ok: true, status: 200, text: () => Promise.resolve('{}') };
  tileA.selects.cols.value = '4';
  listeners['dashboard-grid:change']({ target: tileA.selects.cols });
  await settle();
  check('the columns choice patches the widget', calls, [{ url: '/api/dashboards/d%201/widgets/w-a', method: 'PATCH', body: '{"cols":4}' }]);
  const classesOf = (tile) => tile.className.split(' ').sort();
  check('the columns choice resizes the tile', [classesOf(tileA), tileA.dataset.widgetCols], [['dashboard-tile', 'dashboard-tile-c4', 'dashboard-tile-r2'], '4']);
  tileA.selects.rows.value = '1';
  listeners['dashboard-grid:change']({ target: tileA.selects.rows });
  await settle();
  check('the rows choice resizes the tile', [classesOf(tileA), tileA.dataset.widgetRows], [['dashboard-tile', 'dashboard-tile-c4', 'dashboard-tile-r1'], '1']);
  reply = { ok: false, status: 400, text: () => Promise.resolve('{"message":"rows must be 1 to 4"}') };
  tileA.selects.rows.value = '3';
  listeners['dashboard-grid:change']({ target: tileA.selects.rows });
  await settle();
  check('a refused size puts the choice back', [tileA.selects.rows.value, classesOf(tileA)], ['1', ['dashboard-tile', 'dashboard-tile-c4', 'dashboard-tile-r1']]);
  check('a refused size shows the reason', element('dashboard-layout-error').textContent, 'Could not resize the widget: rows must be 1 to 4');

  // Remove asks first, sends no DELETE until it is accepted, then deletes and drops the tile
  element('dashboard-grid').children = [tileA, tileB];
  let failOrder = null;
  heldOrder = new Promise((resolve) => { failOrder = resolve; });
  reply = { ok: true, status: 200, text: () => Promise.resolve('') };
  sortables[0].options.onEnd();
  calls = [];
  confirms.length = 0;
  const reloadsBefore = reloads;
  listeners['dashboard-grid:click'](hit({ '[data-dash-act="remove-widget"]': {}, '[data-widget-id]': tileB }));
  check('Remove asks before it calls the API', calls.length, 0);
  check('Remove names the widget in the confirm', [confirms[0].title, confirms[0].message, confirms[0].label],
    ['Remove widget', 'Remove the widget "Name w-b"? This cannot be undone.', 'Remove']);
  confirms[0].action();
  await settle();
  check('a confirmed Remove calls DELETE', calls, [{ url: '/api/dashboards/d%201/widgets/w-b', method: 'DELETE', body: undefined }]);
  check('widget_remove_should_drop_the_tile_without_reload',
    [element('dashboard-grid').children.map((tile) => tile.dataset.widgetId), reloads, element('dashboard-empty').hidden],
    [['w-a'], reloadsBefore, true]);
  calls = [];
  reply = { ok: false, status: 404, text: () => Promise.resolve('{"message":"widget not found"}') };
  confirms[0].action();
  await settle();
  check('a refused Remove shows the reason', element('dashboard-layout-error').textContent, 'Could not remove the widget: widget not found');
  check('a refused Remove stays on the page', [element('dashboard-grid').children.length, reloads], [1, reloadsBefore]);

  // A failed order save that ends after a Remove restores the tiles that are left
  failOrder({ ok: false, status: 400, text: () => Promise.resolve('{"message":"order must name each widget of the dashboard once"}') });
  await settle();
  heldOrder = null;
  check('widget_remove_should_keep_the_saved_order_in_step_during_an_order_save',
    [element('dashboard-grid').children.map((tile) => tile.dataset.widgetId), element('dashboard-layout-error').textContent],
    [['w-a'], 'Could not save the order: order must name each widget of the dashboard once']);

  // Removing the last tile shows the empty note again
  calls = [];
  confirms.length = 0;
  reply = { ok: true, status: 200, text: () => Promise.resolve('') };
  listeners['dashboard-grid:click'](hit({ '[data-dash-act="remove-widget"]': {}, '[data-widget-id]': tileA }));
  confirms[0].action();
  await settle();
  check('widget_remove_should_show_the_empty_note_for_the_last_tile',
    [element('dashboard-grid').children.length, element('dashboard-empty').hidden, reloads], [0, false, reloadsBefore]);
  confirms.length = 0;

  // Done turns the controls and dragging off
  listeners['dashboard-edit-done:click']();
  check('Done unmarks the page', element('dashboard-page').classes['dashboard-editing'], false);
  check('Done turns dragging off', sortables[0].options.disabled, true);
  calls = [];

  // Rename saves through PATCH and shows the stored name
  element('dashboard-name-form').elements.name.value = ' Release ';
  reply = { ok: true, status: 200, json: () => Promise.resolve({ name: 'Release' }), text: () => Promise.resolve('') };
  listeners['dashboard-name-form:submit'](event);
  await settle();
  check('rename patches the dashboard', calls[0], { url: '/api/dashboards/d%201', method: 'PATCH', body: '{"name":" Release "}' });
  check('rename shows the saved name', element('dashboard-name').value, 'Release');
  check('rename says it saved', element('dashboard-status').textContent, 'Saved.');
  reply = { ok: false, status: 400, text: () => Promise.resolve('{"message":"name must be 1 to 100 characters"}') };
  listeners['dashboard-name-form:submit'](event);
  await settle();
  check('a refused rename shows the reason', element('dashboard-error').textContent,
    'Could not rename the dashboard: name must be 1 to 100 characters');
  check('a refused rename shows the error', element('dashboard-error').hidden, false);

  // Delete asks first, then deletes and returns to the create-board page
  calls = [];
  reply = { ok: true, status: 200, text: () => Promise.resolve('') };
  listeners['dashboard-delete:click']();
  check('delete asks before it calls the API', calls.length, 0);
  check('delete asks with the renamed name', confirms[0].message, 'Delete the dashboard "Release"? This cannot be undone.');
  check('delete titles the dialog', confirms[0].title, 'Delete dashboard');
  confirms[0].action();
  await settle();
  check('a confirmed delete calls DELETE', calls, [{ url: '/api/dashboards/d%201', method: 'DELETE', body: undefined }]);
  check('a delete returns to the create-board page', window.location.href, '/boards/new');
  window.location.href = '';
  reply = { ok: false, status: 500, text: () => Promise.resolve('boom') };
  confirms[0].action();
  await settle();
  check('a refused delete stays on the page', window.location.href, '');
  check('a refused delete shows the reason', element('dashboard-error').textContent, 'Could not delete the dashboard: boom');
  check('a refused delete frees the button', element('dashboard-delete').disabled, false);

  // The Dashboard type hides the template cards and posts the name to the dashboard API
  typePicked = 'dashboard';
  listeners['type:change']();
  check('Dashboard hides the template cards', element('nb-board-options').hidden, true);
  check('Dashboard words the name label', element('nb-name-label').textContent, 'Dashboard name');
  check('Dashboard words the create button', element('nb-create').textContent, 'Create dashboard');
  calls = [];
  element('nb-name').value = '  Sprint  ';
  reply = { ok: true, status: 200, json: () => Promise.resolve({ id: 'd 2' }), text: () => Promise.resolve('') };
  listeners['nb-create:click']();
  await settle();
  check('a dashboard posts its trimmed name', calls, [{ url: '/api/dashboards', method: 'POST', body: '{"name":"Sprint"}' }]);
  check('a dashboard opens its page', window.location.href, '/d/d%202');

  element('nb-name').value = '   ';
  calls = [];
  listeners['nb-create:click']();
  await settle();
  check('a blank dashboard name posts nothing', calls.length, 0);
  check('a blank dashboard name is refused', element('nb-error').textContent, 'Dashboard name is required.');

  element('nb-name').value = 'a'.repeat(101);
  calls = [];
  listeners['nb-create:click']();
  await settle();
  check('an over-long dashboard name posts nothing', calls.length, 0);
  check('an over-long dashboard name is refused', element('nb-error').textContent,
    'Dashboard name must be 1-100 characters.');

  element('nb-name').value = 'x';
  const unreachable = global.fetch;
  global.fetch = () => Promise.reject(new Error('offline'));
  listeners['nb-create:click']();
  await settle();
  check('a failed request shows the generic error', element('nb-error').textContent,
    'Could not create the dashboard.');
  global.fetch = unreachable;

  reply = { ok: false, status: 409, text: () => Promise.resolve('{"message":"the account holds 99 dashboards already"}') };
  window.location.href = '';
  listeners['nb-create:click']();
  await settle();
  check('a refused dashboard shows the reason', element('nb-error').textContent, 'the account holds 99 dashboards already');
  check('a refused dashboard stays on the page', window.location.href, '');

  // A board still posts to the board API
  typePicked = 'board';
  listeners['type:change']();
  check('Board shows the template cards again', element('nb-board-options').hidden, false);
  check('Board words the create button', element('nb-create').textContent, 'Create board');
  calls = [];
  element('nb-name').value = 'Plain';
  reply = { ok: true, status: 200, json: () => Promise.resolve({ id: 'b 1' }), text: () => Promise.resolve('') };
  listeners['nb-create:click']();
  await settle();
  check('a board posts to the board API', calls.map((call) => call.url), ['/api/boards']);
  finish();
})();

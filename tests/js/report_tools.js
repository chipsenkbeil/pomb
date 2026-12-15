const shared = require('./support/slice.js');
const { loadApiJson } = require('./support/api_json.js');
const block = (start) => shared.block(start, '\n  })();');
const { ReportFile, escapeHtml } = require('../../static/pure.js');
const apiJson = loadApiJson();
const saveBlob = () => {};
const toasts = [];
const toast = (message) => { toasts.push(message); };
eval(block('  var ReportTools = (function () {'));

const { check, finish } = require('./support/check.js');

const flush = () => new Promise((resolve) => setImmediate(resolve));

const stub = () => ({
  hidden: false,
  checked: false,
  value: '',
  textContent: '',
  innerHTML: '',
  attrs: {},
  setAttribute(name, value) { this.attrs[name] = value; },
  getAttribute(name) { return name in this.attrs ? this.attrs[name] : null; },
  focus() {},
});

const fakeHost = () => {
  const host = {
    handlers: {},
    parts: {},
    html: '',
    addEventListener(type, fn) { this.handlers[type] = fn; },
    contains: () => true,
    querySelectorAll: () => [],
    querySelector(sel) {
      const named = /^\[data-rt="(\w+)"\]$/.exec(sel);
      if (named) return this.parts[named[1]] || null;
      return sel === '.rt-export-menu' && this.html.includes('rt-export-menu') ? stub() : null;
    },
    set innerHTML(html) {
      this.html = html;
      this.parts = {};
      Array.from(html.matchAll(/data-rt="(\w+)"/g), (m) => m[1]).forEach((name) => { this.parts[name] = stub(); });
    },
  };
  return host;
};

const target = (attrs, li) => {
  const button = {
    getAttribute: (name) => (name in attrs ? attrs[name] : null),
    classList: { contains: () => false },
    closest: (sel) => (sel === 'button' ? button : li),
  };
  return button;
};

const rowItem = (id) => ({ inserted: '', getAttribute: () => id, insertAdjacentHTML(where, html) { this.inserted += html; }, querySelector: () => null });

const requests = [];
const respond = { bookmarks: [], refuse: '' };
const filters = { user: 'u1' };
const mineBookmark = { id: 'k1', name: 'Mine', own: true, report: 'board', shared: false, filters: { color: 'red' } };

const mountAt = async (search, bookmarks, config = {}) => {
  const host = fakeHost();
  const documentClicks = [];
  const applied = [];
  global.window = { location: { search, origin: 'http://pomb' }, navigator: {} };
  global.document = { getElementById: () => host, addEventListener: (type, fn) => documentClicks.push(fn) };
  respond.bookmarks = bookmarks;
  ReportTools.mount(Object.assign({
    report: 'board', boardId: 'b1', hostId: 'filter-bookmarks', shortcuts: false,
    getFilters: () => filters, applyFilters: (saved) => applied.push(saved),
  }, config));
  await flush();
  return { host, applied, documentClicks };
};

const actionsOf = (html) => Array.from(html.matchAll(/data-act="([a-z-]+)"/g), (m) => m[1]);
const exportKinds = (html) => Array.from(html.matchAll(/data-export="([a-z]+)"/g), (m) => m[1]);

const sendChecks = async () => {
  const calls = [];
  global.fetch = (url, init) => {
    calls.push([url, init.method, init.body || null]);
    return Promise.resolve({
      ok: init.method !== 'PATCH',
      json: () => Promise.resolve({ done: true }),
      text: () => Promise.resolve('{"message":"name too long"}'),
      status: 400,
    });
  };
  const out = await Promise.all([
    ReportTools.send('POST', '/x', { a: 1 }),
    ReportTools.send('DELETE', '/y'),
    ReportTools.send('PATCH', '/z', {}).then(() => 'ok', (e) => e.message),
  ]);
  check('a write returns the JSON', out[0], { done: true });
  check('a delete returns nothing', out[1], null);
  check('a refusal carries the server message', out[2], 'name too long');
  check('the requests', calls, [['/x', 'POST', '{"a":1}'], ['/y', 'DELETE', null], ['/z', 'PATCH', '{}']]);
};

const barAndFormChecks = async () => {
  const plain = (await mountAt('', [])).host;
  check('rt_bar_hides_export_without_chart drops the Export button', plain.html.includes('data-rt="export"'), false);
  check('rt_bar_hides_export_without_chart keeps the Bookmarks toggle', plain.html.includes('data-rt="toggle"'), true);
  const charted = (await mountAt('', [], { chartId: 'chart' })).host;
  check('rt_bar_hides_export_without_chart lists the exports for a chart', exportKinds(charted.html), ['png', 'svg', 'xlsx', 'pdf']);

  check('rt_form_hides_shortcut_when_off drops the shortcut box', plain.html.includes('data-rt="shortcut"'), false);
  check('rt_form_hides_shortcut_when_off keeps the share box', plain.html.includes('data-rt="shared"'), true);
  const report = (await mountAt('', [], { shortcuts: undefined })).host;
  check('rt_form_hides_shortcut_when_off shows the shortcut box for a report page', report.html.includes('data-rt="shortcut"'), true);
};

const rowChecks = async () => {
  const mine = (await mountAt('', [mineBookmark])).host;
  check('rt_row_menu_actions_for_owner lists every action for the owner', actionsOf(mine.parts.list.innerHTML),
    ['edit', 'update', 'url', 'delete']);
  const theirs = (await mountAt('', [{ id: 'k2', name: 'Theirs', own: false, shared: true, report: 'board', filters: {} }])).host;
  check('rt_row_menu_actions_for_owner leaves only Get URL for another member', actionsOf(theirs.parts.list.innerHTML), ['url']);
  check('a shared bookmark carries its tag', theirs.parts.list.innerHTML.includes('<span class="rt-tag">Shared</span>'), true);
  const empty = (await mountAt('', [])).host;
  check('no bookmark says so', [empty.parts.list.innerHTML, empty.parts.count.textContent],
    ['<li class="rt-empty">No bookmarks yet.</li>', '0']);
  const other = (await mountAt('', [Object.assign({}, mineBookmark, { report: 'throughput' })])).host;
  check('a bookmark of another report stays out of the list', other.parts.count.textContent, '0');
};

const linkChecks = async () => {
  const known = await mountAt('?bookmark=k1', [mineBookmark]);
  check('rt_link_opens_bookmark applies the filter of a known id', known.applied, [{ color: 'red' }]);
  check('rt_link_opens_bookmark opens the drawer and says which bookmark', [known.host.parts.drawer.hidden, known.host.parts.status.textContent],
    [false, 'Applied "Mine".']);
  const gone = await mountAt('?bookmark=k9', [mineBookmark]);
  check('rt_link_opens_bookmark applies nothing for a gone id and says so', [gone.applied, gone.host.parts.status.textContent],
    [[], 'That bookmark is gone or is not shared with you.']);
  check('rt_link_opens_bookmark toasts a gone id where the hidden panel cannot', toasts, ['That bookmark is gone or is not shared with you.']);

  const spaced = await mountAt('?x=1&bookmark=k%202&y=2', [Object.assign({}, mineBookmark, { id: 'k 2' })]);
  check('the id is read from the query', spaced.applied, [{ color: 'red' }]);
  const absent = await mountAt('?x=1', [mineBookmark]);
  check('no bookmark in the query applies nothing and says nothing', [absent.applied, absent.host.parts.status.textContent], [[], '']);
  const none = await mountAt('', [mineBookmark]);
  check('an empty query applies nothing and says nothing', [none.applied, none.host.parts.status.textContent], [[], '']);
  const broken = await mountAt('?bookmark=%E0%A4%A', [mineBookmark]);
  check('an undecodable id applies nothing and says nothing', [broken.applied, broken.host.parts.status.textContent], [[], '']);
  check('only the gone id toasted', toasts.length, 1);
};

const mountChecks = async () => {
  global.fetch = (url, init) => {
    requests.push([init.method, url, init.body ? JSON.parse(init.body) : null]);
    if (respond.refuse === init.method) {
      return Promise.resolve({ ok: false, status: 400, text: () => Promise.resolve('{"message":"name too long"}') });
    }
    const body = init.method === 'GET' ? { bookmarks: respond.bookmarks } : { id: 'k1', name: 'Mine', own: true, shared: false };
    return Promise.resolve({ ok: true, json: () => Promise.resolve(body) });
  };

  check('the list endpoint', ReportTools.endpoint('b 1'), '/api/boards/b%201/report-bookmarks');
  check('a bookmark endpoint', ReportTools.endpoint('b1', 'k/2'), '/api/boards/b1/report-bookmarks/k%2F2');
  check('the bookmark link opens the report with the id',
    ReportTools.bookmarkPath('b1', 'cumulative-flow', 'k2'), '/b/b1/cumulative-flow?bookmark=k2');
  check('board_bookmark_path_has_no_report_segment',
    ReportTools.bookmarkPath('b1', 'board', 'k2'), '/b/b1?bookmark=k2');

  await barAndFormChecks();
  await rowChecks();

  const { host, documentClicks } = await mountAt('', [mineBookmark]);
  const li = rowItem('k1');
  const click = (attrs) => host.handlers.click({ target: target(attrs, li) });

  check('rt_mount_without_chart_or_shortcut builds the board drawer', [
    host.html.includes('data-rt="export"'), host.html.includes('data-rt="shortcut"'), host.parts.count.textContent,
  ], [false, false, '1']);
  const outsideClick = () => {
    try { documentClicks[0]({ target: {} }); return 'ok'; } catch (e) { return e.message; }
  };
  check('rt_mount_without_chart_or_shortcut closes menus with no export menu', outsideClick(), 'ok');
  click({ 'data-act': 'edit' });
  check('rt_mount_without_chart_or_shortcut edits a row with no shortcut box', host.parts.name.value, 'Mine');

  requests.length = 0;
  click({ 'data-act': 'update' });
  await flush();
  check('rt_update_replaces_the_stored_filter sends the current filters', requests.pop(), ['PATCH', '/api/boards/b1/report-bookmarks/k1', { filters }]);

  click({ 'data-act': 'delete' });
  check('rt_delete_asks_in_the_page shows the confirm text', li.inserted.includes('data-act="confirm-delete"'), true);
  check('rt_delete_asks_in_the_page sends nothing before the confirm', requests.some((r) => r[0] === 'DELETE'), false);
  click({ 'data-act': 'confirm-delete' });
  await flush();
  check('rt_delete_asks_in_the_page deletes after the confirm', requests.pop().slice(0, 2), ['DELETE', '/api/boards/b1/report-bookmarks/k1']);
  check('rt_delete_asks_in_the_page reports it', host.parts.status.textContent, 'Deleted "Mine".');

  host.parts.name.value = 'Saved';
  host.parts.shared.checked = true;
  await host.handlers.submit({ preventDefault() {} });
  await flush();
  check('rt_save_without_shortcut_box sends the share flag and no shortcut', requests.pop(), [
    'POST', '/api/boards/b1/report-bookmarks', { name: 'Saved', shared: true, report: 'board', filters },
  ]);

  respond.refuse = 'POST';
  host.parts.name.value = 'Again';
  await host.handlers.submit({ preventDefault() {} });
  await flush();
  check('rt_save_refused shows the server message', host.parts.status.textContent, 'name too long');
  respond.refuse = '';

  await linkChecks();
};

sendChecks().then(mountChecks).then(finish, (err) => {
  console.log('FAIL ' + err.stack);
  process.exit(1);
});

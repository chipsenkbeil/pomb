var src = require('fs').readFileSync(process.argv[2], 'utf8');
function block(start) {
  var from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  var to = src.indexOf('\n  })();', from) + '\n  })();'.length;
  return src.slice(from, to);
}
function escapeHtml(s) {
  return String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}
const { ReportFile } = require('../../static/pure.js');
const apiJson = eval('(() => {' + src.slice(src.indexOf('  function api(path'), src.indexOf('  // read the response body')) + '\nreturn apiJson; })()');
var saveBlob = function () {};
const toasts = [];
const toast = (message) => { toasts.push(message); };
eval(block('  var ReportTools = (function () {'));

const { check, finish } = require('./support/check.js');

check('the list endpoint', ReportTools.endpoint('b 1'), '/api/boards/b%201/report-bookmarks');
check('a bookmark endpoint', ReportTools.endpoint('b1', 'k/2'), '/api/boards/b1/report-bookmarks/k%2F2');
check('the bookmark link opens the report with the id',
  ReportTools.bookmarkPath('b1', 'cumulative-flow', 'k2'), '/b/b1/cumulative-flow?bookmark=k2');
check('the id is read from the query', ReportTools.bookmarkIdOf('?x=1&bookmark=k%202&y=2'), 'k 2');
check('no bookmark in the query', ReportTools.bookmarkIdOf('?x=1'), '');
check('an empty query', ReportTools.bookmarkIdOf(''), '');
check('board_bookmark_path_has_no_report_segment',
  ReportTools.bookmarkPath('b1', 'board', 'k2'), '/b/b1?bookmark=k2');

const actionsOf = (html) => Array.from(html.matchAll(/data-act="([a-z-]+)"/g), (m) => m[1]);
check('rt_row_menu_actions_for_owner lists every action for the owner',
  actionsOf(ReportTools.rowHtml({ id: 'k1', name: 'Mine', own: true })), ['edit', 'update', 'url', 'delete']);
check('rt_row_menu_actions_for_owner leaves only Get URL for another member',
  actionsOf(ReportTools.rowHtml({ id: 'k2', name: 'Theirs', own: false, shared: true })), ['url']);

const exportKinds = (html) => Array.from(html.matchAll(/data-export="([a-z]+)"/g), (m) => m[1]);
check('rt_bar_hides_export_without_chart drops the Export button',
  ReportTools.barHtml({}).includes('data-rt="export"'), false);
check('rt_bar_hides_export_without_chart keeps the Bookmarks toggle',
  ReportTools.barHtml({}).includes('data-rt="toggle"'), true);
check('rt_bar_hides_export_without_chart lists the exports for a chart',
  exportKinds(ReportTools.barHtml({ chartId: 'chart' })), ['png', 'svg', 'xlsx', 'pdf']);

check('rt_form_hides_shortcut_when_off drops the shortcut box',
  ReportTools.formHtml({ shortcuts: false }).includes('data-rt="shortcut"'), false);
check('rt_form_hides_shortcut_when_off keeps the share box',
  ReportTools.formHtml({ shortcuts: false }).includes('data-rt="shared"'), true);
check('rt_form_hides_shortcut_when_off shows the shortcut box for a report page',
  ReportTools.formHtml({}).includes('data-rt="shortcut"'), true);

var calls = [];
global.fetch = function (url, init) {
  calls.push([url, init.method, init.body || null]);
  return Promise.resolve({
    ok: init.method !== 'PATCH',
    json: function () { return Promise.resolve({ done: true }); },
    text: function () { return Promise.resolve('{"message":"name too long"}'); },
    status: 400,
  });
};
Promise.all([
  ReportTools.send('POST', '/x', { a: 1 }),
  ReportTools.send('DELETE', '/y'),
  ReportTools.send('PATCH', '/z', {}).then(function () { return 'ok'; }, function (e) { return e.message; }),
]).then(function (out) {
  check('a write returns the JSON', out[0], { done: true });
  check('a delete returns nothing', out[1], null);
  check('a refusal carries the server message', out[2], 'name too long');
  check('the requests', calls, [['/x', 'POST', '{"a":1}'], ['/y', 'DELETE', null], ['/z', 'PATCH', '{}']]);
  return mountChecks();
}).then(finish);

const flush = () => new Promise((resolve) => setImmediate(resolve));

const stub = () => ({
  hidden: false,
  checked: false,
  value: '',
  textContent: '',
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

const rowItem = (id) => {
  const item = { inserted: '', getAttribute: () => id, insertAdjacentHTML(where, html) { this.inserted += html; }, querySelector: () => null };
  return item;
};

const mountChecks = async () => {
  const requests = [];
  const respond = { bookmarks: [], refuse: '' };
  global.fetch = (url, init) => {
    requests.push([init.method, url, init.body ? JSON.parse(init.body) : null]);
    if (respond.refuse === init.method) {
      return Promise.resolve({ ok: false, status: 400, text: () => Promise.resolve('{"message":"name too long"}') });
    }
    const body = init.method === 'GET' ? { bookmarks: respond.bookmarks } : { id: 'k1', name: 'Mine', own: true, shared: false };
    return Promise.resolve({ ok: true, json: () => Promise.resolve(body) });
  };
  const documentClicks = [];
  const host = fakeHost();
  global.window = { location: { search: '', origin: 'http://pomb' }, navigator: {} };
  global.document = { getElementById: (id) => (id === 'filter-bookmarks' ? host : null), addEventListener: (type, fn) => documentClicks.push(fn) };
  const applied = [];
  const filters = { user: 'u1' };
  respond.bookmarks = [{ id: 'k1', name: 'Mine', own: true, report: 'board', shared: false, filters: { color: 'red' } }];
  ReportTools.mount({
    report: 'board', boardId: 'b1', hostId: 'filter-bookmarks', shortcuts: false,
    getFilters: () => filters, applyFilters: (saved) => applied.push(saved),
  });
  await flush();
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

  const linked = async (search) => {
    const linkHost = fakeHost();
    global.window = { location: { search, origin: 'http://pomb' }, navigator: {} };
    global.document = { getElementById: () => linkHost, addEventListener() {} };
    const seen = [];
    respond.bookmarks = [{ id: 'k1', name: 'Mine', own: true, report: 'board', shared: false, filters: { color: 'red' } }];
    ReportTools.mount({
      report: 'board', boardId: 'b1', hostId: 'filter-bookmarks', shortcuts: false,
      getFilters: () => filters, applyFilters: (saved) => seen.push(saved),
    });
    await flush();
    return [seen, linkHost.parts.status.textContent];
  };
  check('rt_link_opens_bookmark applies the filter of a known id', (await linked('?bookmark=k1'))[0], [{ color: 'red' }]);
  check('rt_link_opens_bookmark applies nothing for a gone id and says so', await linked('?bookmark=k9'),
    [[], 'That bookmark is gone or is not shared with you.']);
  check('rt_link_opens_bookmark toasts a gone id where the hidden panel cannot', toasts, ['That bookmark is gone or is not shared with you.']);
};

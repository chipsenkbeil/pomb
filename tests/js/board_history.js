const { slice, block } = require('./support/slice.js');
const historySource = slice('  var BoardHistoryPage = (function () {', '  // Calendar report: tasks laid out by due date');
const toolsSource = block('  var ReportTools = (function () {', '\n  })();');
const realTools = eval('(function () {' + toolsSource + '\n return ReportTools; })()');
var BoardHistoryPage;
function escapeHtml(s) { return String(s); }
var document = {};
var elements = {};
var handlers = {};
var fetches = [];
var fetchReplies = [];
var ReportTools = {
  send: () => Promise.resolve({ bookmarks: [] }),
  endpoint: () => '/bookmarks',
  importLegacyBookmarks: realTools.importLegacyBookmarks,
};
var LocalTime = { clockOf: () => '10:00' };
var window = { localStorage: { getItem: () => null, setItem() {}, removeItem() {} }, navigator: {} };
function toast() {}
function apiJson(path) {
  fetches.push(path);
  return Promise.resolve(fetchReplies.shift());
}
document.getElementById = (id) => {
  if (!elements[id]) {
    elements[id] = {
      value: '', textContent: '', innerHTML: '', hidden: false, href: '', checked: false,
      addEventListener: (type, fn) => { handlers[id] = fn; },
      setAttribute() {},
      focus() {},
    };
  }
  return elements[id];
};
document.querySelectorAll = () => [];
eval(historySource);

const { check, finish } = require('./support/check.js');
function day(d) { return d && [d.getFullYear(), d.getMonth() + 1, d.getDate()].join('-'); }
function range(period, now, f, t) {
  var r = BoardHistoryPage.periodRange(period, now, f, t);
  return [day(r.from), day(r.to)];
}

var wednesday = new Date(2026, 9, 28, 15, 30);
check('latest is open', range('latest', wednesday), [null, null]);
check('this week runs Monday to the next Monday', range('this-week', wednesday), ['2026-10-26', '2026-11-2']);
check('last week is the seven days before', range('last-week', wednesday), ['2026-10-19', '2026-10-26']);
check('this month runs to the first of the next', range('this-month', wednesday), ['2026-10-1', '2026-11-1']);
check('last month wraps the year', range('last-month', new Date(2026, 0, 15)), ['2025-12-1', '2026-1-1']);
check('custom includes the last day', range('custom', wednesday, '2026-10-01', '2026-10-31'), ['2026-10-1', '2026-11-1']);
check('custom with one end is open at the other', range('custom', wednesday, '', '2026-10-31'), [null, '2026-11-1']);

const mount = (values, stored, refusal, existing = []) => {
  const els = {};
  const requested = [];
  const posts = [];
  const saved = existing.slice();
  const toasts = [];
  const listeners = {};
  let gets = 0;
  const toast = (message) => toasts.push(message);
  const element = () => {
    const children = [];
    return {
      children,
      appendChild: (child) => children.push(child),
      addEventListener() {},
      setAttribute() {},
    };
  };
  const document = {
    getElementById: (id) => {
      if (!els[id]) {
        els[id] = {
          value: values[id] || '', textContent: '', hidden: false, href: '', checked: false,
          children: [],
          get innerHTML() { return this.children.length ? '<li>' : ''; },
          set innerHTML(html) { this.children.length = 0; },
          addEventListener: (type, fn) => { listeners[id + ':' + type] = fn; },
          appendChild(child) { this.children.push(child); },
          setAttribute() {}, focus() {},
        };
      }
      return els[id];
    },
    createElement: element,
    querySelectorAll: () => [],
  };
  const apiJson = (path) => {
    requested.push(path);
    return Promise.resolve({ ok: true, json: () => Promise.resolve({ rows: [], users: [] }) });
  };
  const ReportTools = {
    importLegacyBookmarks: realTools.importLegacyBookmarks,
    endpoint: realTools.endpoint,
    send: (method, path, body) => {
      if (method === 'POST') {
        posts.push(body);
        if (refusal) return Promise.reject(new Error(refusal));
        saved.push({ id: 'n' + saved.length, report: 'history', name: body.name, filters: body.filters, own: true });
        return Promise.resolve({});
      }
      gets += 1;
      return Promise.resolve({ bookmarks: saved.slice() });
    },
  };
  const window = {
    localStorage: { getItem: () => (stored === undefined ? null : stored), setItem() {}, removeItem() {} },
    navigator: {},
  };
  eval(historySource);
  BoardHistoryPage.init('b1');
  const settled = async () => {
    for (let i = 0; i < 100 && gets < 2; i++) await tick();
  };
  const field = (id) => document.getElementById(id);
  const save = async (name) => {
    field('history-bookmark-name').value = name;
    await listeners['history-bookmark-save:click']();
  };
  const listed = () => field('history-bookmarks-list').children.map((li) => li.children[0].textContent);
  return { requested, posts, settled, field, save, listed, toasts };
};
const queryFor = (event, property, user, period, order) => mount({
  'history-event-filter': event, 'history-property-filter': property, 'history-user-filter': user,
  'history-period-filter': period, 'history-order-filter': order,
}).requested[0];

check('board history page: the filters reach the first request',
  queryFor('changed', 'moved', 'ann b', 'latest', 'oldest'),
  '/api/boards/b1/history?event=changed&property=moved&user=ann%20b&order=oldest');
check('board history page: the property is dropped outside the changed event',
  queryFor('comment', 'moved', '', 'latest', 'newest'), '/api/boards/b1/history?event=comment&order=newest');
check('board history page: no filter asks for the plain history path',
  queryFor('', '', '', 'latest', ''), '/api/boards/b1/history');
check('board history page: a period sends both instants',
  /^\/api\/boards\/b1\/history\?from=[^&]+&to=[^&]+$/.test(queryFor('', '', '', 'last-week', '')), true);

const HISTORY_KEY = 'pomb-history-bookmarks-b1';
const legacyBodies = (raw) => JSON.parse(raw).map((b) => ({ report: 'history', name: b.name, filters: b.filters }));
const importLegacy = (post, storage, toast, have, locks) =>
  realTools.importLegacyBookmarks(HISTORY_KEY, post, storage, toast, have, locks, legacyBodies);
const legacyList = (names) => JSON.stringify(names.map((name) => ({ name, filters: {} })));
const storageWith = (raw) => {
  const map = { [HISTORY_KEY]: raw };
  const writes = [];
  return {
    writes,
    getItem: (key) => (key in map ? map[key] : null),
    setItem: (key, value) => { writes.push(JSON.parse(value).map((b) => b.name)); map[key] = value; },
    removeItem: (key) => { delete map[key]; },
  };
};
const replier = (replies) => {
  const sent = [];
  const post = (body) => {
    sent.push(body.name);
    const reply = replies.shift();
    return reply ? Promise.reject(reply) : Promise.resolve();
  };
  return { sent, post };
};
const toaster = () => {
  const seen = [];
  return { seen, toast: (message) => seen.push(message) };
};
const names = (raw) => JSON.parse(raw).map((b) => b.name);
const importLabel = (name) => (text) => name + ' ' + text;

const cases = [];
const testCase = (fn) => cases.push(fn);

const old = JSON.stringify([
  { name: ' Ann moves ', filters: { 'history-event-filter': 'changed', 'history-user-filter': 'ann', stray: 'x', 'history-from': 3 } },
  { name: '   ', filters: {} },
  { name: 'No filters' },
  { filters: { 'history-order-filter': 'oldest' } },
]);

testCase(async () => {
  const page = mount({}, old);
  await page.settled();
  check('board history page: old bookmarks post trimmed bodies with only known filters', page.posts, [
    { report: 'history', name: 'Ann moves', filters: { 'history-event-filter': 'changed', 'history-user-filter': 'ann' } },
    { report: 'history', name: 'No filters', filters: {} },
  ]);
});

testCase(async () => {
  const page = mount({}, '{oops');
  await page.settled();
  check('board history page: a broken old key imports nothing', page.posts, []);
});

testCase(async () => {
  const page = mount({}, '{"a":1}');
  await page.settled();
  check('board history page: an old key that is not a list imports nothing', page.posts, []);
});

testCase(async () => {
  const storage = storageWith(legacyList(['A', 'B', 'C']));
  const { sent, post } = replier([{ status: 409 }, undefined, { status: 400 }]);
  const { seen, toast } = toaster();
  await importLegacy(post, storage, toast);
  const label = importLabel('history_bookmark_import_should_drop_refused_entries_and_toast_once');
  check(label('posts every entry'), sent, ['A', 'B', 'C']);
  check(label('clears the refused entries'), storage.getItem(HISTORY_KEY), null);
  check(label('toasts once with the count'), seen, ['Dropped 2 old bookmarks the board refused.']);
});

testCase(async () => {
  const storage = storageWith(legacyList(['A', 'B', 'C']));
  const { sent, post } = replier([undefined, new TypeError('Failed to fetch')]);
  const { seen, toast } = toaster();
  await importLegacy(post, storage, toast);
  const label = importLabel('history_bookmark_import_should_keep_entries_after_a_network_failure');
  check(label('stops at the failed entry'), sent, ['A', 'B']);
  check(label('keeps the failed and later entries'), names(storage.getItem(HISTORY_KEY)), ['B', 'C']);
  check(label('shows no toast'), seen, []);
});

testCase(async () => {
  const storage = storageWith(legacyList(['A', 'B']));
  const { sent, post } = replier([{ status: 500 }]);
  const { seen, toast } = toaster();
  await importLegacy(post, storage, toast);
  check('a 5xx keeps the failed entry for the next load', names(storage.getItem(HISTORY_KEY)), ['A', 'B']);
  check('a 5xx shows no toast when nothing was refused', seen, []);
  check('a 5xx stops the import', sent, ['A']);
});

testCase(async () => {
  const storage = storageWith(legacyList(['A', 'B', 'C']));
  const { sent, post } = replier([]);
  const { seen, toast } = toaster();
  await importLegacy(post, storage, toast);
  const label = importLabel('history_bookmark_import_should_post_in_order_and_clear_the_key_with_no_toast');
  check(label('posts in order'), sent, ['A', 'B', 'C']);
  check(label('shrinks the key after each post'), storage.writes, [['B', 'C'], ['C']]);
  check(label('clears the key'), storage.getItem(HISTORY_KEY), null);
  check(label('shows no toast'), seen, []);
});

testCase(async () => {
  const label = importLabel('history_bookmark_import_should_keep_entries_on_session_and_rate_limit_replies');
  for (const status of [401, 403, 408, 429]) {
    const storage = storageWith(legacyList(['A', 'B']));
    const { sent, post } = replier([{ status }]);
    const { seen, toast } = toaster();
    await importLegacy(post, storage, toast);
    check(label('keeps the entry after ' + status), names(storage.getItem(HISTORY_KEY)), ['A', 'B']);
    check(label('stops after ' + status), sent, ['A']);
    check(label('shows no toast after ' + status), seen, []);
  }
});

const fakeLocks = () => {
  const held = [];
  let tail = Promise.resolve();
  return {
    held,
    request: (name, fn) => {
      held.push(name);
      const run = tail.then(fn);
      tail = run.catch(() => {});
      return run;
    },
  };
};
const sharedStorage = (raw) => {
  const map = { [HISTORY_KEY]: raw };
  return {
    getItem: (key) => (key in map ? map[key] : null),
    setItem: (key, value) => { map[key] = value; },
    removeItem: (key) => { delete map[key]; },
  };
};
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

testCase(async () => {
  const storage = sharedStorage(legacyList(['A', 'B', 'C']));
  const locks = fakeLocks();
  const sent = [];
  const post = (body) => tick().then(() => { sent.push(body.name); });
  const { toast } = toaster();
  await Promise.all([
    importLegacy(post, storage, toast, () => [], locks),
    importLegacy(post, storage, toast, () => [], locks),
  ]);
  const label = importLabel('history_bookmark_import_should_post_each_entry_once_across_tabs');
  check(label('posts each entry once'), sent, ['A', 'B', 'C']);
  check(label('locks the per-board name'), locks.held, [HISTORY_KEY, HISTORY_KEY]);
  check(label('clears the key'), storage.getItem(HISTORY_KEY), null);
});

testCase(async () => {
  const storage = storageWith(legacyList(['A', 'B', 'C']));
  const { sent, post } = replier([]);
  const { seen, toast } = toaster();
  await importLegacy(post, storage, toast, () => ['A', 'C']);
  const label = importLabel('history_bookmark_import_should_skip_entries_already_on_the_board');
  check(label('posts only the missing entry'), sent, ['B']);
  check(label('drops the skipped entries'), storage.getItem(HISTORY_KEY), null);
  check(label('shows no toast'), seen, []);
});

testCase(async () => {
  const storage = storageWith(legacyList(['A', 'B']));
  const { sent, post } = replier([{ status: 500 }]);
  const { toast } = toaster();
  await importLegacy(post, storage, toast, () => ['A']);
  const label = importLabel('history_bookmark_import_should_keep_an_entry_until_its_post_succeeds');
  check(label('skips the known entry'), sent, ['B']);
  check(label('keeps the failed entry'), names(storage.getItem(HISTORY_KEY)), ['B']);
});

testCase(async () => {
  const storage = storageWith(legacyList(['A']));
  const { sent, post } = replier([]);
  const { toast } = toaster();
  await importLegacy(post, storage, toast, () => [], undefined);
  const label = importLabel('history_bookmark_import_should_run_without_navigator_locks');
  check(label('posts the entry'), sent, ['A']);
  check(label('clears the key'), storage.getItem(HISTORY_KEY), null);
});

testCase(async () => {
  const rows = [{ kind: 'change', task: 'T', user: 'ann', time: '2026-10-28T10:00:00Z', event: 'moved' }];
  const reply = (status, body) => ({ ok: status < 400, status, json: () => Promise.resolve(body) });
  fetchReplies.push(reply(200, { rows, users: [] }), reply(400, {}), reply(200, { rows, users: [] }));
  BoardHistoryPage.init('b1');
  await tick();
  await tick();
  const name = 'history_feed_should_empty_when_a_reload_fails';
  check(name + ' fills the feed on the first load', elements['history-feed'].innerHTML !== '', true);
  await handlers['history-reload']();
  check(name + ' empties the feed after the failure', elements['history-feed'].innerHTML, '');
  check(name + ' shows the failure', elements['history-status'].textContent.indexOf('Could not load'), 0);
  await handlers['history-reload']();
  check(name + ' fills the feed again after a later success', elements['history-feed'].innerHTML !== '', true);
});

testCase(async () => {
  const page = mount({}, undefined, 'The board holds 50 bookmarks.',
    [{ id: 'e1', report: 'history', name: 'Earlier', filters: {}, own: true }]);
  await page.settled();
  await page.save('Weekly');
  const label = importLabel('history_bookmark_save_should_keep_the_name_when_the_board_refuses_it');
  check(label('posts the name'), page.posts.map((b) => b.name), ['Weekly']);
  check(label('keeps the typed name'), page.field('history-bookmark-name').value, 'Weekly');
  check(label('keeps the list as it was'), page.listed(), ['Earlier']);
  check(label('toasts the refusal'), page.toasts, ['The board holds 50 bookmarks.']);
});

testCase(async () => {
  const page = mount({});
  await page.settled();
  await page.save('Weekly');
  const label = importLabel('history_bookmark_save_should_empty_the_name_and_list_the_bookmark');
  check(label('empties the name field'), page.field('history-bookmark-name').value, '');
  check(label('lists the new bookmark'), page.listed(), ['Weekly']);
  check(label('shows no toast'), page.toasts, []);
});

cases.reduce((chain, fn) => chain.then(fn), Promise.resolve()).then(() => {
  finish();
});

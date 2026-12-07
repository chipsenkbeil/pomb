const { CARD_KIND } = require('../../static/pure.js');
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const start = src.indexOf('  var BoardChrome = {');
const end = src.indexOf('\n  };', start) + '\n  };'.length;
if (start < 0 || end < start) throw new Error('BoardChrome not found');
const historyStart = src.indexOf('  var BoardHistoryPage = (function () {');
const historyEnd = src.indexOf('  // Calendar report: tasks laid out by due date', historyStart);
if (historyStart < 0 || historyEnd < historyStart) throw new Error('BoardHistoryPage not found');

const select = (value, values = ['', 'e1']) => ({
  tagName: 'SELECT', value, options: values.map((v) => ({ value: v })), dataset: {}, appendChild: () => {},
});

const epicSelect = () => ({
  ...select(''),
  added: [],
  set textContent(text) { this.added = []; },
  appendChild(option) { this.added.push(option.textContent); },
});

const card = (id, kind, parent) => {
  const tag = parent ? { dataset: { epicId: parent } } : null;
  return {
    dataset: { taskId: id, kind, labels: '[]', filterFields: '{}', memberIds: '', dueAt: '' },
    style: {},
    classList: { toggle: () => {} },
    querySelector: (sel) => (sel === '.card-epic-tag' ? tag : null),
    closest: () => null,
  };
};

const store = () => {
  const m = {};
  return {
    getItem: (k) => (k in m ? m[k] : null),
    setItem: (k, v) => { m[k] = String(v); },
    removeItem: (k) => { delete m[k]; },
  };
};

const fakeServer = () => {
  const server = { list: [], posts: 0, fail: '', mounts: 0, postsAtMount: -1, config: null };
  server.ReportTools = {
    endpoint: (board, id) => '/api/boards/' + board + '/report-bookmarks' + (id ? '/' + id : ''),
    mount: (config) => {
      server.mounts += 1;
      server.postsAtMount = server.posts;
      server.config = config;
    },
    send: (method, url, body) => {
      if (server.fail === method) return Promise.reject(Object.assign(new Error('The board refused it.'), { status: 500 }));
      if (method === 'GET') return Promise.resolve({ bookmarks: server.list.map((b) => ({ ...b })) });
      if (method !== 'POST') throw new Error('the page never sends ' + method);
      server.posts += 1;
      const saved = { id: 'bm' + server.posts, own: true, shared: false, shortcut: false, ...body };
      server.list.push(saved);
      return Promise.resolve({ ...saved });
    },
  };
  return server;
};

const load = (localStorage, server = fakeServer()) => {
  const cards = [card('e1', 'epic'), card('e2', 'epic'), card('1', '', 'e1'), card('2', '', 'e2'), card('3', '')];
  const radios = ['hide', 'collapse'].map((value) => {
    let on = value === 'hide';
    return {
      value,
      get checked() { return on; },
      set checked(next) {
        if (next) radios.forEach((r) => r.clear());
        on = next;
      },
      clear: () => { on = false; },
    };
  });
  const boxes = ['a', 'b'].map((value) => ({ value, checked: false }));
  const team = { ...select('', ['', 'red', 'blue']), dataset: { fieldKey: 'team' } };
  const els = {
    'f-user': select('all', ['all', 'u1']),
    'f-color': select('all', ['all', 'red']),
    'f-date': select('all'),
    'f-epic': epicSelect(),
    'f-label-mode': select('and', ['and', 'or']),
    'f-owner': { value: '' },
    'f-hide-epics': { checked: false },
    'filter-remember': { checked: false },
    'filter-btn': { classList: { toggle: () => {} } },
    'filter-reset': { hidden: true },
    'filter-reset-panel': { hidden: true },
    'filter-panel': { hidden: true },
    'filter-bookmarks': {},
  };
  const owners = [{ value: 'Ann', dataset: { owner: 'u1' } }];
  const document = {
    getElementById: (id) => els[id] || null,
    createElement: () => ({}),
    querySelector: (sel) => {
      const named = /^input\[name="f-fold"\]:checked$/.exec(sel);
      if (named) return radios.find((r) => r.checked) || null;
      const value = /^input\[name="f-fold"\]\[value="(.*)"\]$/.exec(sel);
      return value ? radios.find((r) => r.value === value[1]) || null : null;
    },
    querySelectorAll: (sel) => {
      if (sel === '.task-card') return cards;
      if (sel === 'input[name="f-label"]') return boxes;
      if (sel === 'input[name="f-label"]:checked') return boxes.filter((b) => b.checked);
      if (sel === '.f-field') return [team];
      if (sel === '#f-owner-list option') return owners;
      return [];
    },
  };
  const window = { localStorage, sessionStorage: store(), navigator: {} };
  const boardId = () => 'b1';
  const ReportTools = server.ReportTools;
  const toasts = [];
  const preamble = 'let cssEscape = function (s) { return s; }; let cardEstimateMinutes = function () { return 0; };' +
    'let setSumBadge = function () {}; let syncWarningLine = function () {}; let toast = function (m) { toasts.push(m); };' +
    'var escapeHtml = String; var BoardHistoryPage;';
  const history = src.slice(historyStart, historyEnd);
  const chrome = eval('(function () {' + preamble + history + src.slice(start, end) + '\n return BoardChrome; })()');
  chrome.epics = [{ id: 'e1', name: 'One' }, { id: 'e2', name: 'Two' }];
  chrome.epicsLoaded = true;
  chrome.initFilterBookmarks();
  return { chrome, cards, els, radios, boxes, team, server, toasts };
};

const { check, finish } = require('./support/check.js');
const flush = () => new Promise((resolve) => setImmediate(resolve));
const shown = (page) => page.cards.filter((c) => c.style.display !== 'none').map((c) => c.dataset.taskId);
const checked = (page) => page.radios.filter((r) => r.checked).map((r) => r.value);
const saveAs = (page, label) => {
  const { config } = page.server;
  page.server.list.push({ id: 'bm' + label, own: true, report: config.report, name: label, filters: config.getFilters() });
};
const apply = (page, index) => page.server.config.applyFilters(page.server.list[index].filters);

(async () => {
  const local = store();
  const page = load(local);
  await flush();
  check('filter_bookmarks_mount mounts the report drawer once', page.server.mounts, 1);
  check('filter_bookmarks_mount names the panel host without shortcuts', [
    page.server.config.report, page.server.config.boardId, page.server.config.hostId, page.server.config.shortcuts,
  ], ['board', 'b1', 'filter-bookmarks', false]);
  page.chrome.setEpicFilter('e1');
  page.chrome.setRadio('f-fold', 'collapse');
  saveAs(page, 'epic one');
  page.chrome.setEpicFilter('');
  page.chrome.setRadio('f-fold', 'hide');
  saveAs(page, 'plain');
  const saved = page.server.list;
  check('bookmark_should_restore_the_epic stores the epic', saved.map((b) => b.filters.epic), ['e1', '']);

  page.chrome.setEpicFilter('');
  page.chrome.applyFilter();
  apply(page, 0);
  check('bookmark_should_restore_the_epic sets the filter', page.chrome.epicFilter, 'e1');
  check('bookmark_should_restore_the_epic sets the select', page.els['f-epic'].value, 'e1');
  check('bookmark_should_restore_the_epic filters the board', shown(page), ['e1', '1']);
  check('bookmark_should_restore_the_epic refills the select', page.els['f-epic'].added, ['Show all', 'One', 'Two']);

  check('bookmark_link_opens_the_panel shows the filter panel when a bookmark applies', page.els['filter-panel'].hidden, false);

  apply(page, 1);
  check('bookmark_should_clear_the_epic clears a saved empty epic', page.chrome.epicFilter, '');
  check('bookmark_should_clear_the_epic clears the select', page.els['f-epic'].value, '');
  check('bookmark_should_clear_the_epic shows the whole board', shown(page), ['e1', 'e2', '1', '2', '3']);

  page.chrome.setEpicFilter('e2');
  page.chrome.setRadio('f-fold', 'collapse');
  page.server.list = [{ id: 'old', own: true, report: 'board', name: 'old', filters: { user: 'all', color: 'all', date: 'all', labels: [] } }];
  apply(page, 0);
  check('bookmark_should_clear_the_epic clears for a bookmark with no epic field', page.chrome.epicFilter, '');
  check('bookmark_should_restore_the_fold_mode defaults an old bookmark to hide', checked(page), ['hide']);

  page.server.list = saved;
  check('bookmark_should_restore_the_fold_mode stores the mode', saved.map((b) => b.filters.fold), ['collapse', 'hide']);
  apply(page, 0);
  check('bookmark_should_restore_the_fold_mode restores collapse', checked(page), ['collapse']);
  apply(page, 1);
  check('bookmark_should_restore_the_fold_mode restores hide', checked(page), ['hide']);

  const down = store();
  down.setItem('pomb-filter-bookmarks:b1', JSON.stringify([{ name: 'kept', user: 'all' }]));
  const failing = fakeServer();
  failing.fail = 'GET';
  const blocked = load(down, failing);
  await flush();
  check('legacy_filter_bookmarks_convert waits for a failed load', failing.posts, 0);
  check('legacy_filter_bookmarks_convert keeps the browser key after a failed load', down.getItem('pomb-filter-bookmarks:b1') !== null, true);
  check('legacy_filter_bookmarks_convert tells about a failed load', blocked.toasts, ['Could not load the bookmarks.']);
  check('legacy_filter_bookmarks_convert still mounts the drawer after a failed load', failing.mounts, 1);

  const round = load(store());
  await flush();
  round.chrome.setRadio('f-user', 'u1');
  round.chrome.setRadio('f-color', 'red');
  round.chrome.setOwner('u1');
  round.chrome.setLabelMode('or');
  round.chrome.setFilterFields({ team: 'blue' });
  round.chrome.setHideEpics(true);
  round.chrome.setEpicFilter('e2');
  round.chrome.setRadio('f-fold', 'collapse');
  round.boxes[1].checked = true;
  const filters = round.chrome.bookmarkFilters();
  check('filter_bookmark_filters_round_trip sends strings and lists', filters, {
    user: 'u1', owner: 'u1', color: 'red', date: 'all', labelMode: 'or', epic: 'e2', fold: 'collapse',
    labels: ['b'], hideEpics: 'true', 'field:team': 'blue',
  });
  round.chrome.resetFilter();
  check('filter_bookmark_filters_round_trip starts from a reset panel', round.chrome.bookmarkFilters().hideEpics, 'false');
  round.chrome.applyBookmarkFilters(JSON.parse(JSON.stringify(filters)));
  check('filter_bookmark_filters_round_trip restores the panel', round.chrome.bookmarkFilters(), filters);
  check('filter_bookmark_filters_round_trip restores the custom field', round.team.value, 'blue');
  check('filter_bookmark_filters_round_trip restores the label box', round.boxes.map((b) => b.checked), [false, true]);

  const old = JSON.stringify([
    { name: ' Ann open ', user: 'u1', owner: 'u1', color: 'red', date: 'all', labels: ['a'], labelMode: 'or', fields: { team: 'red' }, hideEpics: true, epic: 'e1', fold: 'collapse' },
    { name: '', user: 'all' },
    { name: 'bare', user: 'all' },
    null,
  ]);
  check('legacy_filter_bookmarks_convert turns old entries into bodies', round.chrome.legacyFilterBookmarkBodies(old), [
    {
      report: 'board',
      name: 'Ann open',
      filters: {
        user: 'u1', owner: 'u1', color: 'red', date: 'all', labelMode: 'or', epic: 'e1', fold: 'collapse',
        labels: ['a'], hideEpics: 'true', 'field:team': 'red',
      },
    },
    { report: 'board', name: 'bare', filters: { user: 'all', hideEpics: 'false' } },
  ]);
  check('legacy_filter_bookmarks_convert drops a broken key', round.chrome.legacyFilterBookmarkBodies('{oops'), []);
  check('legacy_filter_bookmarks_convert drops a key that is not a list', round.chrome.legacyFilterBookmarkBodies('{"a":1}'), []);

  const legacy = store();
  legacy.setItem('pomb-filter-bookmarks:b1', old);
  const imported = load(legacy);
  await flush();
  check('legacy_filter_bookmarks_convert uploads each old entry once', imported.server.list.map((b) => b.name), ['Ann open', 'bare']);
  check('legacy_filter_bookmarks_convert clears the browser key', legacy.getItem('pomb-filter-bookmarks:b1'), null);
  check('legacy_filter_bookmarks_convert mounts the drawer after the upload', [imported.server.mounts, imported.server.postsAtMount], [1, 2]);
  load(legacy, imported.server);
  await flush();
  check('legacy_filter_bookmarks_convert uploads nothing on the next load', imported.server.posts, 2);
  check('legacy_filter_bookmarks_convert mounts again on the next load', imported.server.mounts, 2);

  finish();
})();

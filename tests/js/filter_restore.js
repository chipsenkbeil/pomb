const { CARD_KIND } = require('../../static/pure.js');
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const start = src.indexOf('  var BoardChrome = {');
const end = src.indexOf('\n  };', start) + '\n  };'.length;
if (start < 0 || end < start) throw new Error('BoardChrome not found');

const store = () => {
  const m = {};
  return {
    getItem: (k) => (k in m ? m[k] : null),
    setItem: (k, v) => { m[k] = String(v); },
    removeItem: (k) => { delete m[k]; },
  };
};

const accountStore = () => {
  const account = {
    held: {},
    puts: [],
    toasts: [],
    status: 200,
    set: (board, filter) => {
      if (filter) account.held[board] = filter; else delete account.held[board];
    },
  };
  return account;
};

const load = (sessionStorage, account) => {
  const localStorage = {
    touched: [],
    getItem(k) { this.touched.push(k); return null; },
    setItem(k) { this.touched.push(k); },
    removeItem(k) { this.touched.push(k); },
  };
  const boxes = [];
  const remember = { checked: false };
  const els = {
    'f-user': { tagName: 'SELECT', value: 'all', options: [], dataset: {} },
    'f-color': { tagName: 'SELECT', value: 'all', options: [], dataset: {} },
    'f-date': { tagName: 'SELECT', value: 'all', options: [], dataset: {} },
    'f-hide-epics': { checked: false },
    'f-label-mode': { value: 'and' },
    'filter-remember': remember,
    'filter-panel': { dataset: { remembered: account.held.b1 || '' } },
    'filter-labels-list': {
      appendChild: (label) => { boxes.push(label.input); },
      querySelectorAll: () => boxes,
    },
  };
  const document = {
    getElementById: (id) => els[id] || null,
    querySelector: () => null,
    querySelectorAll: (sel) => (sel === 'input[name="f-label"]:checked' ? boxes.filter((b) => b.checked) : []),
    createElement: (tag) => {
      const el = { tag, checked: false };
      el.appendChild = (child) => { if (child.tag === 'input') el.input = child; };
      return el;
    },
    createTextNode: () => ({}),
  };
  const window = { sessionStorage, localStorage };
  const boardId = () => 'b1';
  const toast = (message) => { account.toasts.push(message); };
  const api = (path, method, body) => {
    account.puts.push([path, method, body]);
    if (account.status === 0) return Promise.reject(new Error('offline'));
    if (account.status === 200) account.set(body.remembered_filter.board_id, body.remembered_filter.filter);
    return Promise.resolve({ ok: account.status === 200 });
  };
  const chrome = eval('(function () {' + src.slice(start, end) + '\n return BoardChrome; })()');
  chrome.applyFilter = () => {};
  return { chrome, boxes, remember, els, list: els['filter-labels-list'], local: localStorage };
};

const { check, finish } = require('./support/check.js');
const flush = () => new Promise((resolve) => setImmediate(resolve));
const options = [{ value: 'all', textContent: 'all' }, { value: 'timer', textContent: 'timer' }];

(async () => {
  const session = store();
  const account = accountStore();

  let page = load(session, account);
  page.chrome.addLabelOption(page.list, 'needs:human').checked = true;
  page.chrome.maybeSaveFilter();
  await flush();
  check('nothing is sent with remember off', account.puts, []);

  page = load(session, account);
  page.chrome.restoreFilter();
  page.chrome.addLabelOption(page.list, 'other');
  page.chrome.restoreLabelFilter();
  check('label missing from the board list stays checked', page.chrome.filterLabels(), ['needs:human']);
  check('remember stays off', page.remember.checked, false);

  page.boxes.forEach((b) => { b.checked = false; });
  page.chrome.maybeSaveFilter();
  page = load(session, account);
  page.chrome.restoreFilter();
  page.chrome.restoreLabelFilter();
  check('cleared filter stays cleared', page.chrome.filterLabels(), []);

  page = load(session, account);
  page.els['f-user'].options = options;
  page.els['f-user'].value = 'timer';
  page.chrome.maybeSaveFilter();
  page = load(session, account);
  page.els['f-user'].options = options;
  page.chrome.restoreFilter();
  check('select filter restored', page.els['f-user'].value, 'timer');

  const kept = store();
  page = load(kept, account);
  page.els['f-hide-epics'].checked = true;
  page.chrome.maybeSaveFilter();
  page = load(kept, account);
  page.chrome.restoreFilter();
  check('a_restored_filter_keeps_hide_epics: a restored filter brings Hide epics back on', page.els['f-hide-epics'].checked, true);

  page = load(kept, account);
  page.els['f-label-mode'].value = 'or';
  page.chrome.maybeSaveFilter();
  page = load(kept, account);
  page.chrome.restoreFilter();
  check('a_restored_filter_keeps_the_label_mode: a restored filter brings the or mode back', page.els['f-label-mode'].value, 'or');

  page = load(store(), account);
  page.chrome.restoreFilter();
  check('new tab starts unfiltered', page.els['f-user'].value, 'all');

  const sent = accountStore();
  page = load(store(), sent);
  page.remember.checked = true;
  page.chrome.addLabelOption(page.list, 'x').checked = true;
  page.chrome.maybeSaveFilter();
  await flush();
  check('remember sends the state for this board', [sent.puts.length, sent.puts[0][0], sent.puts[0][1], sent.puts[0][2].remembered_filter.board_id], [1, '/api/settings', 'PUT', 'b1']);
  page.chrome.maybeSaveFilter();
  await flush();
  check('an unchanged state is sent once', sent.puts.length, 1);

  page = load(store(), sent);
  page.chrome.restoreFilter();
  page.chrome.restoreLabelFilter();
  check('remembered_filter_restores_from_the_panel: a new tab restores the board\'s own state', [page.chrome.filterLabels(), page.remember.checked], [['x'], true]);

  page = load(store(), sent);
  page.chrome.restoreFilter();
  page.remember.checked = false;
  page.chrome.maybeSaveFilter();
  await flush();
  check('turning remember off sends null for this board', [sent.puts.length, sent.puts[1][2]], [2, { remembered_filter: { board_id: 'b1', filter: null } }]);
  page = load(store(), sent);
  page.chrome.restoreFilter();
  check('a forgotten filter does not come back', [page.remember.checked, page.chrome.filterLabels()], [false, []]);

  const refusing = accountStore();
  refusing.status = 400;
  page = load(store(), refusing);
  page.remember.checked = true;
  page.chrome.maybeSaveFilter();
  await flush();
  check('a refused save tells the user', refusing.toasts.length, 1);
  page.chrome.maybeSaveFilter();
  await flush();
  check('a refused save is sent again on the next change', refusing.puts.length, 2);

  const offline = accountStore();
  offline.status = 0;
  page = load(store(), offline);
  page.remember.checked = true;
  page.chrome.maybeSaveFilter();
  await flush();
  check('a save that never arrives tells the user', offline.toasts.length, 1);

  const global = accountStore();
  page = load(store(), global);
  page.remember.checked = true;
  page.chrome.maybeSaveFilter();
  await flush();
  page.chrome.restoreFilter();
  page.remember.checked = false;
  page.chrome.maybeSaveFilter();
  await flush();
  check('remembered_filter_never_uses_the_global_key: the browser key is never read or written', page.local.touched, []);

  finish();
})();

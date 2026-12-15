const { slice } = require('./support/slice.js');

const calls = [];
let reply = null;
const apiJson = (url, method, body) => {
  calls.push([method, url, body]);
  return Promise.resolve(reply(url, method));
};
const jsonIfJson = (res) => (res.ok ? Promise.resolve(res.body) : null);
const refusalMessage = (res) => Promise.resolve(res.message);

const makeEl = (id) => {
  const handlers = {};
  const el = {
    id: id,
    hidden: false,
    value: '',
    disabled: false,
    className: '',
    children: [],
    attrs: {},
    text: '',
    addEventListener: (type, fn) => { handlers[type] = fn; },
    fire: (type, event) => handlers[type](event || {}),
    appendChild: (child) => { el.children.push(child); },
    setAttribute: (name, value) => { el.attrs[name] = value; },
  };
  Object.defineProperty(el, 'textContent', {
    get: () => el.text,
    set: (v) => { el.text = v; if (v === '') el.children = []; },
  });
  return el;
};

const ids = ['bs-archived-panel', 'bs-archived-back', 'bs-archived-search', 'bs-archived-list', 'bs-archived-empty', 'bs-archived-error', 'bs-all'];
const els = {};
ids.forEach((id) => { els[id] = makeEl(id); });
const document = {
  getElementById: (id) => els[id] || null,
  createElement: () => makeEl(''),
};
const link = makeEl('');
const mainParts = [makeEl(''), els['bs-all'], link, makeEl('')];
const dropdown = {
  querySelector: () => link,
  querySelectorAll: () => mainParts,
};

const helpers = eval('(() => {' + slice('  const archivedBoardMatches', '  function initBoardsDropdown') + 'return { archivedBoardMatches, unarchiveRequest, initArchivedPanel }; })()');
const { archivedBoardMatches, unarchiveRequest, initArchivedPanel } = helpers;

const { check, finish } = require('./support/check.js');
const flush = () => new Promise((resolve) => setImmediate(resolve));

const boards = [
  { id: 'a', name: 'Alpha', archived: true, role: 'owner' },
  { id: 'b', name: 'Beta', archived: false, role: 'owner' },
  { id: 'c', name: 'alpine Garden', archived: true, role: 'owner' },
  { id: 'd', name: 'Delta' },
];
const names = (list) => list.map((b) => b.id);

check('list.keeps.only.archived.boards: an empty query keeps every archived board and no other', names(archivedBoardMatches(boards, '')), ['a', 'c']);
check('list.keeps.only.archived.boards: a board with no archived flag is dropped', archivedBoardMatches([{ id: 'd', name: 'Delta' }], ''), []);
check('list.keeps.only.archived.boards: a non-boolean archived value is dropped', archivedBoardMatches([{ id: 'e', name: 'E', archived: 'true' }], ''), []);
check('no list means no boards', archivedBoardMatches(null, 'x'), []);
check('search.narrows.the.archived.list: the query matches any case', names(archivedBoardMatches(boards, 'ALPH')), ['a']);
check('search.narrows.the.archived.list: the query matches inside the name', names(archivedBoardMatches(boards, 'garden')), ['c']);
check('search.narrows.the.archived.list: the query is trimmed', names(archivedBoardMatches(boards, '  alp ')), ['a', 'c']);
check('search.narrows.the.archived.list: a whitespace-only query keeps them all', names(archivedBoardMatches(boards, '   ')), ['a', 'c']);
check('search.narrows.the.archived.list: an archived board with no name never matches a query', archivedBoardMatches([{ id: 'f', archived: true }], 'x'), []);
check('search never reveals an active board', archivedBoardMatches(boards, 'beta'), []);
check('unarchive.request.puts.archived.false: the request is a PUT of the config', unarchiveRequest('b1'), { url: '/api/boards/b1/config', method: 'PUT', body: { archived: false } });
check('unarchive.request.puts.archived.false: the id is escaped', unarchiveRequest('a/b').url, '/api/boards/a%2Fb/config');

const rowNames = () => els['bs-archived-list'].children.map((li) => li.children[0].text);
const clickLink = () => {
  const event = { prevented: false, preventDefault: () => { event.prevented = true; } };
  link.fire('click', event);
  return event;
};
const okList = () => (url, method) => (method === 'GET' ? { ok: true, body: boards } : { ok: true });

const reset = initArchivedPanel(dropdown);
reply = okList();
const event = clickLink();
check('the archived link does not navigate', event.prevented, true);
check('the panel opens and the main parts hide', [els['bs-archived-panel'].hidden, mainParts.map((p) => p.hidden)], [false, [true, true, true, true]]);
check('the list is fetched with archived boards included', calls[0], ['GET', '/api/boards?include_archived=true', undefined]);
check('nothing shows as empty while the list loads', els['bs-archived-empty'].hidden, true);
flush().then(() => {
  check('the panel lists only the archived boards', rowNames(), ['Alpha', 'alpine Garden']);
  check('the empty line stays hidden with rows', els['bs-archived-empty'].hidden, true);

  els['bs-archived-search'].value = 'garden';
  els['bs-archived-search'].fire('input');
  check('typing in the search box narrows the rows', rowNames(), ['alpine Garden']);
  els['bs-archived-search'].value = 'nothing';
  els['bs-archived-search'].fire('input');
  check('a search with no match shows the empty line', [rowNames(), els['bs-archived-empty'].hidden], [[], false]);
  els['bs-archived-search'].value = '';
  els['bs-archived-search'].fire('input');

  const alphaBtn = els['bs-archived-list'].children[0].children[1];
  reply = () => ({ ok: false, message: 'Not allowed.' });
  alphaBtn.fire('click');
  return flush().then(() => {
    check('a refused unarchive sends the PUT', calls[1], ['PUT', '/api/boards/a/config', { archived: false }]);
    check('a refused unarchive shows the refusal in the panel', [els['bs-archived-error'].hidden, els['bs-archived-error'].text], [false, 'Could not unarchive board. Not allowed.']);
    check('a refused unarchive keeps the row and re-enables the button', [rowNames(), alphaBtn.disabled], [['Alpha', 'alpine Garden'], false]);

    reply = () => ({ ok: true });
    alphaBtn.fire('click');
    return flush().then(() => {
      check('an unarchive clears the earlier error', els['bs-archived-error'].hidden, true);
      check('an unarchived board leaves the archived list', rowNames(), ['alpine Garden']);
      const added = els['bs-all'].children.map((li) => [li.attrs['data-board-id'], li.attrs['data-board-name'], li.children[0].href]);
      check('an unarchived board joins the boards list', added, [['a', 'Alpha', '/b/a']]);
    });
  });
}).then(() => {
  reset();
  check('closing the menu restores the main parts and hides the panel', [els['bs-archived-panel'].hidden, mainParts.map((p) => p.hidden)], [true, [false, false, false, false]]);
  els['bs-archived-back'].fire('click');
  check('the back button hides the panel', els['bs-archived-panel'].hidden, true);

  reply = () => ({ ok: false, message: 'x' });
  clickLink();
  return flush();
}).then(() => {
  check('a failed load shows an error and not the empty line', [els['bs-archived-error'].text, els['bs-archived-error'].hidden, els['bs-archived-empty'].hidden], ['Could not load archived boards.', false, true]);

  els['bs-archived-back'].fire('click');
  reply = okList();
  clickLink();
  els['bs-archived-back'].fire('click');
  return flush();
}).then(() => {
  check('a load that finishes after the panel closed draws nothing', rowNames(), []);

  const mixed = [
    { id: 'm', name: 'Joined', archived: true, role: 'member' },
    { id: 'o', name: 'Mine', archived: true, role: 'owner' },
  ];
  reply = (url, method) => (method === 'GET' ? { ok: true, body: mixed } : { ok: true });
  clickLink();
  return flush().then(() => {
    const rows = els['bs-archived-list'].children;
    check('archived_panel_should_hide_unarchive_for_a_joined_board: every archived board is listed', rowNames(), ['Joined', 'Mine']);
    check('archived_panel_should_hide_unarchive_for_a_joined_board: a member row has only its link', rows[0].children.length, 1);
    check('archived_panel_should_hide_unarchive_for_a_joined_board: an owner row has the Unarchive button', [rows[1].children.length, rows[1].children[1].text], [2, 'Unarchive']);
    finish();
  });
});

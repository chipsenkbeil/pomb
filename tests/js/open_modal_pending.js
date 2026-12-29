const { escapeHtml } = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');
const { slice, block } = require('./support/slice.js');
const { settle } = require('./support/modal_page.js');

const makePage = () => {
  const page = {
    html: '',
    openTask: null,
    tiles: {},
    fetched: [],
    waiting: [],
    rendered: [],
    closes: 0,
    locks: 0,
    clicks: {},
  };

  const root = {
    set innerHTML(html) {
      page.html = html;
      page.clicks = {};
    },
    querySelector: (selector) => {
      if (selector === '[data-pending-retry]' && !page.html.includes('data-pending-retry')) return null;
      return { addEventListener: (type, handler) => { page.clicks[selector] = handler; } };
    },
  };

  page.document = {
    body: { classList: { add: () => { page.locks++; } } },
    getElementById: () => root,
    querySelector: (selector) => {
      if (selector === '#modal-root .task-modal') return page.openTask ? { dataset: { taskId: page.openTask } } : null;
      if (selector === '#modal-root .task-modal-pending') {
        const found = /task-modal-pending[^>]*data-task-id="([^"]*)"/.exec(page.html);
        return found ? { dataset: { taskId: found[1] } } : null;
      }
      const tile = /^\.task-card\[data-task-id="([^"]*)"\]$/.exec(selector);
      return tile && page.tiles[tile[1]] ? { dataset: { taskName: page.tiles[tile[1]] } } : null;
    },
  };

  page.fetchModalHtml = (taskId) => {
    page.fetched.push(taskId);
    return new Promise((resolve, reject) => { page.waiting.push({ taskId, resolve, reject }); });
  };
  page.renderModal = (taskId, html, keepDirty, commentId) => {
    page.rendered.push([taskId, html, keepDirty, commentId]);
    page.html = html;
    page.openTask = taskId;
  };
  page.closeModal = () => {
    page.closes++;
    page.html = '';
  };
  const lastAsk = (taskId) => page.waiting.filter((w) => w.taskId === taskId).pop();
  page.reply = (taskId, html) => lastAsk(taskId).resolve(html);
  page.fail = (taskId) => lastAsk(taskId).reject(500);
  return page;
};

const load = (page) => {
  const body = [
    'let modalSubviewOpen = true;',
    'const modalTaskId = () => (document.querySelector("#modal-root .task-modal") || { dataset: {} }).dataset.taskId || null;',
    slice('  const cardTileTitle', '  function refreshModal'),
    'return { openModal, subview: () => modalSubviewOpen };',
  ].join('\n');
  const stubs = {
    document: page.document,
    escapeHtml,
    cssEscape: (s) => s,
    fetchModalHtml: page.fetchModalHtml,
    renderModal: page.renderModal,
    closeModal: page.closeModal,
  };
  return new Function(...Object.keys(stubs), body)(...Object.values(stubs));
};

const loadBoardGuards = (page) => {
  const body = [
    'let dragging = false;',
    'const live = ({ holds: 0, reloadHeld: false, ' + slice('    busy() {', '  };\n\n  if (document.readyState') + '});',
    block('  function selectionBlocked() {'),
    'return { live, selectionBlocked };',
  ].join('\n');
  const matching = (selector) => selector.split(', ')
    .map((part) => page.document.querySelector(part))
    .find(Boolean) || null;
  const reloads = { count: 0 };
  const stubs = {
    document: { querySelector: matching },
    window: {
      location: { reload: () => { reloads.count++; } },
      setInterval: () => 1,
      clearInterval: () => {},
    },
    BOARD_LIVE_IDLE_POLL_MS: 1000,
  };
  return Object.assign(new Function(...Object.keys(stubs), body)(...Object.values(stubs)), { reloads });
};

const run = async () => {
  const page = makePage();
  const modal = load(page);
  page.tiles.t1 = 'Write <b>docs</b>';

  const first = modal.openModal('t1');
  check('a click asks for the card once', page.fetched, ['t1']);
  check('the dialog is up before the fetch resolves', page.html.includes('task-modal-pending'), true);
  check('the dialog shows the tile title, escaped', page.html.includes('Write &lt;b&gt;docs&lt;/b&gt;'), true);
  check('the dialog shows a loading indicator', page.html.includes('tm-pending-spinner') && page.html.includes('Loading the card'), true);
  check('the dialog is marked busy', page.html.includes('aria-busy="true"'), true);
  check('the board scroll is locked at once', page.locks, 1);
  check('the pending dialog fills nothing yet', page.rendered, []);
  check('the pending dialog clears the sub-view flag', modal.subview(), false);
  page.reply('t1', '<modal t1>');
  await first;
  check('the reply fills the same dialog through one render', page.rendered, [['t1', '<modal t1>', undefined, undefined]]);
  check('the reply opens no second dialog', page.locks, 1);

  page.html = '';
  page.openTask = null;
  const failing = modal.openModal('t2', true, 'c9');
  page.fail('t2');
  await failing;
  check('a failed fetch shows an error in the dialog', page.html.includes('Could not open this card.'), true);
  check('a failed fetch offers a retry', page.html.includes('data-pending-retry'), true);
  check('a failed fetch is no longer busy', page.html.includes('aria-busy="false"'), true);
  check('a failed fetch renders nothing', page.rendered.length, 1);
  check('the title falls back when the card has no tile', page.html.includes('Opening card'), true);
  page.clicks['[data-pending-retry]']();
  check('a retry shows the loading dialog again', page.html.includes('Loading the card'), true);
  check('a retry asks for the card again', page.fetched, ['t1', 't2', 't2']);
  page.reply('t2', '<modal t2>');
  await settle();
  const renderedFor = (taskId) => page.rendered.find((entry) => entry[0] === taskId);
  check('a retry that resolves fills the dialog with the same flags', renderedFor('t2'), ['t2', '<modal t2>', true, 'c9']);

  page.html = '';
  page.openTask = null;
  const stale = modal.openModal('t3');
  const second = modal.openModal('t4');
  page.reply('t3', '<modal t3>');
  await stale;
  check('a late reply for a replaced card is dropped', page.rendered.length, 2);
  check('the replaced card leaves the newer dialog up', page.html.includes('data-task-id="t4"'), true);
  page.reply('t4', '<modal t4>');
  await second;
  check('the newer card fills its dialog', renderedFor('t4'), ['t4', '<modal t4>', undefined, undefined]);

  page.html = '';
  page.openTask = null;
  const closed = modal.openModal('t5');
  page.clicks['[data-pending-close]']();
  page.reply('t5', '<modal t5>');
  await closed;
  check('closing the pending dialog counts one close', page.closes, 1);
  check('a reply after the close is dropped', page.rendered.length, 3);
  check('a reply after the close leaves the page empty', page.html, '');
  const lost = modal.openModal('t6');
  page.clicks['[data-pending-close]']();
  page.fail('t6');
  await lost;
  check('a failure after the close shows no dialog', page.html, '');

  page.openTask = null;
  modal.openModal('t7');
  page.clicks['.modal-overlay']({ target: 'inner', currentTarget: 'overlay' });
  check('a click inside the dialog does not close it', page.closes, 2);
  page.clicks['.modal-overlay']({ target: 'overlay', currentTarget: 'overlay' });
  check('a click on the backdrop closes it', page.closes, 3);

  page.html = '<modal t8>';
  page.openTask = 't8';
  const refreshed = modal.openModal('t8', true);
  check('a refresh of the open card keeps its dialog', page.html, '<modal t8>');
  page.reply('t8', '<modal t8 fresh>');
  await refreshed;
  check('a refresh renders the new html in place', renderedFor('t8'), ['t8', '<modal t8 fresh>', true, undefined]);

  page.html = '<modal t9>';
  page.openTask = 't9';
  const refusedRefresh = modal.openModal('t9', true);
  page.fail('t9');
  await refusedRefresh;
  check('a failed refresh keeps the open dialog', page.html, '<modal t9>');
  check('a failed refresh shows no error dialog', page.html.includes('Could not open this card.'), false);
  check('a failed refresh renders nothing', renderedFor('t9'), undefined);

  page.html = '<modal a>';
  page.openTask = 'a';
  page.locks = 0;
  modal.openModal('b');
  check('opening another card over an open one shows its loading dialog', page.html.includes('data-task-id="b"'), true);
  check('opening another card locks the board scroll again', page.locks, 1);

  page.html = '';
  page.openTask = null;
  const guards = loadBoardGuards(page);
  guards.live.reloadWhenIdle();
  check('an idle board with no dialog reloads at once', guards.reloads.count, 1);
  check('no dialog leaves the selection keys free', guards.selectionBlocked(), false);

  modal.openModal('t10');
  guards.live.reloadHeld = false;
  guards.live.reloadWhenIdle();
  check('a board event during the loading dialog does not reload', guards.reloads.count, 1);
  check('the loading dialog keeps the board busy', guards.live.busy(), true);
  check('the loading dialog blocks the selection keys', guards.selectionBlocked(), true);
  page.clicks['[data-pending-close]']();
  check('a closed loading dialog lets the board go idle', guards.live.busy(), false);

  finish();
};

run();

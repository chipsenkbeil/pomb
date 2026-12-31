const fs = require('fs');
const { check, finish } = require('./support/check.js');
const { fakePage } = require('./support/fake_page.js');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const swapStart = src.indexOf('  function presentIds(');
const swapEnd = src.indexOf('\n  let permissionCatalog', swapStart);
const actionsStart = src.indexOf('    const rolesDeps = ');
const actionsTail = '    bindTokenRevokeButtons(document);\n';
const actionsEnd = src.indexOf(actionsTail, actionsStart) + actionsTail.length;
if (swapStart < 0 || swapEnd < swapStart || actionsStart < 0 || actionsEnd < actionsStart) throw new Error('token actions not found');
const body = src.slice(swapStart, swapEnd) + '\n' + src.slice(actionsStart, actionsEnd);

const suite = 'token actions should refresh the settings lists';
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const button = (dataset) => {
  const el = { dataset, listeners: {} };
  el.addEventListener = (type, fn) => { el.listeners[type] = fn; };
  return el;
};

const listOf = (page, id, tag) => {
  const el = page.element(id, {}, tag);
  const fill = (html) => {
    el.children = {
      '.token-owner-mark': [button({ id: 't1', marked: 'false' })],
      '.token-revoke': [button({ id: 't1', name: html })],
      '.token-revoke-children': [button({ id: 't1', name: html })],
    };
  };
  el.onHtml = fill;
  fill(tag);
  return el;
};

const world = (withRoles) => {
  const page = fakePage();
  const list = listOf(page, 'token-list', 'list 1');
  page.live['token-list'] = list;
  if (withRoles) page.live['agent-roles'] = listOf(page, 'agent-roles', 'roles 1');
  page.fetched.page2 = {
    'token-list': page.element('token-list', {}, 'list 2'),
    'agent-roles': page.element('agent-roles', {}, 'roles 2'),
  };
  const calls = [];
  const errors = [];
  let confirmOk = null;
  let reloaded = false;
  const okButton = () => ({
    textContent: '',
    cloneNode: () => ({
      textContent: '',
      listeners: {},
      addEventListener(type, fn) { this.listeners[type] = fn; },
      focus() {},
    }),
    parentNode: { replaceChild: (fresh) => { confirmOk = fresh; } },
  });
  confirmOk = okButton();
  const dialog = { hidden: true };
  const plain = { textContent: '' };
  const document = {
    activeElement: null,
    getElementById: (id) => {
      if (id === 'confirm-ok') return confirmOk;
      if (id === 'confirm-dialog') return dialog;
      if (id === 'confirm-title' || id === 'confirm-message') return plain;
      return page.live[id] || null;
    },
    querySelectorAll: (selector) => list.querySelectorAll(selector),
  };
  const wired = [];
  const roleMenus = [];
  const sorted = [];
  const answers = { 'DELETE': { ok: true }, 'PATCH': { ok: true } };
  const settings = { status: 200 };
  const window = {
    confirm: () => true,
    pombPasskey: {
      fetch: (url, options) => {
        calls.push([options.method, url, options.body]);
        return Promise.resolve(answers[options.method]);
      },
    },
  };
  const fetch = (url, options) => {
    if (options && options.method) {
      calls.push([options.method, url]);
      return Promise.resolve(answers[options.method]);
    }
    return page.fetch(settings.status, 'page2')(url, options);
  };
  const make = new Function('document', 'fetch', 'window', 'location', 'DOMParser', 'showError', 'jsonRequest', 'failed',
    'wireAgentRoles', 'bindTokenSort', 'reloadTokenRoles', body);
  make(document, fetch, window, { reload: () => { reloaded = true; } }, page.DOMParser, (msg) => errors.push(msg),
    () => {}, () => {}, (element, deps) => wired.push([element.id, typeof deps.refresh]),
    (element) => sorted.push(element.id), () => { roleMenus.push(true); });
  return {
    page, list, calls, errors, wired, sorted, answers, settings, roleMenus,
    reloaded: () => reloaded,
    sentToSettings: () => page.sent.length,
    confirm: () => confirmOk.listeners.click(),
    window,
  };
};

const revokeClick = (w, selector) => {
  w.list.children[selector][0].listeners.click();
};

const run = async () => {
  const revoke = world(true);
  revokeClick(revoke, '.token-revoke');
  revoke.confirm();
  await settle();
  check(`${suite}: a revoke sends one DELETE for the token`, revoke.calls, [['DELETE', '/api/v1/auth/tokens/t1']]);
  check(`${suite}: a revoke re-reads the settings page once`, revoke.sentToSettings(), 1);
  check(`${suite}: a revoke swaps the token list and the agent roles`,
    [revoke.page.live['token-list'].innerHTML, revoke.page.live['agent-roles'].innerHTML], ['list 2', 'roles 2']);
  check(`${suite}: a revoke reloads nothing`, revoke.reloaded(), false);
  check(`${suite}: a revoke binds the new token buttons and sort`, [
    typeof revoke.page.live['token-list'].children['.token-revoke'][0].listeners.click,
    revoke.sorted,
  ], ['function', ['token-list']]);
  check(`${suite}: a revoke wires the swapped agent roles again`, revoke.wired, [['agent-roles', 'function']]);
  check(`${suite}: a revoke reloads the role menu of the token form once`, revoke.roleMenus.length, 1);
  check(`${suite}: a revoke shows no error`, revoke.errors, []);

  const children = world(true);
  revokeClick(children, '.token-revoke-children');
  children.confirm();
  await settle();
  check(`${suite}: revoke all children sends its DELETE`, children.calls, [['DELETE', '/api/v1/auth/tokens/t1/children']]);
  check(`${suite}: revoke all children swaps both lists without a reload`,
    [children.page.live['token-list'].innerHTML, children.page.live['agent-roles'].innerHTML, children.reloaded()],
    ['list 2', 'roles 2', false]);

  const mark = world(true);
  revokeClick(mark, '.token-owner-mark');
  await settle();
  check(`${suite}: the owner mark sends its PATCH`, mark.calls, [['PATCH', '/api/v1/auth/tokens/t1', '{"owner_integration":true}']]);
  check(`${suite}: the owner mark swaps both lists without a reload`,
    [mark.page.live['token-list'].innerHTML, mark.page.live['agent-roles'].innerHTML, mark.reloaded()],
    ['list 2', 'roles 2', false]);

  const plainPage = world(false);
  revokeClick(plainPage, '.token-revoke');
  plainPage.confirm();
  await settle();
  check(`${suite}: a page with no agent roles swaps the token list alone`,
    [plainPage.page.live['token-list'].innerHTML, plainPage.wired, plainPage.errors, plainPage.reloaded(), plainPage.roleMenus],
    ['list 2', [], [], false, []]);

  const refused = world(true);
  refused.answers.DELETE = { ok: false, status: 403 };
  revokeClick(refused, '.token-revoke');
  refused.confirm();
  await settle();
  check(`${suite}: a refused revoke shows its error and swaps nothing`,
    [refused.errors, refused.sentToSettings(), refused.page.live['token-list'].innerHTML, refused.reloaded()],
    [['Could not revoke token: HTTP 403'], 0, 'list 1', false]);

  const stale = world(true);
  stale.settings.status = 500;
  revokeClick(stale, '.token-revoke');
  stale.confirm();
  await settle();
  check(`${suite}: a failed re-read shows the refresh error and reloads nothing`,
    [stale.errors, stale.page.live['token-list'].innerHTML, stale.reloaded()],
    [['Could not refresh token list: HTTP 500'], 'list 1', false]);
};

run().then(finish, (ex) => {
  console.log('FAIL ' + ex.stack);
  process.exit(1);
});

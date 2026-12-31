const fs = require('fs');
const { check, finish } = require('./support/check.js');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');

const pull = (name) => {
  const head = `const ${name} = `;
  const start = src.indexOf(head) + head.length;
  const end = src.indexOf('\n  };\n', start) + '\n  }'.length;
  if (start < head.length || end < start) throw new Error(`${name} not found`);
  return src.slice(start, end);
};
const wireStart = src.indexOf('  let permissionCatalog = null;');
const wireEnd = src.indexOf('  function wireTokenCreatedDialog(', wireStart);
if (wireStart < 0 || wireEnd < wireStart) throw new Error('wireAgentRoles not found');
const wireBody = src.slice(wireStart, wireEnd);

const storage = () => {
  const items = new Map();
  return {
    getItem: (key) => (items.has(key) ? items.get(key) : null),
    setItem: (key, value) => { items.set(key, String(value)); },
    removeItem: (key) => { items.delete(key); },
  };
};

const suite = 'wireAgentRoles should refresh and not reload';
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const control = (extra = {}) => {
  const el = { listeners: {}, hidden: false, textContent: '', value: '', checked: false, ...extra };
  el.addEventListener = (type, fn) => { el.listeners[type] = fn; };
  el.focus = () => {};
  return el;
};

const buildPane = () => {
  const tabs = ['r1', 'r2', 'new'].map((id, i) => {
    const tab = control({ dataset: { roleTab: id }, attrs: { 'aria-selected': i === 0 ? 'true' : 'false' }, tabIndex: i === 0 ? 0 : -1 });
    tab.setAttribute = (name, value) => { tab.attrs[name] = value; };
    tab.getAttribute = (name) => tab.attrs[name];
    return tab;
  });
  const roleCard = (id, withMissing) => {
    const box = control({ dataset: { boardId: 'b1', boardName: 'Board', }, checked: true });
    const card = control({
      dataset: { roleId: id, name: `Role ${id}`, permissions: 'tasks.read' },
      hidden: id !== 'r1',
    });
    const parts = {
      '.role-picker': control({ id: `picker-${id}` }),
      '.role-save': control(),
      '.role-name-input': control({ value: ` Role ${id} ` }),
      '.role-all-input': control(),
      '.role-add-missing': withMissing ? control({ dataset: { missing: 'tasks.claim' } }) : null,
      '.role-revoke-all': control(),
      '.role-delete': control(),
    };
    card.querySelector = (selector) => parts[selector];
    card.querySelectorAll = (selector) => (selector === '.role-board input' ? [box] : []);
    card.parts = parts;
    card.box = box;
    return card;
  };
  const fresh = control({ dataset: { roleId: 'new' }, hidden: true });
  const freshParts = {
    '.role-picker': control({ id: 'picker-new' }),
    '.role-create': control(),
    '.role-name-input': control({ value: ' Made ' }),
    '.role-all-input': control(),
  };
  fresh.querySelector = (selector) => freshParts[selector];
  fresh.parts = freshParts;
  const cards = [roleCard('r1', true), roleCard('r2', false)];
  const everyCard = cards.concat([fresh]);
  const pane = {
    querySelectorAll: (selector) => {
      if (selector === '[data-role-tab]') return tabs;
      if (selector === '.role-card, .role-new-card') return everyCard;
      if (selector === '.role-card') return cards;
      throw new Error('unexpected selector ' + selector);
    },
    querySelector: (selector) => {
      if (selector === '.role-new-card') return fresh;
      throw new Error('unexpected selector ' + selector);
    },
  };
  return { pane, tabs, cards, fresh, everyCard };
};

const world = () => {
  const sent = [];
  const mounted = [];
  const confirms = [];
  const loads = [];
  const refreshes = [];
  const state = { reloaded: false, nextRequest: null, refresh: () => Promise.resolve(), catalogFails: false };
  const location = { hash: '', reload: () => { state.reloaded = true; } };
  const error = control({ hidden: true });
  const standard = control();
  const document = { getElementById: (id) => (id === 'roles-error' ? error : standard) };
  const memo = new Function('sessionStorage', `const NewRoleMemo = ${pull('NewRoleMemo')}; return NewRoleMemo;`)(storage());
  const RoleTabs = new Function('TabKeys', `const RoleTabs = ${pull('RoleTabs')}; return RoleTabs;`)(null);
  const RoleForm = new Function(`const RoleForm = ${pull('RoleForm')}; return RoleForm;`)();
  const loadJson = (url) => {
    loads.push(url);
    return state.catalogFails ? Promise.reject(new Error('HTTP 500')) : Promise.resolve([{ name: 'tasks.read' }]);
  };
  const mountPermissionPicker = (root) => {
    mounted.push(root.id);
    return { start: () => {}, held: () => ['tasks.read'] };
  };
  const confirmThen = (title, message, label, action) => confirms.push({ title, label, action });
  const TokenForm = { reachingTokens: () => 0, removeBoardMessage: () => 'sure?' };
  const deps = {
    jsonRequest: (method, url, body) => {
      sent.push([method, url, body]);
      return state.nextRequest ? state.nextRequest() : Promise.resolve({ id: 'made' });
    },
    failed: (element, prefix) => (ex) => { element.textContent = prefix + ex.message; element.hidden = false; },
    refresh: () => { refreshes.push(true); return state.refresh(); },
  };
  const wire = new Function('document', 'location', 'loadJson', 'mountPermissionPicker', 'confirmThen', 'RoleTabs',
    'NewRoleMemo', 'RoleForm', 'TokenForm', wireBody + '; return wireAgentRoles;')(
    document, location, loadJson, mountPermissionPicker, confirmThen, RoleTabs, memo, RoleForm, TokenForm);
  return { sent, mounted, confirms, loads, refreshes, state, location, error, standard, memo, deps, wire };
};

const shown = (built) => built.tabs.filter((tab) => tab.attrs['aria-selected'] === 'true').map((tab) => tab.dataset.roleTab);
const visible = (built) => built.everyCard.filter((card) => !card.hidden).map((card) => card.dataset.roleId);

const run = async () => {
  const w = world();
  const first = buildPane();
  w.wire(first.pane, w.deps);
  await settle();
  check(`${suite}: mounts a picker for every role card and the new card`, w.mounted, ['picker-r1', 'picker-r2', 'picker-new']);
  check(`${suite}: loads the catalog from the permissions route`, w.loads, ['/api/v1/auth/permissions']);

  first.tabs[1].listeners.click();
  w.sent.length = 0;
  first.cards[1].parts['.role-save'].listeners.click();
  await settle();
  check(`${suite}: a save sends one PATCH for the role`, w.sent, [['PATCH', '/api/v1/agent-roles/r2', { name: 'Role r2', permissions: ['tasks.read'], all: false }]]);
  check(`${suite}: a save refreshes both lists once`, w.refreshes.length, 1);
  check(`${suite}: a save reloads nothing and writes no hash`, [w.state.reloaded, w.location.hash], [false, '']);

  const second = buildPane();
  w.wire(second.pane, w.deps);
  await settle();
  check(`${suite}: a second run mounts pickers on the new elements`, w.mounted.slice(3), ['picker-r1', 'picker-r2', 'picker-new']);
  check(`${suite}: a second run loads the catalog no more`, w.loads.length, 1);
  check(`${suite}: a save keeps the selected tab across the refresh`, [shown(second), visible(second)], [['r2'], ['r2']]);

  w.sent.length = 0;
  second.cards[0].parts['.role-save'].listeners.click();
  await settle();
  check(`${suite}: the second run acts on its own elements`, [w.sent.map((entry) => entry[1]), w.refreshes.length], [['/api/v1/agent-roles/r1'], 2]);

  const created = world();
  const built = buildPane();
  created.wire(built.pane, created.deps);
  await settle();
  created.state.nextRequest = () => Promise.resolve({ id: 'r2' });
  built.fresh.parts['.role-create'].listeners.click();
  await settle();
  check(`${suite}: a create posts the new role`, created.sent, [['POST', '/api/v1/agent-roles', { name: 'Made', permissions: ['tasks.read'], all: false }]]);
  check(`${suite}: a create refreshes and reloads nothing`, [created.refreshes.length, created.state.reloaded], [1, false]);
  const again = buildPane();
  created.wire(again.pane, created.deps);
  check(`${suite}: a create selects the made role after the refresh`, shown(again), ['r2']);

  const edits = world();
  const pane = buildPane();
  edits.wire(pane.pane, edits.deps);
  await settle();
  edits.standard.listeners.click();
  await settle();
  pane.cards[0].parts['.role-add-missing'].listeners.click();
  await settle();
  check(`${suite}: add standard roles and add missing permissions send and refresh`,
    [edits.sent.map((entry) => `${entry[0]} ${entry[1]}`), edits.refreshes.length],
    [['POST /api/v1/agent-roles/standard', 'PATCH /api/v1/agent-roles/r1'], 2]);

  pane.cards[0].parts['.role-revoke-all'].listeners.click();
  pane.cards[0].parts['.role-delete'].listeners.click();
  check(`${suite}: revoke all tokens and delete ask first`, edits.confirms.map((entry) => entry.title), ['Revoke all tokens', 'Delete role']);
  edits.sent.length = 0;
  edits.confirms[0].action();
  edits.confirms[1].action();
  await settle();
  check(`${suite}: a token revoke and a delete send then refresh both lists`,
    [edits.sent.map((entry) => `${entry[0]} ${entry[1]}`), edits.refreshes.length],
    [['POST /api/v1/agent-roles/r1/revoke-tokens', 'DELETE /api/v1/agent-roles/r1'], 4]);

  const box = pane.cards[0].box;
  edits.sent.length = 0;
  box.checked = true;
  box.listeners.change();
  await settle();
  check(`${suite}: granting a board sends a PUT and refreshes`, [edits.sent[0].slice(0, 2), edits.refreshes.length],
    [['PUT', '/api/v1/agent-roles/r1/boards/b1'], 5]);
  box.checked = false;
  box.listeners.change();
  check(`${suite}: removing a board asks first and puts the tick back`, [edits.confirms[2].title, box.checked], ['Remove board', true]);
  edits.confirms[2].action();
  await settle();
  check(`${suite}: a confirmed board removal sends a DELETE and refreshes`,
    [edits.sent[1].slice(0, 2), edits.refreshes.length], [['DELETE', '/api/v1/agent-roles/r1/boards/b1'], 6]);
  check(`${suite}: no change reloaded the page or wrote the hash`, [edits.state.reloaded, edits.location.hash], [false, '']);

  const failing = world();
  const dead = buildPane();
  failing.wire(dead.pane, failing.deps);
  await settle();
  failing.state.nextRequest = () => Promise.reject(new Error('HTTP 403'));
  dead.cards[0].box.checked = false;
  dead.cards[0].box.listeners.change();
  failing.confirms[0].action();
  await settle();
  dead.cards[0].parts['.role-save'].listeners.click();
  await settle();
  check(`${suite}: a refused change shows its error and refreshes nothing`,
    [failing.error.textContent, failing.error.hidden, failing.refreshes.length], ['Could not change the role: HTTP 403', false, 0]);
  failing.state.nextRequest = () => Promise.reject(new Error('HTTP 409'));
  dead.cards[0].box.checked = true;
  dead.cards[0].box.listeners.change();
  await settle();
  check(`${suite}: a refused board grant unticks the box`, dead.cards[0].box.checked, false);

  const slow = world();
  const blank = buildPane();
  slow.wire(blank.pane, slow.deps);
  await settle();
  slow.state.refresh = () => Promise.reject(new Error('HTTP 500'));
  blank.cards[0].parts['.role-save'].listeners.click();
  await settle();
  check(`${suite}: a failed refresh says the role changed`,
    slow.error.textContent, 'The role changed but the lists did not refresh: HTTP 500');

  const broken = world();
  broken.state.catalogFails = true;
  const stuck = buildPane();
  broken.wire(stuck.pane, broken.deps);
  await settle();
  check(`${suite}: a failed catalog load shows its error`, broken.error.textContent, 'Could not load permissions: HTTP 500');
  broken.state.catalogFails = false;
  broken.wire(buildPane().pane, broken.deps);
  await settle();
  check(`${suite}: a failed catalog load is tried again on the next run`, [broken.loads.length, broken.mounted.length], [2, 3]);
};

run().then(finish, (ex) => {
  console.log('FAIL ' + ex.stack);
  process.exit(1);
});

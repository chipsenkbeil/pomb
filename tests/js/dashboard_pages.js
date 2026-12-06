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
      addEventListener: (type, fn) => { listeners[`${id}:${type}`] = fn; },
    };
  }
  return elements[id];
};
let typePicked = '';
const document = {
  getElementById: (id) => (id === 'nb-copy-radio' ? null : element(id)),
  querySelector: (selector) => (selector.includes('nb-type') && typePicked ? { value: typePicked } : null),
  querySelectorAll: (selector) => (selector.includes('nb-type')
    ? [{ addEventListener: (type, fn) => { listeners[`type:${type}`] = fn; } }]
    : []),
  addEventListener: (type, fn) => { listeners[`document:${type}`] = fn; },
};
const window = { location: { href: '' }, WipGuard: { run: (send) => send(false), withForce: (p) => p } };
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

let calls = [];
let reply = { ok: true, status: 200, json: () => Promise.resolve({}), text: () => Promise.resolve('') };
global.fetch = (url, options) => {
  calls.push({ url, method: options.method, body: options.body });
  return Promise.resolve(reply);
};
const confirms = [];
const confirmThen = (title, message, label, action) => confirms.push({ title, message, label, action });

const pages = {};
eval(slice("  pages['dashboard'] = ", "  document.querySelectorAll('[data-page]')"));
eval(slice('  const WIZARD_STEP = ', '  function wireTokenCreatedDialog(')
  + slice('  const NAME_MAX_CHARS = ', "  pages['new-board-templates']"));
pages['new-board']();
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

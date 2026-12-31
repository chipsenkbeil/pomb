const fs = require('fs');
const { check, finish } = require('./support/check.js');
const { fakePage, settled } = require('./support/fake_page.js');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf('  function presentIds(');
const end = src.indexOf('\n  let permissionCatalog', start);
if (start < 0 || end < start) throw new Error('swapFromPage not found');
const body = src.slice(start, end);

const helpers = (page, fetch) =>
  new Function('document', 'fetch', 'DOMParser', body + '; return { presentIds, swapFromPage };')(
    page.document, fetch, page.DOMParser);

const swapSuite = 'swapFromPage should swap and rebind';
const rejectSuite = 'swapFromPage should reject and swap nothing';

const swapping = async () => {
  const page = fakePage();
  const list = page.element('token-list', { style: 'display: none', 'data-old': '1', 'data-keep': 'a', class: 'x' }, 'old list');
  const roles = page.element('agent-roles', { hidden: '', 'data-count': '3' }, 'old roles');
  page.live['token-list'] = list;
  page.live['agent-roles'] = roles;
  page.fetched.page2 = {
    'token-list': page.element('token-list', { style: 'color: red', 'data-keep': 'b', 'data-new': '2', class: 'y' }, 'new list'),
    'agent-roles': page.element('agent-roles', { 'data-count': '4' }, 'new roles'),
  };
  const { swapFromPage } = helpers(page, page.fetch(200, 'page2'));
  const rebound = [];
  const done = await settled(swapFromPage('/settings', ['token-list', 'agent-roles'], (el, id) => {
    rebound.push([id, el === page.live[id], el.innerHTML]);
  }));
  check(`${swapSuite}: resolves`, done.rejected, false);
  check(`${swapSuite}: asks for the page as HTML`, [page.sent[0].url, page.sent[0].options.headers.Accept], ['/settings', 'text/html']);
  check(`${swapSuite}: copies each container contents`, [list.innerHTML, roles.innerHTML], ['new list', 'new roles']);
  check(`${swapSuite}: sets the style and data attributes the fetched element has`,
    [list.attrs.style, list.attrs['data-keep'], list.attrs['data-new']], ['color: red', 'b', '2']);
  check(`${swapSuite}: removes the style and data attributes the fetched element lacks`,
    [list.hasAttribute('data-old'), roles.hasAttribute('hidden'), roles.attrs['data-count']], [false, true, '4']);
  check(`${swapSuite}: leaves the class alone`, list.attrs.class, 'x');
  check(`${swapSuite}: leaves the hidden state of a container alone`, roles.attrs.hidden, '');
  check(`${swapSuite}: calls rebind with the live element after its swap`,
    rebound, [['token-list', true, 'new list'], ['agent-roles', true, 'new roles']]);
  check(`${swapSuite}: moves no focus when none was inside`, [page.active, list.hasAttribute('tabindex')], [null, false]);

  const bare = page.element('token-list', { style: 'x' }, 'a');
  page.live['token-list'] = bare;
  page.fetched.page3 = { 'token-list': page.element('token-list', {}, 'b') };
  await helpers(page, page.fetch(200, 'page3')).swapFromPage('/settings', ['token-list'], () => {});
  check(`${swapSuite}: removes a style the fetched element lacks`, bare.hasAttribute('style'), false);

  const inner = page.element('revoke');
  const held = page.element('token-list', {}, 'a');
  inner.parent = held;
  page.live['token-list'] = held;
  page.active = inner;
  await helpers(page, page.fetch(200, 'page3')).swapFromPage('/settings', ['token-list'], () => {});
  check(`${swapSuite}: moves focus held inside a container to it`, [page.active === held, held.attrs.tabindex], [true, '-1']);

  const own = page.element('token-list', { tabindex: '0' }, 'a');
  inner.parent = own;
  page.live['token-list'] = own;
  page.active = inner;
  await helpers(page, page.fetch(200, 'page3')).swapFromPage('/settings', ['token-list'], () => {});
  check(`${swapSuite}: keeps a tabindex the container already has`, own.attrs.tabindex, '0');

  const only = helpers(page, page.fetch(200, 'page3'));
  page.live['agent-roles'] = roles;
  check(`${swapSuite}: presentIds lists only the ids the page holds`,
    only.presentIds(['token-list', 'missing', 'agent-roles']), ['token-list', 'agent-roles']);
  delete page.live['agent-roles'];
  check(`${swapSuite}: presentIds leaves out an id the page lacks`, only.presentIds(['token-list', 'agent-roles']), ['token-list']);
};

const rejecting = async () => {
  const page = fakePage();
  const list = page.element('token-list', { 'data-keep': 'a' }, 'old list');
  const roles = page.element('agent-roles', {}, 'old roles');
  page.live['token-list'] = list;
  page.live['agent-roles'] = roles;
  const rebound = [];
  const run = (fetch, ids) => settled(helpers(page, fetch).swapFromPage('/settings', ids, (el, id) => rebound.push(id)));
  const untouched = () => [list.innerHTML, roles.innerHTML, list.attrs['data-keep'], rebound];

  const failure = await run(page.fetch(500, 'ignored'), ['token-list', 'agent-roles']);
  check(`${rejectSuite}: rejects naming the status`, failure, { rejected: true, message: 'HTTP 500' });
  check(`${rejectSuite}: swaps nothing after a failed status`, untouched(), ['old list', 'old roles', 'a', []]);

  page.fetched.login = {};
  const expired = await run(page.fetch(200, 'login'), ['token-list', 'agent-roles']);
  check(`${rejectSuite}: rejects naming the id an expired session login page lacks`,
    expired, { rejected: true, message: 'the page has no #token-list' });
  check(`${rejectSuite}: swaps nothing for an expired session`, untouched(), ['old list', 'old roles', 'a', []]);

  page.fetched.half = { 'token-list': page.element('token-list', { 'data-keep': 'b' }, 'new list') };
  const half = await run(page.fetch(200, 'half'), ['token-list', 'agent-roles']);
  check(`${rejectSuite}: rejects naming the second id when only it is missing`,
    half, { rejected: true, message: 'the page has no #agent-roles' });
  check(`${rejectSuite}: swaps no earlier id when a later one is missing`, untouched(), ['old list', 'old roles', 'a', []]);

  delete page.live['agent-roles'];
  page.fetched.full = {
    'token-list': page.element('token-list', {}, 'new list'),
    'agent-roles': page.element('agent-roles', {}, 'new roles'),
  };
  const absent = await run(page.fetch(200, 'full'), ['token-list', 'agent-roles']);
  check(`${rejectSuite}: rejects naming an id the live page lacks`, absent, { rejected: true, message: 'the page has no #agent-roles' });
  check(`${rejectSuite}: swaps nothing when the live page lacks an id`, [list.innerHTML, rebound], ['old list', []]);
};

swapping().then(rejecting).then(finish, (ex) => {
  console.log('FAIL ' + ex.stack);
  process.exit(1);
});

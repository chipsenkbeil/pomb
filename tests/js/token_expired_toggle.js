const fs = require('fs');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf('  function wireExpiredTokens(');
const end = src.indexOf('\n  }\n', start) + '\n  }\n'.length;
if (start < 0 || end < start) throw new Error('wireExpiredTokens not found');

const { check, finish } = require('./support/check.js');

function node(tag) {
  let text = '';
  const el = { tag: tag, children: [], className: '', listeners: {}, dataset: {} };
  Object.defineProperty(el, 'textContent', {
    get: () => text,
    set: (value) => { text = value; el.children = []; },
  });
  el.appendChild = (child) => { el.children.push(child); };
  el.addEventListener = (type, handler) => { el.listeners[type] = handler; };
  return el;
}
const elements = {};
let liveRows = [];
const document = {
  getElementById: (id) => elements[id] || null,
  querySelectorAll: () => liveRows,
  createElement: (tag) => node(tag),
};
let requests = [];
let reply = { ok: true, tokens: [] };
const fetch = (url, options) => {
  requests.push([url, options]);
  return Promise.resolve({
    ok: reply.ok,
    status: reply.status,
    json: () => Promise.resolve(reply.tokens),
  });
};
eval(src.slice(start, end));

const settle = () => new Promise((resolve) => setImmediate(resolve));
const rows = () => elements['token-expired-list'].children.length
  ? elements['token-expired-list'].children[0].children.slice(1)
  : [];
const texts = (row) => row.children.map((td) => td.textContent);

const now = Math.floor(Date.now() / 1000);
const token = (name, expires) => ({
  id: 'id-' + name, name: name, prefix: 'pomb_ab', last4: '1234', scopes: ['read', 'write'], expires_at: expires,
});
liveRows = [{ dataset: { id: 'id-live' } }, { dataset: { id: 'id-forever' } }];

(async () => {
  wireExpiredTokens();
  check('token_expired_toggle: a page with no button wires nothing', requests, []);

  elements['token-expired-list'] = node('div');
  elements['token-expired-toggle'] = node('button');
  elements['token-expired-toggle'].dataset.count = '2';
  elements['token-expired-toggle'].textContent = 'Show expired (2)';
  const button = elements['token-expired-toggle'];
  wireExpiredTokens();

  reply = {
    ok: true,
    tokens: [
      token('old', now - 86400),
      token('live', now + 86400),
      token('forever', null),
      token('older', 1000000000),
    ],
  };
  button.listeners.click();
  button.listeners.click();
  await settle();
  check('token_expired_toggle: a click fetches with include_expired=true, once while it loads',
    requests.map((r) => r[0]), ['/api/v1/auth/tokens?include_expired=true']);
  check('token_expired_toggle: the table lists only the expired tokens',
    rows().map((row) => row.children[0].textContent), ['old', 'older']);
  check('token_expired_toggle: a row shows the token, its scope and its expiry date',
    texts(rows()[1]), ['older', 'pomb_ab…1234', 'read, write', '2001-09-09']);
  check('token_expired_toggle: the button then offers Hide', button.textContent, 'Hide expired (2)');

  button.listeners.click();
  check('token_expired_toggle: a second click removes the table', rows(), []);
  check('token_expired_toggle: a second click offers Show again', button.textContent, 'Show expired (2)');
  check('token_expired_toggle: a second click fetches nothing', requests.length, 1);

  reply = { ok: false, status: 500, tokens: [] };
  button.listeners.click();
  await settle();
  check('token_expired_toggle: a failed fetch says so in the container',
    elements['token-expired-list'].textContent, 'Could not load the expired tokens: HTTP 500');
  check('token_expired_toggle: a failed fetch keeps the button on Show', button.textContent, 'Show expired (2)');

  reply = { ok: true, tokens: [token('old', now - 5)] };
  button.listeners.click();
  await settle();
  check('token_expired_toggle: a retry after a failure draws the table', rows().length, 1);

  finish();
})();

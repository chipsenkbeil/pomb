const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

const { check, finish } = require('./support/check.js');

const code = slice('  function descriptionRestoreRequest', '  var MD_VIEW_KEY');

const text = 'Line one\n"quoted" & <b>markup</b>\n' + 'word '.repeat(300);

const build = (opts) => {
  const state = { calls: [], listener: null };
  const fetch = (url, init) => {
    state.calls.push('fetch');
    state.url = url;
    state.init = init;
    return opts.fetchFails ? Promise.reject(new Error('network')) : Promise.resolve({ ok: !opts.refused });
  };
  const modalTaskId = () => opts.noId ? '' : 't/1';
  const reloadDescription = () => {
    state.calls.push('description');
    return opts.reloadFails ? Promise.reject(new Error('reload')) : Promise.resolve();
  };
  const refreshModal = () => { state.calls.push('refresh'); };
  const loadModalHistory = () => { state.calls.push('history'); };
  const toast = (message) => { state.calls.push(message); };
  const document = { addEventListener: (name, fn) => { if (name === 'click') state.listener = fn; } };
  let modalDirty = false;
  const api = eval('(() => {' + code + 'return { descriptionRestoreRequest, restoreDescription, getDirty: () => modalDirty };})()');
  state.api = api;
  state.button = {
    disabled: false,
    parentNode: { querySelector: () => (opts.noPre ? null : { textContent: text }) },
    closest: () => state.button,
  };
  return state;
};

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const request = build({}).api.descriptionRestoreRequest('t/1', text);
check('the request targets the task', request.url, '/api/tasks/t%2F1');
check('the request is a PATCH', request.init.method, 'PATCH');
check('the request sends JSON', request.init.headers['Content-Type'], 'application/json');
check('the body holds exactly the earlier text', JSON.parse(request.init.body), { description: text });

(async () => {
  const ok = build({});
  ok.listener({ target: ok.button });
  check('a click on the button disables it while the request runs', ok.button.disabled, true);
  await settle();
  check('the click sends a PATCH of the pre text', JSON.parse(ok.init.body), { description: text });
  check('the click targets the modal task', ok.url, '/api/tasks/t%2F1');
  check('a restore reloads the description, then the history, then toasts', ok.calls, ['fetch', 'description', 'history', 'Description restored.']);
  check('a restore marks the modal dirty', ok.api.getDirty(), true);

  const other = build({});
  other.listener({ target: { closest: () => null } });
  check('a click elsewhere sends nothing', other.calls, []);

  const refused = build({ refused: true });
  refused.listener({ target: refused.button });
  await settle();
  check('a refused restore toasts and skips the reloads', refused.calls, ['fetch', 'Could not restore the description.']);
  check('a refused restore enables the button again', refused.button.disabled, false);
  check('a refused restore leaves the modal clean', refused.api.getDirty(), false);

  const down = build({ fetchFails: true });
  down.listener({ target: down.button });
  await settle();
  check('a network failure toasts', down.calls, ['fetch', 'Could not restore the description.']);
  check('a network failure enables the button again', down.button.disabled, false);

  const stale = build({ reloadFails: true });
  stale.listener({ target: stale.button });
  await settle();
  check('a failed description reload falls back to refreshing the modal', stale.calls, ['fetch', 'description', 'refresh', 'history', 'Description restored.']);

  const noId = build({ noId: true });
  noId.listener({ target: noId.button });
  await settle();
  check('no open task sends nothing', noId.calls, []);
  check('no open task leaves the button enabled', noId.button.disabled, false);

  const noPre = build({ noPre: true });
  noPre.listener({ target: noPre.button });
  await settle();
  check('a button with no text sends nothing', noPre.calls, []);

  finish();
})();

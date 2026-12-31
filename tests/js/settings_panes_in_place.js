const fs = require('fs');
const { check, finish } = require('./support/check.js');
const { fakePage } = require('./support/fake_page.js');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');

const cut = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) throw new Error('anchor not found: ' + from);
  return src.slice(start, end);
};
const helpers = cut('  function presentIds(', '\n  let permissionCatalog');
const passkeyBlock = cut('    var passkeyError = ', '    var storageForm = ');
const storageBlock = cut('    var storageForm = ', '    var recoveryButton = ');
const dateBlock = cut('    var dateTimeError = ', '    var showTips = ')
  + cut("    document.querySelectorAll('.date-time-form')", '    var avatarDialog = ');
const avatarBlock = cut('    var avatarDialog = ', '    var toggles = ');

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const button = (dataset, extra = {}) => {
  const el = { dataset, listeners: {}, disabled: false, ...extra };
  el.addEventListener = (type, fn) => { el.listeners[type] = fn; };
  return el;
};

const world = () => {
  const page = fakePage();
  const state = { reloaded: 0, calls: [], settingsStatus: 200, answers: {}, errors: [] };
  let confirmOk = null;
  const freshConfirm = () => ({
    textContent: '',
    listeners: {},
    addEventListener(type, fn) { this.listeners[type] = fn; },
    focus() {},
    cloneNode: () => freshConfirm(),
    parentNode: { replaceChild: (fresh) => { confirmOk = fresh; } },
  });
  confirmOk = freshConfirm();
  const dialog = { hidden: true };
  const plain = { textContent: '' };
  const add = (id, fields = {}, html = '', attrs = {}) => {
    const el = page.element(id, attrs, html);
    el.hidden = true;
    el.textContent = '';
    el.dataset = {};
    el.listeners = {};
    el.addEventListener = (type, fn) => { el.listeners[type] = fn; };
    Object.assign(el, fields);
    page.live[id] = el;
    return el;
  };
  const document = {
    activeElement: null,
    getElementById: (id) => {
      if (id === 'confirm-ok') return confirmOk;
      if (id === 'confirm-dialog') return dialog;
      if (id === 'confirm-title' || id === 'confirm-message') return plain;
      return page.live[id] || null;
    },
    querySelectorAll: (selector) => Object.values(page.live).flatMap((el) => el.children[selector] || []),
  };
  const api = (method, url, body) => {
    state.calls.push([method, url, body]);
    const answer = state.answers[method + ' ' + url] || { ok: true, status: 200 };
    return Promise.resolve({
      ...answer,
      json: () => Promise.resolve({}),
      text: () => Promise.resolve(answer.text || ''),
    });
  };
  const fetch = (url, options) => {
    if (options && options.method) return api(options.method, url, options.body);
    return page.fetch(state.settingsStatus, 'page2')(url, options);
  };
  const window = {
    pombPasskey: {
      fetch: (url, options) => api(options.method, url, options.body),
      attempt: (errorElement, prefix, action) => {
        errorElement.hidden = true;
        return Promise.resolve().then(action).then(() => true, (ex) => {
          errorElement.textContent = prefix + ex.message;
          errorElement.hidden = false;
          return false;
        });
      },
      register: () => { state.calls.push(['REGISTER']); return Promise.resolve({}); },
      remove: (id) => { state.calls.push(['REMOVE', id]); return Promise.resolve(); },
    },
  };
  const location = { reload: () => { state.reloaded++; } };
  const run = (body, extra = {}) => {
    const names = ['document', 'fetch', 'window', 'location', 'DOMParser', 'wireTimerForm', ...Object.keys(extra)];
    const make = new Function(...names, helpers + '\n' + body);
    return make(document, fetch, window, location, page.DOMParser, () => {}, ...Object.values(extra));
  };
  const clone = () => confirmOk;
  return { page, state, add, document, run, confirm: () => clone().listeners.click(), freshConfirm, reload: () => state.reloaded };
};

const fresh = (w, id, html, attrs = {}) => {
  w.page.fetched.page2 = w.page.fetched.page2 || {};
  w.page.fetched.page2[id] = w.page.element(id, attrs, html);
};

const passkeyWorld = (signOut) => {
  const w = world();
  const list = w.add('passkey-list', {}, 'keys 1');
  list.onHtml = (html) => {
    list.children = { '.passkey-remove': [button({ id: 'new-' + html, name: 'Phone' })] };
  };
  list.onHtml('keys 1');
  fresh(w, 'passkey-list', 'keys 2');
  if (signOut) {
    const sessions = w.add('sessions-table', {}, 'sessions 1');
    sessions.onHtml = () => {
      sessions.children = { '.session-revoke': [button({ id: 's1' }, { closest: () => ({ remove: () => w.state.calls.push(['ROW']) }) })] };
    };
    sessions.onHtml('sessions 1');
    fresh(w, 'sessions-table', 'sessions 2');
  }
  w.error = w.add('passkey-error');
  w.name = w.add('passkey-name', { value: 'Phone' });
  w.form = w.add('passkey-add-form');
  w.add('session-revoke-result');
  w.add('backup-error');
  w.add('backup-saved');
  w.add('timer-form');
  w.list = list;
  w.run(passkeyBlock);
  return w;
};

const passkeySuite = 'passkey actions should refresh the lists';

const backupWorld = () => {
  const w = world();
  w.add('backup-error');
  w.add('backup-saved');
  w.form = w.add('backup-settings-form');
  w.add('backup-enabled', { checked: true });
  w.add('backup-interval', { value: '24' });
  w.add('backup-keep', { value: '7' });
  w.now = w.add('backup-now');
  const last = w.add('backup-last', {}, 'last 1');
  const kept = w.add('backup-list', {}, 'kept 1');
  const unnamed = w.add('unnamed-files', { dataset: { count: '3', size: '9 KiB' } }, 'unnamed 1', { 'data-count': '3', 'data-size': '9 KiB' });
  unnamed.onHtml = (html) => {
    unnamed.children = { '#unnamed-remove': [button({}, { id: 'btn-' + html })] };
  };
  Object.defineProperty(unnamed, 'dataset', {
    get: () => ({ count: unnamed.attrs['data-count'], size: unnamed.attrs['data-size'] }),
  });
  unnamed.onHtml('unnamed 1');
  fresh(w, 'backup-last', 'last 2');
  fresh(w, 'backup-list', 'kept 2');
  fresh(w, 'unnamed-files', 'unnamed 2', { 'data-count': '0', 'data-size': '0 B' });
  w.add('passkey-error');
  w.add('timer-form');
  w.last = last;
  w.kept = kept;
  w.unnamed = unnamed;
  w.run(passkeyBlock);
  return w;
};

const backupSuite = 'backup actions should refresh the containers';

const run = async () => {
  const added = passkeyWorld(true);
  added.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${passkeySuite}: an add registers one passkey`, added.state.calls.filter((c) => c[0] === 'REGISTER').length, 1);
  check(`${passkeySuite}: an add swaps the passkey list and the sessions table`,
    [added.page.live['passkey-list'].innerHTML, added.page.live['sessions-table'].innerHTML], ['keys 2', 'sessions 2']);
  check(`${passkeySuite}: an add re-reads the settings page once`, added.page.sent.length, 1);
  check(`${passkeySuite}: an add clears the name field`, added.name.value, '');
  check(`${passkeySuite}: an add reloads nothing`, added.reload(), 0);
  check(`${passkeySuite}: an add binds the new remove and revoke buttons`, [
    typeof added.page.live['passkey-list'].children['.passkey-remove'][0].listeners.click,
    typeof added.page.live['sessions-table'].children['.session-revoke'][0].listeners.click,
  ], ['function', 'function']);
  check(`${passkeySuite}: an add shows no error`, added.error.hidden, true);

  const removed = passkeyWorld(true);
  removed.page.live['passkey-list'].children['.passkey-remove'][0].listeners.click();
  removed.confirm();
  await settle();
  check(`${passkeySuite}: a remove sends the passkey id`, removed.state.calls.filter((c) => c[0] === 'REMOVE'), [['REMOVE', 'new-keys 1']]);
  check(`${passkeySuite}: a remove swaps the list and the sessions the removal ended`,
    [removed.page.live['passkey-list'].innerHTML, removed.page.live['sessions-table'].innerHTML, removed.reload()],
    ['keys 2', 'sessions 2', 0]);
  check(`${passkeySuite}: a remove keeps the typed passkey name`, removed.name.value, 'Phone');

  const revoke = passkeyWorld(true);
  revoke.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  revoke.state.calls.length = 0;
  revoke.page.live['sessions-table'].children['.session-revoke'][0].listeners.click();
  await settle();
  check(`${passkeySuite}: a revoke button bound after the swap sends its DELETE and drops the row`,
    revoke.state.calls, [['DELETE', '/api/v1/auth/sessions/s1', undefined], ['ROW']]);

  const plainPage = passkeyWorld(false);
  plainPage.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${passkeySuite}: a page with no sessions table swaps the passkey list alone`,
    [plainPage.page.live['passkey-list'].innerHTML, plainPage.error.hidden, plainPage.reload()], ['keys 2', true, 0]);

  const stale = passkeyWorld(true);
  stale.state.settingsStatus = 500;
  stale.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${passkeySuite}: a failed re-read shows the add error, keeps the list and reloads nothing`,
    [stale.error.textContent, stale.page.live['passkey-list'].innerHTML, stale.name.value, stale.reload()],
    ['Could not add passkey: HTTP 500', 'keys 1', 'Phone', 0]);

  const saved = backupWorld();
  saved.form.listeners.submit({ preventDefault: () => {} });
  check(`${backupSuite}: a save hides the Saved line while it runs`, saved.page.live['backup-saved'].hidden, true);
  await settle();
  check(`${backupSuite}: a save sends the schedule`,
    saved.state.calls, [['PUT', '/api/v1/backups/settings', '{"enabled":true,"interval_hours":24,"keep":7}']]);
  check(`${backupSuite}: a save shows the Saved line, swaps nothing and reloads nothing`,
    [saved.page.live['backup-saved'].hidden, saved.page.sent.length, saved.last.innerHTML, saved.reload()], [false, 0, 'last 1', 0]);
  saved.form.listeners.submit({ preventDefault: () => {} });
  check(`${backupSuite}: the next save hides the Saved line again`, saved.page.live['backup-saved'].hidden, true);
  await settle();

  const refusedSave = backupWorld();
  refusedSave.state.answers['PUT /api/v1/backups/settings'] = { ok: false, status: 400, text: 'keep is too high' };
  refusedSave.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${backupSuite}: a refused save shows its error and no Saved line`,
    [refusedSave.page.live['backup-error'].textContent, refusedSave.page.live['backup-error'].hidden, refusedSave.page.live['backup-saved'].hidden],
    ['Could not save backup settings: keep is too high', false, true]);

  const now = backupWorld();
  now.page.live['backup-saved'].hidden = false;
  now.now.listeners.click.call(now.now);
  check(`${backupSuite}: back up now disables the button and hides the Saved line while it runs`,
    [now.now.disabled, now.page.live['backup-saved'].hidden], [true, true]);
  await settle();
  check(`${backupSuite}: back up now sends one POST`, now.state.calls, [['POST', '/api/v1/backups', undefined]]);
  check(`${backupSuite}: back up now swaps the three containers`,
    [now.last.innerHTML, now.kept.innerHTML, now.unnamed.innerHTML], ['last 2', 'kept 2', 'unnamed 2']);
  check(`${backupSuite}: back up now carries the unnamed counts and re-enables the button`,
    [now.unnamed.attrs, now.now.disabled], [{ 'data-count': '0', 'data-size': '0 B' }, false]);
  check(`${backupSuite}: back up now reloads nothing and binds the remove button`,
    [now.reload(), typeof now.unnamed.children['#unnamed-remove'][0].listeners.click], [0, 'function']);

  const failedNow = backupWorld();
  failedNow.state.answers['POST /api/v1/backups'] = { ok: false, status: 500, text: 'disk full' };
  failedNow.now.listeners.click.call(failedNow.now);
  await settle();
  check(`${backupSuite}: a failed back up shows its error, re-enables the button and swaps nothing`,
    [failedNow.page.live['backup-error'].textContent, failedNow.now.disabled, failedNow.last.innerHTML],
    ['Could not back up: disk full', false, 'last 1']);

  const unnamedRemove = backupWorld();
  const oldButton = unnamedRemove.unnamed.children['#unnamed-remove'][0];
  oldButton.listeners.click.call(oldButton);
  check(`${backupSuite}: remove unnamed files asks with the counts of the live box`,
    unnamedRemove.document.getElementById('confirm-message').textContent,
    'Delete 3 attachment files (9 KiB) that no task names? This cannot be undone.');
  unnamedRemove.confirm();
  await settle();
  check(`${backupSuite}: remove unnamed files sends one DELETE and swaps the containers`,
    [unnamedRemove.state.calls, unnamedRemove.last.innerHTML, unnamedRemove.unnamed.innerHTML],
    [[['DELETE', '/api/v1/backups/unnamed-files', undefined]], 'last 2', 'unnamed 2']);
  check(`${backupSuite}: remove unnamed files reloads nothing and rebinds the button`,
    [unnamedRemove.reload(), typeof unnamedRemove.unnamed.children['#unnamed-remove'][0].listeners.click], [0, 'function']);
  const secondClick = unnamedRemove.unnamed.children['#unnamed-remove'][0];
  secondClick.listeners.click.call(secondClick);
  check(`${backupSuite}: the rebound remove button reads the carried counts`,
    unnamedRemove.document.getElementById('confirm-message').textContent,
    'Delete 0 attachment files (0 B) that no task names? This cannot be undone.');

  const refusedRemove = backupWorld();
  refusedRemove.state.answers['DELETE /api/v1/backups/unnamed-files'] = { ok: false, status: 500, text: 'locked' };
  const refusedButton = refusedRemove.unnamed.children['#unnamed-remove'][0];
  refusedButton.listeners.click.call(refusedButton);
  refusedRemove.confirm();
  await settle();
  check(`${backupSuite}: a refused remove shows its error, re-enables the button and swaps nothing`,
    [refusedRemove.page.live['backup-error'].textContent, refusedButton.disabled, refusedRemove.last.innerHTML],
    ['Could not remove the files: locked', false, 'last 1']);

  const staleNow = backupWorld();
  staleNow.state.settingsStatus = 500;
  staleNow.now.listeners.click.call(staleNow.now);
  await settle();
  check(`${backupSuite}: a failed re-read after back up now shows the error and re-enables the button`,
    [staleNow.page.live['backup-error'].textContent, staleNow.now.disabled, staleNow.last.innerHTML, staleNow.reload()],
    ['Could not back up: HTTP 500', false, 'last 1', 0]);
};

const storageSuite = 'storage save should show saved';

const storageWorld = (max) => {
  const w = world();
  const form = w.add('storage-form', { dataset: { maxDatabaseMib: max }, elements: {} });
  w.add('storage-error');
  w.add('storage-saved');
  const ids = {
    'storage-token-burst': '10',
    'storage-token-per-second': '5',
    'storage-account-burst': '20',
    'storage-account-per-second': '8',
    'storage-ip-per-minute': '30',
    'storage-min-free': '100',
    'storage-max-attachment': '50',
    'storage-send-floor': '64',
  };
  Object.keys(ids).forEach((id) => w.add(id, { value: ids[id] }));
  const jsonRequest = (method, url, body) => {
    w.state.calls.push([method, url, body]);
    if (w.state.refuse) return Promise.reject(new Error('limit too low'));
    return Promise.resolve({});
  };
  const failed = (element, prefix) => (ex) => { element.textContent = prefix + ex.message; element.hidden = false; };
  w.run(storageBlock, { jsonRequest, failed });
  w.form = form;
  return w;
};

const storageChecks = async () => {
  const w = storageWorld('512');
  w.form.listeners.submit({ preventDefault: () => {} });
  check(`${storageSuite}: the Saved line stays hidden until the save lands`, w.page.live['storage-saved'].hidden, true);
  await settle();
  check(`${storageSuite}: the save sends the form values with the stored database limit`, w.state.calls, [['PUT', '/api/v1/admin/settings', {
    limits: { token_burst: 10, token_per_second: 5, account_burst: 20, account_per_second: 8, ip_per_minute: 30 },
    disk: { max_database_mib: 512, min_free_mib: 100, max_attachment_mib: 50 },
    send_floor_kib: 64,
  }]]);
  check(`${storageSuite}: the Saved line shows and nothing reloads`, [w.page.live['storage-saved'].hidden, w.reload()], [false, 0]);
  w.form.listeners.submit({ preventDefault: () => {} });
  check(`${storageSuite}: the next save hides the Saved line`, w.page.live['storage-saved'].hidden, true);
  await settle();

  const unset = storageWorld('');
  unset.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${storageSuite}: an unset database limit goes back as null`, unset.state.calls[0][2].disk.max_database_mib, null);

  const refused = storageWorld('512');
  refused.state.refuse = true;
  refused.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${storageSuite}: a refused save shows its error and no Saved line`,
    [refused.page.live['storage-error'].textContent, refused.page.live['storage-error'].hidden, refused.page.live['storage-saved'].hidden, refused.reload()],
    ['Could not save storage settings: limit too low', false, true, 0]);
};

const dateSuite = 'date and time save should swap the values';

const dateWorld = () => {
  const w = world();
  w.add('date-time-error');
  w.add('time-format-dialog', { hidden: true });
  const overlay = { hidden: false };
  const formFor = (setting, value) => {
    const form = button({ setting });
    form.elements = { [setting]: { value } };
    form.closest = () => overlay;
    return form;
  };
  const timeForm = formFor('time_format', 'h24');
  const holder = w.add('forms');
  holder.children = { '.date-time-form': [timeForm] };
  const openers = (id) => {
    const el = w.add(id, {}, id + ' 1');
    el.onHtml = (html) => {
      el.children = { '[data-open-dialog]': [button({ openDialog: 'time-format-dialog' })] };
    };
    el.onHtml(id + ' 1');
    fresh(w, id, id + ' 2');
    return el;
  };
  w.timeValue = openers('time-format-value');
  w.weekValue = openers('week-start-value');
  w.account = w.add('account-btn', {}, 'account 1', { 'data-time-format': '12h', style: 'background:blue' });
  fresh(w, 'account-btn', 'account 2', { 'data-time-format': 'h24', style: 'background:red' });
  w.overlay = overlay;
  w.timeForm = timeForm;
  w.run(dateBlock);
  return w;
};

const dateChecks = async () => {
  const w = dateWorld();
  w.timeForm.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${dateSuite}: the save sends the setting`, w.state.calls, [['PUT', '/api/settings', '{"time_format":"h24"}']]);
  check(`${dateSuite}: the save closes the dialog`, w.overlay.hidden, true);
  check(`${dateSuite}: the save swaps the shown values and the topbar button`,
    [w.timeValue.innerHTML, w.weekValue.innerHTML, w.account.innerHTML], ['time-format-value 2', 'week-start-value 2', 'account 2']);
  check(`${dateSuite}: the topbar button takes the new data attribute and style`, w.account.attrs, { 'data-time-format': 'h24', style: 'background:red' });
  check(`${dateSuite}: the save reloads nothing and shows no error`, [w.reload(), w.page.live['date-time-error'].hidden], [0, true]);
  const rebound = w.timeValue.children['[data-open-dialog]'][0];
  check(`${dateSuite}: the swapped Edit button is bound`, typeof rebound.listeners.click, 'function');
  w.page.live['date-time-error'].hidden = false;
  rebound.listeners.click();
  check(`${dateSuite}: the swapped Edit button opens its dialog and hides the old error`,
    [w.page.live['time-format-dialog'].hidden, w.page.live['date-time-error'].hidden], [false, true]);
  check(`${dateSuite}: the other swapped Edit button is bound too`, typeof w.weekValue.children['[data-open-dialog]'][0].listeners.click, 'function');

  const refused = dateWorld();
  refused.state.answers['PUT /api/settings'] = { ok: false, status: 500 };
  refused.timeForm.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${dateSuite}: a refused save shows its error, closes the dialog and swaps nothing`,
    [refused.page.live['date-time-error'].textContent, refused.overlay.hidden, refused.timeValue.innerHTML, refused.page.sent.length, refused.reload()],
    ['Could not save the setting: HTTP 500', true, 'time-format-value 1', 0, 0]);

  const stale = dateWorld();
  stale.state.settingsStatus = 500;
  stale.timeForm.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${dateSuite}: a failed re-read shows the error, closes the dialog and reloads nothing`,
    [stale.page.live['date-time-error'].textContent, stale.overlay.hidden, stale.timeValue.innerHTML, stale.reload()],
    ['Could not save the setting: HTTP 500', true, 'time-format-value 1', 0]);
};

const avatarSuite = 'avatar save should swap the preview and topbar';

const avatarWorld = (kind) => {
  const w = world();
  w.dialog = w.add('avatar-dialog', { hidden: false });
  const form = w.add('avatar-form', { elements: { 'avatar-kind': { value: kind } }, querySelectorAll: () => [] });
  w.add('avatar-error');
  w.add('avatar-text-fields');
  w.add('avatar-image-fields');
  w.add('avatar-change');
  w.add('avatar-text', { value: 'CS' });
  w.add('avatar-text-color', { value: '#ffffff' });
  w.add('avatar-background', { value: '#112233' });
  w.file = w.add('avatar-file', { files: [] });
  w.preview = w.add('avatar-preview', {}, 'preview 1', { style: 'background:blue' });
  w.account = w.add('account-btn', {}, 'account 1', { style: 'background:blue' });
  fresh(w, 'avatar-preview', 'preview 2', { style: 'background:#112233' });
  fresh(w, 'account-btn', 'account 2', { style: 'background:#112233' });
  w.form = form;
  w.run(avatarBlock);
  return w;
};

const avatarChecks = async () => {
  const w = avatarWorld('text');
  w.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${avatarSuite}: a text save sends the avatar`, w.state.calls,
    [['PUT', '/api/settings', '{"avatar":{"text":"CS","text_color":"#ffffff","background":"#112233"}}']]);
  check(`${avatarSuite}: the save closes the dialog`, w.dialog.hidden, true);
  check(`${avatarSuite}: the save swaps the preview and the topbar button`,
    [w.preview.innerHTML, w.account.innerHTML], ['preview 2', 'account 2']);
  check(`${avatarSuite}: the swapped elements take the new style`, [w.preview.attrs, w.account.attrs],
    [{ style: 'background:#112233' }, { style: 'background:#112233' }]);
  check(`${avatarSuite}: the save reloads nothing and shows no error`, [w.reload(), w.page.live['avatar-error'].hidden], [0, true]);

  const image = avatarWorld('image');
  image.file.files = [{ type: 'image/png' }];
  image.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${avatarSuite}: an image save puts the file and swaps without a reload`,
    [image.state.calls.map((c) => c[0] + ' ' + c[1]), image.preview.innerHTML, image.account.innerHTML, image.dialog.hidden, image.reload()],
    [['PUT /api/avatar'], 'preview 2', 'account 2', true, 0]);

  const none = avatarWorld('image');
  none.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${avatarSuite}: an image save with no file shows its error and keeps the dialog`,
    [none.page.live['avatar-error'].textContent, none.dialog.hidden, none.state.calls.length], ['Could not save the avatar: select an image file', false, 0]);

  const refused = avatarWorld('text');
  refused.state.answers['PUT /api/settings'] = { ok: false, status: 500 };
  refused.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${avatarSuite}: a refused save shows its error, keeps the dialog and swaps nothing`,
    [refused.page.live['avatar-error'].textContent, refused.dialog.hidden, refused.preview.innerHTML, refused.reload()],
    ['Could not save the avatar: HTTP 500', false, 'preview 1', 0]);

  const stale = avatarWorld('text');
  stale.state.settingsStatus = 500;
  stale.form.listeners.submit({ preventDefault: () => {} });
  await settle();
  check(`${avatarSuite}: a failed re-read shows the error, keeps the old preview and reloads nothing`,
    [stale.page.live['avatar-error'].textContent, stale.preview.innerHTML, stale.reload()],
    ['Could not save the avatar: HTTP 500', 'preview 1', 0]);
};

process.on('unhandledRejection', (ex) => check('a rejection should not go unhandled: ' + ex.message, false, true));

const guarded =(suite) => () => suite().catch((ex) => check('a suite should not throw: ' + ex.message, false, true));

guarded(run)()
  .then(guarded(storageChecks))
  .then(guarded(dateChecks))
  .then(guarded(avatarChecks))
  .then(finish);

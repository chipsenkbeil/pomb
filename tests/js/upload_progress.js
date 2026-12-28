const { slice } = require('./support/slice.js');
const { fakeXhr } = require('./support/fake_xhr.js');
const { requestProgress, uploadProgressText } = require('../../static/pure.js');

const BYTES_PER_MIB = 1048576;
const toasts = [];
const refusals = [];
const sent = [];
const bar = [];
let refreshes = 0;
let modalDirty = false;
let modalTab = '';
let respond = () => ({ status: 200, text: '{}', progress: [] });

const element = () => ({
  attrs: {},
  children: [],
  setAttribute(key, value) { this.attrs[key] = value; },
  append(...nodes) { this.children.push(...nodes); },
  remove() { this.removed = true; },
});
const panel = element();
panel.prepend = (node) => { panel.children.unshift(node); };
const rowsDuring = [];
const input = { getAttribute: () => String(2 * BYTES_PER_MIB) };
const document = {
  getElementById: (id) => ({ 'tm-panel-attachments': panel, 'modal-attachment-file': input })[id] || null,
  createElement: () => element(),
};
const timers = { set: (run) => { run(); return 1; }, clear: () => {} };
const pageProgress = requestProgress(0, timers, (on) => bar.push(on));
const XMLHttpRequest = fakeXhr((xhr) => {
  rowsDuring.push(panel.children.filter((row) => !row.removed).map((row) => row.children[0].textContent));
  return respond(xhr);
}, sent);
const toast = (message) => { toasts.push(message); };
const attachmentRefusal = (res, name, limit) => { refusals.push([res.status, name, limit]); return Promise.resolve(); };
const modalTaskId = () => 't1';
const refreshModal = () => { refreshes++; };
eval(slice('  const uploadRow', '  function attachPastedImages') + slice('  function uploadAttachments', '  function deleteAttachmentMessage'));

const { check, finish } = require('./support/check.js');
const UNTIL_TIMEOUT_MS = 2000;
const until = (ready) => new Promise((done, fail) => {
  const started = Date.now();
  const poll = () => {
    if (ready()) done();
    else if (Date.now() - started > UNTIL_TIMEOUT_MS) fail(new Error('upload_progress: condition never held'));
    else setTimeout(poll, 1);
  };
  poll();
});
const rowText = (row) => row.children[0].textContent;

(async () => {
  respond = () => ({ status: 200, text: '{"id":"a1","name":"a.txt"}', progress: [[5, 10]] });
  uploadAttachments([{ name: 'a.txt', size: 10, type: 'text/plain' }]);
  await until(() => refreshes === 1);
  const row = panel.children[0];
  check('an upload adds a row to the attachments panel', rowText(row), 'a.txt 50%');
  check('the row carries the progress meter', [row.children[1].max, row.children[1].value], [1, 0.5]);
  check('the row is removed when the upload finishes', row.removed, true);
  check('the row showed the file name while the request ran', rowsDuring[0], ['a.txt 0%']);
  check('an upload counts toward the page bar and releases it', bar, [true, false]);
  check('a finished upload refreshes the dialog', [refreshes, modalDirty, modalTab], [1, true, 'attachments']);

  respond = () => ({ status: 413, text: 'too big', progress: [[2, 10]] });
  uploadAttachments([{ name: 'b.txt', size: 10, type: '' }]);
  await until(() => panel.children[0].removed && refusals.length === 1);
  check('a refused upload removes its row', panel.children[0].removed, true);
  check('a refused upload reports the status and limit', refusals, [[413, 'b.txt', 2]]);
  check('a refused upload releases the page bar', bar, [true, false, true, false]);

  respond = () => { throw new Error('offline'); };
  uploadAttachments([{ name: 'c.txt', size: 10, type: '' }]);
  await until(() => toasts.length === 1);
  check('a failed upload removes its row and says so', [panel.children[0].removed, toasts], [true, ['Could not upload c.txt.']]);
  check('a failed upload releases the page bar', bar, [true, false, true, false, true, false]);

  respond = () => ({ abort: true });
  uploadAttachments([{ name: 'f.txt', size: 10, type: '' }]);
  await until(() => toasts.length === 2);
  check('an aborted upload removes its row and says so', [panel.children[0].removed, toasts[1]], [true, 'Could not upload f.txt.']);
  check('an aborted upload releases the page bar', bar.slice(-2), [true, false]);

  const sentBefore = sent.length;
  const rowsBefore = panel.children.length;
  uploadAttachments([{ name: 'huge.bin', size: 3 * BYTES_PER_MIB, type: '' }]);
  await until(() => toasts.length === 3);
  check('a file over the limit sends nothing and adds no row', [sent.length, panel.children.length], [sentBefore, rowsBefore]);

  respond = () => ({ status: 200, text: '{}', progress: [[10, 10]] });
  rowsDuring.length = 0;
  uploadAttachments([{ name: 'd.txt', size: 1, type: '' }, { name: 'e.txt', size: 1, type: '' }]);
  await until(() => refreshes === 2);
  check('files upload one after the other, each with its own row', rowsDuring, [['d.txt 0%'], ['e.txt 0%']]);
  finish();
})();

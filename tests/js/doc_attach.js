const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

let modalDirty = false;
let docState = { taskId: 't1' };
const toasts = [];
const refusals = [];
const urls = [];
const inserted = [];
let respond = () => ({ ok: true, json: () => Promise.resolve({ id: 'a1', name: 'notes.pdf' }) });
let dialogHidden = false;
let clicks = 0;
const BYTES_PER_MIB = 1048576;
const toast = (message) => { toasts.push(message); };
const attachmentRefusal = (res, name, limit) => { refusals.push([res.status, name, limit]); return Promise.resolve(); };
const insertAtCaret = (el, text) => { inserted.push(text); };
const fetch = (url) => { urls.push(url); try { return Promise.resolve(respond()); } catch (e) { return Promise.reject(e); } };
const nodes = {
  'doc-text': { value: '' },
  'document-dialog': { get hidden() { return dialogHidden; } },
  'doc-attach-file': { click() { clicks++; } },
  'modal-attachment-file': { getAttribute: () => String(2 * BYTES_PER_MIB) },
};
const document = { getElementById: (id) => nodes[id] };
eval(slice('  function uploadFile(', '  function attachPastedImages') +
  slice('  function attachmentLink(', '  function wireDocumentDialog'));

const { check, finish } = require('./support/check.js');
const later = () => new Promise((done) => { setTimeout(done, 5); });

check('doc_attach_inserts_link: a plain name links the file route', attachmentLink('t1', { id: 'a1', name: 'notes.pdf' }),
  '[notes.pdf](/api/tasks/t1/attachments/a1/file)');
check('doc_attach_inserts_link: both ids are encoded', attachmentLink('t/1', { id: 'a 1', name: 'x' }),
  '[x](/api/tasks/t%2F1/attachments/a%201/file)');
check('doc_attach_inserts_link: a realistic name keeps its text', attachmentLink('t1', { id: 'a1', name: 'Q3 report (final) é.pdf' }),
  '[Q3 report (final) é.pdf](/api/tasks/t1/attachments/a1/file)');
check('doc_attach_escapes: brackets are escaped', attachmentLink('t1', { id: 'a1', name: 'a[1].txt' }),
  '[a\\[1\\].txt](/api/tasks/t1/attachments/a1/file)');
check('doc_attach_escapes: a backslash is escaped', attachmentLink('t1', { id: 'a1', name: 'a\\b' }),
  '[a\\\\b](/api/tasks/t1/attachments/a1/file)');
check('doc_attach_escapes: a closing bracket before a paren cannot end the link', attachmentLink('t1', { id: 'a1', name: '](x)' }),
  '[\\](x)](/api/tasks/t1/attachments/a1/file)');

documentTool('attach');
check('doc_attach_inserts_link: the Attach tool opens the file input', clicks, 1);

(async () => {
  attachToDocument({ name: 'notes.pdf', type: 'application/pdf' });
  await later();
  check('doc_attach_inserts_link: the file is posted to the task', urls[0],
    '/api/tasks/t1/attachments?name=notes.pdf&mime=application%2Fpdf');
  check('doc_attach_inserts_link: the link is inserted', inserted, ['[notes.pdf](/api/tasks/t1/attachments/a1/file)']);
  check('doc_attach_inserts_link: the modal is marked dirty', modalDirty, true);

  attachToDocument({ name: 'blob', type: '' });
  await later();
  check('doc_attach_inserts_link: an empty type falls back to octet-stream', urls[1],
    '/api/tasks/t1/attachments?name=blob&mime=application%2Foctet-stream');

  inserted.length = 0;
  modalDirty = false;
  respond = () => ({ ok: false, status: 413 });
  attachToDocument({ name: 'big.bin', type: '' });
  await later();
  check('doc_attach_refused: nothing is inserted', inserted, []);
  check('doc_attach_refused: the refusal names the file and limit', refusals, [[413, 'big.bin', 2]]);
  check('doc_attach_refused: the modal stays clean', modalDirty, false);

  respond = () => { throw new Error('offline'); };
  attachToDocument({ name: 'lost.txt', type: 'text/plain' });
  await later();
  check('doc_attach_refused: a network failure inserts nothing', inserted, []);
  check('doc_attach_refused: a network failure toasts the name', toasts, ['Could not upload lost.txt.']);

  respond = () => ({ ok: true, json: () => Promise.resolve({ id: 'a2', name: 'late.txt' }) });
  toasts.length = 0;
  dialogHidden = true;
  attachToDocument({ name: 'late.txt', type: 'text/plain' });
  await later();
  check('doc_attach_stale: a closed dialog inserts nothing', inserted, []);
  check('doc_attach_stale: a closed dialog toasts', toasts, ['late.txt was attached, but the text it belonged to is gone.']);
  dialogHidden = false;

  const before = urls.length;
  attachToDocument(undefined);
  docState = { taskId: null };
  attachToDocument({ name: 'x', type: '' });
  await later();
  check('doc_attach_refused: no file or no task uploads nothing', urls.length, before);
  finish();
})();

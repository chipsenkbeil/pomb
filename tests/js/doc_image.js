const { slice } = require('./support/slice.js');
const { fakeXhr } = require('./support/fake_xhr.js');

let modalDirty = false;
let docState = { taskId: 't1' };
const toasts = [];
const refusals = [];
const sent = [];
const inserted = [];
const previews = [];
const reply = (id, name) => ({ status: 200, text: JSON.stringify({ id, name }) });
let respond = () => reply('a1', 'shot.png');
let dialogHidden = false;
let imageClicks = 0;
let attachClicks = 0;
const BYTES_PER_MIB = 1048576;
const PASTE_IMAGE_TYPE = /^image\/(png|jpeg|webp|gif)$/;
const toast = (message) => { toasts.push(message); };
const attachmentRefusal = (res, name, limit) => { refusals.push([res.status, name, limit]); return Promise.resolve(); };
const insertAtCaret = (el, text) => { inserted.push(text); };
const XMLHttpRequest = fakeXhr((xhr) => respond(xhr), sent);
const pageProgress = { begin: () => {}, end: () => {} };
const uploadProgressText = (name, fraction) => name + ' ' + fraction;
const api = (url, method, body) => {
  previews.push([url, method, body]);
  return Promise.resolve({ ok: true, text: () => Promise.resolve('<p>html</p>') });
};
const nodes = {
  'doc-text': { value: 'typed', selectionStart: 0, selectionEnd: 0 },
  'document-dialog': { get hidden() { return dialogHidden; } },
  'doc-image-file': { click() { imageClicks++; } },
  'doc-attach-file': { click() { attachClicks++; } },
  'modal-attachment-file': { getAttribute: () => String(2 * BYTES_PER_MIB) },
};
const document = { getElementById: (id) => nodes[id] };
const attachmentImageMarkup = eval(slice('  function imageAlt(', '  function insertAtCaret') +
  slice('  function uploadImage(', '  function attachPastedImages') +
  slice('  function docRender(', '  function docShow') +
  slice('  function attachmentLink(', '  function wireDocumentDialog') +
  ';attachmentImageMarkup');

const { check, finish } = require('./support/check.js');
const png = (name) => ({ name, type: 'image/png' });

check('doc_image_inserts_markup: the name becomes the alt text', attachmentImageMarkup('shot.png', 'a1'),
  '![shot](attachment:a1)\n');
check('doc_image_inserts_markup: a name with markup characters is cleaned', attachmentImageMarkup('a[1]_*b*.jpg', 'a1'),
  '![a 1 b](attachment:a1)\n');
check('doc_image_inserts_markup: a name of only an extension falls back to image', attachmentImageMarkup('.png', 'a1'),
  '![image](attachment:a1)\n');

documentTool('image');
check('doc_image_inserts_markup: the Image tool opens the image input', [imageClicks, attachClicks], [1, 0]);
check('doc_image_inserts_markup: the Image tool types no template', nodes['doc-text'].value, 'typed');

(async () => {
  await docRender('![x](attachment:a1)', { textContent: '' });
  check('doc_image_preview: the preview request carries the task id', previews,
    [['/api/markdown/preview', 'POST', { description: '![x](attachment:a1)', task_id: 't1' }]]);

  await attachChosenImage(png('shot.png'));
  check('doc_image_inserts_markup: the image is posted to the task', sent[0].url,
    '/api/tasks/t1/attachments?name=shot.png&mime=image%2Fpng');
  check('doc_image_inserts_markup: the markup is inserted', inserted, ['![shot](attachment:a1)\n']);
  check('doc_image_inserts_markup: the modal is marked dirty', modalDirty, true);

  respond = () => reply('a2', 'pasted');
  await attachChosenImage(png('image.png'));
  check('doc_image_inserts_markup: a camera name gets a unique one', /^\/api\/tasks\/t1\/attachments\?name=pasted-\d+-0\.png&/.test(sent[1].url), true);

  const posted = sent.length;
  inserted.length = 0;
  await attachChosenImage({ name: 'doc.pdf', type: 'application/pdf' });
  await attachChosenImage({ name: 'mystery', type: '' });
  check('doc_image_type: a non-image file uploads nothing', [sent.length, inserted], [posted, []]);
  check('doc_image_type: a non-image file toasts the allowed types', toasts,
    ['Only PNG, JPEG, WebP and GIF images can be inserted.', 'Only PNG, JPEG, WebP and GIF images can be inserted.']);
  toasts.length = 0;

  modalDirty = false;
  respond = () => ({ status: 413 });
  await attachChosenImage(png('big.png'));
  check('doc_image_refused: nothing is inserted', inserted, []);
  check('doc_image_refused: the refusal names the file and limit', refusals, [[413, 'big.png', 2]]);
  check('doc_image_refused: the modal stays clean', modalDirty, false);

  respond = () => { throw new Error('offline'); };
  await attachChosenImage(png('lost.png'));
  check('doc_image_refused: a network failure inserts nothing', inserted, []);
  check('doc_image_refused: a network failure toasts the name', toasts, ['Could not upload lost.png.']);

  respond = () => reply('a3', 'late.png');
  toasts.length = 0;
  dialogHidden = true;
  await attachChosenImage(png('late.png'));
  check('doc_image_stale: a closed dialog inserts nothing', inserted, []);
  check('doc_image_stale: a closed dialog toasts', toasts, ['late.png was attached, but the text it belonged to is gone.']);
  dialogHidden = false;

  const before = sent.length;
  await attachChosenImage(undefined);
  docState = { taskId: null };
  await attachChosenImage(png('x.png'));
  check('doc_image_refused: no file or no task uploads nothing', sent.length, before);
  finish();
})();

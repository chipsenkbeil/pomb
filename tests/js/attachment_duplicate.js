const { check, finish } = require('./support/check.js');

const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

let toasts = [];
const toast = (...args) => { toasts.push(args); };
eval(slice('  const duplicateAttachmentText', '  var PASTE_IMAGE_TYPE'));

const id = '0b7d4c1e-5a52-4d0e-9a57-3f1f0f6c2a11';
const held = (name) => 'the task already holds this file as attachment ' + id + ' named ' + name;

const respond = (status, text, header) => ({
  status,
  headers: { get: (key) => (key === 'X-Pomb-Error-Code' && header ? header : null) },
  text: () => Promise.resolve(text),
});
const refuse = (name, res) => {
  toasts = [];
  return attachmentRefusal(res, name, 10).then(() => toasts);
};
const duplicate = (message) => respond(409, JSON.stringify({ code: 'duplicate_attachment', message }));

refuse('a.png', duplicate(held('a.png'))).then((got) => {
  check('a same-name file is told to rename', got, [['a.png is already attached to this task. To attach a different file with this name, rename it first.']]);
  check('the same-name toast hides the id', JSON.stringify(got).indexOf(id), -1);
  return refuse('b.png', duplicate(held('a.png')));
}).then((got) => {
  check('a same-content file names the holder', got, [['b.png is already attached to this task as a.png.']]);
  check('the holder toast hides the id', JSON.stringify(got).indexOf(id), -1);
  return refuse('c.png', duplicate('the task already holds this file'));
}).then((got) => {
  check('no held name gives the short sentence', got, [['c.png is already attached to this task.']]);
  return refuse('é ü.png', duplicate(held('a named b.png')));
}).then((got) => {
  check('a held name with spaces and the word named is kept whole', got, [['é ü.png is already attached to this task as a named b.png.']]);
  return refuse('a named b.png', duplicate(held('a named b.png')));
}).then((got) => {
  check('a same-name file whose name holds the word named is told to rename', got[0][0].indexOf('rename it first') > 0, true);
  return refuse('d.png', respond(409, held('d.png'), 'duplicate_attachment'));
}).then((got) => {
  check('a plain text body with the code header is a duplicate', got, [['d.png is already attached to this task. To attach a different file with this name, rename it first.']]);
  check('the plain text toast hides the id', JSON.stringify(got).indexOf(id), -1);
  return refuse('e.png', respond(409, JSON.stringify({ code: 'quota_exceeded', message: 'too many' })));
}).then((got) => {
  check('another 409 keeps the title and message', got, [['Could not upload e.png.', 'Too many']]);
  return refuse('f.png', respond(500, 'broke'));
}).then((got) => {
  check('a plain text refusal keeps the title and message', got, [['Could not upload f.png.', 'Broke']]);
  finish();
});

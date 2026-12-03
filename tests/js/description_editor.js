const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

let els = {};
let pastedImages = false;
let previews = [];
let saves = 0;
let refreshes = 0;
const modalTaskId = () => 't1';
const docRender = (text, into, taskId) => { previews.push([text, taskId]); };
const bindImagePaste = () => {};
const saveDescriptionEditor = () => { saves++; };
const closeCommentEditors = () => false;
const fitCommentBox = () => {};
const refreshModal = () => { refreshes++; };
const cssEscape = (s) => s;
const bindDescriptionBlock = () => {};
const swapped = { block: null };
const document = {
  getElementById: (id) => els[id] || null,
  querySelector: () => ({}),
  querySelectorAll: () => [],
  importNode: (node) => node,
};
class DOMParser {
  parseFromString() {
    return {
      getElementById: (id) => (id === 'modal-description-text' ? swapped.block : { dataset: { description: 'new', descriptionHash: 'h2' } }),
      querySelectorAll: () => [],
    };
  }
}

const field = (extra) => Object.assign({
  hidden: false, value: '', dataset: {}, focus() { this.focused = true; }, setSelectionRange(a, b) { this.range = [a, b]; },
  replaceWith(next) { els['modal-description-text'] = next; },
}, extra);

const reset = () => {
  els = {
    'desc-editor': field({ hidden: true }),
    'desc-editor-input': field(),
    'desc-editor-preview': field({ hidden: true }),
    'desc-editor-tools': field(),
    'modal-description-text': field(),
    'modal-description-wrap': field({ dataset: { description: 'saved text' } }),
  };
  pastedImages = false;
  previews = [];
  saves = 0;
};

const api = eval('(() => {' +
  slice('  const MD_WRAPS', '  var DESC_SKIP') +
  slice('  function swapDescription', '  function saveDescriptionEditor') +
  slice('  function discardModalDrafts', '  // ---------- timer log page') +
  'return { mdToolbarApply, mdContinueList, openDescriptionEditor, closeDescriptionEditor, descEditorTab, descEditorEnter,' +
  ' descEditorDraft, descEditorRestore, swapDescription, discardModalDrafts };})()');

const { check, finish } = require('./support/check.js');

const at = (value, start, end) => ({ value, start, end: end === undefined ? start : end });

check('toolbar wraps the selection in bold', api.mdToolbarApply(at('a word b', 2, 6), 'bold'), at('a **word** b', 4, 8));
check('toolbar wraps the selection in italic', api.mdToolbarApply(at('a word b', 2, 6), 'italic'), at('a _word_ b', 3, 7));
check('toolbar wraps the selection in a link', api.mdToolbarApply(at('see docs', 4, 8), 'link'), at('see [docs](https://)', 5, 9));
check('toolbar inserts the pair at the caret', api.mdToolbarApply(at('ab', 1), 'bold'), at('a****b', 3, 3));
check('toolbar marks the caret line as a heading', api.mdToolbarApply(at('one\ntwo', 5), 'heading'), at('one\n## two', 8, 8));
check('toolbar marks every selected line as a heading', api.mdToolbarApply(at('a\nb', 0, 3), 'heading'), at('## a\n## b', 3, 9));
check('toolbar marks the first line at offset zero', api.mdToolbarApply(at('\nx', 0), 'list'), at('- \nx', 2, 2));
check('toolbar marks every selected line as a list', api.mdToolbarApply(at('a\nb\nc', 0, 3), 'list'), at('- a\n- b\nc', 2, 7));
check('toolbar ignores an unknown action', api.mdToolbarApply(at('a', 0), 'nope'), at('a', 0));

check('enter continues a list with a dash', api.mdContinueList(at('- one', 5)), at('- one\n- ', 8));
check('enter continues a list with a star', api.mdContinueList(at('* one', 5)), at('* one\n* ', 8));
check('enter continues a numbered list and counts up', api.mdContinueList(at('1. one', 6)), at('1. one\n2. ', 10));
check('enter counts up across a digit boundary', api.mdContinueList(at('9. nine', 7)), at('9. nine\n10. ', 12));
check('enter continues an indented item', api.mdContinueList(at('- a\n  - b', 9)), at('- a\n  - b\n  - ', 14));
check('enter in the middle of an item moves the rest down', api.mdContinueList(at('- ab', 3)), at('- a\n- b', 6));
check('enter on a plain line is left alone', api.mdContinueList(at('hello', 5)), at('hello', 5));
check('enter with a selection is left alone', api.mdContinueList(at('- one', 2, 5)), at('- one', 2, 5));
check('enter inside the marker is left alone', api.mdContinueList(at('- one', 1)), at('- one', 1));

check('empty item ends the list', api.mdContinueList(at('- one\n- ', 8)), at('- one\n', 6));
check('empty numbered item ends the list', api.mdContinueList(at('1. a\n2. \nz', 8)), at('1. a\n\nz', 5));
check('a blank dash item with spaces ends the list', api.mdContinueList(at('- a\n-   ', 8)), at('- a\n', 4));

const key = (extra) => Object.assign({
  key: 'Enter', prevented: false, stopped: false, preventDefault() { this.prevented = true; }, stopPropagation() { this.stopped = true; },
}, extra);

reset();
api.openDescriptionEditor();
check('opening shows the editor with the saved text', [els['desc-editor'].hidden, els['modal-description-text'].hidden, els['desc-editor-input'].value], [false, true, 'saved text']);

els['desc-editor-input'].value = 'draft';
api.openDescriptionEditor();
check('opening again keeps the draft', els['desc-editor-input'].value, 'draft');

api.descEditorTab('preview');
check('the preview tab renders the text through the preview call', [previews, els['desc-editor-preview'].hidden, els['desc-editor-input'].hidden], [[['draft', 't1']], false, true]);
api.descEditorTab('write');
check('the write tab shows the field again', [els['desc-editor-preview'].hidden, els['desc-editor-input'].hidden], [true, false]);

api.closeDescriptionEditor();
check('closing shows the text block again', [els['desc-editor'].hidden, els['modal-description-text'].hidden], [true, false]);

reset();
api.openDescriptionEditor();
els['desc-editor-input'].value = 'draft';
pastedImages = true;
const draft = api.descEditorDraft();
reset();
api.descEditorRestore(draft);
check('a refreshed modal gets the open editor and its draft back', [els['desc-editor'].hidden, els['desc-editor-input'].value, pastedImages], [false, 'draft', true]);

reset();
check('a closed editor leaves no draft', api.descEditorDraft(), null);

reset();
api.openDescriptionEditor();
swapped.block = field();
api.swapDescription('<html>');
check('a restore keeps the text block hidden while the editor is open', els['modal-description-text'].hidden, true);
api.closeDescriptionEditor();
swapped.block = field();
api.swapDescription('<html>');
check('a restore shows the text block when the editor is closed', els['modal-description-text'].hidden, false);

reset();
api.openDescriptionEditor();
check('escape discards the open editor', [api.discardModalDrafts(), els['desc-editor'].hidden], [true, true]);
check('escape with nothing open discards nothing', api.discardModalDrafts(), false);

reset();
let event = key({ ctrlKey: true });
api.descEditorEnter(Object.assign(event, { target: els['desc-editor-input'] }));
check('control enter saves and stops the modal handler', [saves, event.prevented, event.stopped], [1, true, true]);

els['desc-editor-input'].value = '- one';
els['desc-editor-input'].selectionStart = 5;
els['desc-editor-input'].selectionEnd = 5;
event = key({ target: els['desc-editor-input'] });
api.descEditorEnter(event);
check('enter on a list line is taken and continues the list', [event.prevented, els['desc-editor-input'].value, els['desc-editor-input'].range], [true, '- one\n- ', [8, 8]]);

els['desc-editor-input'].value = 'plain';
els['desc-editor-input'].selectionStart = 5;
els['desc-editor-input'].selectionEnd = 5;
event = key({ target: els['desc-editor-input'] });
api.descEditorEnter(event);
check('enter on a plain line is left to the browser', event.prevented, false);

els['desc-editor-input'].value = '- one';
els['desc-editor-input'].selectionStart = 5;
els['desc-editor-input'].selectionEnd = 5;
event = key({ target: els['desc-editor-input'], shiftKey: true });
api.descEditorEnter(event);
check('shift enter is left to the browser', [event.prevented, els['desc-editor-input'].value], [false, '- one']);

finish();

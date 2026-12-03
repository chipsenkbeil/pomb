const src = require('fs').readFileSync(process.argv[2], 'utf8');
const fn = (start) => {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  return src.slice(from, src.indexOf('\n  }\n', from) + '\n  }\n'.length);
};

let modal = null;
let barTitle = null;
let boardsResult = null;
let loaded = [];
let toasts = [];
const relationDialog = { boardId: 'b1' };

const select = () => {
  const s = { options: [], value: '' };
  Object.defineProperty(s, 'textContent', {
    get: () => '',
    set: () => { s.options = []; },
  });
  s.appendChild = (o) => { s.options.push(o); };
  return s;
};
const boardSel = select();
const overlay = {
  hidden: true,
  querySelector: () => ({ style: {}, offsetWidth: 0, offsetHeight: 0 }),
};
const elements = {
  'relation-dialog': overlay,
  'rel-board': boardSel,
  'rel-search': { value: '', focus: () => {} },
  'rel-kind': { selectedIndex: 1 },
};
const document = {
  title: 'Cycle & lead time — Pomb',
  getElementById: (id) => elements[id] || null,
  querySelector: (sel) => {
    if (sel === '#modal-root .task-modal') return modal;
    if (sel === '.board-bar-title') return barTitle;
    return null;
  },
};
const window = { innerWidth: 1000, innerHeight: 800 };
const modalBoardId = () => 'b1';
const relationNode = (tag, cls, text) => ({ value: '', textContent: text });
const loadRelationTasks = (id) => { loaded.push(id); };
const toast = (m) => { toasts.push(m); };
const fetchJson = () => boardsResult();
eval(fn('  function modalTaskBoard() {'));
eval(fn('  function boardNameFor(id) {'));
eval(fn('  function openRelationDialog() {'));

const { check, finish } = require('./support/check.js');
const settle = () => new Promise((r) => setTimeout(r, 0)).then(() => new Promise((r) => setTimeout(r, 0)));
const labels = (sel) => sel.options.map((o) => o.textContent);
const reopen = () => {
  overlay.hidden = true;
  loaded = [];
  toasts = [];
  openRelationDialog();
};

modal = { dataset: { boardId: 'b1', boardName: 'Alpha board' } };
boardsResult = () => Promise.reject(new Error('down'));
reopen();
check('a report page labels the board with its name', labels(boardSel), ['Alpha board']);
settle().then(() => {
  check('the label survives a failed boards call', labels(boardSel), ['Alpha board']);
  check('the board stays selected', boardSel.options[0].value, 'b1');
  check('the failure is toasted', toasts, ['Could not load the boards.']);
  check('the tasks load for the current board', loaded, ['b1']);

  boardsResult = () => Promise.resolve([{ id: 'b2', name: 'Other' }]);
  reopen();
  return settle();
}).then(() => {
  check('an omitted current board is kept after the list', labels(boardSel), ['Other', 'Alpha board']);
  check('the selector stays on the current board', boardSel.value, 'b1');

  boardsResult = () => Promise.resolve([{ id: 'b1', name: 'Alpha board' }, { id: 'b2', name: 'Other' }]);
  reopen();
  return settle();
}).then(() => {
  check('a listed board is not repeated', labels(boardSel), ['Alpha board', 'Other']);

  modal = { dataset: { boardId: 'b9', boardName: 'Elsewhere' } };
  barTitle = null;
  boardsResult = () => Promise.reject(new Error('down'));
  reopen();
  check('another board modal falls back to the page title', labels(boardSel), ['Cycle & lead time']);
  return settle();
}).then(() => {
  modal = null;
  barTitle = { textContent: ' Beta ' };
  reopen();
  check('the board page reads its bar title', labels(boardSel), ['Beta']);
  return settle();
}).then(() => {
  finish();
}).catch((e) => { console.log('ERROR ' + e.stack); process.exit(1); });

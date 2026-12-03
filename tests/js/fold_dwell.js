const { CARD_KIND } = require('../../static/pure.js');
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const start = src.indexOf('  var BoardChrome = {');
const end = src.indexOf('\n  };', start) + '\n  };'.length;
if (start < 0 || end < start) throw new Error('BoardChrome not found');

const CARD = 100;
const FOLD = 50;
const VIEW = 300;

const store = () => {
  const m = {};
  return {
    getItem: (k) => (k in m ? m[k] : null),
    setItem: (k, v) => { m[k] = String(v); },
    removeItem: (k) => { delete m[k]; },
  };
};

const select = (value) => {
  const options = ['all', 'red', 'blue', ''].map((v) => ({ value: v }));
  return { tagName: 'SELECT', value, options, children: [], dataset: {} };
};

function load() {
  let raw = 0;
  const list = { dataset: { columnId: 'c1' }, children: [] };
  const isFold = (el) => el.className === 'filter-fold';
  const visible = () => list.children.filter((el) => (el.isCard || isFold(el)) && !el.hidden && el.style.display !== 'none');
  const height = (el) => (el.isCard ? CARD : FOLD);
  const limit = () => Math.max(0, visible().reduce((sum, el) => sum + height(el), 0) - VIEW);
  Object.defineProperty(list, 'scrollTop', {
    get: () => { raw = Math.min(raw, limit()); return raw; },
    set: (v) => { raw = Math.max(0, Math.min(v, limit())); },
  });
  const rect = (el) => {
    const above = visible().slice(0, visible().indexOf(el)).reduce((sum, e) => sum + height(e), 0);
    const top = above - list.scrollTop;
    return { top, bottom: top + height(el) };
  };
  list.getBoundingClientRect = () => ({ top: 0, bottom: VIEW });
  list.contains = (el) => list.children.indexOf(el) !== -1;
  list.querySelectorAll = (sel) => {
    if (sel === '.task-card') return list.children.filter((el) => el.isCard);
    if (sel === '.task-card, .filter-fold') return list.children.filter((el) => el.isCard || isFold(el));
    return [];
  };
  list.insertBefore = (row, ref) => { list.children.splice(list.children.indexOf(ref), 0, row); };
  list.querySelector = () => null;
  const card = (i) => {
    const el = {
      isCard: true,
      dataset: { taskId: String(i), colorValue: i % 2 === 0 ? 'red' : 'blue', labels: '[]', filterFields: '{}', memberIds: '', dueAt: '' },
      style: new Proxy({}, {
        set: (target, key, value) => {
          target[key] = value;
          list.scrollTop = list.scrollTop;
          return true;
        },
      }),
      hidden: false,
      classList: { contains: (name) => name === 'task-card', toggle: () => {} },
      closest: (sel) => (sel === '.task-list' ? list : null),
      querySelector: () => null,
      getBoundingClientRect: () => rect(el),
    };
    return el;
  };
  const cards = [];
  for (let i = 0; i < 10; i++) cards.push(card(i));
  list.children = cards.slice();
  const els = {
    'f-user': select('all'),
    'f-color': select('all'),
    'f-date': select('all'),
    'f-epic': select(''),
    'filter-btn': { classList: { toggle: () => {} }, addEventListener: () => {} },
    'filter-remember': { checked: false },
  };
  const document = {
    getElementById: (id) => els[id] || null,
    querySelector: (sel) => (sel === 'input[name="f-fold"]:checked' ? { value: 'hide' } : null),
    createElement: (tag) => {
      const handlers = {};
      const row = {
        tagName: tag.toUpperCase(),
        className: '',
        style: {},
        textContent: '',
        handlers,
        addEventListener: (type, fn) => { handlers[type] = fn; },
      };
      row.remove = () => { list.children.splice(list.children.indexOf(row), 1); };
      row.getBoundingClientRect = () => rect(row);
      return row;
    },
    querySelectorAll: (sel) => {
      if (sel === '.task-card') return list.children.filter((el) => el.isCard);
      if (sel === '.task-list') return [list];
      if (sel === '.filter-fold') return list.children.filter(isFold);
      return [];
    },
  };
  const timers = [];
  let now = 0;
  const window = {
    sessionStorage: store(),
    localStorage: store(),
    addEventListener: () => {},
    setTimeout: (fn, ms) => { timers.push({ fn, at: now + ms }); return timers.length; },
    clearTimeout: (id) => { if (id) timers[id - 1] = null; },
  };
  const tick = (ms) => {
    const until = now + ms;
    for (;;) {
      const due = timers.filter((t) => t && t.at <= until).sort((a, b) => a.at - b.at)[0];
      if (!due) break;
      timers[timers.indexOf(due)] = null;
      now = due.at;
      due.fn();
    }
    now = until;
  };
  const boardId = () => 'b1';
  const chrome = eval('(function () {' + src.slice(start, end) + '\n return BoardChrome; })()');
  chrome.syncLegendFilter = () => {};
  return { chrome, cards, list, els, tick };
}

const { check, finish } = require('./support/check.js');

const folded = () => {
  const page = load();
  page.chrome.filterOnEpic('7');
  const fold = page.list.children.find((el) => el.className === 'filter-fold');
  const onFold = { closest: (sel) => (sel === '.filter-fold' ? fold : null) };
  const away = { closest: () => null };
  const inRun = {
    closest: (sel) => (sel === '.task-list' ? page.list : sel === '.task-card' ? fold._run[0] : null),
  };
  return { page, fold, onFold, away, inRun };
};
const isOpen = (fold) => fold.style.display === 'none';

let t = folded();
check('the dwell constants carry their unit', [t.page.chrome.OPEN_DWELL_MS, t.page.chrome.CLOSE_GRACE_MS], [400, 150]);
t.page.chrome.foldDragOver(t.onFold);
check('a fold stays closed on first contact', isOpen(t.fold), false);
t.page.tick(399);
check('a fold stays closed before the dwell', isOpen(t.fold), false);
t.page.chrome.foldDragOver(t.onFold);
t.page.tick(1);
check('a fold opens once the pointer has rested for the dwell', isOpen(t.fold), true);
check('a dwell open keeps the column at the top', t.page.list.scrollTop, 0);

t = folded();
t.page.chrome.foldDragOver(t.onFold);
t.page.tick(200);
t.page.chrome.foldDragOver(t.away);
t.page.tick(1000);
check('leaving before the dwell leaves the fold closed', isOpen(t.fold), false);

t = folded();
t.page.chrome.foldDragOver(t.onFold);
t.page.tick(300);
t.page.chrome.foldDragOver(t.onFold);
t.page.tick(100);
check('repeated dragover does not restart the dwell', isOpen(t.fold), true);

t = folded();
t.page.chrome.foldDragOver(t.onFold);
t.page.tick(400);
t.page.chrome.foldDragOver(t.away);
t.page.tick(149);
check('an open fold survives the close grace', isOpen(t.fold), true);
t.page.tick(1);
check('an open fold closes after the pointer leaves', isOpen(t.fold), false);
check('the closed fold row shows again', t.fold.style.display, '');

t = folded();
t.page.chrome.foldDragOver(t.onFold);
t.page.tick(400);
t.page.chrome.foldDragOver(t.away);
t.page.tick(100);
t.page.chrome.foldDragOver(t.inRun);
t.page.tick(1000);
check('returning to the opened cards cancels the close', isOpen(t.fold), true);

t = folded();
t.page.chrome.foldDragOver(t.onFold);
t.page.chrome.unfold();
t.page.tick(1000);
check('drag end cancels a pending open', t.page.chrome.openedFold, null);

t = folded();
t.page.chrome.foldDragOver(t.onFold);
t.page.tick(400);
t.page.chrome.foldDragOver(t.away);
t.page.chrome.unfold();
t.page.tick(1000);
check('drag end leaves no timer to close or open a fold later', t.page.chrome.openedFold, null);

t = folded();
t.page.chrome.foldDragOver(t.onFold);
t.page.chrome.refold();
t.page.tick(1000);
check('a refold cancels a pending open', t.page.chrome.openedFold, null);

t = folded();
t.page.chrome.foldDragOver(t.onFold);
t.page.chrome.openUnderPointer();
check('fold_should_open_at_once_for_the_fold_under_the_pointer', isOpen(t.fold), true);
t.page.tick(1000);
check('fold_should_open_at_once_for_the_fold_under_the_pointer leaves it open', isOpen(t.fold), true);

t = folded();
t.page.chrome.foldDragOver(t.onFold, true);
t.page.tick(1000);
check('fold_should_open_at_once_when_dragover_holds_alt', [isOpen(t.fold), t.page.chrome.openTimer], [true, null]);

t = folded();
t.page.chrome.openUnderPointer();
t.page.chrome.foldDragOver(t.onFold);
t.page.chrome.foldDragOver(t.away);
t.page.chrome.openUnderPointer();
t.page.tick(1000);
check('fold_should_stay_closed_with_no_fold_under_the_pointer', isOpen(t.fold), false);

t = folded();
check('fold_row_should_be_a_button', [t.fold.tagName, t.fold.type], ['BUTTON', 'button']);

t = folded();
t.fold.handlers.click();
check('fold_click_should_open_the_row', [isOpen(t.fold), t.page.chrome.openedFold === t.fold], [true, true]);
check('fold_click_should_open_the_row shows the run', t.fold._run.map((el) => el.style.display), t.fold._run.map(() => ''));

t = folded();
t.fold.handlers.click();
t.page.chrome.filterOnEpic('7');
const refolded = t.page.list.children.find((el) => el.className === 'filter-fold');
check('fold_click_should_refold_on_next_filter', [t.page.chrome.openedFold, t.page.list.children.includes(t.fold), refolded.style.display, refolded._run.map((el) => el.style.display)], [null, false, undefined, refolded._run.map(() => 'none')]);

const withVisible = (...shown) => {
  const page = load();
  page.chrome.filterOnEpic('7');
  page.cards[7].style.display = 'none';
  shown.forEach((i) => { page.cards[i].style.display = ''; });
  page.chrome.refold();
  const fold = page.list.children.find((el) => el.className === 'filter-fold');
  const rect = fold.getBoundingClientRect();
  return { page, fold, top: rect.top + 1, bottom: rect.bottom - 1 };
};

t = withVisible(5);
check('fold_edge a top-half drop places the card before the first folded card', t.page.chrome.foldDropPlace(t.fold, t.top, null), t.page.cards[0]);
check('fold_edge a bottom-half drop places the card after the last folded card', t.page.chrome.foldDropPlace(t.fold, t.bottom, null), t.page.cards[5]);
check('fold_edge a bottom-half drop skips the dragged card', t.page.chrome.foldDropPlace(t.fold, t.bottom, t.page.cards[5]), t.page.cards[6]);

t = withVisible(1, 3);
check('fold_edge a bottom-half drop skips the dragged card and the next fold row', t.page.chrome.foldDropPlace(t.fold, t.bottom, t.page.cards[1]), t.page.cards[2]);

t = withVisible(9);
check('fold_edge a bottom-half drop of the last card appends', t.page.chrome.foldDropPlace(t.fold, t.bottom, t.page.cards[9]), null);

t = withVisible(1);
check('fold_edge a fold of one card places before it on the top half', t.page.chrome.foldDropPlace(t.fold, t.top, null), t.page.cards[0]);
check('fold_edge a fold of one card places after it on the bottom half', t.page.chrome.foldDropPlace(t.fold, t.bottom, null), t.page.cards[1]);

t = withVisible();
check('fold_edge a fold that ends the list appends on the bottom half', t.page.chrome.foldDropPlace(t.fold, t.bottom, null), null);

finish();

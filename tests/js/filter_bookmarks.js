const src = require('fs').readFileSync(process.argv[2], 'utf8');
const start = src.indexOf('  var BoardChrome = {');
const end = src.indexOf('\n  };', start) + '\n  };'.length;
if (start < 0 || end < start) throw new Error('BoardChrome not found');

const select = (value) => ({ tagName: 'SELECT', value, options: [{ value: '' }, { value: 'e1' }], dataset: {}, appendChild: () => {} });

const epicSelect = () => ({
  ...select(''),
  added: [],
  set textContent(text) { this.added = []; },
  appendChild(option) { this.added.push(option.textContent); },
});

const card = (id, kind, parent) => {
  const tag = parent ? { dataset: { epicId: parent } } : null;
  return {
    dataset: { taskId: id, kind, labels: '[]', filterFields: '{}', memberIds: '', dueAt: '' },
    style: {},
    classList: { toggle: () => {} },
    querySelector: (sel) => (sel === '.card-epic-tag' ? tag : null),
    closest: () => null,
  };
};

const store = () => {
  const m = {};
  return {
    getItem: (k) => (k in m ? m[k] : null),
    setItem: (k, v) => { m[k] = String(v); },
    removeItem: (k) => { delete m[k]; },
  };
};

const listener = () => {
  const handlers = {};
  return {
    addEventListener: (type, fn) => { handlers[type] = fn; },
    fire: (type, event) => handlers[type](event || {}),
  };
};

const element = () => ({
  ...listener(),
  children: [],
  appendChild(child) { this.children.push(child); },
  setAttribute: () => {},
});

const load = (localStorage) => {
  const cards = [card('e1', 'epic'), card('e2', 'epic'), card('1', '', 'e1'), card('2', '', 'e2'), card('3', '')];
  const radios = ['hide', 'collapse'].map((value) => {
    let on = value === 'hide';
    return {
      value,
      get checked() { return on; },
      set checked(next) {
        if (next) radios.forEach((r) => r.clear());
        on = next;
      },
      clear: () => { on = false; },
    };
  });
  const els = {
    'f-user': select('all'),
    'f-color': select('all'),
    'f-date': select('all'),
    'f-epic': epicSelect(),
    'f-label-mode': select('and'),
    'f-hide-epics': { checked: false },
    'filter-remember': { checked: false },
    'filter-btn': { classList: { toggle: () => {} } },
    'filter-reset': { hidden: true },
    'filter-reset-panel': { hidden: true },
    'filter-panel': { hidden: true },
    'filter-bookmarks-toggle': listener(),
    'filter-bookmarks-count': {},
    'filter-bookmarks-list': {
      children: [],
      set innerHTML(html) { this.children = []; },
      appendChild(li) { this.children.push(li); },
    },
    'filter-bookmark-name': { ...listener(), value: '', focus: () => {} },
    'filter-bookmark-save': listener(),
  };
  const document = {
    getElementById: (id) => els[id] || null,
    createElement: element,
    querySelector: (sel) => {
      const named = /^input\[name="f-fold"\]:checked$/.exec(sel);
      if (named) return radios.find((r) => r.checked) || null;
      const value = /^input\[name="f-fold"\]\[value="(.*)"\]$/.exec(sel);
      return value ? radios.find((r) => r.value === value[1]) || null : null;
    },
    querySelectorAll: (sel) => (sel === '.task-card' ? cards : []),
  };
  const window = { localStorage, sessionStorage: store() };
  const boardId = () => 'b1';
  const preamble = 'let cssEscape = function (s) { return s; }; let cardEstimateMinutes = function () { return 0; };' +
    'let setSumBadge = function () {}; let syncWarningLine = function () {}; let toast = function () {};';
  const chrome = eval('(function () {' + preamble + src.slice(start, end) + '\n return BoardChrome; })()');
  chrome.epics = [{ id: 'e1', name: 'One' }, { id: 'e2', name: 'Two' }];
  chrome.initFilterBookmarks();
  return { chrome, cards, els, radios };
};

const { check, finish } = require('./support/check.js');
const shown = (page) => page.cards.filter((c) => c.style.display !== 'none').map((c) => c.dataset.taskId);
const checked = (page) => page.radios.filter((r) => r.checked).map((r) => r.value);
const saveAs = (page, label) => {
  page.els['filter-bookmark-name'].value = label;
  page.els['filter-bookmark-save'].fire('click');
};
const apply = (page, index) => page.els['filter-bookmarks-list'].children[index].children[0].fire('click');

const local = store();
const page = load(local);
page.chrome.setEpicFilter('e1');
page.chrome.setRadio('f-fold', 'collapse');
saveAs(page, 'epic one');
page.chrome.setEpicFilter('');
page.chrome.setRadio('f-fold', 'hide');
saveAs(page, 'plain');
const saved = JSON.parse(local.getItem('pomb-filter-bookmarks:b1'));
check('bookmark_should_restore_the_epic stores the epic', saved.map((b) => b.epic), ['e1', '']);

page.chrome.setEpicFilter('');
page.chrome.applyFilter();
apply(page, 0);
check('bookmark_should_restore_the_epic sets the filter', page.chrome.epicFilter, 'e1');
check('bookmark_should_restore_the_epic sets the select', page.els['f-epic'].value, 'e1');
check('bookmark_should_restore_the_epic filters the board', shown(page), ['e1', '1']);
check('bookmark_should_restore_the_epic refills the select', page.els['f-epic'].added, ['Show all', 'One', 'Two']);

apply(page, 1);
check('bookmark_should_clear_the_epic clears a saved empty epic', page.chrome.epicFilter, '');
check('bookmark_should_clear_the_epic clears the select', page.els['f-epic'].value, '');
check('bookmark_should_clear_the_epic shows the whole board', shown(page), ['e1', 'e2', '1', '2', '3']);

page.chrome.setEpicFilter('e2');
page.chrome.setRadio('f-fold', 'collapse');
local.setItem('pomb-filter-bookmarks:b1', JSON.stringify([{ name: 'old', user: 'all', color: 'all', date: 'all', labels: [] }]));
page.chrome.renderFilterBookmarks();
apply(page, 0);
check('bookmark_should_clear_the_epic clears for a bookmark with no epic field', page.chrome.epicFilter, '');
check('bookmark_should_restore_the_fold_mode defaults an old bookmark to hide', checked(page), ['hide']);

local.setItem('pomb-filter-bookmarks:b1', JSON.stringify(saved));
page.chrome.renderFilterBookmarks();
check('bookmark_should_restore_the_fold_mode stores the mode', saved.map((b) => b.fold), ['collapse', 'hide']);
apply(page, 0);
check('bookmark_should_restore_the_fold_mode restores collapse', checked(page), ['collapse']);
apply(page, 1);
check('bookmark_should_restore_the_fold_mode restores hide', checked(page), ['hide']);

finish();

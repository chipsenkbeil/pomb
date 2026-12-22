const fs = require('fs');
const path = require('path');
const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const hosted = [];
const document = {
  getElementById: () => ({ appendChild: (node) => { hosted.push(node); } }),
  createElement: () => ({ textContent: '' }),
};
const fetched = [];
const fetchJson = (url) => {
  fetched.push(url);
  return Promise.resolve([{ name: 'Ops', id: 'b1' }, { name: 'ops', id: 'b2' }, { name: 'Dev', id: 'b3' }]);
};
const Finder = eval(
  slice('  const cycleIndex', '\n\n') + '\n' +
  slice('  const FINDER_SOURCE', '\n\n') + '\n({\n' +
  slice('    KEYS: [', '    options: [],') +
  slice('    tokens: function', '    toggleHelp: function') +
  slice('    loadChoices: function', '    fillMenu: function') +
  slice('    onKey: function (e) {', '    query: function () {') +
  slice('    query: function () {', '    search: function () {') +
  slice('    select: function (i, scroll) {', '    excerpt: function') + '\n})',
);

const labels = (items) => items.map((item) => item.label);
const inserts = (items) => items.map((item) => item.insert);
const withState = (state) => Object.assign(Object.create(Finder), state);
const inputFor = (value, caret) => ({ value: value, selectionStart: caret === undefined ? value.length : caret });

const searchSource = fs.readFileSync(path.join(__dirname, '..', '..', 'src', 'search.rs'), 'utf8');
const rustKeys = Array.from(searchSource.matchAll(/^    \("([a-z]+)", Qualifier::/gm), (found) => found[1]);
check('every key the search API accepts is a known key, in the order of the Rust list',
  Finder.KEYS.map((def) => def.key), rustKeys);
check('the Rust list names the custom prefix the finder uses',
  searchSource.includes("pub const CUSTOM_PREFIX: char = '" + Finder.CUSTOM_HELP.example.charAt(0) + "';"), true);
check('every key in the one list is a key the search parser handles',
  Finder.KEYS.map((def) => searchSource.includes('"' + def.key + '"')), Finder.KEYS.map(() => true));
check('every key becomes a chip once it has a value',
  Finder.KEYS.map((def) => Finder.isTerm(def.key + ':abcdef')), Finder.KEYS.map(() => true));
check('an unknown key and a bare key never become chips',
  [Finder.isTerm('foo:bar'), Finder.isTerm('label:')], [false, false]);
check('a prefixed custom key becomes a chip, and a bare one only once the boards name it',
  [Finder.isTerm('$agentctl.turn:owner'), Finder.isTerm('agentctl.turn:owner'), withState({ fieldKeys: ['agentctl.turn'] }).isTerm('agentctl.turn:owner'), Finder.isTerm('$:x')],
  [true, false, true, false]);

check('a known key with its colon is boxed before a value is typed',
  ['label:', 'LABEL:b', '-is:o', 'label', 'foo:bar', '"in:x"', '$env:', '-$env:p'].map((text) => Finder.boxed(text)),
  [true, true, true, false, false, false, true, true]);

check('a typed prefix offers the new qualifiers too',
  [labels(Finder.suggest('du', [])), labels(Finder.suggest('as', [])), labels(Finder.suggest('co', []))],
  [['due:'], ['assignee:'], ['column:', 'color:', 'comment:', 'completed:']]);
check('the values of kind: and link: are offered', [labels(Finder.suggest('kind:', [])), labels(Finder.suggest('link:bl', []))], [['task', 'epic'], ['blocked_by', 'blocks']]);
check('no: offers the qualifiers and, after a load, the custom keys with their prefix',
  [labels(Finder.suggest('no:du', [])), inserts(Finder.suggest('no:$en', ['env', 'stage'])), labels(Finder.suggest('no:$', ['env']))],
  [['due'], ['no:$env '], ['$env']]);
check('a custom key is suggested with its prefix beside the built-in qualifiers',
  [labels(Finder.suggest('ag', ['agentctl.turn'])), inserts(Finder.suggest('-ag', ['agentctl.turn'])), labels(Finder.suggest('$ag', ['agentctl.turn', 'env']))],
  [['$agentctl.turn:'], ['-$agentctl.turn:'], ['$agentctl.turn:']]);
check('a custom key that equals a built-in qualifier shows both, marked built-in and custom',
  [Finder.suggest('size', ['size', 'env'])],
  [[{ label: 'size:', hint: 'built-in', insert: 'size:' }, { label: '$size:', hint: 'custom field', insert: '$size:' }]]);
check('a built-in qualifier with no custom twin keeps its example as the hint',
  Finder.suggest('size', ['env']), [{ label: 'size:', hint: 'size:3..5', insert: 'size:' }]);
check('a prefixed head offers only custom keys', labels(Finder.suggest('$si', ['size'])), ['$size:']);
check('a custom key offers no values after its colon', Finder.suggest('$env:', []), []);

check('a typed prefix offers the keys that start with it',
  labels(Finder.suggest('la', [])), ['lane:', 'label:']);
check('a negated prefix keeps its minus and skips in:, which cannot be excluded',
  inserts(Finder.suggest('-i', [])), ['-id:', '-is:']);
check('a negated in: offers no values', Finder.suggest('-in:', []), []);
check('a negated value keeps its minus in the inserted term', inserts(Finder.suggest('-is:o', [])), ['-is:open ']);
check('a bare word that starts no key offers nothing', Finder.suggest('invoice', []), []);
check('the fixed values of is: are offered after the colon', labels(Finder.suggest('is:', [])), ['open', 'done', 'archived']);
check('the typed value narrows the values', labels(Finder.suggest('is:o', [])), ['open']);
check('a value already typed in full is not offered again', Finder.suggest('is:open', []), []);
check('in: offers the searchable fields', labels(Finder.suggest('in:', [])), ['title', 'description', 'subtasks', 'comments']);
check('loaded names join the fixed values without a duplicate',
  labels(Finder.suggest('lane:ar', ['Archive', 'archived'])), ['archived', 'Archive']);
check('a value with a space is quoted and ends in a space so it becomes a chip',
  inserts(Finder.suggest('column:in', ['In progress', 'Done'])), ['column:"In progress" ']);
check('a key with no value list offers nothing after its colon', Finder.suggest('id:', []), []);

check('the colour list skips disabled colours and the lane list skips archived lanes', [
  Finder.SOURCES.color.names([{ label: 'Red' }, { label: 'Gone', enabled: false }]),
  Finder.SOURCES.lane.names({ swimlanes: [{ name: 'Ops', archived: false }, { name: 'Old', archived: true }] }),
  Finder.SOURCES.label.names(['bug']),
], [['Red'], ['Ops'], ['bug']]);

const absorbed = withState({ input: inputFor('id:abcdef lane:Ops draft'), terms: [], hasTerm: (term) => absorbed.terms.indexOf(term) !== -1, paintChips: () => {} });
Finder.absorb.call(absorbed);
check('a space turns id: and lane: terms into chips', [absorbed.terms, absorbed.input.value], [['id:abcdef', 'lane:Ops'], 'draft']);

const draftOf = (value, caret) => withState({ input: inputFor(value, caret) }).draft();
check('the draft is the last word still being typed', draftOf('a label:b', 9), 'label:b');
check('a word followed by a space is no draft', draftOf('label:b ', 8), null);
check('a caret before the end leaves no draft', draftOf('label:b', 3), null);

const queryText = (value) => withState({ input: inputFor(value), chip: null, terms: [] }).query().text;
check('a key with no value yet stays out of the search text',
  [queryText('label:'), queryText('a label:'), queryText('a label:b'), queryText('a -is:')], ['', 'a', 'a label:b', 'a']);

const helpRows = (fieldKeys) => {
  hosted.length = 0;
  Finder.paintHelpKeys.call(Finder, fieldKeys);
  return [hosted.filter((node, i) => i % 2 === 0).map((node) => node.textContent), hosted.filter((node, i) => i % 2 === 1).map((node) => node.textContent)];
};
check('the help panel lists every key and its text from the one list, then the custom prefix',
  helpRows([]),
  [Finder.KEYS.map((def) => def.example).concat([Finder.CUSTOM_HELP.example]), Finder.KEYS.map((def) => def.help).concat([Finder.CUSTOM_HELP.help])]);
check('the help panel lists each loaded custom field key',
  helpRows(['agentctl.turn', 'env']).map((column) => column.slice(Finder.KEYS.length + 1)),
  [['$agentctl.turn:value', '$env:value'], [Finder.CUSTOM_KEY_HELP, Finder.CUSTOM_KEY_HELP]]);

const accepting = withState({ input: Object.assign(inputFor('a label:b'), { focus: () => {} }), options: [{ insert: 'label:bug ' }], typed: () => {} });
accepting.accept(0);
check('accepting replaces the word being typed with the suggestion', accepting.input.value, 'a label:bug ');

const attrs = {};
const pointing = (options, row) => {
  const finder = withState({
    options: options,
    list: { querySelector: () => row },
    input: { setAttribute: (name, value) => { attrs[name] = value; }, removeAttribute: (name) => { delete attrs[name]; } },
  });
  finder.pointInput(null);
  return Object.assign({}, attrs);
};
check('the input points at the selected result while no suggestions are open',
  pointing([], { id: 'finder-row-0' }), { 'aria-activedescendant': 'finder-row-0' });
check('the input points at no result while suggestions are open', pointing([1], { id: 'finder-row-0' }), {});

const selecting = (options) => {
  const set = {};
  const row = { id: 'finder-row-2', classList: { add: () => {}, remove: () => {} }, setAttribute: () => {} };
  const finder = withState({
    options: options, index: -1, hits: [{}, {}, {}], showPreview: () => {},
    list: { querySelector: (selector) => (selector.indexOf('data-finder-index') === -1 ? null : row) },
    input: { setAttribute: (name, value) => { set[name] = value; } },
  });
  finder.select(2, false);
  return set;
};
check('a selected result moves the input pointer only while no suggestions are open',
  [selecting([]), selecting([1])], [{ 'aria-activedescendant': 'finder-row-2' }, {}]);

const press = (key, options, optionIndex) => {
  const calls = [];
  const input = {};
  const finder = withState({
    options: options, optionIndex: optionIndex, input: input, help: { hidden: true }, dismissed: false, pending: true,
    setOptions: () => { calls.push('clear'); },
    moveOption: (step) => { calls.push('move' + step); },
    accept: (i) => { calls.push('accept' + i); },
    close: () => { calls.push('close'); },
  });
  let stopped = false;
  finder.onKey({ key: key, target: input, preventDefault: () => {}, stopPropagation: () => { stopped = true; } });
  return { calls: calls, dismissed: finder.dismissed, stopped: stopped };
};
check('Escape closes only the suggestions while they are open',
  press('Escape', [1], -1), { calls: ['clear'], dismissed: true, stopped: true });
check('Escape closes the finder when no suggestions are open',
  press('Escape', [], -1).calls, ['close']);
check('arrow keys move through the suggestions',
  [press('ArrowDown', [1, 2], -1).calls, press('ArrowUp', [1, 2], 0).calls], [['move1'], ['move-1']]);
check('Tab accepts the first suggestion when none is chosen and the chosen one otherwise',
  [press('Tab', [1, 2], -1).calls, press('Tab', [1, 2], 1).calls], [['accept0'], ['accept1']]);
check('Enter accepts only a suggestion the user chose',
  [press('Enter', [1, 2], 1).calls, press('Enter', [1, 2], -1).calls], [['accept1'], []]);

const stepped = (optionIndex, step, count) => {
  const marks = [];
  const rows = [];
  for (let i = 0; i < count; i++) rows.push({ setAttribute: (name, value) => { marks.push(i + ':' + value); }, scrollIntoView: () => {} });
  const finder = withState({
    options: rows, optionIndex: optionIndex, pointInput: () => {},
    suggestEl: {
      querySelector: (selector) => {
        if (selector.indexOf('data-suggest-index') === -1) return optionIndex < 0 ? null : rows[optionIndex];
        return rows[Number(selector.replace(/\D/g, ''))];
      },
    },
  });
  finder.moveOption(step);
  return { index: finder.optionIndex, marks: marks };
};
check('ArrowUp from no choice lands on the last suggestion and the list wraps',
  [stepped(-1, -1, 3).index, stepped(-1, 1, 3).index, stepped(2, 1, 3).index, stepped(0, -1, 3).index], [2, 0, 0, 2]);
check('the chosen suggestion is marked selected and the previous one is cleared',
  [stepped(-1, 1, 3).marks, stepped(0, 1, 3).marks], [['0:true'], ['0:false', '1:true']]);

const shown = [];
const pending = [];
let settle = () => {};
const settled = new Promise((resolve) => { settle = resolve; });
const refreshing = withState({
  dismissed: false, suggestSeq: 0,
  draft: () => 'lane:ar',
  setOptions: (items) => {
    shown.push(labels(items));
    if (shown.length === 3) settle();
  },
  choicesFor: () => new Promise((resolve) => { pending.push(resolve); }),
});
refreshing.refreshSuggest();
refreshing.refreshSuggest();
pending[0](['Archive Old']);
pending[1](['Archive New']);

Promise.all([
  Finder.loadChoices.call(withState({ chip: null }), 'board'),
  settled,
]).then(([boards]) => {
  check('an older load that answers late never replaces the newer suggestions',
    shown, [['archived'], ['archived'], ['archived', 'Archive New']]);
  check('the board names load once from the board list, case-insensitively unique', [boards, fetched], [['Ops', 'Dev'], ['/api/boards']]);
  finish();
});

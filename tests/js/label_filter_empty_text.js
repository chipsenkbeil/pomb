const { check, finish } = require('./support/check.js');
const { labelSuggestionsMatching } = require('../../static/pure.js');
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const from = src.indexOf('  var LabelsDialog = {');
const to = src.indexOf('\n  };', from) + '\n  };'.length;
if (from < 0 || to < from) throw new Error('LabelsDialog not found');
const code = src.slice(from, to);

const RECENT = 'No recently used labels exist';

const element = () => {
  const el = {
    children: [],
    className: '',
    textContent: '',
    htmlWrites: [],
    value: '',
    setAttribute: () => {},
    addEventListener: () => {},
    appendChild: (child) => { el.children.push(child); return child; },
  };
  Object.defineProperty(el, 'innerHTML', {
    get: () => '',
    set: (html) => {
      el.htmlWrites.push(html);
      el.children = [];
    },
  });
  return el;
};

const render = (suggestions, labels, typed) => {
  const ids = {};
  ['labels-current', 'labels-suggestions', 'labels-all', 'labels-input'].forEach((id) => { ids[id] = element(); });
  ids['labels-input'].value = typed;
  const document = {
    getElementById: (id) => ids[id],
    createElement: () => element(),
    createTextNode: (text) => ({ textContent: text }),
  };
  const dialog = eval('(function (document, labelSuggestionsMatching) {' + code + '\nreturn LabelsDialog; })')(document, labelSuggestionsMatching);
  dialog.suggestions = suggestions;
  dialog.labels = labels;
  dialog.render();
  return ids['labels-suggestions'];
};

const notes = (area) => area.children.map((c) => [c.className, c.textContent]);

let current = '';
const verify = (name, got, want) => check(current + ' ' + name, got, want);

const tests = [];
const test = (name, body) => { tests.push([name, body]); };

test('label_filter_should_say_when_nothing_matches', () => {
  const area = render(['Bug', 'Docs'], [], 'zzz');
  verify('one empty note says nothing matches', notes(area), [['empty-note', 'No label matches "zzz"']]);
  const padded = render(['Bug', 'Docs'], [], '  zzz ');
  verify('the typed text is trimmed', notes(padded), [['empty-note', 'No label matches "zzz"']]);
  const hit = render(['Bug', 'Docs'], [], 'bu');
  verify('a matching filter still shows its chip', hit.children.map((c) => c.textContent), ['Bug']);
});

test('label_filter_should_keep_the_recent_text_when_the_board_has_no_labels', () => {
  const none = render([], [], 'zzz');
  verify('no suggestions keeps the recent text', notes(none), [['empty-note', RECENT]]);
  const onCard = render(['Bug', 'Docs'], ['Bug', 'Docs'], '');
  verify('an empty input with every label on the card keeps the recent text', notes(onCard), [['empty-note', RECENT]]);
  const hitsOnCard = render(['Bug', 'Docs'], ['Bug'], 'bug');
  verify('a filter that only hits a label on the card keeps the recent text', notes(hitsOnCard), [['empty-note', RECENT]]);
});

test('label_filter_should_not_parse_typed_text_as_html', () => {
  const area = render(['Bug'], [], '<b>x');
  verify('the markup shows as text', notes(area), [['empty-note', 'No label matches "<b>x"']]);
  verify('no innerHTML write holds the typed text', area.htmlWrites.some((html) => html.includes('<b>x')), false);
  verify('the note holds no children of its own', area.children[0].children, []);
});

tests.forEach(([name, body]) => {
  current = name;
  body();
});
finish();

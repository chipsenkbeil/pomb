const { CARD_KIND } = require('../../static/pure.js');
const { block } = require('./support/slice.js');
const chromeSource = block('  var BoardChrome = {', '\n  };');

function card(column, labels) {
  var list = { dataset: { columnId: column } };
  return {
    column: column,
    dataset: { labels: JSON.stringify(labels), colorValue: 'yellow', taskId: 't' },
    style: { display: '' },
    classList: { toggle: function () {} },
    querySelector: function () { return null; },
    closest: function () { return list; },
  };
}

function header(column, labels) {
  var handlers = {};
  var buttons = labels.map(function (label) {
    var classes = {};
    var count = { textContent: '' };
    return {
      count: count,
      hidden: false,
      querySelector: function () { return count; },
      dataset: { markLabel: label },
      classList: { toggle: function (name, on) { classes[name] = on; } },
      setAttribute: function () {},
      classes: classes,
    };
  });
  var marks = {
    hidden: false,
    closest: function () { return { dataset: { columnId: column } }; },
    querySelectorAll: function () { return buttons; },
    addEventListener: function (type, fn) { handlers[type] = fn; },
  };
  function click(target) {
    handlers.click({
      target: {
        closest: (sel) => (sel === '.columnHeader-mark' ? target : null),
      },
    });
  }
  return { marks: marks, buttons: buttons, click: click };
}

var cards = [
  card('c1', ['needs:human']),
  card('c1', ['other']),
  card('c2', ['other']),
  card('c2', ['needs:human']),
];
var headers = [header('c1', ['needs:human']), header('c2', ['needs:human'])];
var els = {
  'f-user': { tagName: 'SELECT', value: 'all', dataset: {} },
  'f-color': { tagName: 'SELECT', value: 'all', dataset: {} },
  'f-date': { tagName: 'SELECT', value: 'all', dataset: {} },
};
var checkedLabels = [];
var document = {
  getElementById: function (id) { return els[id] || null; },
  querySelector: function () { return null; },
  querySelectorAll: function (sel) {
    if (sel === '.columnHeader-marks') return headers.map(function (h) { return h.marks; });
    if (sel === '.task-card') return cards;
    if (sel === 'input[name="f-label"]:checked') return checkedLabels;
    var inColumn = /^\.task-list\[data-column-id="(\w+)"\] \.task-card$/.exec(sel);
    if (inColumn) return cards.filter(function (c) { return c.column === inColumn[1]; });
    return [];
  },
};
var cssEscape = function (value) { return value; };
var window = {};
var boardId = function () { return 'b1'; };
var chrome = eval('(function () {' + chromeSource + '\n return BoardChrome; })()');
chrome.refreshFilteredCounts = function () {};
chrome.syncFilterBtn = function () {};
chrome.initColumnLabels();

const { check, finish } = require('./support/check.js');
function hidden() {
  return cards.map(function (c) { return c.style.display === 'none'; });
}

check('nothing filtered at first', [chrome.isFiltering(), hidden()], [false, [false, false, false, false]]);

headers[0].click(headers[0].buttons[0]);
check('a count narrows only its own column', hidden(), [false, true, false, false]);
check('the filter reports itself', chrome.isFiltering(), true);
check('the clicked mark shows as active', headers[0].buttons[0].classes['is-active'], true);
check('the other column keeps its filter off', chrome.columnLabels, { c1: 'needs:human' });

headers[1].click(headers[1].buttons[0]);
check('each column narrows on its own', hidden(), [false, true, true, false]);

headers[0].click(headers[0].buttons[0]);
check('a second click on the active mark clears only its column', hidden(), [false, false, true, false]);

headers[1].click(headers[1].buttons[0]);
check('a second click on the count clears it', [hidden(), chrome.isFiltering()], [[false, false, false, false], false]);

checkedLabels = [{ value: 'other' }];
headers[0].click(headers[0].buttons[0]);
check('the column label and the panel label both apply', hidden(), [true, true, false, true]);
checkedLabels = [];
headers[0].click(headers[0].buttons[0]);

headers[1].click(headers[1].buttons[0]);
cards[3].dataset.labels = '[]';
chrome.refreshMarks();
check('an active mark at count 0 stays visible', [headers[1].buttons[0].hidden, headers[1].buttons[0].classes['is-active']], [false, true]);
headers[1].click(headers[1].buttons[0]);
check('a second click on the zero active mark clears its filter', [hidden(), chrome.isFiltering()], [[false, false, false, false], false]);
check('the cleared zero mark hides without a manual refresh', headers[1].buttons[0].hidden, true);

cards[0].dataset.labels = '[]';
cards[2].dataset.labels = JSON.stringify(['needs:human']);
cards[3].dataset.labels = JSON.stringify(['needs:human']);
chrome.refreshMarks();
check('counts follow the cards in each column', headers.map(function (h) { return h.buttons[0].count.textContent; }), ['0', '2']);
check('a chip with no cards hides', headers.map(function (h) { return h.buttons[0].hidden; }), [true, false]);
check('a header with no chips hides its row', headers.map(function (h) { return h.marks.hidden; }), [true, false]);

const swappedIn = header('c1', ['needs:human']);
let listeners = 0;
const addListener = swappedIn.marks.addEventListener;
swappedIn.marks.addEventListener = (type, fn) => { listeners++; addListener(type, fn); };
chrome.bindColumnMarks(swappedIn.marks);
chrome.bindColumnMarks(swappedIn.marks);
check('marks swapped into a header bind one click listener however often they are bound', listeners, 1);

finish();

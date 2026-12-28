// The Swimlane control of the Time spent page and the parameters it sends. The lane rule itself is
// checked by the Rust report tests. Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/spent_swimlane.js static/app.js
const { check, finish } = require('./support/check.js');
const { block } = require('./support/slice.js');
const { ReportLanes } = require('../../static/pure.js');
const timerLogSrc = block('  var TimerLogPage = (function () {', '\n  })();');

const elements = {};
const make = (id) => new Proxy({
  id,
  value: '',
  hidden: false,
  textContent: '',
  innerHTML: '',
  listeners: {},
  addEventListener(type, handler) { this.listeners[type] = handler; },
}, {
  get: (target, key) => (key in target ? target[key] : () => make('child')),
  set: (target, key, value) => { target[key] = value; return true; },
});
const element = (id) => {
  if (!elements[id]) elements[id] = make(id);
  return elements[id];
};
const lanes = element('spent-swimlane');
lanes.options = [];
lanes.parentNode = { hidden: true };
lanes.appendChild = (option) => { lanes.options.push(option); };
let chosen = '';
Object.defineProperty(lanes, 'innerHTML', {
  get: () => '',
  set: () => { lanes.options.length = 0; chosen = ''; },
});
Object.defineProperty(lanes, 'value', {
  get: () => (lanes.options.some((o) => o.value === chosen) ? chosen : ''),
  set: (value) => { chosen = value; },
});
Object.defineProperty(lanes, 'selectedIndex', {
  get: () => lanes.options.findIndex((o) => o.value === chosen),
});
element('spent-group').value = 'date-desc';
element('spent-period').value = 'last-7';

const buttons = [];
const document = {
  getElementById: element,
  addEventListener: () => {},
  querySelector: () => null,
  createElement: () => {
    const created = {
      listeners: {},
      addEventListener(type, handler) { this.listeners[type] = handler; },
      setAttribute: () => {},
      appendChild: () => {},
    };
    buttons.push(created);
    return created;
  },
};
const window = { localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} } };
const escapeHtml = (text) => String(text);
const fmtDuration = (mins) => mins + 'm';
const periodToRange = () => ['2026-12-01', '2026-12-07'];
const toast = () => {};
const lane = (id, name, archived) => ({ id, name, archived: Boolean(archived) });
const details = {
  many: { swimlanes: [lane('m', 'Main'), lane('s', 'Second')] },
  one: { swimlanes: [lane('m', 'Main'), lane('o', 'Old', true)] },
  trio: { swimlanes: [lane('a', 'A'), lane('b', 'B'), lane('c', 'C')] },
};
const bookmark = (name, filters) => ({ name, filters });
const saved = [
  bookmark('Trio B', { 'spent-board': 'trio', 'spent-swimlane': 'b' }),
  bookmark('Many gone', { 'spent-board': 'many', 'spent-swimlane': 'gone' }),
  bookmark('Many old', { 'spent-board': 'many' }),
  bookmark('Many M', { 'spent-board': 'many', 'spent-swimlane': 'm' }),
  bookmark('Many S', { 'spent-board': 'many', 'spent-swimlane': 's' }),
];
let requested = [];
const waiting = {};
const fetchJson = (url) => {
  requested.push(url);
  if (url.indexOf('/api/boards/') === 0) {
    const board = url.slice('/api/boards/'.length);
    return new Promise((resolve) => { (waiting[board] = waiting[board] || []).push(resolve); });
  }
  if (url.indexOf('/api/timer/time-spent') === 0) return Promise.resolve({ days: [] });
  if (url === '/api/settings') return Promise.resolve({ spent_bookmarks: saved });
  return Promise.resolve([]);
};
const answer = (board, which) => waiting[board].splice(which || 0, 1)[0](details[board]);
const apiJson = () => Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve({ spent_bookmarks: [] }) });

const TimerLogPage = eval('(function () {' + timerLogSrc + '\nreturn TimerLogPage; })()');
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
const lastParams = () => new URLSearchParams(requested[requested.length - 1].split('?')[1]);
const pick = (board) => {
  element('spent-board').value = board;
  element('spent-board').listeners.change();
};

const run = async () => {
  TimerLogPage.init();
  await flush();
  check('no board leaves the select hidden', lanes.parentNode.hidden, true);
  check('no board sends no lane', lastParams().has('swimlane_id'), false);

  pick('many');
  await flush();
  answer('many');
  await flush();
  check('two lanes unhide the select', lanes.parentNode.hidden, false);
  check('two lanes list Show all and each lane',
    lanes.options.map((o) => [o.value, o.textContent]), ReportLanes.options(details.many).map((o) => [o.value, o.text]));
  check('a board with no chosen lane sends the board only', [lastParams().get('board_id'), lastParams().has('swimlane_id')], ['many', false]);

  lanes.value = 's';
  lanes.listeners.change();
  await flush();
  check('choosing a lane sends it with the board', [lastParams().get('board_id'), lastParams().get('swimlane_id')], ['many', 's']);

  pick('one');
  check('a board change clears the old lanes before the reply', [lanes.options.length, lanes.parentNode.hidden], [0, true]);
  await flush();
  answer('one');
  await flush();
  check('one non-archived lane hides the select', [lanes.options.length, lanes.parentNode.hidden], [0, true]);
  check('one non-archived lane sends no lane', lastParams().has('swimlane_id'), false);

  pick('many');
  await flush();
  pick('');
  await flush();
  answer('many');
  await flush();
  check('a reply for a board no longer chosen is dropped', [lanes.options.length, lanes.parentNode.hidden], [0, true]);
  check('clearing the board sends no board or lane', [lastParams().has('board_id'), lastParams().has('swimlane_id')], [false, false]);

  const reports = () => requested.filter((url) => url.indexOf('/api/timer/time-spent') === 0);
  const apply = async (name) => {
    const found = buttons.filter((b) => b.className === 'spent-bookmark-apply' && b.textContent === name);
    found[found.length - 1].listeners.click();
    await flush();
  };
  const choose = async (board, lane) => {
    pick(board);
    await flush();
    answer(board);
    await flush();
    lanes.value = lane;
    lanes.listeners.change();
    await flush();
  };

  await choose('many', 's');
  let before = reports().length;
  await apply('Trio B');
  check('apply sends no report before the board reply', reports().length, before);
  answer('trio');
  await flush();
  check('apply sends one report after the board reply', reports().length, before + 1);
  check('the report carries the bookmark board and lane', [lastParams().get('board_id'), lastParams().get('swimlane_id')], ['trio', 'b']);
  check('the select stays on the bookmark lane', [lanes.value, lanes.selectedIndex], ['b', 2]);

  for (const name of ['Many gone', 'Many old']) {
    await choose('trio', 'c');
    before = reports().length;
    await apply(name);
    answer('many');
    await flush();
    check(name + ' sends one report', reports().length, before + 1);
    check(name + ' sends the board with no lane', [lastParams().get('board_id'), lastParams().has('swimlane_id')], ['many', false]);
    check(name + ' leaves the select on Show all', [lanes.value, lanes.selectedIndex], ['', 0]);
  }

  for (const order of [[0, 1], [1, 0]]) {
    await choose('trio', 'c');
    before = reports().length;
    await apply('Many M');
    await apply('Many S');
    check('two applies wait on two board replies', waiting.many.length, 2);
    answer('many', order[0]);
    answer('many');
    await flush();
    check('two applies resolved as ' + order + ' send one report', reports().length, before + 1);
    check('two applies resolved as ' + order + ' end on the second lane', [lastParams().get('swimlane_id'), lanes.value], ['s', 's']);
  }
};

run().then(finish);

// The Swimlane control of the Time spent page and the parameters it sends. The lane rule itself is
// checked by the Rust report tests. Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/spent_swimlane.js static/app.js
const { check, finish } = require('./support/check.js');
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const { ReportLanes } = require('../../static/pure.js');
const from = src.indexOf('  var TimerLogPage = (function () {');
const to = src.indexOf('\n  })();', from) + '\n  })();'.length;
if (from < 0 || to < from) throw new Error('TimerLogPage not found');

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
Object.defineProperty(lanes, 'innerHTML', {
  get: () => '',
  set: () => { lanes.options.length = 0; lanes.value = ''; },
});
element('spent-group').value = 'date-desc';
element('spent-period').value = 'last-7';

const document = {
  getElementById: element,
  addEventListener: () => {},
  querySelector: () => null,
  createElement: () => ({}),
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
};
let requested = [];
const pending = {};
const fetchJson = (url) => {
  requested.push(url);
  if (url.indexOf('/api/boards/') === 0) {
    return new Promise((resolve) => { pending[url.slice('/api/boards/'.length)] = resolve; });
  }
  if (url.indexOf('/api/timer/time-spent') === 0) return Promise.resolve({ days: [] });
  return Promise.resolve([]);
};
const apiJson = () => Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve({ spent_bookmarks: [] }) });

const TimerLogPage = eval('(function () {' + src.slice(from, to) + '\nreturn TimerLogPage; })()');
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
  pending.many(details.many);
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
  pending.one(details.one);
  await flush();
  check('one non-archived lane hides the select', [lanes.options.length, lanes.parentNode.hidden], [0, true]);
  check('one non-archived lane sends no lane', lastParams().has('swimlane_id'), false);

  pick('many');
  await flush();
  pick('');
  await flush();
  pending.many(details.many);
  await flush();
  check('a reply for a board no longer chosen is dropped', [lanes.options.length, lanes.parentNode.hidden], [0, true]);
  check('clearing the board sends no board or lane', [lastParams().has('board_id'), lastParams().has('swimlane_id')], [false, false]);
};

run().then(finish);

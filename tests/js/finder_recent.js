var src = require('fs').readFileSync(process.argv[2], 'utf8');
var start = src.indexOf('    recent: function () {');
var end = src.indexOf('    activate: function (highlight) {', start);
if (start < 0 || end < start) throw new Error('finder recent methods not found');

var store = {};
var failWrites = false;
var window = {
  localStorage: {
    getItem: function (k) { return k in store ? store[k] : null; },
    setItem: function (k, v) {
      if (failWrites) throw new Error('quota');
      store[k] = v;
    },
  },
};
var Finder = eval('({ RECENT_KEY: "k", RECENT_MAX_ENTRIES: 2, MATCH: { TITLE: "title" },\n' +
  src.slice(start, end).replace(/,\s*$/, '') + '\n})');

const { check, finish } = require('./support/check.js');
function ids() { return JSON.parse(store.k).map(function (e) { return e.task_id; }); }

check('the finder has one recent-list save helper', typeof Finder.saveRecent, 'function');

Finder.remember({ task_id: 'a', name: 'A' });
Finder.remember({ task_id: 'b', name: 'B' });
Finder.remember({ task_id: 'c', name: 'C' });
check('remember keeps the newest entries up to the cap', ids(), ['c', 'b']);

Finder.remember({ task_id: 'b', name: 'B' });
check('remember moves a repeated card to the front', ids(), ['b', 'c']);

Finder.forget('b');
check('forget drops the card from the list', ids(), ['c']);

failWrites = true;
Finder.remember({ task_id: 'd', name: 'D' });
Finder.forget('c');
failWrites = false;
check('a failed write leaves the stored list as it was', ids(), ['c']);

const { slice } = require('./support/slice.js');
eval(slice('  const cycleIndex', '\n\n') + 'var Keys = ({\n' + slice('    onKey: function (e) {', '\n    query: function () {').replace(/,\s*$/, '') + '\n});');
const pressArrow = (key, index) => {
  const picked = [];
  const finder = {
    help: { hidden: true }, hits: ['a', 'b', 'c'], index: index,
    select: (i) => { picked.push(i); },
  };
  Keys.onKey.call(finder, { key: key, preventDefault: () => {} });
  return picked;
};
check('finder_arrow_keys_wrap_both_ways', [pressArrow('ArrowUp', 0), pressArrow('ArrowDown', 2)], [[2], [0]]);

finish();

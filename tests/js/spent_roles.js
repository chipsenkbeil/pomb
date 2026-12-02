const { check, finish } = require('./support/check.js');
const src = require('fs').readFileSync(process.argv[2], 'utf8');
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
element('spent-group').value = 'role';
element('spent-period').value = 'last-7';

const document = {
  getElementById: element,
  addEventListener: () => {},
  querySelector: () => null,
};
const window = { localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} } };
const escapeHtml = (text) => String(text)
  .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
const fmtDuration = (mins) => Math.floor(mins / 60) + 'h ' + (mins % 60) + 'm';
const periodToRange = () => ['2026-12-01', '2026-12-07'];
const toast = () => {};
const requested = [];
let report = {};
const fetchJson = (url) => {
  requested.push(url);
  if (url.indexOf('/api/timer/time-spent') === 0) return Promise.resolve(report);
  return Promise.resolve([]);
};
const apiJson = () => Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve({ spent_bookmarks: [] }) });

const TimerLogPage = eval('(function () {' + src.slice(from, to) + '\nreturn TimerLogPage; })()');
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

const rowsOf = (html) => (html.match(/<tr[^>]*>.*?<\/tr>/g) || [])
  .map((row) => (row.match(/<t[dh][^>]*>.*?<\/t[dh]>/g) || []).map((cell) => cell.replace(/<[^>]*>/g, '')));

report = {
  total_cost_usd: 1.92,
  roles: [
    { role: 'reviewer', seconds: 1800, cost_usd: 0.42 },
    { role: 'lead', seconds: 600, cost_usd: 1.5 },
    { role: 'quick', seconds: 600, cost_usd: null },
  ],
};
TimerLogPage.init();
flush().then(() => {
  const rows = rowsOf(elements['spent-list'].innerHTML);
  check('spent_roles_should_show_a_cost_column the header names it', rows[0], ['Role', '', 'Duration', 'Cost']);
  check('spent_roles_should_show_a_cost_column a role shows its dollars', rows[1][3], '$0.42');
  check('spent_roles_should_show_a_cost_column a role with none shows a dash', rows[3][3], '—');
  check('spent_roles_should_show_a_cost_column the footer shows the total', rows[4], ['Total', '', '0h 50m', '$1.92']);

  report = { total_cost_usd: null, roles: [{ role: 'lead', seconds: 600, cost_usd: null }] };
  elements['spent-group'].listeners.change();
  return flush();
}).then(() => {
  const rows = rowsOf(elements['spent-list'].innerHTML);
  check('spent_roles_should_show_a_cost_column no reported cost shows dashes', [rows[1][3], rows[2][3]], ['—', '—']);
}).then(finish);

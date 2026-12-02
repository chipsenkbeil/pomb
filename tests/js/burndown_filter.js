// The burndown page's controls, the query it sends, the chart it draws from the report and how it
// shows a refusal. The math behind the counts and the projection is checked against server goldens.
// Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/burndown_filter.js static/app.js
var fs = require('fs');
var src = fs.readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const { block, fn } = prelude.extractors(src);
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
var page = {};
var document = {
  getElementById: function (id) {
    if (!page[id]) page[id] = { innerHTML: '', textContent: '', addEventListener: function () {} };
    return page[id];
  },
};
const requests = [];
let reply = { ok: false, status: 400 };
const apiJson = (url, method, body, headers, signal) => {
  requests.push({ url, signal });
  return new Promise((resolve) => setTimeout(() => resolve(reply), 0));
};
const accountPrefs = prelude.accountPrefs(1);
LocalTime.use(accountPrefs);
eval(fn('  function daysIntoWeek(d) {'));
eval(fn('  function refusalMessage(res) {'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
eval(block('  var BurndownPage = (function () {'));

const { check, finish } = require('./support/check.js');
function day(offset) {
  var d = new Date();
  d.setDate(d.getDate() + offset);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate());
}

var data = {
  columns: [
    { id: 'todo', name: 'To-do', former_names: [], is_done: false },
    { id: 'doing', name: 'Doing', former_names: [], is_done: false },
    { id: 'done', name: 'Finished', former_names: [], is_done: true },
  ],
  users: [],
  colors: [],
  tasks: [],
};

var controls = BurndownPage.controls(data);
function control(id) { return controls.filter(function (c) { return c.id === id; })[0]; }
check('the default target is the done column', control('target').value, 'done');
check('the done column is found by flag, not name', control('target').options[2].text, 'Finished');
check('from columns default to every column', control('from').value, ['todo', 'doing', 'done']);
check('value types offered', control('valueType').options.map(function (o) { return o.text; }),
  ['Task count', 'Time estimate', 'Points']);
check('the default start date is 30 days ago', control('start').value, isoDate(day(-30)));
check('basis choices', control('basis').options.map(function (o) { return o.value; }),
  ['7', '14', '21', '30', '60', '90', '120']);
check('the default basis is 30 days', control('basis').value, '30');

const report = (over) => Object.assign({ value_type: 'count', matched: 3, board_tasks: 4,
  days: ['2026-10-01', '2026-10-02', '2026-10-03'], counts: [2, 3, 2], projection: [] }, over);
var series = BurndownPage.fromReport(report({ projection: [1, 0], days: ['2026-10-01', '2026-10-02', '2026-10-03', '2026-10-04', '2026-10-05'] }));
check('the report keeps its totals', [series.type, series.matched, series.boardTasks], ['count', 3, 4]);
check('the report days are local dates', series.ends.map(isoDate),
  ['2026-10-01', '2026-10-02', '2026-10-03', '2026-10-04', '2026-10-05']);
check('the report keeps its counts and projection', [series.counts, series.projection], [[2, 3, 2], [1, 0]]);

var estimate = BurndownPage.fromReport(report({ value_type: 'estimate' }));
check('estimate axis label', />Time estimate \(hours\)<\/text>/.test(BurndownPage.chartSvg(estimate)), true);
check('count axis label', />Task count<\/text>/.test(BurndownPage.chartSvg(BurndownPage.fromReport(report()))), true);
check('estimate tooltip says hours', BurndownPage.tipFor(estimate, 1).rows[0].label, 'Hours remaining');
var points = BurndownPage.fromReport(report({ value_type: 'points' }));
check('points axis label', />Points<\/text>/.test(BurndownPage.chartSvg(points)), true);
check('points tooltip says points', BurndownPage.tipFor(points, 1).rows[0].label, 'Points remaining');
check('the projection is drawn as a polyline', /<polyline[^>]*class="chart-projection"/.test(BurndownPage.chartSvg(series)), true);
check('the stylesheet dashes the projection line',
  /\.chart-projection\s*\{[^}]*stroke-dasharray:\s*6 4/.test(fs.readFileSync('static/style.css', 'utf8')), true);

var base = { valueType: 'estimate', target: 'doing', from: ['todo', 'doing', 'done'], start: '2026-10-01', basis: '14',
  user: '', color: '', labels: [], labelMode: 'and' };
function params(over) { return BurndownPage.reportParams(Object.assign({}, base, over), 3); }
check('every column and no filter', params({}), { value_type: 'estimate', target: 'doing', start: '2026-10-01',
  basis: '14', label_mode: 'and' });
check('a subset of columns is listed by id', params({ from: ['todo', 'done'] }).columns, 'todo,done');
check('no column at all is sent as an empty list', params({ from: [] }).columns, '');
check('unassigned becomes none', params({ user: 'unassigned' }).user, 'none');
check('a user is passed as it is', params({ user: 'u1' }).user, 'u1');
check('a color is passed as it is', params({ color: 'red' }).color, 'red');
check('labels go as a JSON array with their mode', [params({ labels: ['x', 'a,b'], labelMode: 'or' }).labels,
  params({ labels: ['x'], labelMode: 'or' }).label_mode], ['["x","a,b"]', 'or']);

const load = ReportFetch.loader('b1', 'burndown', { explain: true });
const shown = [];
const handlersOf = {
  render: (r) => shown.push(['render', r]),
  invalid: (m) => shown.push(['invalid', m]),
  error: (e) => shown.push(['error', e.message]),
};
const of = (kind) => shown.filter((s) => s[0] === kind);
reply = { ok: false, status: 400, text: () => Promise.resolve(JSON.stringify({ message: 'start must be on or before today' })) };
load({ start: '2999-01-01' }, handlersOf);
check('the loader asks for the report with the zone and its query',
  /^\/api\/boards\/b1\/reports\/burndown\?tz=.*&start=2999-01-01$/.test(requests[0].url), true);
setTimeout(() => {
  check('a refusal shows the server message', of('invalid'), [['invalid', 'start must be on or before today']]);
  finish();
}, 0);

// The throughput page's controls, the query it sends and its tooltips. The buckets themselves are
// checked against goldens in src/routes/reports_tests.rs. Run with node against static/app.js;
// exits 1 on any failure:
//   node tests/js/throughput_options.js static/app.js
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const { block } = prelude.extractors(src);
const page = {};
const document = {
  getElementById: (id) => {
    if (!page[id]) page[id] = { innerHTML: '', textContent: '', addEventListener: () => {} };
    return page[id];
  },
};
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
const accountPrefs = prelude.accountPrefs(1);
LocalTime.use(accountPrefs);
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
eval(block('  var ThroughputPage = (function () {'));

const { check, finish } = require('./support/check.js');

const now = new Date(2026, 10, 15, 14, 0, 0);
const data = {
  columns: [{ id: 'todo', name: 'To do', is_done: false }, { id: 'done', name: 'Done', is_done: true }],
  users: [{ id: 'u1', username: 'ana' }],
  colors: [],
  tasks: [
    { id: 'a', owner: { holder: { kind: 'human', id: 'u1' } } },
    { id: 'b', owner: { holder: { kind: 'agent', token_id: null, name: 'builder' } } },
    { id: 'c', owner: null },
  ],
};

const controls = ThroughputPage.controls(data, now);
check('the panel offers every option in order', controls.map((c) => c.id),
  ['valueType', 'target', 'period', 'from', 'to', 'days', 'user', 'color', 'labels', 'labelMode', 'group']);
check('target defaults to the done column', controls[1].value, 'done');
check('period options', controls[2].options.map((o) => o.value),
  ['12w', '24w', 'this-year', 'last-year', 'absolute', 'relative']);
check('user options hold the owners', controls[6].options.map((o) => o.value),
  ['', 'unassigned', 'u:u1', 'a:builder']);
check('group options', controls[10].options.map((o) => o.text),
  ['Day', 'Week', '2 weeks', '3 weeks', '4 weeks', 'Month']);

const base = { valueType: 'estimate', target: 'done', group: '2w', period: '12w', days: '10',
  from: '2026-10-01', to: '2026-10-10', user: '', color: '', labels: [], labelMode: 'and' };
const params = (over) => ThroughputPage.reportParams(Object.assign({}, base, over));
check('a preset period and no filter', params({}),
  { value_type: 'estimate', target: 'done', group: '2w', owner: '', period: '12w', label_mode: 'and' });
check('an absolute period sends its days', [params({ period: 'absolute' }).period, params({ period: 'absolute' }).from,
  params({ period: 'absolute' }).to], ['custom', '2026-10-01', '2026-10-10']);
check('a relative period sends its number of days', params({ period: 'relative' }).period, '10');
check('an owner goes through as chosen', [params({ user: 'u:u1' }).owner, params({ user: 'a:builder' }).owner,
  params({ user: 'unassigned' }).owner], ['u:u1', 'a:builder', 'unassigned']);
check('labels go as a JSON array with their mode', [params({ labels: ['x'], labelMode: 'or' }).labels,
  params({ labels: ['x'], labelMode: 'or' }).label_mode], ['["x"]', 'or']);

const starts = ['2026-09-07', '2026-09-21', '2026-10-05'];
const report = (type, values) => ThroughputPage.fromReport({
  value_type: type, group: '2w', target: 'done', board_tasks: 3, matched: 3, starts, values,
});
const s = report('estimate', [6, 8, 1]);
check('the report starts are local dates', s.starts.map(isoDate), starts);
check('the report keeps its type and totals', [s.type, s.group, s.matched, s.boardTasks], ['estimate', '2w', 3, 3]);
check('tooltip holds the date and the value', ThroughputPage.tipFor(s, 1),
  { title: '21 September 12:00 AM', rows: [{ label: 'Time estimate', value: '8 hours' }] });
check('tooltip counts tasks', ThroughputPage.tipFor(report('count', [3, 4, 1]), 2),
  { title: '5 October 12:00 AM', rows: [{ label: 'Task count', value: '1 task' }] });

finish();

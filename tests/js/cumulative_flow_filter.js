// The cumulative flow page's controls, the query it sends and how it shows a refusal. The math
// behind the bands is checked against goldens in src/routes/reports_tests.rs. Run with node
// against static/app.js; exits 1 on any failure:
//   node tests/js/cumulative_flow_filter.js static/app.js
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
const requests = [];
let reply = { ok: false, status: 400 };
const apiJson = (url, method, body, headers, signal) => {
  requests.push({ url, signal });
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => resolve(reply), 0);
    signal.addEventListener('abort', () => {
      clearTimeout(timer);
      reject(new Error('aborted'));
    });
  });
};
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
eval(block('  var CumulativeFlowPage = (function () {'));

const { check, finish } = require('./support/check.js');

const data = {
  columns: [
    { id: 'todo', name: 'To-do', former_names: [], is_done: false },
    { id: 'done', name: 'Done', former_names: [], is_done: true },
  ],
  users: [{ id: 'u1', username: 'ana' }],
  colors: [],
  tasks: [{ id: 'a', column_id: 'todo', labels: ['x', 'y'] }],
};
const controls = CumulativeFlowPage.controls(data);
const control = (id) => controls.filter((c) => c.id === id)[0];
check('period choices', control('period').options.map((o) => o.text),
  ['Last 7 days', 'Last 30 days', 'This month', 'Last month', 'Custom absolute', 'Custom relative']);
check('value types', control('valueType').options.map((o) => o.text), ['Task count', 'Time estimate', 'Points']);
check('the pickers show for their period only',
  [control('from').when, control('to').when, control('days').when].map((w) => w.value),
  ['absolute', 'absolute', 'relative']);

const handlers = {};
const picker = { hidden: true, getAttribute: (n) => (n === 'data-when' ? 'period' : 'absolute') };
const host = {
  innerHTML: '',
  addEventListener: (type, fn) => { handlers[type] = fn; },
  querySelectorAll: (sel) => (sel === '[data-when]' ? [picker] : []),
};
ReportFilter.mount(host, ReportFilter.create(controls, () => {}));
check('a picker starts hidden', /data-when-value="absolute" hidden/.test(host.innerHTML), true);
handlers.change({ target: { getAttribute: () => 'period', type: 'select-one', value: 'absolute' } });
check('choosing its period shows the picker', picker.hidden, false);
handlers.change({ target: { getAttribute: () => 'period', type: 'select-one', value: '7' } });
check('choosing another period hides it again', picker.hidden, true);

const base = { period: '30', days: '10', from: '2026-10-01', to: '2026-10-10', valueType: 'estimate',
  user: '', color: '', labels: [], labelMode: 'and' };
const params = (over) => CumulativeFlowPage.reportParams(Object.assign({}, base, over));
check('a preset period and no filter', params({}), { value_type: 'estimate', period: '30', label_mode: 'and' });
check('an absolute period sends its days', params({ period: 'absolute' }),
  { value_type: 'estimate', period: 'custom', from: '2026-10-01', to: '2026-10-10', label_mode: 'and' });
check('a relative period sends its number of days', params({ period: 'relative' }),
  { value_type: 'estimate', period: '10', label_mode: 'and' });
check('unassigned becomes none', params({ user: 'unassigned' }).user, 'none');
check('a user is passed as it is', params({ user: 'u1' }).user, 'u1');
check('a color is passed as it is', params({ color: 'red' }).color, 'red');
check('labels go as a JSON array with their mode', [params({ labels: ['x', 'a,b'], labelMode: 'or' }).labels,
  params({ labels: ['x'], labelMode: 'or' }).label_mode], ['["x","a,b"]', 'or']);
check('no label sends no list', 'labels' in params({}), false);

const report = CumulativeFlowPage.fromReport({
  value_type: 'points', matched: 2, board_tasks: 3, days: ['2026-10-01', '2026-10-02'],
  bands: [{ key: 'todo', name: 'To-do', counts: [1, 2] }],
});
check('the report keeps its totals', [report.type, report.matched, report.boardTasks], ['points', 2, 3]);
check('the report days are local dates', report.ends.map(isoDate), ['2026-10-01', '2026-10-02']);

const load = ReportFetch.loader('b1', 'cumulative-flow');
const shown = [];
const handlersOf = {
  render: (r) => shown.push(['render', r]),
  invalid: (m) => shown.push(['invalid', m]),
  error: (e) => shown.push(['error', e.message]),
};
const of = (kind) => shown.filter((s) => s[0] === kind);
load({ period: '7' }, handlersOf);
const first = requests[0];
load({ period: '30' }, handlersOf);
check('the loader asks for the report with the zone and its query',
  /^\/api\/boards\/b1\/reports\/cumulative-flow\?tz=.*&period=7$/.test(first.url), true);
check('a newer request aborts the one in flight', first.signal.aborted, true);
reply = { ok: false, status: 400 };
load({ period: '99999' }, handlersOf);
setTimeout(() => {
  check('a refusal shows the period message', of('invalid'),
    [['invalid', 'Pick a valid period of at most 3 years that starts on or before today.']]);
  check('an aborted request shows nothing', of('error'), []);
  reply = { ok: false, status: 500 };
  load({ period: '7' }, handlersOf);
  setTimeout(() => {
    check('another failure is reported', of('error'), [['error', 'HTTP 500']]);
    reply = { ok: true, json: () => Promise.resolve({ days: [] }) };
    load({ period: '7' }, handlersOf);
    setTimeout(() => {
      check('an answer is handed to the page', of('render'), [['render', { days: [] }]]);
      finish();
    }, 0);
  }, 0);
}, 0);

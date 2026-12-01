// The cumulative flow chart draws the server's report: the tooltip, the crosshair, the pointer
// maths, the axis labels and the toggled bands. The bands themselves are checked against goldens in
// src/routes/reports_tests.rs. Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/cumulative_flow.js static/app.js
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const { block } = prelude.extractors(src);
globalThis.document = {
  getElementById: () => null,
  createElement: () => ({ style: {}, offsetWidth: 100, hidden: false }),
};
const { LocalTime, ReportChart, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
const accountPrefs = prelude.accountPrefs(1);
LocalTime.use(accountPrefs);
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var CumulativeFlowPage = (function () {'));

const { check, finish } = require('./support/check.js');

const colors = (html) => (html.match(/chart-tip-swatch" style="background:[^"]+"/g) || []).length;

const days = [];
for (let i = 0; i < 30; i++) days.push(isoDate(new Date(2026, 9, 17 + i)));
const band = (key, name, fill) => ({ key, name, counts: days.map(() => fill) });
const report = (type, bands) => CumulativeFlowPage.fromReport({
  value_type: type, matched: 1, board_tasks: 1, days, bands,
});
const flow = report('count', [band('todo', 'To-do', 0), band('done', 'Done', 1)]);
check('the report becomes one local day per entry', [flow.ends.length, isoDate(flow.ends[0])], [30, '2026-10-17']);
check('the bands keep the server order and keys', [flow.keys, flow.order], [['todo', 'done'], ['To-do', 'Done']]);

const GEO = { W: 720, H: 320, padL: 46, padR: 32, padT: 16, padB: 34 };
const rect = { left: 100, top: 50, width: 360, height: 160 };
const at2x = (px, py) => [rect.left + px / 2, rect.top + py / 2];
const idx = (px, py) => {
  const p = at2x(px, py);
  return ReportChart.pointIndex(GEO, 30, rect, p[0], p[1]);
};

check('pointer at the left edge of the plot', idx(46, 100), 0);
check('pointer at the right edge of the plot', idx(688, 100), 29);
check('pointer between two points snaps to the nearer', idx(46 + 642 / 29 * 10.4, 100), 10);
check('pointer left of the plot', idx(20, 100), -1);
check('pointer above the plot', idx(300, 4), -1);
check('pointer below the plot', idx(300, 300), -1);

const tip = CumulativeFlowPage.tipFor(flow, 28);
check('tooltip title is the long date', /^\d{1,2} [A-Z][a-z]+ 12:00 AM$/.test(tip.title), true);
check('tooltip has one row per column', tip.rows.map((r) => r.label + '=' + r.value), ['To-do=0', 'Done=1']);
check('tooltip rows are coloured', colors(ReportChart.tipHtml(tip)), 2);

const svg = CumulativeFlowPage.chartSvg(flow);
check('chart draws a hidden crosshair', /<line class="chart-crosshair"[^>]*visibility="hidden"/.test(svg), true);

const handlers = {};
const attrs = {};
const line = { setAttribute: (k, v) => { attrs[k] = v; } };
let box = null;
const svgEl = {
  querySelector: () => line,
  addEventListener: (type, fn) => { handlers[type] = fn; },
  getBoundingClientRect: () => rect,
};
const host = {
  querySelector: (sel) => (sel === 'svg' ? svgEl : box),
  appendChild: (el) => { box = el; },
  getBoundingClientRect: () => ({ left: 90, top: 40, width: 400, height: 200 }),
};
ReportChart.attachCrosshair(host, GEO, 30, (i) => CumulativeFlowPage.tipFor(flow, i));
let p = at2x(46 + 642 / 29 * 10.4, 100);
handlers.pointermove({ clientX: p[0], clientY: p[1] });
check('crosshair follows the pointer to the nearest day', attrs.x1, ReportChart.pointX(GEO, 30, 10).toFixed(1));
check('crosshair is shown', attrs.visibility, 'visible');
check('tooltip is shown away from the data', box.hidden, false);
handlers.pointerleave();
check('leaving the plot hides the crosshair', attrs.visibility, 'hidden');
check('leaving the plot hides the tooltip', box.hidden, true);
p = at2x(10, 100);
handlers.pointermove({ clientX: p[0], clientY: p[1] });
check('pointer outside the plot shows nothing', box.hidden, true);

const empty = report('count', [band('todo', 'To-do', 0), band('done', 'Done', 0)]);
check('a report with no match keeps every band', empty.order.join('|'), 'To-do|Done');

const axis = (type) => CumulativeFlowPage.chartSvg(report(type, [band('todo', 'To-do', 1)]));
check('time estimate labels the axis in hours', />Time estimate \(hours\)<\/text>/.test(axis('estimate')), true);
check('points mode labels the axis in points', />Points<\/text>/.test(axis('points')), true);
check('count mode labels the axis', />Task count<\/text>/.test(axis('count')), true);

const names = (series) => CumulativeFlowPage.tipFor(series, 0).rows.map((r) => r.label);
flow.hidden = { todo: true };
check('a toggled off column leaves the tooltip', names(flow), ['Done']);
check('a toggled off column leaves the chart', /To-do/.test(CumulativeFlowPage.chartSvg(flow)), false);
flow.hidden = {};
check('a shown column is in the tooltip', names(flow), ['To-do', 'Done']);
check('the tooltip rows carry no toggle control', /data-band|button/.test(JSON.stringify(CumulativeFlowPage.tipFor(flow, 0))), false);

const twins = report('count', [band('c1', 'Review', 1), band('c2', 'Review', 1)]);
twins.hidden = { c1: true };
check('cumulative-flow-same-name-columns-toggle-apart', [twins.keys, CumulativeFlowPage.tipFor(twins, 0).rows.length], [['c1', 'c2'], 1]);
check('cumulative-flow-prune-drops-deleted-columns',
  CumulativeFlowPage.pruneHidden({ c1: true, gone: true, 'name:x': true }, ['c1', 'c2']), { c1: true });
finish();

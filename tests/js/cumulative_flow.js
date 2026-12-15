// The cumulative flow page draws the server's report: the tooltip, the crosshair, the pointer maths,
// the axis labels, the legend and the toggled bands. The bands themselves are checked against server goldens.
// Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/cumulative_flow.js static/app.js
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const { reply, flush, createWorld, tipOf } = require('./support/report_page_driver.js');
const { block } = prelude.extractors(src);
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use(prelude.accountPrefs(1));

const world = createWorld({ data: { columns: [], users: [], colors: [], tasks: [] } });
world.install();
const filter = world.filter();
const chart = world.element('cumulative-flow-chart');
const legend = world.element('cumulative-flow-legend');
const status = world.element('cumulative-flow-status');
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
eval(block('  var ReportTools = (function () {'));
eval(block('  var CumulativeFlowPage = (function () {'));

const { check, finish } = require('./support/check.js');

const days = [];
for (let i = 0; i < 30; i++) days.push(isoDate(new Date(2026, 9, 17 + i)));
const band = (key, name, fill) => ({ key, name, counts: days.map(() => fill) });
const report = (type, bands, over) => Object.assign({
  value_type: type, matched: 1, board_tasks: 1, days, bands,
}, over);

const show = async (body) => {
  world.report = reply(200, body);
  await filter.reload();
};
const legendNames = () => [...legend.innerHTML.matchAll(/<\/span>([^<]*)<\/button>/g)].map((m) => m[1]);
const legendPressed = () => [...legend.innerHTML.matchAll(/aria-pressed="(\w+)"/g)].map((m) => m[1]);
const legendClick = (index) => legend.fire('click', { target: { closest: () => ({ getAttribute: () => String(index) }) } });
const dayLabels = () => [...chart.innerHTML.matchAll(/class="chart-tick">([A-Z][a-z]{2} \d+)<\/text>/g)].map((m) => m[1]);
const at = (index) => chart.hoverPoint(index, 30);
const tipTitle = () => tipOf(chart.tip().innerHTML).title;
const tipRows = () => tipOf(chart.tip().innerHTML).rows.map((row) => row.label + '=' + row.value);
const swatches = () => (chart.tip().innerHTML.match(/chart-tip-swatch" style="background:[^"]+"/g) || []).length;

const main = async () => {
  world.report = reply(200, report('count', [band('todo', 'To-do', 0), band('done', 'Done', 1)]));
  CumulativeFlowPage.init('b1');
  await flush();

  check('the page asks for the board data first', world.requests[0], '/api/boards/b1/export-data');
  check('the first load asks for the cumulative flow report',
    [world.lastPath(), world.queries()[0]],
    ['/api/boards/b1/reports/cumulative-flow', { value_type: 'count', period: '30', label_mode: 'and' }]);
  check('the report becomes one local day per tick', dayLabels(), ['Oct 17', 'Oct 22', 'Oct 27', 'Nov 1', 'Nov 6', 'Nov 11']);
  check('the bands keep the server order', legendNames(), ['To-do', 'Done']);
  check('the status sums the last day', status.textContent, '1 task across 2 columns on the last day of the period.');
  check('chart draws a hidden crosshair', /<line class="chart-crosshair"[^>]*visibility="hidden"/.test(chart.innerHTML), true);

  at(0);
  check('pointer at the left edge of the plot', [chart.crosshair().x1, tipTitle()], ['46.0', '17 October 12:00 AM']);
  chart.point(688, 100);
  check('pointer at the right edge of the plot', [chart.crosshair().x1, tipTitle()], ['688.0', '15 November 12:00 AM']);
  chart.point(46 + 642 / 29 * 10.4, 100);
  check('pointer between two points snaps to the nearer', [chart.crosshair().x1, tipTitle()], ['267.4', '27 October 12:00 AM']);
  at(28);
  check('tooltip title is the long date', /^\d{1,2} [A-Z][a-z]+ 12:00 AM$/.test(tipTitle()), true);
  check('tooltip has one row per column', tipRows(), ['To-do=0', 'Done=1']);
  check('tooltip rows are coloured', swatches(), 2);
  check('crosshair is shown', [chart.crosshair().visibility, chart.tip().hidden], ['visible', false]);
  chart.leave();
  check('leaving the plot hides the crosshair and the tooltip', [chart.crosshair().visibility, chart.tip().hidden], ['hidden', true]);
  [[20, 100], [300, 4], [300, 300]].forEach(([px, py]) => {
    at(5);
    chart.point(px, py);
    check('pointer outside the plot at ' + px + ',' + py + ' shows nothing', [chart.crosshair().visibility, chart.tip().hidden], ['hidden', true]);
  });

  legendClick(0);
  check('a toggled off column is marked in the legend', legendPressed(), ['false', 'true']);
  check('a toggled off column leaves the chart', /To-do/.test(chart.innerHTML), false);
  at(0);
  check('a toggled off column leaves the tooltip', tipRows(), ['Done=1']);
  check('the tooltip rows carry no toggle control', /data-band|button/.test(chart.tip().innerHTML), false);
  legendClick(0);
  at(0);
  check('a shown column is in the legend and the chart', [legendPressed(), /To-do/.test(chart.innerHTML)], [['true', 'true'], true]);
  check('a shown column is in the tooltip', tipRows(), ['To-do=0', 'Done=1']);
  legendClick(7);
  check('a legend click on no band changes nothing', legendPressed(), ['true', 'true']);

  await show(report('count', [band('c1', 'Review', 1), band('c2', 'Review', 1)]));
  legendClick(0);
  at(0);
  check('cumulative-flow-same-name-columns-toggle-apart', [legendNames(), legendPressed(), tipRows()],
    [['Review', 'Review'], ['false', 'true'], ['Review=1']]);

  await show(report('count', [band('c2', 'Review', 1), band('c3', 'Other', 1)]));
  await show(report('count', [band('c1', 'Review', 1), band('c2', 'Review', 1)]));
  check('cumulative-flow-prune-drops-deleted-columns', legendPressed(), ['true', 'true']);

  await show(report('count', [band('todo', 'To-do', 0), band('done', 'Done', 0)], { matched: 0 }));
  check('a report with no match keeps every band', [legendNames(), status.textContent],
    [['To-do', 'Done'], 'No tasks match the filter.']);
  await show(report('count', [band('todo', 'To-do', 0)], { matched: 0, board_tasks: 0 }));
  check('a board with no tasks says so', status.textContent, 'No tasks on this board.');

  const axis = async (type, value) => {
    filter.pick('valueType', value);
    await show(report(type, [band('todo', 'To-do', 1)]));
    return [world.lastQuery().value_type,
      [...chart.innerHTML.matchAll(/chart-axis-label"[^>]*>([^<]*)</g)].map((m) => m[1])];
  };
  check('time estimate labels the axis in hours', await axis('estimate', 'estimate'), ['estimate', ['Time estimate (hours)']]);
  check('points mode labels the axis in points', await axis('points', 'points'), ['points', ['Points']]);
  check('count mode labels the axis', await axis('count', 'count'), ['count', ['Task count']]);
  check('the status names the unit', status.textContent, '1 task across 1 columns on the last day of the period.');
};

main().then(finish, (err) => {
  console.log('FAIL ' + err.stack);
  process.exit(1);
});

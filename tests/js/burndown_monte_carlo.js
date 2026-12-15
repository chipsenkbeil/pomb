const fs = require('fs');
const src = fs.readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const driver = require('./support/report_page_driver.js');
const { block, fn } = prelude.extractors(src);
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use(prelude.accountPrefs(1));
eval(fn('  function daysIntoWeek(d) {'));
eval(fn('  function refusalMessage(res) {'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
const burndownSource = block('  var BurndownPage = (function () {');
const loadBurndown = () => eval(burndownSource + '\nBurndownPage;');

const { check, finish } = require('./support/check.js');
const { reply, flush, createWorld, ticks, tipOf, count } = driver;

const ends = [];
for (let j = 0; j < 30; j++) ends.push(new Date(2026, 9, 1 + j, 23, 59, 59, 999));
const counts = ends.map((_, k) => 12 - Math.floor(k / 5));
const days = [];
for (let d = 0; d < 34; d++) days.push(isoDate(new Date(2026, 9, 1 + d)));

const burndown = async (report) => {
  const world = createWorld({ data: { columns: [], users: [], colors: [], tasks: [] } });
  world.install();
  world.report = reply(200, report);
  loadBurndown().init('b1');
  await flush();
  return world.element('burndown-chart');
};

(async () => {
  const flat = await burndown({ days: days.slice(0, 30), counts, projection: [], value_type: 'count', matched: 3, board_tasks: 3 });
  check('burndown fills the area under the line', /<polygon[^>]*class="chart-area"/.test(flat.innerHTML), true);
  check('burndown names the Y axis Task count', />Task count<\/text>/.test(flat.innerHTML), true);
  check('burndown without a projection draws none', /chart-projection/.test(flat.innerHTML), false);

  const projected = await burndown({ days, counts, projection: [5, 3, 1, 0], value_type: 'count', matched: 3, board_tasks: 3 });
  check('projection keeps the actual counts', count(projected.innerHTML, /class="chart-dot"/g), 30);
  check('burndown draws the projection line', /<polyline[^>]*class="chart-projection"/.test(projected.innerHTML), true);
  check('burndown labels the projected end date', ticks(projected.innerHTML).slice(-1)[0], 'Nov 3');
  check('projection extends the dates one day each', projected.hoverPoint(33, 34).includes('3 November'), true);
  check('burndown tooltip on a projected day', tipOf(projected.hoverPoint(31, 34)),
    { title: '1 November 12:00 AM', rows: [{ label: 'Projected remaining', value: '3' }] });
  check('burndown tooltip on an actual day', tipOf(projected.hoverPoint(3, 34)).rows[0].label, 'Tasks remaining');

  finish();
})();

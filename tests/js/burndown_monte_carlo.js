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
eval(block('  var MonteCarloPage = (function () {'));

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

  check('Monte Carlo percentile lines', MonteCarloPage.PCTS, [95, 85, 70, 50]);
  check('Monte Carlo line colours', MonteCarloPage.PCTS.map((p) => MonteCarloPage.PCT_COLORS[p]),
    ['#1b5e20', '#7cb342', '#e6b800', '#fb8c00']);

  check('Today sends no start, so the server uses its today', MonteCarloPage.startParam('text', 'Today'), {});
  check('a picked date is sent', MonteCarloPage.startParam('date', '2026-03-04'), { start: '2026-03-04' });
  check('an emptied date field sends no start', MonteCarloPage.startParam('date', ''), {});

  const handlers = {};
  const input = { type: 'text', value: 'Today', addEventListener: (type, fn) => { handlers[type] = fn; } };
  MonteCarloPage.bindStartDate(input);
  handlers.focus();
  check('focusing the start date opens a date field', [input.type, /^\d{4}-\d{2}-\d{2}$/.test(input.value)], ['date', true]);
  input.value = '2030-01-02';
  handlers.blur();
  check('a picked date stays after blur', [input.type, input.value], ['date', '2030-01-02']);
  input.value = '';
  handlers.blur();
  check('an emptied start date returns to Today', [input.type, input.value], ['text', 'Today']);

  const page = fs.readFileSync('templates/monte_carlo.html', 'utf8');
  check('task count is a button that starts unset', /<button[^>]*id="mc-task-count"[^>]*>Set task count<\/button>/.test(page), true);
  check('start date reads Today', /id="mc-start-date"[^>]*value="Today"/.test(page), true);
  check('the simulations box is gone', /mc-sims/.test(page), false);
  check('the Getting started box is in the page', /id="mc-getting-started"[^>]*>\s*<h3>Getting started/.test(page), true);
  check('the charts wait for the first run', [/id="mc-basis-title" hidden/.test(page), /id="mc-chart-title" hidden/.test(page)], [true, true]);

  finish();
})();

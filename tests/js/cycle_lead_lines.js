const src = require('fs').readFileSync(process.argv[2], 'utf8');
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
eval(block('  var ThroughputPage = (function () {'));
const pageSource = block('  var CycleLeadPage = (function () {');
const loadPage = () => eval(pageSource + '\nCycleLeadPage;');
const openModal = () => {};

const { check, finish } = require('./support/check.js');
const { reply, flush, createWorld } = driver;

const dayText = (d) => isoDate(d);
const starts = [];
for (let i = 0; i < 4; i++) starts.push(new Date(2026, 9, 5 + 7 * i));
const days = [];
for (let i = 0; i < 28; i++) days.push(dayText(new Date(2026, 9, 5 + i)));
const labels = (svg) => (svg.match(/<text[^>]*data-line-label="[^"]*"[^>]*>[^<]*<\/text>/g) || [])
  .map((el) => el.replace(/<[^>]*>/g, ''));
const runs = (svg, key) => (svg.match(new RegExp('<polyline[^>]*data-line="' + key + '"', 'g')) || []).length;

const chartWith = async (lines, hide = []) => {
  const world = createWorld({ data: { columns: [], users: [], colors: [], tasks: [] }, series: ['metric', 'lines'] });
  world.install();
  world.report = reply(200, { completed: 0, weeks: starts.map((d) => ({ start: dayText(d), span: 2, n: 1 })), lines, tasks: [] });
  loadPage().init('b1');
  await flush();
  hide.forEach((key) => world.button(key).click());
  return world.element('cycle-lead-chart').innerHTML;
};

(async () => {
  const percentiles = days.map((day, i) => {
    return i === 10 ? { day: day, p50: null, p85: null, p95: null } : { day: day, p50: 3, p85: 7.25, p95: 12 };
  });
  const svg = await chartWith(percentiles);
  check('the chart labels the 50th, 85th and 95th lines with their values in days', labels(svg),
    ['50th 3 days', '85th 7.3 days', '95th 12 days']);
  check('a null day breaks a line in two', [runs(svg, 'p50'), runs(svg, 'p85'), runs(svg, 'p95')], [2, 2, 2]);

  const whole = await chartWith(percentiles.filter((line) => line.p50 !== null));
  check('a line with no null day stays in one piece', runs(whole, 'p95'), 1);

  const average = await chartWith(days.map((day) => ({ day: day, mean: 4 })));
  check('the average line is drawn without a percentile label', [runs(average, 'mean'), labels(average)], [1, []]);

  const hiddenLines = await chartWith(percentiles, ['lines']);
  check('hiding the lines drops the lines and their labels', [runs(hiddenLines, 'p50'), labels(hiddenLines)], [0, []]);

  const none = await chartWith(days.map((day) => ({ day: day, p50: null, p85: null, p95: null })));
  check('a report with no span draws no line and no label', [runs(none, 'p50'), labels(none)], [0, []]);

  finish();
})();

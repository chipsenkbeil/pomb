const src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const { block } = prelude.extractors(src);
globalThis.document = { getElementById: () => null, querySelector: () => null };
const { LocalTime, ReportChart, escapeHtml } = require('../../static/pure.js');
LocalTime.use(prelude.accountPrefs(1));
eval(block('  var CycleLeadPage = (function () {'));

const { check, finish } = require('./support/check.js');

const dayText = (d) => {
  return d.getFullYear() + '-' + String(d.getMonth() + 1).padStart(2, '0') + '-' + String(d.getDate()).padStart(2, '0');
};
const starts = [];
for (let i = 0; i < 4; i++) starts.push(new Date(2026, 9, 5 + 7 * i));
const days = [];
for (let i = 0; i < 28; i++) days.push(dayText(new Date(2026, 9, 5 + i)));
const data = (lines) => ({ starts: starts, avg: starts.map(() => ({ span: 2, n: 1 })), tasks: [], lines: lines });
const labels = (svg) => (svg.match(/<text[^>]*data-line-label="[^"]*"[^>]*>[^<]*<\/text>/g) || [])
  .map((el) => el.replace(/<[^>]*>/g, ''));
const runs = (svg, key) => (svg.match(new RegExp('<polyline[^>]*data-line="' + key + '"', 'g')) || []).length;

const percentiles = days.map((day, i) => {
  return i === 10 ? { day: day, p50: null, p85: null, p95: null } : { day: day, p50: 3, p85: 7.25, p95: 12 };
});
const svg = CycleLeadPage.chartSvg(data(percentiles), { hidden: {} });
check('the chart labels the 50th, 85th and 95th lines with their values in days', labels(svg),
  ['50th 3 days', '85th 7.3 days', '95th 12 days']);
check('a null day breaks a line in two', [runs(svg, 'p50'), runs(svg, 'p85'), runs(svg, 'p95')], [2, 2, 2]);

const whole = CycleLeadPage.chartSvg(data(percentiles.filter((line) => line.p50 !== null)), { hidden: {} });
check('a line with no null day stays in one piece', runs(whole, 'p95'), 1);

const mean = days.map((day) => ({ day: day, mean: 4 }));
const average = CycleLeadPage.chartSvg(data(mean), { hidden: {} });
check('the average line is drawn without a percentile label', [runs(average, 'mean'), labels(average)], [1, []]);

check('hiding the lines drops the lines and their labels',
  [runs(CycleLeadPage.chartSvg(data(percentiles), { hidden: { lines: true } }), 'p50'),
    labels(CycleLeadPage.chartSvg(data(percentiles), { hidden: { lines: true } }))], [0, []]);

const empty = days.map((day) => ({ day: day, p50: null, p85: null, p95: null }));
const none = CycleLeadPage.chartSvg(data(empty), { hidden: {} });
check('a report with no span draws no line and no label', [runs(none, 'p50'), labels(none)], [0, []]);

finish();

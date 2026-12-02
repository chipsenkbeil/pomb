// The Monte Carlo page's query, the forecast text and exports it builds from the report, and its
// template. The basis and the forecast are checked against server goldens. Run with node against
// static/app.js; exits 1 on any failure:
//   node tests/js/monte_carlo_board.js static/app.js
var fs = require('fs');
var src = fs.readFileSync(process.argv[2], 'utf8');
const { LocalTime, ReportChart, ReportFile, ReportRange, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use({ hour12: true });
function block(start) {
  var from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  var to = src.indexOf('\n  })();', from) + '\n  })();'.length;
  return src.slice(from, to);
}
var document = { getElementById: function () { return null; } };
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var MonteCarloPage = (function () {'));

const { check, finish } = require('./support/check.js');

const form = { period: '90', from: '2026-10-01', to: '2026-10-10', target: 'done', user: '', color: '', label: '',
  start: 'Today', mode: 'fixed', count: '12', countColumn: '', countUser: '', countColor: '', countLabel: '' };
const query = (over) => MonteCarloPage.reportParams(Object.assign({}, form, over));
check('a preset period sends its days and the target', query({}), { period: '90', target: 'done' });
check('a custom period sends its days', query({ period: 'custom' }),
  { period: 'custom', target: 'done', from: '2026-10-01', to: '2026-10-10' });
check('a month period is passed as it is', query({ period: '6m' }).period, '6m');
check('the history filters are passed as they are', query({ user: 'none', color: 'red', label: 'ui' }),
  { period: '90', target: 'done', user: 'none', color: 'red', label: 'ui' });
check('the count filters are passed under their own names',
  query({ countColumn: 'todo', countUser: 'u1', countColor: 'blue', countLabel: 'bug' }),
  { period: '90', target: 'done', count_column: 'todo', count_user: 'u1', count_color: 'blue', count_label: 'bug' });

const fc = { nTasks: 12, start: '2026-11-15', sims: 10000, basisTotal: 40,
  percentiles: [{ probability: 95, date: '2026-12-03' }, { probability: 85, date: '2026-12-02' },
    { probability: 70, date: '2026-12-01' }, { probability: 50, date: '2026-11-30' }] };
var rows = MonteCarloPage.forecastRows(fc);
check('forecast rows start with the percentiles', rows.slice(0, 5).map((r) => r[0]), ['Probability', '95%', '85%', '70%', '50%']);
check('forecast rows carry the dates', rows.slice(1, 5).map((r) => r[1]),
  ['2026-12-03', '2026-12-02', '2026-12-01', '2026-11-30']);
check('forecast rows carry the settings', rows.slice(-4), [['Tasks', 12], ['Start date', '2026-11-15'], ['Simulations', 10000], ['Completed tasks in the period', 40]]);
check('forecast text lists the 95 percent date', MonteCarloPage.forecastLines(fc)[2], '95% probability: December 3, 2026');
check('forecast text names the start', MonteCarloPage.forecastLines(fc)[0], 'Forecast to complete 12 tasks starting November 15, 2026');
check('not enough data names the minimum', /at least 5 completed tasks/.test(MonteCarloPage.notEnoughMessage(3)), true);

function ascii(bytes) { return Array.prototype.map.call(bytes, function (b) { return String.fromCharCode(b); }).join(''); }
var pdf = ascii(ReportFile.pdfBytes('Title (x)', MonteCarloPage.forecastLines(fc)));
check('pdf header and trailer', [pdf.indexOf('%PDF-1.4'), /%%EOF\n$/.test(pdf)], [0, true]);
var startxref = +/startxref\n(\d+)/.exec(pdf)[1];
check('pdf startxref points at the xref table', pdf.slice(startxref, startxref + 4), 'xref');
var offsets = pdf.slice(startxref).split('\n').filter(function (l) { return / 00000 n $/.test(l); }).map(function (l) { return +l.slice(0, 10); });
check('pdf xref offsets point at objects', offsets.map(function (o, i) { return pdf.slice(o).indexOf((i + 1) + ' 0 obj') === 0; }).every(Boolean), true);
check('pdf escapes parentheses in text', pdf.indexOf('(Title \\(x\\))') > 0, true);
var many = ascii(ReportFile.pdfBytes('T', new Array(100).fill('line')));
check('pdf pages long text', /\/Count 3 /.test(many), true);
var xlsx = ReportFile.xlsxBytes(rows, 'Forecast');
check('xlsx is a zip', [xlsx[0], xlsx[1]], [0x50, 0x4b]);
check('xlsx names the sheet', ascii(xlsx).indexOf('<sheet name="Forecast"') > 0, true);

var page = fs.readFileSync('templates/monte_carlo.html', 'utf8');
check('task count opens a popover with both modes',
  [/id="mc-count-mode-fixed"/.test(page), /Count tasks on board \(current count: <span id="mc-count-current">/.test(page)], [true, true]);
check('popover filters', ['mc-count-column', 'mc-count-user', 'mc-count-color', 'mc-count-label'].every(function (id) { return page.indexOf('id="' + id + '"') > 0; }), true);
check('more options reveal user, colour and label', ['mc-user', 'mc-color', 'mc-label'].every(function (id) { return page.indexOf('id="' + id + '"') > 0; }), true);
check('period has six choices', (page.match(/<option value="(30|60|90|6m|12m|custom)"/g) || []).length, 6);
check('export buttons', [/id="mc-export-pdf"/.test(page), /id="mc-export-xlsx"/.test(page)], [true, true]);

finish();

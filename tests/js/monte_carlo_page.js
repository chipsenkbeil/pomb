// The Monte Carlo page driven through init and Run: the request it sends, the forecast it draws from the
// report, the files it saves and its template. Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/monte_carlo_page.js static/app.js
const fs = require('fs');
const src = fs.readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const driver = require('./support/report_page_driver.js');
const { readZip } = require('./support/zip.js');
const { block, fn } = prelude.extractors(src);
const { LocalTime, ReportChart, ReportFile, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use(prelude.accountPrefs(1));
eval(fn('  function daysIntoWeek(d) {'));
eval(fn('  function refusalMessage(res) {'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
const pageSource = block('  var MonteCarloPage = (function () {');

const { check, finish } = require('./support/check.js');
const { reply, flush, createWorld, queryOf } = driver;

const SELECTS = ['mc-period', 'mc-target-column', 'mc-user', 'mc-color', 'mc-label',
  'mc-count-column', 'mc-count-user', 'mc-count-color', 'mc-count-label'];
const board = {
  columns: [{ id: 'todo', name: 'To do' }, { id: 'done', name: 'Done' }],
  users: [{ id: 'u1', username: 'ann' }],
  colors: [{ id: 'red', label: 'Red', value: '#f00' }],
  tasks: [{ id: 'g', column_id: 'todo', color_id: 'red', labels: ['bug'] }],
};

const forecastOf = (query) => ({
  tasks: query.tasks === 'board' ? 1 : Number(query.tasks),
  start: query.start || '2026-11-15',
  runs: 10000,
  seed: 0,
  percentiles: [['95', '2026-12-03'], ['85', '2026-12-02'], ['70', '2026-12-01'], ['50', '2026-11-30']]
    .map(([probability, date]) => ({ probability: Number(probability), date })),
  histogram: { first: '2026-11-28', buckets: [1, 2, 4, 3, 2, 1] },
});

const reportFor = (query, shape) => ({
  board_tasks: 7, matched: 7, board_count: 1, total: shape.total,
  basis: { from: '2026-10-01', counts: [0, 1, 1, 1, 1, 1, 1] },
  forecast: 'tasks' in query ? forecastOf(query) : null,
});

const boot = async (shape = { total: 40 }) => {
  const world = createWorld({ data: board, selects: SELECTS });
  world.document.addEventListener = () => {};
  world.report = (signal, url) => Promise.resolve(reply(200, reportFor(queryOf(url), shape)));
  ['30', '60', '90', '6m', '12m', 'custom'].forEach((value) => world.element('mc-period').options.push({ value, text: value }));
  world.element('mc-period').value = '30';
  world.element('mc-start-date').type = 'text';
  world.element('mc-start-date').value = 'Today';
  world.element('mc-count-mode-fixed').checked = true;
  world.install();
  eval(pageSource + '\nMonteCarloPage;').init('b1', 'done');
  await flush();
  return world;
};

const setCount = (world, count) => {
  const field = world.element('mc-count-fixed');
  field.value = String(count);
  field.fire('input');
};

const run = async (world) => {
  world.element('mc-run').fire('click');
  await flush();
};

const forecastQuery = (world) => world.queries().filter((query) => 'tasks' in query).slice(-1)[0];

const forecastLines = (world) => Array.from(world.element('mc-forecast-lines').innerHTML
  .matchAll(/<div class="mc-forecast-line" style="color:([^"]*)">([^<]*)<\/div>/g), (m) => [m[1], m[2]]);

const savedBytes = async (world, at) => Buffer.from(await world.saved[at].blob.arrayBuffer());

const sheetOf = (bytes) => {
  const zip = readZip(bytes);
  const rows = zip['xl/worksheets/sheet1.xml'].match(/<row [\s\S]*?<\/row>/g);
  return {
    sheet: zip['xl/workbook.xml'].match(/<sheet name="([^"]*)"/)[1],
    rows: rows.map((row) => (row.match(/<c [\s\S]*?<\/c>/g) || []).map((cell) => cell.replace(/<[^>]*>/g, ''))),
  };
};

const queryChecks = async () => {
  let world = await boot();
  setCount(world, 12);
  await run(world);
  check('monte carlo page: a preset period sends its days and the target', forecastQuery(world),
    { period: '30', target: 'done', tasks: '12' });

  world = await boot();
  setCount(world, 12);
  world.element('mc-period').value = '90';
  await run(world);
  check('monte carlo page: a chosen period sends its days', forecastQuery(world).period, '90');

  world.element('mc-period').value = 'custom';
  world.element('mc-from').value = '2026-10-01';
  world.element('mc-to').value = '2026-10-10';
  await run(world);
  check('monte carlo page: a custom period sends its days', forecastQuery(world),
    { period: 'custom', target: 'done', from: '2026-10-01', to: '2026-10-10', tasks: '12' });

  world.element('mc-period').value = '6m';
  await run(world);
  check('monte carlo page: a month period is passed as it is', forecastQuery(world).period, '6m');

  world = await boot();
  setCount(world, 12);
  world.element('mc-user').value = 'none';
  world.element('mc-color').value = 'red';
  world.element('mc-label').value = 'ui';
  await run(world);
  check('monte carlo page: the history filters are passed as they are', forecastQuery(world),
    { period: '30', target: 'done', user: 'none', color: 'red', label: 'ui', tasks: '12' });

  world = await boot();
  setCount(world, 12);
  world.element('mc-count-column').value = 'todo';
  world.element('mc-count-user').value = 'u1';
  world.element('mc-count-color').value = 'blue';
  world.element('mc-count-label').value = 'bug';
  await run(world);
  check('monte carlo page: the count filters are passed under their own names', forecastQuery(world),
    { period: '30', target: 'done', count_column: 'todo', count_user: 'u1', count_color: 'blue', count_label: 'bug', tasks: '12' });
};

const startChecks = async () => {
  const world = await boot();
  setCount(world, 12);
  await run(world);
  check('monte carlo page: Today sends no start, so the server uses its today', 'start' in forecastQuery(world), false);

  const start = world.element('mc-start-date');
  start.type = 'date';
  start.value = '2026-03-04';
  await run(world);
  check('monte carlo page: a picked start date is sent with the forecast request', forecastQuery(world).start, '2026-03-04');
  check('monte carlo page: the forecast starts on the picked date', world.element('mc-headline').textContent,
    'Forecast to complete 12 tasks starting Mar 4');

  start.value = '';
  await run(world);
  check('monte carlo page: an emptied date field sends no start', 'start' in forecastQuery(world), false);

  const input = world.element('mc-start-date');
  input.type = 'text';
  input.value = 'Today';
  input.fire('focus');
  check('monte carlo page: focusing the start date opens a date field', [input.type, /^\d{4}-\d{2}-\d{2}$/.test(input.value)], ['date', true]);
  input.value = '2030-01-02';
  input.fire('blur');
  check('monte carlo page: a picked date stays after blur', [input.type, input.value], ['date', '2030-01-02']);
  input.value = '';
  input.fire('blur');
  check('monte carlo page: an emptied start date returns to Today', [input.type, input.value], ['text', 'Today']);
  input.fire('focus');
  input.fire('blur');
  check('monte carlo page: today picked in the date field returns to Today', [input.type, input.value], ['text', 'Today']);
};

const forecastChecks = async () => {
  const world = await boot();
  setCount(world, 12);
  world.element('mc-export-pdf').fire('click');
  world.element('mc-export-xlsx').fire('click');
  check('monte carlo page: the export buttons save nothing before a forecast', world.saved.length, 0);
  await run(world);
  check('monte carlo page: the headline names the task count and the start', world.element('mc-headline').textContent,
    'Forecast to complete 12 tasks starting Nov 15');
  check('monte carlo page: the forecast lines list each percentile date in its colour', forecastLines(world), [
    ['#1b5e20', 'December 3, 2026 (95% probability)'],
    ['#7cb342', 'December 2, 2026 (85% probability)'],
    ['#e6b800', 'December 1, 2026 (70% probability)'],
    ['#fb8c00', 'November 30, 2026 (50% probability)'],
  ]);
  const chart = world.element('mc-chart').innerHTML;
  check('monte carlo page: the chart draws the percentile markers in the same colours',
    Array.from(chart.matchAll(/class="mc-pct" style="stroke:([^"]*)"/g), (m) => m[1]),
    ['#1b5e20', '#7cb342', '#e6b800', '#fb8c00']);
  check('monte carlo page: the chart labels the markers with the percentiles in order',
    Array.from(chart.matchAll(/style="fill:([^"]*)">(\d+)%<\/text>/g), (m) => [m[2], m[1]]),
    [['95', '#1b5e20'], ['85', '#7cb342'], ['70', '#e6b800'], ['50', '#fb8c00']]);
  check('monte carlo page: the status counts the basis and the simulations', world.element('mc-status').textContent,
    'Forecast based on 40 completed tasks in the selected period (10000 simulations).');

  const rows = world.tools.rows();
  check('monte carlo page: the forecast rows start with the percentiles', rows.slice(0, 5).map((r) => r[0]),
    ['Probability', '95%', '85%', '70%', '50%']);
  check('monte carlo page: the forecast rows carry the dates', rows.slice(1, 5).map((r) => r[1]),
    ['2026-12-03', '2026-12-02', '2026-12-01', '2026-11-30']);
  check('monte carlo page: the forecast rows carry the settings', rows.slice(-4),
    [['Tasks', 12], ['Start date', '2026-11-15'], ['Simulations', 10000], ['Completed tasks in the period', 40]]);

  world.element('mc-export-xlsx').fire('click');
  const xlsx = await savedBytes(world, 0);
  check('monte carlo page: the xlsx export is a zip named for the forecast',
    [world.saved[0].name, world.saved[0].blob.type, xlsx[0], xlsx[1]],
    ['monte-carlo-forecast.xlsx', ReportFile.XLSX_MIME, 0x50, 0x4b]);
  check('monte carlo page: the xlsx export names the sheet and holds the rows', sheetOf(xlsx), {
    sheet: 'Forecast',
    rows: [['Probability', 'Completion date'], ['95%', '2026-12-03'], ['85%', '2026-12-02'], ['70%', '2026-12-01'],
      ['50%', '2026-11-30'], [], ['Tasks', '12'], ['Start date', '2026-11-15'], ['Simulations', '10000'],
      ['Completed tasks in the period', '40']],
  });

  world.element('mc-export-pdf').fire('click');
  const pdf = (await savedBytes(world, 1)).toString('latin1');
  check('monte carlo page: the pdf export is named for the forecast', [world.saved[1].name, world.saved[1].blob.type],
    ['monte-carlo-forecast.pdf', 'application/pdf']);
  check('monte carlo page: pdf header and trailer', [pdf.indexOf('%PDF-1.4'), /%%EOF\n$/.test(pdf)], [0, true]);
  const startxref = +/startxref\n(\d+)/.exec(pdf)[1];
  check('monte carlo page: pdf startxref points at the xref table', pdf.slice(startxref, startxref + 4), 'xref');
  const offsets = pdf.slice(startxref).split('\n').filter((l) => / 00000 n $/.test(l)).map((l) => +l.slice(0, 10));
  check('monte carlo page: pdf xref offsets point at objects',
    offsets.map((o, i) => pdf.slice(o).indexOf((i + 1) + ' 0 obj') === 0).every(Boolean), true);
  check('monte carlo page: the pdf lists the 95 percent date', pdf.includes('(95% probability: December 3, 2026)'), true);
  check('monte carlo page: the pdf names the start', pdf.includes('(Forecast to complete 12 tasks starting November 15, 2026)'), true);

  const ascii = (bytes) => Array.prototype.map.call(bytes, (b) => String.fromCharCode(b)).join('');
  check('monte carlo page: pdf escapes parentheses in text', ascii(ReportFile.pdfBytes('Title (x)', [])).indexOf('(Title \\(x\\))') > 0, true);
  check('monte carlo page: pdf pages long text', /\/Count 3 /.test(ascii(ReportFile.pdfBytes('T', new Array(100).fill('line')))), true);
};

const notEnoughChecks = async () => {
  let world = await boot({ total: 3 });
  setCount(world, 12);
  await run(world);
  const message = 'A forecast needs at least 5 completed tasks in the selected period, and there are 3.';
  check('monte carlo page: the not enough data message names the minimum', world.element('mc-forecast-lines').textContent, message);
  check('monte carlo page: not enough data says so in the headline and the status',
    [world.element('mc-headline').textContent, world.element('mc-status').textContent, world.element('mc-export').hidden],
    ['Not enough throughput data', 'The forecast is not shown: ' + message, true]);

  world = await boot({ total: 1 });
  setCount(world, 12);
  await run(world);
  check('monte carlo page: one completed task reads in the singular', world.element('mc-forecast-lines').textContent,
    'A forecast needs at least 5 completed tasks in the selected period, and there is 1.');
};

const templateChecks = () => {
  const page = fs.readFileSync('templates/monte_carlo.html', 'utf8');
  const hasIds = (ids) => ids.every((id) => page.indexOf('id="' + id + '"') > 0);
  check('monte carlo page: task count opens a popover with both modes',
    [/id="mc-count-mode-fixed"/.test(page), /Count tasks on board \(current count: <span id="mc-count-current">/.test(page)], [true, true]);
  check('monte carlo page: popover filters', hasIds(['mc-count-column', 'mc-count-user', 'mc-count-color', 'mc-count-label']), true);
  check('monte carlo page: more options reveal user, colour and label', hasIds(['mc-user', 'mc-color', 'mc-label']), true);
  check('monte carlo page: period has six choices', (page.match(/<option value="(30|60|90|6m|12m|custom)"/g) || []).length, 6);
  check('monte carlo page: export buttons', [/id="mc-export-pdf"/.test(page), /id="mc-export-xlsx"/.test(page)], [true, true]);
  check('monte carlo page: task count is a button that starts unset',
    /<button[^>]*id="mc-task-count"[^>]*>Set task count<\/button>/.test(page), true);
  check('monte carlo page: start date reads Today', /id="mc-start-date"[^>]*value="Today"/.test(page), true);
  check('monte carlo page: the simulations box is gone', /mc-sims/.test(page), false);
  check('monte carlo page: the Getting started box is in the page', /id="mc-getting-started"[^>]*>\s*<h3>Getting started/.test(page), true);
  check('monte carlo page: the charts wait for the first run',
    [/id="mc-basis-title" hidden/.test(page), /id="mc-chart-title" hidden/.test(page)], [true, true]);
};

(async () => {
  await queryChecks();
  await startChecks();
  await forecastChecks();
  await notEnoughChecks();
  templateChecks();
  finish();
})().catch((err) => {
  console.log('FAIL ' + err.stack);
  process.exit(1);
});

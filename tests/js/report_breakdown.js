var fs = require('fs');
const shared = require('./support/slice.js');
function block(start) {
  return shared.block(start, '\n  })();');
}
var document = { getElementById: function () { return null; }, createElement: function () { return {}; } };
function escapeHtml(s) { return String(s); }
const { ReportLanes, isoDate, ReportFile } = require('../../static/pure.js');
const { readZip } = require('./support/zip.js');
let reply = null;
const apiJson = (url) => Promise.resolve(reply(url));
eval(shared.block('  function refusalMessage(res) {', '\n  }\n'));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
const timeEstimateSource = block('  var TimeEstimatePage = (function () {');

const { check, finish } = require('./support/check.js');

check('the page no longer computes the breakdown', ['build', 'periodRange', 'groupsOf', 'passes'].map(function (n) { return n in ReportBreakdown; }), [false, false, false, false]);

const downloads = [];
let lastBlob = null;
const URL = { createObjectURL: (blob) => { lastBlob = blob; return 'blob:x'; }, revokeObjectURL: () => {} };
function Blob(parts, opts) { this.parts = parts; this.type = opts.type; }
eval(shared.block('  function saveBlob(filename, blob) {', '\n  }\n'));

const est = {
  group: 'color',
  columns: [{ id: 'todo', name: 'To do' }, { id: 'done', name: 'Done' }],
  rows: [{ label: 'Urgent', value: 'red', sums: [1.5, 2] }, { label: 'No color', value: null, sums: [4.5, 0] }],
  matched: 3,
  total: 8,
};
const exportData = { columns: [], colors: [], users: [], tasks: [], swimlanes: [] };
const jsonOf = (body) => ({ ok: true, status: 200, json: () => Promise.resolve(body) });
const refused = (message) => ({ ok: false, status: 400, text: () => Promise.resolve(JSON.stringify({ message })) });
const flush = () => new Promise((resolve) => setImmediate(resolve));

const mountEstimate = async (answer) => {
  const registry = {};
  const element = (id) => {
    if (!registry[id]) {
      registry[id] = {
        value: '', hidden: false, innerHTML: '', textContent: '', children: [], listeners: {}, parentNode: { hidden: true },
        addEventListener(type, fn) { this.listeners[type] = fn; },
        appendChild(child) { this.children.push(child); },
        querySelector: () => null,
      };
    }
    return registry[id];
  };
  document.getElementById = element;
  document.createElement = () => ({
    click() { downloads.push({ name: this.download, blob: lastBlob }); },
    remove() {},
  });
  document.body = { appendChild: () => {} };
  reply = (url) => (/export-data/.test(url) ? answer.data || jsonOf(exportData) : answer.report);
  const page = eval(timeEstimateSource + '\nTimeEstimatePage');
  page.init('b1');
  await flush();
  return registry;
};
const sheetCells = (blob) => {
  const zip = readZip(blob.parts[0]);
  const rows = zip['xl/worksheets/sheet1.xml'].match(/<row [\s\S]*?<\/row>/g);
  return {
    sheet: zip['xl/workbook.xml'].match(/<sheet name="([^"]*)"/)[1],
    rows: rows.map((row) => (row.match(/<c [\s\S]*?<\/c>/g)).map((cell) => cell.replace(/<[^>]*>/g, ''))),
  };
};

const estimateChecks = async () => {
  let page = await mountEstimate({ report: jsonOf(est) });
  const cellTexts = (page['time-estimate-table'].innerHTML.match(/<(td|th)[^>]*>[\s\S]*?<\/\1>/g) || [])
    .map((cell) => cell.replace(/<[^>]*>/g, '').trim());
  check('the table shows each estimate as hours and minutes',
    [cellTexts, page['time-estimate-status'].textContent],
    [['Color', 'To do', 'Done', 'Urgent', '1h 30m', '2h 00m', 'No color', '4h 30m', '0h 00m'],
      'Total estimated workload: 8h 00m across 3 tasks with estimates.']);
  page['te-export-human'].listeners.click();
  page['te-export-seconds'].listeners.click();
  check('estimate export names its two files', downloads.map((d) => d.name),
    ['time-estimate-human-readable.xlsx', 'time-estimate-total-seconds.xlsx']);
  check('estimate export, human readable', sheetCells(downloads[0].blob),
    { sheet: 'Time estimate', rows: [['Color', 'To do', 'Done'], ['Urgent', '1h 30m', '2h 00m'], ['No color', '4h 30m', '0h 00m']] });
  check('estimate export, total seconds', sheetCells(downloads[1].blob).rows,
    [['Color', 'To do', 'Done'], ['Urgent', '5400', '7200'], ['No color', '16200', '0']]);

  page = await mountEstimate({ report: jsonOf({ group: 'color', columns: [], rows: [], matched: 1, total: 6 }) });
  check('estimate prints six hours as 6h 00m', page['time-estimate-status'].textContent,
    'Total estimated workload: 6h 00m across 1 task with estimates.');
  page = await mountEstimate({ report: jsonOf({ group: 'color', columns: [], rows: [], matched: 0, total: 0 }) });
  check('a report with no estimates says so', [page['time-estimate-status'].textContent, page['time-estimate-table'].innerHTML],
    ['No time estimates match.', '<p class="settings-hint">No tasks match.</p>']);

  downloads.length = 0;
  page = await mountEstimate({ report: refused('Pick a period.') });
  page['te-export-human'].listeners.click();
  check('a refused report shows its message and exports nothing', [page['time-estimate-status'].textContent, downloads.length],
    ['Pick a period.', 0]);
  page = await mountEstimate({ data: { ok: false, status: 500, json: () => Promise.resolve({}) }, report: jsonOf(est) });
  check('a board that fails to load shows the failure', page['time-estimate-status'].textContent,
    'Could not load time estimate data: HTTP 500');
  document.getElementById = () => null;
};

const dotHtml = ReportBreakdown.tableHtml({
  group: 'color',
  columns: [{ id: 'todo', name: 'To do' }],
  rows: [{ label: 'Teal', value: '#14b8a6', sums: [1] }, { label: 'Yellow', value: 'yellow', sums: [1] }],
}, (n) => n);
check('report_dot_should_paint_a_custom_colour_from_its_hex', [dotHtml.indexOf('background:#14b8a6') > 0, dotHtml.indexOf('background:yellow') > 0], [true, true]);

const fakeSelect = () => {
  const self = { children: [], parentNode: { hidden: true }, appendChild: (o) => { self.children.push(o); } };
  return self;
};
const fakeGroup = () => {
  const group = {
    removed: 0,
    querySelector: (q) => (q === 'option[value="swimlane"]' ? { remove: () => { group.removed += 1; } } : null),
  };
  return group;
};
const fillWith = (data, prefix, extra) => {
  const els = Object.assign({ user: fakeSelect(), color: fakeSelect(), label: fakeSelect(), swimlane: fakeSelect(), group: fakeGroup() }, extra);
  document.getElementById = (id) => (id.indexOf(prefix) === 0 ? els[id.slice(prefix.length)] || null : null);
  ReportBreakdown.fillFilters(data, prefix, data.tasks || []);
  document.getElementById = () => null;
  return els;
};
const lane = (id, name, archived) => ({ id, name, archived: !!archived });
const two = fillWith({ swimlanes: [lane('l1', 'Main'), lane('l2', 'Second')] }, 'rb-');
check('two lanes fill the swimlane select and show its label',
  [two.swimlane.children.map((o) => o.value), two.swimlane.parentNode.hidden, two.group.removed], [['l1', 'l2'], false, 0]);
const one = fillWith({ swimlanes: [lane('l1', 'Main'), lane('l3', 'Old', true)] }, 'rb-');
check('one non-archived lane keeps the label hidden and drops the group option',
  [one.swimlane.children.length, one.swimlane.parentNode.hidden, one.group.removed], [0, true, 1]);
const bare = fillWith({ swimlanes: [lane('l1', 'Main'), lane('l2', 'Second')] }, 'mc-', { swimlane: undefined });
check('a form with no swimlane select still fills', bare.user.children.length, 1);

var tc = fs.readFileSync('templates/_report_breakdown.html', 'utf8');
check('four Group by values, Color the default', [(tc.match(/<option value="(total|color|label|swimlane)"/g) || []).length, /value="color" selected/.test(tc), /<option value="user"/.test(tc)], [4, true, false]);
check('the form offers no Responsible group', tc.indexOf('responsible'), -1);
check('the form carries a hidden Swimlane select', /<label hidden>Swimlane\s*<select id="rb-swimlane">/.test(tc), true);
check('Last 7 days is the default period', /value="7" selected/.test(tc), true);
check('both reports include the sidebar', ['task_count', 'time_estimate'].every(function (n) {
  return fs.readFileSync('templates/' + n + '.html', 'utf8').indexOf('_report_breakdown.html') > 0;
}), true);

const template = (n) => fs.readFileSync('templates/' + n + '.html', 'utf8');
const layoutPages = ['task_count', 'time_estimate', '_report_breakdown'];
const layoutText = layoutPages.concat('monte_carlo').map(template).join('\n');
const css = fs.readFileSync('static/style.css', 'utf8');
check('report-layout-classes-on-shared-pages', [
  ['report-layout', 'report-settings', 'report-results'].every((c) => layoutText.indexOf(c) >= 0 && css.indexOf('.' + c + ' {') >= 0),
  /\.mc-(layout|settings|results)\b/.test(css),
  /\bmc-(layout|settings|results)\b/.test(layoutText),
  ['report-layout', 'report-settings', 'report-results'].every((c) => template('monte_carlo').indexOf(c) >= 0),
], [true, false, false, true]);
check('no-mc-class-on-shared-report-pages', layoutPages.map((n) => template(n).indexOf('mc-')), [-1, -1, -1]);

const breakdownSrc = block('  var ReportBreakdown = (function () {');
check('report-group-values-are-named-constants', [
  /(group\s*[!=]==?\s*|case\s*)['"`]/.test(breakdownSrc),
  /option\[value=["'\\]*(total|color|label|responsible|user|swimlane)/.test(breakdownSrc),
  Object.keys(ReportBreakdown.GROUPS),
], [false, false, ['total', 'color', 'label', 'swimlane']]);

estimateChecks().then(finish);

var fs = require('fs');
var src = fs.readFileSync(process.argv[2], 'utf8');
function block(start) {
  var from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  var to = src.indexOf('\n  })();', from) + '\n  })();'.length;
  return src.slice(from, to);
}
var document = { getElementById: function () { return null; } };
function escapeHtml(s) { return String(s); }
const { isoDate } = require('../../static/pure.js');
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var TimeEstimatePage = (function () {'));

const { check, finish } = require('./support/check.js');

check('the page no longer computes the breakdown', ['build', 'periodRange', 'groupsOf', 'passes'].map(function (n) { return n in ReportBreakdown; }), [false, false, false, false]);

var est = {
  group: 'color',
  columns: [{ id: 'todo', name: 'To do' }, { id: 'done', name: 'Done' }],
  rows: [{ label: 'Urgent', value: 'red', sums: [1.5, 2] }, { label: 'No color', value: null, sums: [4.5, 0] }],
};
check('estimate export, human readable', TimeEstimatePage.exportRows(est, false), [['Color', 'To do', 'Done'], ['Urgent', '1h 30m', '2h 00m'], ['No color', '4h 30m', '0h 00m']]);
check('estimate export, total seconds', TimeEstimatePage.exportRows(est, true), [['Color', 'To do', 'Done'], ['Urgent', 5400, 7200], ['No color', 16200, 0]]);
const dotHtml = ReportBreakdown.tableHtml({
  group: 'color',
  columns: [{ id: 'todo', name: 'To do' }],
  rows: [{ label: 'Teal', value: '#14b8a6', sums: [1] }, { label: 'Yellow', value: 'yellow', sums: [1] }],
}, (n) => n);
check('report_dot_should_paint_a_custom_colour_from_its_hex', [dotHtml.indexOf('background:#14b8a6') > 0, dotHtml.indexOf('background:yellow') > 0], [true, true]);
check('estimate prints six hours as 6h 00m', TimeEstimatePage.fmtEstimate(6), '6h 00m');

var tc = fs.readFileSync('templates/_report_breakdown.html', 'utf8');
check('five Group by values, Color the default', [(tc.match(/<option value="(total|color|label|responsible|user)"/g) || []).length, /value="color" selected/.test(tc)], [5, true]);
check('Last 7 days is the default period', /value="7" selected/.test(tc), true);
check('both reports include the sidebar', ['task_count', 'time_estimate'].every(function (n) {
  return fs.readFileSync('templates/' + n + '.html', 'utf8').indexOf('_report_breakdown.html') > 0;
}), true);

finish();

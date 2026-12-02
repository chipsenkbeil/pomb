var src = require('fs').readFileSync(process.argv[2], 'utf8');
var start = src.indexOf('  var DueDatePage = (function () {');
var end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('DueDatePage not found');
var DueDatePage;
var LocalTime = { clockOf: () => '10:00' };
eval(src.slice(start, end));

const { check, finish } = require('./support/check.js');

var rows = DueDatePage.rowsOf({
  rows: [
    { name: 'Ship', due_at: '2026-11-05T12:00:00.000Z', completed_at: '2026-11-05T11:00:00.000Z', status: 'on_time' },
    { name: '', due_at: '2026-11-05T12:00:00.000Z', completed_at: null, status: 'overdue' },
    { name: 'Later', due_at: '2026-11-05T12:00:00.000Z', completed_at: null, status: 'upcoming' },
    { name: 'Slow', due_at: '2026-11-05T12:00:00.000Z', completed_at: '2026-11-06T12:00:00.000Z', status: 'late' },
  ],
});
check('each status keeps its label', rows.map((row) => row.status), ['On time', 'Overdue', 'Upcoming', 'Late']);
check('each status keeps its class', rows.map((row) => row.cls),
  ['report-status-ontime', 'report-status-overdue', 'report-status-upcoming', 'report-status-late']);
check('a task with no name reads as untitled', rows[1].name, '(untitled)');
check('an open task shows a dash for its completion', rows[1].doneText, '—');
check('a completed task shows its completion', rows[0].doneText.endsWith(', 10:00'), true);
check('no rows is an empty list', DueDatePage.rowsOf({}), []);
finish();

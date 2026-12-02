var src = require('fs').readFileSync(process.argv[2], 'utf8');
var start = src.indexOf('  const TimelinePage = (() => {');
var end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('TimelinePage not found');
var TimelinePage;
eval(src.slice(start, end).replace('const TimelinePage', 'TimelinePage'));

const { check, finish } = require('./support/check.js');

var day = TimelinePage.isoDay('2026-11-03');
check('a bad date has no day', TimelinePage.isoDay('2026-1-3'), null);
check('days count up by one', TimelinePage.isoDay('2026-11-04') - day, 1);
check('days count across a clock change', TimelinePage.isoDay('2026-11-02') - TimelinePage.isoDay('2026-10-31'), 2);
var swatches = [
  { dataset: { id: 'red', bg: '#f00', border: '#a00' } },
  { dataset: { id: 'blue', bg: '#00f', border: '#00a', default: 'true' } },
];
var document = { querySelectorAll: () => swatches };
var drawn = TimelinePage.barsOf({
  bars: [
    { id: 'c', name: 'b', column: null, start: '2026-11-02', end: '2026-11-03', due: null, color_id: 'red' },
    { id: 'b', name: 'b', column: 'Doing', start: '2026-11-01', end: '2026-11-05', due: '2026-11-04', color_id: 'ghost' },
    { id: 'a', name: 'a', column: 'Doing', start: '2026-11-01', end: '2026-11-05', due: null, color_id: null },
  ],
});
check('bars sort by start, end and then name', drawn.map((entry) => entry.id), ['a', 'b', 'c']);
check('a bar with no column reads empty', drawn[2].column, '');
check('a due day becomes a day number', drawn[1].due, TimelinePage.isoDay('2026-11-04'));
check('no due day stays null', drawn[0].due, null);
check('a known color is kept', drawn[2].color, { background: '#f00', border: '#a00' });
check('an unknown color falls back to the default', drawn[1].color, { background: '#00f', border: '#00a' });
check('no report is no bars', TimelinePage.barsOf({}), []);
var bar = { start: day, end: day + 3 };
check('a move shifts both ends', TimelinePage.shifted(bar, 'move', 2), { start: day + 2, end: day + 5 });
check('an end resize moves the end', TimelinePage.shifted(bar, 'end', 2), { start: day, end: day + 5 });
check('a start resize moves the start', TimelinePage.shifted(bar, 'start', -2), { start: day - 2, end: day + 3 });
check('the end stops at the start', TimelinePage.shifted(bar, 'end', -9), { start: day, end: day });
check('the start stops at the end', TimelinePage.shifted(bar, 'start', 9), { start: day + 3, end: day + 3 });
check('a day writes as an ISO date', TimelinePage.isoOf(day + 28), '2026-12-01');
check('zoom stops at 30', TimelinePage.clampZoom(10), 30);
check('zoom stops at 80', TimelinePage.clampZoom(200), 80);
check('zoom keeps a value between', TimelinePage.clampZoom('55'), 55);
check('zoom falls back on junk', TimelinePage.clampZoom('x'), 30);
check('epics stay off the timeline',
  TimelinePage.cardsOf([{ id: 'a', kind: 'task' }, { id: 'e', kind: 'epic' }, { id: 'b' }]).map((task) => task.id),
  ['a', 'b']);
check('no tasks is an empty list', TimelinePage.cardsOf(undefined), []);
finish();

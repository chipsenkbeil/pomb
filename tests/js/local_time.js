const { LocalTime } = require('../../static/pure.js');
LocalTime.use({ hour12: true });

const { check, finish } = require('./support/check.js');

var chicago = 'America/Chicago';
var due = Date.parse('2026-10-01T20:30:00Z');
var now = Date.parse('2026-10-01T14:00:00Z');
check('card 12h', LocalTime.write('due-card', due, now, chicago, true), 'Today 3:30 PM');
check('card 24h', LocalTime.write('due-card', due, now, chicago, false), 'Today 15:30');
check('modal 12h', LocalTime.write('due-modal', due, now, chicago, true), 'Today 3:30 PM');
check('datetime 12h', LocalTime.write('datetime', due, now, chicago, true), 'Oct 01, 2026 3:30 PM');
check('datetime 24h', LocalTime.write('datetime', due, now, chicago, false), 'Oct 01, 2026 15:30');
check('clock midnight 24h', LocalTime.write('clock', Date.parse('2026-10-01T05:05:00Z'), now, chicago, false), '00:05');
check('clock midnight 12h', LocalTime.write('clock', Date.parse('2026-10-01T05:05:00Z'), now, chicago, true), '12:05 AM');

var late = Date.parse('2026-10-02T02:30:00Z');
check('zone moves the day back', LocalTime.write('due-card', late, now, chicago, true), 'Today 9:30 PM');
check('utc keeps the day', LocalTime.write('due-card', late, now, 'UTC', true), 'Friday 2:30 AM');
check('weekday', LocalTime.write('due-card', Date.parse('2026-10-03T20:30:00Z'), now, chicago, true), 'Saturday 3:30 PM');
check('modal other day', LocalTime.write('due-modal', Date.parse('2026-10-20T20:30:00Z'), now, chicago, true), 'Oct 20 at 3:30 PM');
check('past is absolute', LocalTime.write('due-card', Date.parse('2026-09-25T20:30:00Z'), now, chicago, true), '25 September 3:30 PM');
check('comment yesterday', LocalTime.write('comment', Date.parse('2026-09-30T20:30:00Z'), now, chicago, true), 'Yesterday 3:30 PM');
check('comment older', LocalTime.write('comment', Date.parse('2026-09-27T20:30:00Z'), now, chicago, true), 'Sep 27 3:30 PM');
const afternoon = new Date(2026, 9, 1, 15, 5);
check('clockOf a date, 12h', LocalTime.clockOf(afternoon, 'x'), '3:05 PM');
LocalTime.use({ hour12: false });
check('clockOf a date, 24h', LocalTime.clockOf(afternoon, 'x'), '15:05');
check('clockOf an invalid date falls back', LocalTime.clockOf(new Date(NaN), 'x'), 'x');
LocalTime.use({ hour12: true });
check('dayOf follows the zone', LocalTime.dayOf('2026-10-02T02:30:00Z', 'x', chicago), '2026-10-01');
check('dayOf in utc', LocalTime.dayOf('2026-10-02T02:30:00Z', 'x', 'UTC'), '2026-10-02');
check('dayOf pads a single-digit month', LocalTime.dayOf('2026-03-05T02:30:00Z', 'x', chicago), '2026-03-04');
check('dayOf crosses the year boundary', LocalTime.dayOf('2026-01-01T03:00:00Z', 'x', chicago), '2025-12-31');
check('dayOf falls back for a bad instant', LocalTime.dayOf('nope', '2026-10-05', chicago), '2026-10-05');
const savedZone = process.env.TZ;
process.env.TZ = chicago;
check('textOf writes an instant in the zone', LocalTime.textOf('Set the due date to 2026-10-01T20:30:00Z (repeats every week)'), 'Set the due date to Oct 01, 2026 3:30 PM (repeats every week)');
check('textOf writes an offset instant', LocalTime.textOf('2026-10-01T22:30:00.500+02:00'), 'Oct 01, 2026 3:30 PM');
check('textOf leaves text without an instant', LocalTime.textOf('Oct 01, 2026 3:30 PM'), 'Oct 01, 2026 3:30 PM');
check('textOf leaves a bad token', LocalTime.textOf('due 2026-13-45T99:00:00Z now'), 'due 2026-13-45T99:00:00Z now');
LocalTime.use({ hour12: false });
check('textOf follows the 24h clock', LocalTime.textOf('2026-10-01T20:30:00Z'), 'Oct 01, 2026 15:30');
LocalTime.use({ hour12: true });
if (savedZone === undefined) delete process.env.TZ; else process.env.TZ = savedZone;
const winter = Date.parse('2026-01-15T12:00:00Z');
const summer = Date.parse('2026-07-15T12:00:00Z');
check('dueToLocal shifts by the zone offset', LocalTime.dueToLocal('09:00', 0, winter, chicago), '03:00');
check('dueToLocal follows summer time', LocalTime.dueToLocal('09:00', 0, summer, chicago), '04:00');
check('dueToLocal reads the server offset', LocalTime.dueToLocal('09:00', 7200, summer, 'UTC'), '07:00');
check('dueToLocal wraps past midnight', LocalTime.dueToLocal('02:00', 0, winter, chicago), '20:00');
check('dueToServer shifts by the zone offset', LocalTime.dueToServer('03:00', 0, winter, chicago), '09:00');
check('dueToServer follows summer time', LocalTime.dueToServer('04:00', 0, summer, chicago), '09:00');
check('dueToServer reads the server offset', LocalTime.dueToServer('07:00', 7200, summer, 'UTC'), '09:00');
[winter, summer].forEach((at) => {
  ['00:00', '09:00', '17:45', '23:59'].forEach((hhmm) => {
    check('dueToServer undoes dueToLocal ' + hhmm + ' at ' + at,
      LocalTime.dueToServer(LocalTime.dueToLocal(hhmm, 7200, at, chicago), 7200, at, chicago), hhmm);
  });
});
const springGap = Date.parse('2026-03-08T12:00:00Z');
check('dueToServer settles a skipped spring time on one hour before', LocalTime.dueToServer('02:30', 0, springGap, chicago), '07:30');
const fallOverlap = Date.parse('2026-11-01T12:00:00Z');
check('dueToServer reads an ambiguous fall time as the first one', LocalTime.dueToServer('01:30', 0, fallOverlap, chicago), '06:30');
const nearMidnight = Date.parse('2026-01-15T23:30:00Z');
check('dueToLocal takes the server date near midnight', LocalTime.dueToLocal('09:00', 7200, nearMidnight, chicago), '01:00');
check('dueToServer takes the zone date near midnight', LocalTime.dueToServer('09:00', 0, nearMidnight, 'Asia/Tokyo'), '00:00');
check('span', LocalTime.writeSpan(due, due + 25 * 60000, now, chicago, true), '3:30 PM - 3:55 PM');

function element(attrs) {
  var el = { attrs: attrs, textContent: 'Today 8:30 PM UTC' };
  el.getAttribute = function (name) { return name in this.attrs ? this.attrs[name] : null; };
  el.setAttribute = function (name, value) { this.attrs[name] = value; };
  el.matches = function () { return !('data-local' in this.attrs); };
  el.querySelectorAll = function () { return []; };
  return el;
}
var el = element({ 'data-at': '2026-10-01T20:30:00Z', 'data-fmt': 'datetime', 'data-clock': '24h' });
LocalTime.apply(el);
check('apply marks the element', 'data-local' in el.attrs, true);
var bad = element({ 'data-at': 'nope', 'data-fmt': 'datetime' });
LocalTime.apply(bad);
check('apply leaves a bad instant', bad.textContent, 'Today 8:30 PM UTC');
check('apply marks a bad instant so it shows', 'data-local' in bad.attrs, true);
var titled = element({ 'data-at': '2026-10-01T20:30:00Z', 'data-fmt': 'datetime', 'data-attr': 'title', 'data-clock': '12h' });
LocalTime.apply(titled);
check('apply sets an attribute', /^[A-Z][a-z]{2} \d\d, 2026 /.test(titled.attrs.title), true);
check('apply keeps the text for an attribute', titled.textContent, 'Today 8:30 PM UTC');

finish();

const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

const accountPrefs = { weekStart: 0 };
const daysIntoWeek = (d) => (d.getDay() - accountPrefs.weekStart + 7) % 7;
const weekdaysFromWeekStart = (names) => names.slice(accountPrefs.weekStart).concat(names.slice(0, accountPrefs.weekStart));
const renderMonthGrid = eval(slice('(el, ym, isSelected, onNav, onPick) =>', '\n  LocalTime.use('));

const fakeEl = () => {
  const el = {
    html: '',
    listeners: new Map(),
    set innerHTML(v) { this.html = v; this.listeners.clear(); },
    get innerHTML() { return this.html; },
    querySelector(sel) {
      const dir = /data-nav="(-?1)"/.exec(sel)[1];
      if (!this.html.includes('data-nav="' + dir + '"')) return null;
      return { addEventListener: (_, fn) => this.listeners.set('nav' + dir, fn) };
    },
    querySelectorAll() {
      return [...this.html.matchAll(/<button type="button" class="([^"]*)" data-date="([^"]*)">(\d+)<\/button>/g)].map((m) => ({
        getAttribute: () => m[2],
        addEventListener: (_, fn) => this.listeners.set('day' + m[2], fn),
      }));
    },
  };
  return el;
};
const days = (el) => [...el.html.matchAll(/<button type="button" class="([^"]*)" data-date="([^"]*)">(\d+)<\/button>/g)]
  .map((m) => ({ cls: m[1], iso: m[2], d: +m[3] }));

const { check, finish } = require('./support/check.js');

const el = fakeEl();
const ym = { y: 2026, m: 1 };
renderMonthGrid(el, ym, () => false, () => {}, () => {});
check('month_grid_cells header names the month and year', /<span>February 2026<\/span>/.test(el.html), true);
check('month_grid_cells weekday names start on Sunday', [...el.html.matchAll(/mt-cal-dow">(\w+)</g)].map((m) => m[1]), ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat']);
check('month_grid_cells February 2026 fills four whole weeks with no other-month day', days(el).length, 28);
check('month_grid_cells a Sunday-start grid has no leading cell for Sunday 1 February', days(el)[0], { cls: 'mt-cal-day', iso: '2026-02-01', d: 1 });

accountPrefs.weekStart = 1;
renderMonthGrid(el, { y: 2026, m: 1 }, () => false, () => {}, () => {});
check('month_grid_cells weekday names follow the week start', [...el.html.matchAll(/mt-cal-dow">(\w+)</g)].map((m) => m[1]), ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun']);
check('month_grid_cells a Monday start leads with six days of January', days(el).slice(0, 7).map((c) => [c.cls, c.iso]), [
  ['mt-cal-day other-month', '2026-01-26'], ['mt-cal-day other-month', '2026-01-27'], ['mt-cal-day other-month', '2026-01-28'],
  ['mt-cal-day other-month', '2026-01-29'], ['mt-cal-day other-month', '2026-01-30'], ['mt-cal-day other-month', '2026-01-31'],
  ['mt-cal-day', '2026-02-01'],
]);
check('month_grid_cells a Monday start trails with the first day of March', days(el).slice(-2).map((c) => [c.cls, c.iso]), [
  ['mt-cal-day', '2026-02-28'], ['mt-cal-day other-month', '2026-03-01'],
]);
check('month_grid_cells the grid is a whole number of weeks', days(el).length, 35);
accountPrefs.weekStart = 0;

const accepted = ['2026-03-31', '2026-04-10', '2026-04-30', '2026-05-01'];
renderMonthGrid(el, { y: 2026, m: 3 }, (iso) => accepted.includes(iso), () => {}, () => {});
check('month_grid_selected marks only the in-month days the test accepts', days(el).filter((c) => c.cls.includes('selected')).map((c) => c.iso), ['2026-04-10', '2026-04-30']);
check('month_grid_selected leaves the other-month days unmarked even when accepted', ['2026-03-31', '2026-05-01'].map((iso) => days(el).find((c) => c.iso === iso).cls), ['mt-cal-day other-month', 'mt-cal-day other-month']);

const navClick = (dir, start) => {
  const ym = { ...start };
  const calls = [];
  const navEl = fakeEl();
  renderMonthGrid(navEl, ym, () => false, () => { calls.push(['nav', { ...ym }]); }, () => {});
  navEl.listeners.get('nav' + dir)();
  return [ym, calls];
};
check('month_grid_clicks next from December rolls into January of the next year', navClick(1, { y: 2026, m: 11 }), [{ y: 2027, m: 0 }, [['nav', { y: 2027, m: 0 }]]]);
check('month_grid_clicks next moves one month inside the year', navClick(1, { y: 2026, m: 4 }), [{ y: 2026, m: 5 }, [['nav', { y: 2026, m: 5 }]]]);
check('month_grid_clicks previous from January rolls back into December', navClick(-1, { y: 2026, m: 0 }), [{ y: 2025, m: 11 }, [['nav', { y: 2025, m: 11 }]]]);
check('month_grid_clicks previous moves one month inside the year', navClick(-1, { y: 2026, m: 4 }), [{ y: 2026, m: 3 }, [['nav', { y: 2026, m: 3 }]]]);

const pickClick = (iso) => {
  const picks = [];
  const pickEl = fakeEl();
  renderMonthGrid(pickEl, { y: 2026, m: 4 }, () => false, () => {}, (day, at) => { picks.push([day, at.y, at.m]); });
  pickEl.listeners.get('day' + iso)();
  return picks;
};
check('month_grid_clicks an in-month day calls onPick once with its ISO date and the month', pickClick('2026-05-15'), [['2026-05-15', 2026, 4]]);
check('month_grid_clicks an adjacent-month day calls onPick once with its own ISO date', pickClick('2026-04-30'), [['2026-04-30', 2026, 4]]);

const timeline = slice('  var TimelineDialog = (function', '\n  var ');
const customRange = slice('var CustomRange = (function', '\n    function currentFilters(');
const dialogs = [['TimelineDialog', timeline, 'tl-cal'], ['CustomRange', customRange, 'log-custom-cal']];
for (const [name, body, id] of dialogs) {
  const call = (side) => new RegExp("renderMonthGrid\\(qs\\('" + id + '-' + side + "'\\), " + side + ', isSelected, renderBoth, pickDay\\);');
  check('month_grid_callers ' + name + ' draws the left calendar with its own state and handlers', call('left').test(body), true);
  check('month_grid_callers ' + name + ' draws the right calendar with its own state and handlers', call('right').test(body), true);
  check('month_grid_callers ' + name + ' selects its start and end', /const isSelected = \((\w+)\) => \1 === startISO \|\| \1 === endISO;/.test(body), true);
  check('month_grid_callers ' + name + ' keeps no renderCal', /\brenderCal\b/.test(body), false);
}
check('month_grid_callers no renderCal remains outside the popup', /\brenderCal\b/.test(src), false);

finish();

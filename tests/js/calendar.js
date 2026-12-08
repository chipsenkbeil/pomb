process.env.TZ = 'UTC';
var src = require('fs').readFileSync(process.argv[2], 'utf8');
var start = src.indexOf('  var CalendarPage = (function () {');
var end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('CalendarPage not found');
const elements = {};
function element(id) {
  if (!elements[id]) elements[id] = {
    value: '', checked: false, hidden: true, textContent: '', innerHTML: '', options: [], dataset: {},
    listeners: {},
    addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); },
    setAttribute() {}, querySelectorAll: () => [],
    closest: () => null, focus() {}, remove() {},
    added: [], appendChild(child) { this.added.push(child); },
  };
  return elements[id];
}
const document = { getElementById: element, createElement: () => ({}) };
const window = { setTimeout: () => 0, clearTimeout() {}, location: { origin: 'https://x.test' }, confirm: () => true };
const settingsSaves = [];
let saveStatus = 200;
let boardData = { board: { name: 'One' }, tasks: [], columns: [], swimlanes: [], colors: [], users: [] };
let boardsData = {};
let feedCreate = null;
const exportRequests = [];
const saveBlob = () => {};
function fetch(url, opts) {
  if (opts && opts.method === 'PUT') {
    settingsSaves.push(JSON.parse(opts.body));
    return Promise.resolve({ ok: saveStatus === 200, status: saveStatus });
  }
  if (opts && opts.method === 'DELETE') {
    return Promise.resolve({ ok: false, status: 403, json: () => Promise.resolve({ message: 'Not yours.' }) });
  }
  if (opts && opts.method === 'POST' && url.indexOf('/calendar-feeds') > -1) {
    return Promise.resolve(feedCreate);
  }
  if (url.indexOf('/calendar-feeds') > -1) {
    return Promise.resolve({
      ok: true,
      json: () => Promise.resolve({ feeds: [{ id: 'f1', label: 'Phone', path: '/api/calendar-feed/t.ics' }] }),
    });
  }
  if (url.indexOf('/api/calendar-export') === 0) {
    exportRequests.push(url);
    return Promise.resolve({ ok: true, blob: () => Promise.resolve({}) });
  }
  const board = /^\/api\/boards\/([^/]+)\/export-data$/.exec(url);
  return Promise.resolve({
    ok: true,
    json: () => Promise.resolve((board && boardsData[board[1]]) || boardData),
  });
}
const fetchJson = (url) => fetch(url, {}).then((res) => res.json());
const api = (path, method, data) => fetch(path, { method, body: data === undefined ? undefined : JSON.stringify(data) });
const apiJson = api;
const toast = (message) => {
  const el = element('toast');
  el.textContent = message;
  el.hidden = false;
};
const REPEAT_KIND = Object.freeze({
  DAILY: 'daily', WEEKLY: 'weekly', MONTHLY: 'monthly', YEARLY: 'yearly',
});
var accountPrefs = { hour12: true, weekStart: 0 };
function escapeHtml(s) { return String(s); }
function parseDueAt(s) { return new Date(s); }
eval(src.slice(start, end));

const RealDate = Date;
Date = class extends RealDate {
  constructor(...args) { super(...(args.length ? args : [2026, 9, 14, 12])); }
  static now() { return new RealDate(2026, 9, 14, 12).getTime(); }
};

const { check, finish } = require('./support/check.js');
function moved(from, to) {
  return { kind: 'moved', detail: 'Moved from ' + from + ' to ' + to, created_at: '2026-10-01T00:00:00Z' };
}
function task(id, extra) {
  var t = { id: id, name: id, due_at: '2026-10-07T12:00:00', member_ids: [], labels: [], color_id: '', swimlane_id: '' };
  Object.keys(extra || {}).forEach(function (k) { t[k] = extra[k]; });
  return t;
}
function headers(html) { return (html.match(/role="columnheader">(\w+)</g) || []).map(function (h) { return h.replace(/^.*>(\w+)<$/, '$1'); }); }

const flush = () => new Promise((resolve) => setImmediate(resolve));
const fire = (id, props) => {
  const el = element(id);
  Object.assign(el, props);
  el.listeners.change.forEach((fn) => fn());
};
const changeFirstDay = (value) => {
  fire('calendar-first-day', { value });
  return flush();
};
const setRepeats = (checked) => {
  fire('calendar-show-repeats', { checked });
  return flush();
};
const view = () => ({ html: element('calendar-grid').innerHTML, status: element('calendar-status').textContent });
const openCalendar = (tasks, extra) => {
  boardData = Object.assign(
    { board: { name: 'One' }, columns: [], swimlanes: [], colors: [], users: [] }, extra, { tasks });
  CalendarPage.open('b1');
  return flush().then(view);
};
const chipIds = (html) => (html.match(/data-task-id="[^"]*"/g) || []).map((m) => m.slice(14, -1));
const filterIds = ['calendar-user-filter', 'calendar-color-filter', 'calendar-label-filter', 'calendar-swimlane-filter'];
const applyFilters = (values) => {
  filterIds.forEach((id) => { fire(id, { value: values[id] || '' }); });
  const { html, status } = view();
  return [chipIds(html), status];
};

const filterChecks = async () => {
  const tasks = [
    task('a', { member_ids: ['u1'], color_id: 'red', labels: ['x'], swimlane_id: 'l1' }),
    task('b', { color_id: 'blue', swimlane_id: 'l2' }),
    task('c', { member_ids: ['u2'], labels: ['x'] }),
  ];
  await openCalendar(tasks, {
    swimlanes: [{ id: 'l1', name: 'One', archived: false }, { id: 'l2', name: 'Two', archived: false }],
    users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bob' }],
  });
  const keeps = (name, values, ids) => {
    const count = ids.length === 1 ? '1 task with a due date in view.' : ids.length + ' tasks with due dates in view.';
    check('calendar_filter_should_keep_matching_tasks: ' + name, applyFilters(values), [ids, count]);
  };
  keeps('no filter keeps every task', {}, ['a', 'b', 'c']);
  keeps('the Unassigned user filter keeps only tasks without members', { 'calendar-user-filter': '__unassigned__' }, ['b']);
  keeps('a user filter keeps that user\'s tasks', { 'calendar-user-filter': 'u1' }, ['a']);
  keeps('a color filter keeps that color', { 'calendar-color-filter': 'red' }, ['a']);
  keeps('a label filter keeps that label', { 'calendar-label-filter': 'x' }, ['a', 'c']);
  keeps('a swimlane filter keeps that lane', { 'calendar-swimlane-filter': 'l2' }, ['b']);
  keeps('filters combine', { 'calendar-user-filter': 'u2', 'calendar-label-filter': 'x' }, ['c']);
  check('calendar_filter_should_keep_matching_tasks: a filter nothing matches says so',
    applyFilters({ 'calendar-color-filter': 'blue', 'calendar-label-filter': 'x' }),
    [[], 'No tasks with due dates in view.']);
  applyFilters({});
};

const schedule = (kind, extra) =>
  Object.assign({ kind, interval: 1, weekdays: [], end_date: null, start_column_id: null }, extra);

const repeatChecks = async () => {
  const weekly = task('w', { due_repeat: schedule('weekly') });
  const plain = task('p');
  await setRepeats(true);
  let shown = await openCalendar([weekly, plain]);
  check('calendar_repeats_should_show_every_instance: the toggle on draws every instance',
    [chipIds(shown.html), shown.status], [['w', 'p', 'w', 'w', 'w'], '5 tasks with due dates in view.']);
  await setRepeats(false);
  shown = view();
  check('calendar_repeats_should_show_every_instance: the toggle off draws a repeating task once',
    [chipIds(shown.html), shown.status], [['w', 'p'], '2 tasks with due dates in view.']);
  const off = chipIds((await openCalendar([plain])).html);
  await setRepeats(true);
  const on = chipIds(view().html);
  check('calendar_repeats_should_show_every_instance: a task that does not repeat shows once either way',
    [off, on], [['p'], ['p']]);
  await setRepeats(false);
};

const chipCells = (html, id) => {
  const cells = html.split('role="gridcell"').slice(1);
  const hits = cells.map((cell, i) => (cell.indexOf('data-task-id="' + id + '"') > -1 ? i : -1)).filter((i) => i > -1);
  return [cells.length, hits];
};
const stepMonths = (months) => {
  const button = months < 0 ? 'calendar-prev' : 'calendar-next';
  for (let i = 0; i < Math.abs(months); i++) element(button).listeners.click.forEach((fn) => fn());
  return flush().then(() => view().html);
};

const monthEndChecks = async () => {
  await changeFirstDay('0');
  await setRepeats(true);
  const { html } = await openCalendar([task('m', { due_at: '2026-07-31T12:00:00', due_repeat: schedule('monthly') })]);
  check('calendar_repeats_should_count_months_from_the_due_date: a monthly repeat due on the 31st sits on 31 October',
    chipCells(html, 'm'), [35, [3, 34]]);
  const leap = task('y', { due_at: '2024-02-29T12:00:00', due_repeat: schedule('yearly') });
  await openCalendar([leap]);
  check('calendar_repeats_should_count_months_from_the_due_date: a yearly repeat due on 29 February sits on 28 February in a common year',
    chipCells(await stepMonths(-20), 'y'), [35, [33]]);
  await openCalendar([leap]);
  check('calendar_repeats_should_count_months_from_the_due_date: a yearly repeat due on 29 February sits on 29 February in a leap year',
    chipCells(await stepMonths(16), 'y'), [35, [30]]);
  await setRepeats(false);
};

const scheduleChecks = async () => {
  await changeFirstDay('0');
  await setRepeats(true);
  const cells = async (due_repeat) => chipCells((await openCalendar([task('s', { due_repeat })])).html, 's');
  check('calendar_repeats_should_expand_a_schedule: a schedule expands by interval, three days apart',
    await cells(schedule('daily', { interval: 3 })), [35, [10, 13, 16, 19, 22, 25, 28, 31, 34]]);
  check('calendar_repeats_should_expand_a_schedule: a schedule expands by interval and weekday, in every second week',
    await cells(schedule('weekly', { interval: 2, weekdays: ['mon', 'thu'] })), [35, [10, 11, 22, 25]]);
  check('calendar_repeats_should_expand_a_schedule: a schedule stops at its end date',
    await cells(schedule('daily', { end_date: '2026-10-09' })), [35, [10, 11, 12]]);
  check('calendar_repeats_should_expand_a_schedule: text in place of a schedule expands nothing',
    await cells('every week'), [35, [10]]);
  await setRepeats(false);
};

const copiedChecks = async () => {
  await changeFirstDay('0');
  await setRepeats(true);
  const cells = async (extra) => chipCells((await openCalendar([task('s', extra)])).html, 's');
  const daily = schedule('daily', { end_date: '2026-10-12' });
  check('copied_occurrence_should_show_once: a daily repeat leaves out the instances up to the latest copy',
    await cells({ due_repeat: daily, repeat_last_at: '2026-10-09T12:00:00Z' }), [35, [10, 13, 14, 15]]);
  check('copied_occurrence_should_show_once: a repeat never copied keeps every instance',
    await cells({ due_repeat: daily, repeat_last_at: null }), [35, [10, 11, 12, 13, 14, 15]]);
  check('copied_occurrence_should_show_once: a weekday repeat leaves out the instances up to the latest copy',
    await cells({ due_repeat: schedule('weekly', { weekdays: ['mon', 'thu'] }), repeat_last_at: '2026-10-12T12:00:00Z' }),
    [35, [10, 18, 22, 25, 29, 32]]);
  await setRepeats(false);
};

const offsetChecks = async () => {
  await changeFirstDay('0');
  await setRepeats(true);
  const weekly = task('o', { due_at: '2026-10-12T23:30:00-05:00', due_repeat: schedule(REPEAT_KIND.WEEKLY, { weekdays: ['mon'] }) });
  check('calendar_repeat_should_place_instances_on_the_due_offset_day: a weekly Monday repeat due at 23:30 in -05:00 shows on Tuesdays in UTC',
    chipCells((await openCalendar([weekly])).html, 'o'), [35, [16, 23, 30]]);
  const monthly = task('n', { due_at: '2026-07-31T23:30:00-05:00', due_repeat: schedule(REPEAT_KIND.MONTHLY) });
  check('calendar_repeat_should_place_instances_on_the_due_offset_day: a monthly repeat due on the 31st holds each instance on its offset day',
    chipCells((await openCalendar([monthly])).html, 'n'), [35, [4]]);
  check('calendar_repeat_should_place_instances_on_the_due_offset_day: the 31 October and 30 November instances show on the next day in UTC',
    chipCells(await stepMonths(1), 'n'), [35, [0, 30]]);
  const ended = task('e', { due_at: '2026-10-12T23:30:00-05:00', due_repeat: schedule(REPEAT_KIND.WEEKLY, { weekdays: ['mon'], end_date: '2026-10-19' }) });
  check('calendar_repeat_should_place_instances_on_the_due_offset_day: an end date counts in the due offset',
    chipCells((await openCalendar([ended])).html, 'e'), [35, [16, 23]]);
  process.env.TZ = 'Etc/GMT+5';
  const east = task('x', { due_at: '2026-10-12T01:00:00+02:00', due_repeat: schedule(REPEAT_KIND.WEEKLY, { weekdays: ['mon'] }) });
  check('calendar_repeat_should_place_instances_on_the_due_offset_day: a viewer in -05:00 sees a Monday 01:00 +02:00 repeat on Sundays',
    chipCells((await openCalendar([east])).html, 'x'), [35, [14, 21, 28]]);
  process.env.TZ = 'UTC';
  await setRepeats(false);
};

const weekdayChecks = async () => {
  await changeFirstDay('0');
  const sunday = (await openCalendar([])).html;
  check('calendar_grid_should_start_on_the_chosen_weekday: the grid starts on Sunday when the week does',
    [headers(sunday)[0], sunday.split('cal-day"').length - 1 + sunday.split('cal-day cal-').length - 1], ['Sun', 35]);
  await changeFirstDay('1');
  const monday = view().html;
  check('calendar_grid_should_start_on_the_chosen_weekday: the grid starts on Monday when the week does',
    [headers(monday)[0], headers(monday)[6], monday.indexOf('>28<') < monday.indexOf('>29<')], ['Mon', 'Sun', true]);
  check('calendar_grid_should_start_on_the_chosen_weekday: the first week differs between the two starts',
    sunday === monday, false);
  await changeFirstDay('0');
};

const dayCells = (html) => {
  const cell = /<div class="(cal-day[^"]*)" role="gridcell"><div class="cal-daynum">(<span class="cal-today-label">Today<\/span>)?<span class="cal-daynum-text">([^<]*)<\/span>/g;
  return [...html.matchAll(cell)].map((m) => ({ classes: m[1].split(' ').slice(1), todayLabel: Boolean(m[2]), text: m[3] }));
};
const indexesWhere = (days, test) => days.flatMap((day, i) => (test(day) ? [i] : []));

const gridChecks = async () => {
  await changeFirstDay('0');
  const sunday = (await openCalendar([])).html;
  await changeFirstDay('1');
  const monday = view().html;
  const sundayDays = dayCells(sunday);
  const mondayDays = dayCells(monday);
  const ends = (days) => [days.length, days[0].text, days[days.length - 1].text];
  check('calendar_grid_should_span_whole_weeks: a Sunday start runs from 27 September to 31 October',
    [headers(sunday), ends(sundayDays)], [['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'], [35, '27', '31']]);
  check('calendar_grid_should_span_whole_weeks: a Monday start runs from 28 September to 1 November',
    [headers(monday), ends(mondayDays)], [['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'], [35, '28', 'November 1']]);
  const named = (days) => days.filter((day) => !/^\d+$/.test(day.text)).map((day) => day.text);
  check('calendar_day_should_name_the_month_on_the_first: only the first of a month names it',
    [named(sundayDays), named(mondayDays)], [['October 1'], ['October 1', 'November 1']]);
  check('calendar_day_should_name_the_month_on_the_first: other days show the day number',
    [sundayDays[17].text, mondayDays[16].text], ['14', '14']);
  const marks = (days) => [
    indexesWhere(days, (day) => day.classes.includes('cal-today')),
    indexesWhere(days, (day) => day.todayLabel),
    indexesWhere(days, (day) => day.classes.includes('cal-outside')),
  ];
  check('calendar_day_should_mark_today_and_outside_days: a Sunday start marks the 14th and the days of September',
    marks(sundayDays), [[17], [17], [0, 1, 2, 3]]);
  check('calendar_day_should_mark_today_and_outside_days: a Monday start marks the 14th and the days of September and November',
    marks(mondayDays), [[16], [16], [0, 1, 2, 34]]);
  await changeFirstDay('0');
};

const chipChecks = async () => {
  const { html } = await openCalendar([{ id: 't9', name: 'Pay', due_at: '2026-10-07T12:00:00', color_id: '', column_id: '' }]);
  check('calendar_chip_should_carry_its_task_id: a chip carries its task id and button role',
    [html.indexOf('data-task-id="t9"') > -1, html.indexOf('role="button"') > -1], [true, true]);
};

const chipRows = (html) => {
  const chip = /data-task-id="([^"]*)" style="background:([^;]*);[^>]*>.*?cal-chip-sub">([^<]*)</g;
  return [...html.matchAll(chip)].map((m) => ({ id: m[1], background: m[2], sub: m[3] }));
};
const optionTexts = (id) => element(id).added.map((option) => option.textContent);
const openBoards = async (data, ids) => {
  boardsData = data;
  CalendarPage.open('b1');
  await flush();
  ['calendar-user-filter', 'calendar-color-filter', 'calendar-swimlane-filter'].forEach((id) => { element(id).added = []; });
  element('calendar-boards-list').querySelectorAll = () => ids.map((value) => ({ checked: true, value }));
  element('calendar-boards-list').listeners.change.forEach((fn) => fn());
  await flush();
  boardsData = {};
  return view();
};

const moveChecks = async () => {
  const columns = [{ id: 'c-done', name: 'Done' }, { id: 'c-b', name: 'B' }, { id: 'c-backlog', name: 'Backlog' }];
  const { html } = await openCalendar([
    task('first', { column_id: 'c-done', history: [moved('Backlog', 'Done')] }),
    task('latest', { column_id: 'c-done', history: [moved('Backlog', 'Doing'), moved('Doing', 'Done')] }),
    task('holds-to', { column_id: 'c-done', history: [moved('Back to work', 'Done')] }),
    task('dropped', { column_id: 'c-b', history: [{ kind: 'moved', detail: 'Moved from A to B; dropped fields: {"x":" to y"}' }] }),
    task('never', { column_id: 'c-backlog', history: [{ kind: 'created', detail: 'Task created in Backlog' }] }),
  ], { columns });
  const subs = chipRows(html).map((row) => row.id + ': ' + row.sub);
  check('calendar_chip_should_show_the_column_move: a chip shows the column the task moved from and to',
    subs[0], 'first: Backlog → Done');
  check('calendar_chip_should_show_the_column_move: a chip uses the latest move', subs[1], 'latest: Doing → Done');
  check('calendar_chip_should_show_the_column_move: a chip keeps the from column when it holds " to "',
    subs[2], 'holds-to: Back to work → Done');
  check('calendar_chip_should_show_the_column_move: a chip ignores the dropped fields note', subs[3], 'dropped: A → B');
  check('calendar_chip_should_show_the_column_move: a chip is the column alone for a task that never moved',
    subs[4], 'never: Backlog');
  check('calendar_chip_should_show_the_column_move: every task has one chip', subs.length, 5);
};

const mergeChecks = async () => {
  const merged = await openBoards({
    b1: {
      board: { name: 'One' }, tasks: [task('a', { column_id: 'c1', color_id: 'k1', member_ids: ['u1'] })],
      columns: [{ id: 'c1', name: 'Todo' }], swimlanes: [], colors: [{ id: 'k1', value: '#111111', label: 'Ink' }],
      users: [{ id: 'u1', username: 'ann' }],
    },
    b2: {
      board: { name: 'Two' }, tasks: [task('b', { column_id: 'c2', swimlane_id: 's2', member_ids: ['u1', 'u2'] })],
      columns: [{ id: 'c2', name: 'Doing' }], swimlanes: [{ id: 's2', name: 'Side', archived: false }], colors: [],
      users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bob' }],
    },
  }, ['b1', 'b2']);
  check('calendar_boards_should_merge_into_one_grid: the grid holds each board\'s task, named for its board',
    chipRows(merged.html), [
      { id: 'a', background: '#111111', sub: 'One · Todo' },
      { id: 'b', background: '#e5e7eb', sub: 'Two · Doing' },
    ]);
  check('calendar_boards_should_merge_into_one_grid: the filters list the merged users, colors and lanes',
    [optionTexts('calendar-user-filter'), optionTexts('calendar-color-filter'), optionTexts('calendar-swimlane-filter')],
    [['ann', 'bob'], ['Ink'], ['Side']]);
  const lanes = [{ id: 'l1', archived: false }, { id: 'l2', archived: true }];
  check('calendar_boards_should_merge_into_one_grid: the grid leaves out cards in archived lanes',
    chipIds((await openCalendar([task('live', { swimlane_id: 'l1' }), task('frozen', { swimlane_id: 'l2' })], { swimlanes: lanes })).html),
    ['live']);
  check('calendar_boards_should_merge_into_one_grid: a card with no lane resolves to the main lane',
    chipIds((await openCalendar([task('live', { swimlane_id: 'l1' }), task('loose', { swimlane_id: null })],
      { board: { name: 'One', main_swimlane_id: 'l2' }, swimlanes: lanes })).html),
    ['live']);
  check('calendar_boards_should_merge_into_one_grid: the grid leaves epics out',
    chipIds((await openCalendar([task('plain'), task('umbrella', { kind: 'epic' })])).html), ['plain']);
};

const exportChecks = async () => {
  const requested = async (values) => {
    ['format', 'from', 'to', 'type'].forEach((key) => { element('calendar-export-' + key).value = values[key] || ''; });
    exportRequests.length = 0;
    element('calendar-export-run').listeners.click.forEach((fn) => fn());
    await flush();
    return exportRequests.slice();
  };
  await openBoards({}, ['b1', 'b2']);
  check('calendar_export_should_name_boards_format_and_range: the request names the boards, format, range and type',
    await requested({ format: 'csv', from: '2026-10-01', to: '2026-10-31', type: 'subtask' }),
    ['/api/calendar-export?boards=b1%2Cb2&format=csv&from=2026-10-01&to=2026-10-31&type=subtask']);
  await openCalendar([]);
  check('calendar_export_should_name_boards_format_and_range: the request defaults to Excel and all due dates',
    await requested({}), ['/api/calendar-export?boards=b1&format=xlsx&type=all']);
};

const feedChecks = async () => {
  await openCalendar([]);
  element('calendar-feed-toggle').listeners.click.forEach((fn) => fn({ stopPropagation() {} }));
  await flush();
  const row = element('calendar-feed-list').innerHTML;
  check('calendar_feed_row_should_show_label_url_and_delete: a feed row shows its label, URL and a delete button',
    [row.indexOf('Phone') > -1, row.indexOf('https://x.test/api/calendar-feed/t.ics') > -1,
      row.indexOf('data-feed-delete') > -1, row.indexOf('data-feed-id="f1"') > -1], [true, true, true, true]);
  const created = async (response) => {
    feedCreate = response;
    element('calendar-feed-label').value = 'Tablet';
    element('calendar-feed-generate').listeners.click.forEach((fn) => fn());
    await flush();
    return element('calendar-feed-status').textContent;
  };
  check('a refused feed request shows the body message',
    await created({ ok: false, status: 403, json: () => Promise.resolve({ message: 'Not yours.' }) }),
    'Could not create the feed: Not yours.');
  check('a refusal with no readable body shows the HTTP status',
    await created({ ok: false, status: 500, json: () => Promise.reject(new Error('bad json')) }),
    'Could not create the feed: HTTP 500');
  const target = { closest: (sel) => (sel === '[data-feed-id]' ? { getAttribute: () => 'f1' } : sel === '[data-feed-delete]' ? {} : null) };
  element('calendar-feed-list').listeners.click.forEach((fn) => fn({ target }));
  await flush();
  check('a refused feed delete shows the server message in the dialog',
    element('calendar-feed-status').textContent, 'Could not delete the feed: Not yours.');
};

settingsSaves.length = 0;
filterChecks().then(repeatChecks).then(monthEndChecks).then(scheduleChecks).then(copiedChecks).then(offsetChecks).then(weekdayChecks).then(gridChecks).then(chipChecks).then(moveChecks).then(mergeChecks).then(exportChecks).then(feedChecks).then(() => {
  settingsSaves.length = 0;
  return openCalendar([]);
}).then(() => {
  element('calendar-grid').innerHTML = 'stale grid';
  saveStatus = 500;
  return changeFirstDay('1');
}).then(() => {
  check('a failed save reverts the select', element('calendar-first-day').value, '0');
  check('a failed save says the setting could not be saved',
    [element('toast').hidden, element('toast').textContent], [false, 'Could not save the setting.']);
  check('a failed save re-renders the grid after the revert', headers(element('calendar-grid').innerHTML)[0], 'Sun');
  saveStatus = 200;
  element('toast').hidden = true;
  element('toast').textContent = '';
  return changeFirstDay('1');
}).then(() => {
  check('a successful save keeps the new first day',
    [element('calendar-first-day').value, headers(element('calendar-grid').innerHTML)[0]], ['1', 'Mon']);
  check('a successful save shows no toast', [element('toast').hidden, element('toast').textContent], [true, '']);
  check('each save sends the week start', settingsSaves, [{ week_start: 'monday' }, { week_start: 'monday' }]);
  finish();
});

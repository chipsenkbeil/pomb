const fs = require('fs');
const { check, finish } = require('./support/check.js');

const src = fs.readFileSync(process.argv[2], 'utf8');
const block = (start) => {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  const to = src.indexOf('\n  })();', from) + '\n  })();'.length;
  return src.slice(from, to);
};

const ids = ['rb-group', 'rb-period', 'rb-from', 'rb-to', 'rb-user', 'rb-color', 'rb-label', 'rb-swimlane', 'rb-custom'];
const elements = {};
const listeners = {};
ids.forEach((id) => {
  elements[id] = {
    value: '',
    hidden: false,
    addEventListener: (type, fn) => { listeners[id] = fn; },
    options: [],
    appendChild: (option) => { elements[id].options.push(option.value); },
  };
});
['ex-color', 'ex-label', 'mc-color', 'mc-label', 'mc-count-color', 'mc-count-label'].forEach((id) => {
  elements[id] = { options: [], appendChild: (option) => { elements[id].options.push(option.value); } };
});
const mixedData = {
  tasks: [
    { id: 'w', labels: ['work'] },
    { id: 'e', kind: 'epic', labels: ['only-epic', 'work'] },
    { id: 'n', kind: 'task', labels: ['plain'] },
  ],
  users: [],
  colors: [],
};
elements['rb-group'].value = 'color';
elements['rb-period'].value = '7';
elements['rb-group'].querySelector = () => null;
elements['rb-swimlane'].value = 'lane-1';
const document = {
  getElementById: (id) => elements[id],
  createElement: () => ({}),
};

const escapeHtml = (s) => String(s);
const { ReportLanes, isoDate } = require('../../static/pure.js');

const timers = [];
const setTimeout = (fn) => { timers.push(fn); return timers.length; };
const clearTimeout = (handle) => { timers[handle - 1] = null; };
const fire = () => { const fn = timers.filter(Boolean).pop(); timers.fill(null); fn(); };
const flush = () => new Promise((resolve) => { global.setImmediate(resolve); });

const calls = [];
let reply = null;
const apiJson = (url, method, body, extra, signal) => {
  calls.push({ url, signal });
  if (url.endsWith('/export-data')) {
    return Promise.resolve({ ok: true, json: () => Promise.resolve(mixedData) });
  }
  return reply(signal);
};
const refusalMessage = (res) => res.text().then((text) => JSON.parse(text).message);

eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportBreakdown = (function () {'));

const seen = { render: [], invalid: [], error: [] };
const handlers = {
  render: (table) => seen.render.push(table),
  invalid: (message) => seen.invalid.push(message),
  error: (err) => seen.error.push(err),
};

const run = async () => {
  reply = () => Promise.resolve({ ok: true, json: () => Promise.resolve({ rows: [] }) });
  ReportBreakdown.mount('b 1', 'task-count', handlers);
  await flush();
  const first = calls[1];
  const params = new URLSearchParams(first.url.split('?')[1]);
  check('the url names the board and the report', first.url.split('?')[0], '/api/boards/b%201/reports/task-count');
  check('the url carries the zone and the group', [params.get('group'), params.get('period'), params.get('tz').length > 0], ['color', '7', true]);
  check('the url carries the swimlane', params.get('swimlane'), 'lane-1');
  check('the first load renders the server table', seen.render, [{ rows: [] }]);
  check('report_breakdown_should_leave_epics_out: the breakdown label list holds no label only an epic holds',
    elements['rb-label'].options, ['plain', 'work']);

  const mixedTasks = ReportFilter.workTasks(mixedData);
  ReportBreakdown.fillFilters(mixedData, 'mc-', mixedTasks);
  ReportBreakdown.fillFilters(mixedData, 'mc-count-', mixedTasks);
  check('report_breakdown_should_leave_epics_out: the Monte Carlo label lists hold no label only an epic holds',
    [elements['mc-label'].options, elements['mc-count-label'].options], [['plain', 'work'], ['plain', 'work']]);

  ReportBreakdown.fillFilters(mixedData, 'ex-', mixedData.tasks);
  check('export_page_should_keep_epic_labels: the Export label list keeps a label only an epic holds',
    elements['ex-label'].options, ['only-epic', 'plain', 'work']);

  listeners['rb-group']();
  listeners['rb-group']();
  check('two quick changes leave one pending load', timers.filter(Boolean).length, 1);
  fire();
  await flush();
  check('the debounced load runs once', calls.length, 3);

  let rejectStale = null;
  reply = (signal) => new Promise((_, reject) => {
    rejectStale = () => reject(Object.assign(new Error('aborted'), { signal }));
  });
  listeners['rb-label']();
  fire();
  const stale = calls[calls.length - 1].signal;
  reply = () => Promise.resolve({ ok: true, json: () => Promise.resolve({ rows: ['fresh'] }) });
  listeners['rb-label']();
  fire();
  check('a new load aborts the stale request', stale.aborted, true);
  rejectStale();
  await flush();
  check('an aborted request calls neither render nor error', [seen.render.length, seen.error.length], [3, 0]);

  reply = () => Promise.resolve({
    ok: false,
    text: () => Promise.resolve(JSON.stringify({ message: 'tz must be an IANA time zone' })),
  });
  listeners['rb-group']();
  fire();
  await flush();
  check('a 400 reaches invalid with its message', seen.invalid, ['tz must be an IANA time zone']);

  const realFormat = Intl.DateTimeFormat;
  const tzSent = async (zone) => {
    Intl.DateTimeFormat = () => ({ resolvedOptions: () => ({ timeZone: zone }) });
    listeners['rb-group']();
    fire();
    await flush();
    return new URLSearchParams(calls[calls.length - 1].url.split('?')[1]).get('tz');
  };
  const unknown = await tzSent('Etc/Unknown');
  const missing = await tzSent(undefined);
  const named = await tzSent('Europe/Paris');
  Intl.DateTimeFormat = realFormat;
  check('an unknown or missing browser zone sends no tz', [unknown, missing, named], ['', '', 'Europe/Paris']);
};

run().then(finish, (err) => {
  console.log('FAIL ' + err.stack);
  process.exit(1);
});

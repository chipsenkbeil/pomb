const { check, finish } = require('./support/check.js');
const shared = require('./support/slice.js');
const { reply, flush, createWorld, element, queryOf } = require('./support/report_page_driver.js');
const block = (start) => shared.block(start, '\n  })();');
const { ReportLanes, isoDate, escapeHtml } = require('../../static/pure.js');

const filterIds = ['rb-group', 'rb-period', 'rb-from', 'rb-to', 'rb-user', 'rb-color', 'rb-label', 'rb-swimlane', 'rb-custom'];
const makeSelect = () => {
  const select = element();
  select.value = '';
  select.options = [];
  select.appendChild = (option) => { select.options.push(option.value); };
  return select;
};

const timers = [];
const setTimeout = (fn) => { timers.push(fn); return timers.length; };
const clearTimeout = (handle) => { timers[handle - 1] = null; };
const fire = () => { const fn = timers.filter(Boolean).pop(); timers.fill(null); fn(); };

eval(shared.block('  function refusalMessage(', '\n  }\n'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportBreakdown = (function () {'));
const pageSource = block('  var TaskCountPage = (function () {');

const board = {
  tasks: [{ id: 'a', labels: ['bug'] }, { id: 'e', kind: 'epic', labels: ['only-epic'] }],
  users: [{ id: 'u1', username: 'ann' }],
  colors: [{ id: 'c1', value: '#f00', label: 'Red' }],
};
const totalTable = {
  group: 'total', matched: 5,
  columns: [{ name: 'To do' }, { name: 'Done' }],
  rows: [{ label: 'All tasks', value: '', sums: [3, 2] }],
};

let world = null;
const boot = () => {
  world = createWorld({ data: board });
  world.report = reply(200, totalTable);
  filterIds.forEach((id) => { world.elements[id] = makeSelect(); });
  world.elements['rb-group'].value = 'total';
  world.elements['rb-period'].value = '7';
  world.install();
  eval(pageSource);
  return TaskCountPage;
};

const cellsOf = (html) => Array.from(html.matchAll(/<(?:td|th)[^>]*>(?:<span[^>]*><\/span> )?([^<]*)<\/(?:td|th)>/g), (m) => m[1]);
const table = () => world.element('taskcount-table').innerHTML;
const status = () => world.element('taskcount-status').textContent;
const control = (id) => world.elements[id];

const run = async () => {
  const page = boot();
  page.init('b 1');
  await flush();
  check('the page loads the board data then the report', world.requests.map((u) => u.split('?')[0]),
    ['/api/boards/b%201/export-data', '/api/boards/b%201/reports/task-count']);
  check('the table shows the group, the column names and the counts', cellsOf(table()),
    ['To do', 'Done', 'All tasks', '3', '2']);
  check('the status counts the matched tasks', status(), '5 tasks.');

  page.init('b 1');
  await flush();
  check('a second init loads nothing more', world.requests.length, 2);

  check('the label list holds no label only an epic holds', control('rb-label').options, ['bug']);

  world.report = reply(200, { group: 'total', matched: 1, columns: [{ name: 'To do' }], rows: [{ label: 'All tasks', value: '', sums: [1] }] });
  control('rb-label').value = 'bug';
  control('rb-label').fire('change');
  check('a changed filter waits before it loads', world.requests.length, 2);
  fire();
  await flush();
  check('the changed filter reloads with its value', queryOf(world.requests[2]).label, 'bug');
  check('one task reads in the singular', status(), '1 task.');
  check('the table shows the new count', cellsOf(table()), ['To do', 'All tasks', '1']);

  world.report = reply(200, {
    group: 'color', matched: 4, columns: [{ name: 'To do' }],
    rows: [{ label: 'Red', value: '#f00', sums: [3] }, { label: 'No color', value: '', sums: [1] }],
  });
  control('rb-group').value = 'color';
  control('rb-group').fire('change');
  fire();
  await flush();
  check('the group is sent to the server', queryOf(world.requests[3]).group, 'color');
  check('a color row shows its swatch', table().includes('style="background:#f00"'), true);
  check('a row with no color shows a dashed swatch', table().includes('border:1px dashed'), true);
  check('the color table names its rows', cellsOf(table()), ['To do', 'Red', '3', 'No color', '1']);

  world.report = reply(200, { group: 'total', matched: 0, columns: [], rows: [] });
  control('rb-group').fire('change');
  fire();
  await flush();
  check('no rows says no task matches', table(), '<p class="settings-hint">No tasks match.</p>');
  check('no task reads as zero tasks', status(), '0 tasks.');

  world.report = reply(400, { message: 'Pick a valid period.' });
  control('rb-period').fire('change');
  fire();
  await flush();
  check('a refused filter shows the server message', status(), 'Pick a valid period.');

  world.report = () => Promise.reject(new Error('offline'));
  control('rb-period').fire('change');
  fire();
  await flush();
  check('a failed report request is named in the status', status(), 'Could not load task data: offline');

  const failing = boot();
  world.exportData = reply(500);
  failing.init('b1');
  await flush();
  check('a failed board data request is named in the status', status(), 'Could not load task data: HTTP 500');
  check('a failed board data request loads no report', world.requests.length, 1);
};

run().then(finish, (err) => {
  console.log('FAIL ' + err.stack);
  process.exit(1);
});

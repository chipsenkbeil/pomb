// The Swimlane control of the shared report filter and the parameter it sends. The lane rule itself
// is checked by the Rust report tests. Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/report_swimlane_filter.js static/app.js
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const { reply, flush, createWorld, controlIds } = require('./support/report_page_driver.js');
const { block } = prelude.extractors(src);
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use(prelude.accountPrefs(1));

eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
eval(block('  var ReportTools = (function () {'));

const { check, finish } = require('./support/check.js');

const lane = (id, name, archived) => ({ id, name, archived: Boolean(archived) });
const columns = [{ id: 'todo', name: 'To do', is_done: false }, { id: 'done', name: 'Done', is_done: true }];
const twoLanes = { columns, users: [], colors: [], tasks: [], swimlanes: [lane('m', 'Main'), lane('s', 'Second')] };
const oneLane = { columns, users: [], colors: [], tasks: [], swimlanes: [lane('m', 'Main'), lane('o', 'Old', true)] };

const openThroughput = async (data) => {
  const world = createWorld({ data });
  world.report = reply(200, {
    value_type: 'count', group: 'week', matched: 1, board_tasks: 1, starts: ['2026-10-05'], values: [1],
  });
  world.install();
  eval(block('  var ThroughputPage = (function () {'));
  ThroughputPage.init('b1');
  await flush();
  return world;
};

const main = async () => {
  check('two lanes list Show all then each lane', ReportFilter.swimlaneControl(twoLanes),
    [{
      id: 'swimlane',
      label: 'Swimlane',
      value: '',
      options: [
        { value: '', text: 'Show all' },
        { value: 'm', text: 'Main' },
        { value: 's', text: 'Second' },
      ],
    }]);
  check('one non-archived lane lists no control', ReportFilter.swimlaneControl(oneLane), []);
  check('the shared panel ends with the swimlane control',
    ReportFilter.taskControls(twoLanes).map((c) => c.id), ['user', 'color', 'labels', 'labelMode', 'swimlane']);
  check('the shared panel has no swimlane control for one lane',
    ReportFilter.taskControls(oneLane).map((c) => c.id), ['user', 'color', 'labels', 'labelMode']);

  const world = await openThroughput(twoLanes);
  const panel = world.filter();
  const ids = controlIds(panel.innerHTML);
  check('throughput lists the control right after color', ids.indexOf('swimlane') - ids.indexOf('color'), 1);
  check('the throughput panel offers Show all then each lane', panel.select('swimlane').texts,
    ['Show all', 'Main', 'Second']);
  check('no value sends no swimlane', 'swimlane' in world.queries()[0], false);
  panel.pick('swimlane', 's');
  await panel.reload();
  check('a chosen lane goes out as swimlane', world.lastQuery().swimlane, 's');
  panel.pick('swimlane', '');
  await panel.reload();
  check('Show all sends no swimlane', 'swimlane' in world.lastQuery(), false);

  const single = (await openThroughput(oneLane)).filter();
  check('throughput lists no control for one lane', controlIds(single.innerHTML).includes('swimlane'), false);
};

main().then(finish, (err) => {
  console.log('FAIL ' + err.stack);
  process.exit(1);
});

// The Swimlane control of the shared report filter and the parameter it sends. The lane rule itself
// is checked by the Rust report tests. Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/report_swimlane_filter.js static/app.js
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const prelude = require('./support/report_prelude.js');
const { block } = prelude.extractors(src);
const page = {};
const document = {
  getElementById: (id) => {
    if (!page[id]) page[id] = { innerHTML: '', textContent: '', addEventListener: () => {} };
    return page[id];
  },
};
const { LocalTime, ReportChart, ReportLanes, ReportRange, ReportValue, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use(prelude.accountPrefs(1));
eval(block('  var ReportBreakdown = (function () {'));
eval(block('  var ReportFilter = (function () {'));
eval(block('  var ReportFetch = (function () {'));
eval(block('  var ThroughputPage = (function () {'));

const { check, finish } = require('./support/check.js');

const lane = (id, name, archived) => ({ id, name, archived: Boolean(archived) });
const columns = [{ id: 'todo', name: 'To do', is_done: false }, { id: 'done', name: 'Done', is_done: true }];
const twoLanes = { columns, users: [], colors: [], tasks: [], swimlanes: [lane('m', 'Main'), lane('s', 'Second')] };
const oneLane = { columns, users: [], colors: [], tasks: [], swimlanes: [lane('m', 'Main'), lane('o', 'Old', true)] };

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
const throughputIds = ThroughputPage.controls(twoLanes, new Date(2026, 10, 15)).map((c) => c.id);
check('throughput lists the control right after color',
  throughputIds.indexOf('swimlane') - throughputIds.indexOf('color'), 1);
check('throughput lists no control for one lane',
  ThroughputPage.controls(oneLane, new Date(2026, 10, 15)).map((c) => c.id).includes('swimlane'), false);

check('a chosen lane goes out as swimlane', ReportFetch.filters({ swimlane: 's' }).swimlane, 's');
check('Show all sends no swimlane', 'swimlane' in ReportFetch.filters({ swimlane: '' }), false);
check('no value sends no swimlane', 'swimlane' in ReportFetch.filters({}), false);

finish();

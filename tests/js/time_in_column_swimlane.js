// The Swimlane control of the Time in column page and the parameter it sends. The lane rule itself
// is checked by the Rust report tests. Run with node against static/app.js; exits 1 on any failure:
//   node tests/js/time_in_column_swimlane.js static/app.js
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const { check, finish } = require('./support/check.js');
const { ReportLanes, escapeHtml } = require('../../static/pure.js');

const start = src.indexOf('  var TimeInColumnPage = (function () {');
const end = src.indexOf('\n  })();', start) + '\n  })();'.length;
if (start < 0 || end < start) throw new Error('TimeInColumnPage not found');

const filterStart = src.indexOf('  var ReportFilter = (function () {');
const filterEnd = src.indexOf('\n  })();', filterStart) + '\n  })();'.length;
if (filterStart < 0 || filterEnd < filterStart) throw new Error('ReportFilter not found');
eval(src.slice(filterStart, filterEnd));

const lane = (id, name, archived) => ({ id, name, archived: Boolean(archived) });
const columns = [{ id: 'todo', name: 'To do' }];
const twoLanes = { columns, users: [], colors: [], tasks: [], swimlanes: [lane('m', 'Main'), lane('s', 'Second')] };
const oneLane = { columns, users: [], colors: [], tasks: [], swimlanes: [lane('m', 'Main'), lane('o', 'Old', true)] };

const flush = () => new Promise((resolve) => { global.setImmediate(resolve); });

const mount = async (data) => {
  const ids = ['tic-filters', 'tic-table', 'tic-status', 'tic-columns', 'tic-period', 'tic-user',
    'tic-color', 'tic-label', 'tic-swimlane', 'tic-format', 'tic-export-kind', 'tic-export-format', 'tic-export'];
  const elements = {};
  const listeners = {};
  ids.forEach((id) => {
    elements[id] = {
      value: '',
      hidden: false,
      options: [],
      textContent: '',
      innerHTML: '',
      parentNode: { hidden: true },
      addEventListener: (type, fn) => { if (type === 'change') listeners[id] = fn; },
      appendChild: (option) => { elements[id].options.push(option); },
    };
  });
  elements['tic-period'].value = 'all';
  elements['tic-format'].value = 'minutes';
  const urls = [];
  const document = {
    getElementById: (id) => elements[id],
    createElement: () => ({}),
  };
  const apiJson = (url) => {
    urls.push(url);
    const body = url.endsWith('/export-data') ? data : { columns, rows: [] };
    return Promise.resolve({ ok: true, json: () => Promise.resolve(body) });
  };
  const openModal = () => {};
  const ReportBreakdown = { zoneName: () => 'UTC' };
  const TimeInColumnPage = eval(src.slice(start, end).replace('var TimeInColumnPage =', 'const page =') + '; page');
  TimeInColumnPage.init('b');
  await flush();
  return { elements, listeners, urls };
};

const run = async () => {
  const many = await mount(twoLanes);
  const options = many.elements['tic-swimlane'].options.map((o) => [o.value, o.textContent]);
  check('two lanes unhide the label', many.elements['tic-swimlane'].parentNode.hidden, false);
  check('two lanes list each lane', options, [['m', 'Main'], ['s', 'Second']]);
  check('the first load sends no swimlane', many.urls[1].includes('swimlane'), false);
  many.elements['tic-swimlane'].value = 's';
  many.listeners['tic-swimlane']();
  await flush();
  check('choosing a lane sends it and reloads',
    new URLSearchParams(many.urls[2].split('?')[1]).get('swimlane'), 's');

  const single = await mount(oneLane);
  check('one non-archived lane leaves the label hidden', single.elements['tic-swimlane'].parentNode.hidden, true);
  check('one non-archived lane lists no lane', single.elements['tic-swimlane'].options.length, 0);

  const withEpic = Object.assign({}, oneLane, {
    tasks: [{ id: 'w', labels: ['work'] }, { id: 'e', kind: 'epic', labels: ['only-epic', 'work'] }],
  });
  const labelled = await mount(withEpic);
  check('report_breakdown_should_leave_epics_out: the Time in column label list holds no label only an epic holds',
    labelled.elements['tic-label'].options.map((o) => o.value), ['work']);
};

run().then(finish);

const { ReportLanes } = require('../../static/pure.js');

const { check, finish } = require('./support/check.js');

const main = { id: 'l1', name: 'Main', archived: false };
const second = { id: 'l2', name: 'Second', archived: false };
const old = { id: 'l3', name: 'Old', archived: true };

check('two lanes list Show all then each lane in order',
  ReportLanes.options({ swimlanes: [main, second] }),
  [{ value: '', text: 'Show all' }, { value: 'l1', text: 'Main' }, { value: 'l2', text: 'Second' }]);
check('one lane lists nothing', ReportLanes.options({ swimlanes: [main] }), []);
check('an archived lane is left out', ReportLanes.options({ swimlanes: [main, old, second] }),
  [{ value: '', text: 'Show all' }, { value: 'l1', text: 'Main' }, { value: 'l2', text: 'Second' }]);
check('one lane beside an archived one lists nothing', ReportLanes.options({ swimlanes: [main, old] }), []);
check('no swimlanes lists nothing', ReportLanes.options({}), []);

finish();

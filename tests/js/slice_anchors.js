const path = require('path');
const { spawnSync } = require('child_process');
const { check, finish } = require('./support/check.js');

const slicePath = path.join(__dirname, 'support', 'slice.js');
const absent = '@@absent@@';
const present = 'Pomb frontend glue';

const run = (from, to) => {
  const code = 'require(' + JSON.stringify(slicePath) + ').slice(' + JSON.stringify(from) + ', ' + JSON.stringify(to) + ');';
  return spawnSync(process.execPath, ['-e', code, 'unused', process.argv[2]], { encoding: 'utf8' });
};

const missingEnd = run(present, absent);
check('slice_should_name_the_missing_end_anchor: a missing end anchor exits 1', missingEnd.status, 1);
check('slice_should_name_the_missing_end_anchor: the output names the end anchor',
  [missingEnd.stdout.includes('end anchor'), missingEnd.stdout.includes(absent)], [true, true]);
check('slice_should_name_the_missing_end_anchor: the output leaves out the start anchor',
  missingEnd.stdout.includes(present), false);

const missingStart = run(absent, present);
check('slice_should_name_the_missing_start_anchor: a missing start anchor exits 1', missingStart.status, 1);
check('slice_should_name_the_missing_start_anchor: the output names the start anchor',
  [missingStart.stdout.includes('start anchor'), missingStart.stdout.includes(absent)], [true, true]);

finish();

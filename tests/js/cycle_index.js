const { check, finish } = require('./support/check.js');
const { slice } = require('./support/slice.js');

const cycleIndex = eval('(() => {' + slice('  const cycleIndex', '\n\n') + '\nreturn cycleIndex; })()');

check('cycle_index_wraps_forward', [cycleIndex(0, 1, 3), cycleIndex(1, 1, 3), cycleIndex(2, 1, 3)], [1, 2, 0]);
check('cycle_index_wraps_back', [cycleIndex(2, -1, 3), cycleIndex(1, -1, 3), cycleIndex(0, -1, 3)], [1, 0, 2]);
check('cycle_index_steps_by_the_given_step', [cycleIndex(0, 2, 5), cycleIndex(4, 2, 5)], [2, 1]);
check('cycle_index_keeps_a_single_item', [cycleIndex(0, 1, 1), cycleIndex(0, -1, 1)], [0, 0]);

finish();

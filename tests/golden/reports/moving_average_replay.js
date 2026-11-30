// Frozen: its output is moving_average_golden.json, and it only runs against the browser math the server replaced
var fs = require('fs');
var src = fs.readFileSync(process.argv[2], 'utf8');
var from = src.indexOf('    function movingAverage(vals) {');
if (from < 0) throw new Error('movingAverage not found');
var end = src.indexOf('\n    }\n', from) + '\n    }\n'.length;
eval(src.slice(from, end));

var inputs = [
  [],
  [5],
  [1, 2],
  [1, 2, 4],
  [0, 0, 10, 0, 0],
  [0.1, 0.2, 0.30000000000000004, 0.7, 1.1, 0.3],
  [14.708333333333334, 0, 0, 0, 0, 10, 0, 0, 0, 1.7083326099537037, 30.70832175925926, 4.052080439814815],
  [0, 0, 0, 0, 10, 0, 0, 0, 4.000002893518518, 2.4722222222222223, 16.208327546296296, 6.916662808641976],
];
console.log('GOLDEN-BEGIN');
console.log('[');
console.log(inputs.map(function (input) {
  return JSON.stringify({ input: input, expected: movingAverage(input) });
}).join(',\n'));
console.log(']');
console.log('GOLDEN-END');

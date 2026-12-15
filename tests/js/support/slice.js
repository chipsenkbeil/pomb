const src = require('fs').readFileSync(process.argv[2], 'utf8');

const slice = (from, to) => {
  const start = src.indexOf(from);
  if (start < 0) {
    console.log('FAIL start anchor not found: ' + from);
    process.exit(1);
  }
  const end = src.indexOf(to, start);
  if (end < 0) {
    console.log('FAIL end anchor not found: ' + to);
    process.exit(1);
  }
  return src.slice(start, end);
};

const block = (start, close = '\n  }\n') => {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  const to = src.indexOf(close, from);
  if (to < 0) throw new Error(close + ' not found');
  return src.slice(from, to + close.length);
};

module.exports = { slice, block };

const path = require('path');
const fs = require('fs');
const css = fs.readFileSync(path.join(path.dirname(process.argv[2]), 'style.css'), 'utf8');

const { check, finish } = require('./support/check.js');

const watchedRow = '.columnHeader--collapsed .columnHeader-titleRow:has(.columnHeader-watch)';
const body = (sel) => {
  const start = css.indexOf('\n' + sel + ' {');
  if (start < 0) return '';
  const end = css.indexOf('}', start);
  return css.slice(start, end);
};

const stack = body(watchedRow);
check('watched_strip_stacks has a rule', stack !== '', true);
check('watched_strip_stacks uses a column', /flex-direction:\s*column/.test(stack), true);
check('watched_strip_stacks centers', /align-items:\s*center/.test(stack), true);
check('watched_strip_stacks drops the strut', /content:\s*none/.test(body(watchedRow + '::before')), true);
const eye = body(watchedRow + ' .columnHeader-watch');
check('watched_strip_stacks sizes the eye at 10px', /(^|[\s;{])width:\s*10px/.test(eye) && /(^|[\s;{])height:\s*10px/.test(eye), true);
check('watched_strip_stacks drops the eye margin', /margin-left:\s*0(px)?\s*;/.test(eye), true);
check('watched_strip_stacks holds the 22.5px title line', /min-height:\s*22\.5px/.test(stack), true);
const count = body(watchedRow + ' .columnHeader-countBadge');
check('watched_strip_stacks keeps the count line at 12px', /(^|[\s;{])line-height:\s*12px/.test(count), true);

const plain = body('.columnHeader--collapsed .columnHeader-titleRow');
check('unwatched_strip_keeps the shared row rule', plain.includes('justify-content: center'), true);
check('unwatched_strip_keeps a row layout', /flex-direction/.test(plain), false);
const strut = body('.columnHeader--collapsed .columnHeader-titleRow::before');
check('unwatched_strip_keeps its strut', /content:\s*"\\200b"/.test(strut), true);
check('unwatched_strip_keeps the badge rule free of the stack', /line-height/.test(body('.columnHeader--collapsed .columnHeader-countBadge')), false);

finish();

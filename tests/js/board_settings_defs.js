const fs = require('fs');
const path = require('path');
const css = fs.readFileSync(path.join(path.dirname(process.argv[2]), 'style.css'), 'utf8');

const rule = (selector) => {
  const at = css.indexOf('\n' + selector + ' {');
  if (at < 0) return '';
  return css.slice(at, css.indexOf('}', at));
};

const { check, finish } = require('./support/check.js');
const expect = (name, ok) => check(name, ok, true);

expect('settings_defs_should_align_label_and_value_on_a_baseline', /align-items: baseline/.test(rule('.bshell-defs')));
expect('settings_defs_should_not_pad_the_numbering_table', /margin: 0;/.test(rule('.bshell-defs dd > .kf-table')));

finish();

const fs = require('fs');
const path = require('path');
const css = fs.readFileSync(path.join(path.dirname(process.argv[2]), 'style.css'), 'utf8');

const rule = (selector) => {
  const at = css.indexOf('\n' + selector + ' {');
  if (at < 0) return '';
  return css.slice(at, css.indexOf('}', at));
};

let failures = 0;
const expect = (name, ok) => {
  if (!ok) failures++;
  console.log((ok ? 'PASS ' : 'FAIL ') + name);
};

expect('settings_defs_should_align_label_and_value_on_a_baseline', /align-items: baseline/.test(rule('.bshell-defs')));
expect('settings_defs_should_not_pad_the_numbering_table', /margin: 0;/.test(rule('.bshell-defs dd > .kf-table')));

process.exit(failures ? 1 : 0);

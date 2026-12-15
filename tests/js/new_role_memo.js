const fs = require('fs');
const { check, finish } = require('./support/check.js');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf('const NewRoleMemo = ') + 'const NewRoleMemo = '.length;
const end = src.indexOf('\n  };\n', start) + '\n  }'.length;
if (start < 'const NewRoleMemo = '.length || end < start) throw new Error('NewRoleMemo not found');
const literal = src.slice(start, end);
const memoFor = (storage) =>
  new Function('sessionStorage', 'const NewRoleMemo = ' + literal + '; return NewRoleMemo;')(storage);

const blocked = {
  getItem() { throw new Error('blocked'); },
  setItem() { throw new Error('blocked'); },
  removeItem() { throw new Error('blocked'); },
};
const working = () => {
  const items = new Map();
  return {
    getItem: (key) => (items.has(key) ? items.get(key) : null),
    setItem: (key, value) => { items.set(key, String(value)); },
    removeItem: (key) => { items.delete(key); },
  };
};
const attempt = (fn) => {
  try {
    return { value: fn(), threw: false };
  } catch (e) {
    return { value: undefined, threw: true };
  }
};

const taken = attempt(() => memoFor(blocked).take());
check('new_role_memo_should: return no role when every storage call throws', taken.value, null);
check('new_role_memo_should: not throw when taking from blocked storage', taken.threw, false);
check('new_role_memo_should: not throw when keeping into blocked storage',
  attempt(() => memoFor(blocked).keep('r1')).threw, false);

const memo = memoFor(working());
memo.keep('r1');
check('new_role_memo_should: hand back the kept role once', memo.take(), 'r1');
check('new_role_memo_should: forget the role after it is taken', memo.take(), null);

finish();

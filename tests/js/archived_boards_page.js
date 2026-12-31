const src = require('fs').readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf("  pages['archived-boards']");
const end = src.indexOf("  pages['questions']", start);
if (start < 0 || end < start) throw new Error('archived boards code not found');

const { check, finish } = require('./support/check.js');

let reloads = 0;
global.location = { reload: () => { reloads++; } };
global.fetch = () => Promise.resolve({ ok: true });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const code = src.slice(start, end);

const run = (names) => {
  const rows = [];
  const buttons = [];
  const elements = {
    'archived-error': { hidden: true, textContent: '' },
    'archived-table': { hidden: false },
    'archived-empty': { hidden: true },
  };
  names.forEach((name) => {
    const row = {
      name,
      remove: () => { rows.splice(rows.indexOf(row), 1); },
    };
    rows.push(row);
    if (name === 'member') return;
    buttons.push({
      name,
      disabled: false,
      addEventListener: (type, fn) => { row.click = fn; },
      getAttribute: () => name,
      closest: () => row,
    });
  });
  const document = {
    getElementById: (id) => elements[id],
    querySelectorAll: () => buttons,
    querySelector: () => rows[0] || null,
  };
  const pages = {};
  eval(code);
  pages['archived-boards']();
  const unarchive = async (name) => {
    rows.find((row) => row.name === name).click();
    await settle();
  };
  return { rows, elements, unarchive };
};

(async () => {
  const two = run(['a', 'b']);
  await two.unarchive('a');
  check('an earlier unarchive removes only its row', two.rows.map((row) => row.name), ['b']);
  check('an earlier unarchive keeps the table', two.elements['archived-table'].hidden, false);
  check('an earlier unarchive keeps the empty line hidden', two.elements['archived-empty'].hidden, true);
  await two.unarchive('b');
  check('archived.page.should.show.the.empty.line hides the table', two.elements['archived-table'].hidden, true);
  check('archived.page.should.show.the.empty.line shows the line', two.elements['archived-empty'].hidden, false);
  check('archived.page.should.show.the.empty.line never reloads', reloads, 0);

  const joined = run(['a', 'member']);
  await joined.unarchive('a');
  check('a joined board row keeps the table after the last unarchive', joined.elements['archived-table'].hidden, false);
  check('a joined board row keeps the empty line hidden', joined.elements['archived-empty'].hidden, true);
  check('a joined board row leaves no reload', reloads, 0);
  finish();
})();

const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

let colMenuColumnId = null;
const makeItem = (label) => ({
  icon: { hidden: false },
  label: { textContent: label },
  querySelector: function (sel) { return sel === '.menu-item-label' ? this.label : this.icon; },
});
const items = { collapse: makeItem('Collapse'), watch: makeItem('Watch') };
const menu = {
  querySelector: (sel) => {
    const named = /"(.*)"/.exec(sel);
    return named ? items[named[1]] : null;
  },
};
const document = { getElementById: () => menu };
const placeMenu = () => {};
eval('function openColumnMenu(th, e) {' + slice("colMenuColumnId = th.dataset.columnId;", "\n    });\n\n    document.getElementById('column-menu').addEventListener") + '}');

const { check, finish } = require('./support/check.js');
const open = (dataset) => openColumnMenu({ dataset: Object.assign({ columnId: 'c1' }, dataset) }, { clientX: 0, clientY: 0 });

open({ collapsed: '1', watched: '1' });
check('a collapsed column reads Expand in the label span', items.collapse.label.textContent, 'Expand');
check('a watched column reads Unwatch in the label span', items.watch.label.textContent, 'Unwatch');
check('the swap leaves the Collapse icon span alone', items.collapse.icon.hidden, false);
check('the swap leaves the Watch icon span alone', items.watch.icon.hidden, false);
check('the swap never sets text on the button itself', [items.collapse.textContent, items.watch.textContent], [undefined, undefined]);

open({ collapsed: '0', watched: '0' });
check('an open column reads Collapse again', items.collapse.label.textContent, 'Collapse');
check('an unwatched column reads Watch again', items.watch.label.textContent, 'Watch');

finish();

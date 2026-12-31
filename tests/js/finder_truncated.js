const { slice } = require('./support/slice.js');
const showSrc = slice('    show: function (hits, heading, truncated) {', '    row: function (hit, i) {');

const element = () => ({
  children: [],
  textContent: '',
  className: '',
  setAttribute: () => {},
  appendChild: function (child) { this.children.push(child); },
});
const document = { createElement: element };
const Finder = eval('({ STATUS_LABELS: { open: "Open" },\n' +
  showSrc.replace(/,\s*$/, '') + ',\n' +
  'row: function () { return element(); }, select: function () {} })');

const { check, finish } = require('./support/check.js');
const notes = (hits, truncated) => {
  const finder = Object.create(Finder);
  finder.list = element();
  finder.preview = element();
  finder.show(hits, null, truncated);
  return finder.list.children
    .filter((child) => child.className === 'finder-note')
    .map((child) => child.textContent);
};

check('finder_empty_page_says_no_matching_cards', notes([], false), ['No matching cards.']);
check('finder_empty_truncated_page_says_the_search_stopped',
  notes([], true), ['The search stopped before it read every card. Keep typing to narrow it.']);
check('finder_truncated_page_with_hits_says_more_cards_match',
  notes([{ status: 'open' }], true), ['More cards match. Keep typing to narrow the list.']);

finish();

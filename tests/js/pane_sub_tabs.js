const fs = require('fs');
const { check, finish } = require('./support/check.js');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const pull = (name) => {
  const head = `const ${name} = `;
  const start = src.indexOf(head) + head.length;
  const end = src.indexOf('\n  };\n', start) + '\n  }'.length;
  if (start < head.length || end < start) throw new Error(`${name} not found`);
  return eval('(' + src.slice(start, end) + ')');
};
const TabKeys = pull('TabKeys');
const PaneTabs = pull('PaneTabs');
const PaneHash = pull('PaneHash');

const suite = 'pane_sub_tabs_should_show_one_panel_at_a_time';

const ids = ['a', 'b', 'c'];
const tabs = ids.map((id, i) => ({
  dataset: { paneTab: id },
  attrs: { 'aria-selected': i === 0 ? 'true' : 'false' },
  tabIndex: i === 0 ? 0 : -1,
  setAttribute(name, value) { this.attrs[name] = value; },
}));
const panels = ids.map((id, i) => ({ dataset: { panePanel: id }, hidden: i !== 0 }));
const visible = () => panels.filter((panel) => !panel.hidden).map((panel) => panel.dataset.panePanel);
const selected = () => tabs.filter((tab) => tab.attrs['aria-selected'] === 'true').map((tab) => tab.dataset.paneTab);

check('the first panel is shown on load', visible(), ['a']);
PaneTabs.show(tabs, panels, 'b');
check('choosing a tab shows only that panel', visible(), ['b']);
check('choosing a tab selects only that tab', selected(), ['b']);
check('only the chosen tab is in the tab order', tabs.map((tab) => tab.tabIndex), [-1, 0, -1]);
PaneTabs.show(tabs, panels, TabKeys.step(ids, 'c', 'ArrowRight'));
check(`${suite}: ArrowRight wraps and shows only the first panel`, visible(), ['a']);
PaneTabs.show(tabs, panels, TabKeys.step(ids, 'a', 'ArrowLeft'));
check(`${suite}: ArrowLeft wraps and shows only the last panel`, visible(), ['c']);
PaneTabs.show(tabs, panels, TabKeys.step(ids, 'b', 'Home'));
check('Home shows the first panel', visible(), ['a']);
PaneTabs.show(tabs, panels, TabKeys.step(ids, 'a', 'End'));
check('End shows the last panel', visible(), ['c']);
check('the step helper ignores other keys', TabKeys.step(ids, 'a', 'Enter'), null);
const field = (id) => ({ closest: () => ({ dataset: { panePanel: id } }) });
check('an invalid field names its panel', PaneTabs.owner(field('b')), 'b');
check('a field outside the panels names none', PaneTabs.owner({ closest: () => null }), null);

const loopHead = "document.querySelectorAll('[data-pane-tabs]').forEach((group) => {";
const loopStart = src.indexOf(loopHead);
const loopEnd = src.indexOf("const rolesPane = document.getElementById('agent-roles');", loopStart);
if (loopStart < 0 || loopEnd < loopStart) throw new Error('pane tab loop not found');
const bindPaneTabs = new Function('document', 'location', 'PaneTabs', 'PaneHash', 'TabKeys', src.slice(loopStart, loopEnd));

const formIds = ['a', 'b'];
const formTabs = formIds.map((id, i) => ({
  dataset: { paneTab: id },
  attrs: { 'aria-selected': i === 0 ? 'true' : 'false' },
  tabIndex: i === 0 ? 0 : -1,
  setAttribute(name, value) { this.attrs[name] = value; },
  addEventListener() {},
}));
const formPanels = formIds.map((id, i) => ({ dataset: { panePanel: id }, hidden: i !== 0 }));
const formVisible = () => formPanels.filter((panel) => !panel.hidden).map((panel) => panel.dataset.panePanel);
const formSelected = () => formTabs.filter((tab) => tab.attrs['aria-selected'] === 'true').map((tab) => tab.dataset.paneTab);
const listeners = [];
const fakeForm = { addEventListener: (type, fn, capture) => listeners.push({ type, fn, capture }) };
const fakePane = { id: 'timer', querySelectorAll: () => formPanels };
const fakeGroup = {
  closest: (selector) => (selector === 'form' ? fakeForm : fakePane),
  querySelectorAll: () => formTabs,
};
bindPaneTabs({ querySelectorAll: () => [fakeGroup] }, { hash: '' }, PaneTabs, PaneHash, TabKeys);
const invalid = listeners.find((entry) => entry.type === 'invalid');
check('pane_invalid_should_listen_in_the_capture_phase', invalid && invalid.capture, true);
invalid.fn({ target: { closest: () => null } });
check('pane_invalid_should_ignore_a_field_outside_the_panels', [formVisible(), formSelected()], [['a'], ['a']]);
invalid.fn({ target: field('b') });
check('pane_invalid_should_show_the_panel_holding_the_invalid_field', [formVisible(), formSelected()], [['b'], ['b']]);

const hashSuite = 'pane_hash_should';
const hashTabs = ['schedule', 'last', 'kept'].map((id, i) => ({
  dataset: { paneTab: id },
  getAttribute: () => (i === 1 ? 'true' : 'false'),
}));
const hashIds = hashTabs.map((tab) => tab.dataset.paneTab);
check(`${hashSuite} name the selected sub-tab`, PaneHash.hashFor('backups', hashTabs), 'backups/last');
check(`${hashSuite} name only the pane when no sub-tab is selected`, PaneHash.hashFor('backups', []), 'backups');
check(`${hashSuite} read a known sub-tab from the hash`, PaneHash.sub('#backups/kept', 'backups', hashIds), 'kept');
check(`${hashSuite} read a known sub-tab from a hash with no leading sign`, PaneHash.sub('backups/last', 'backups', hashIds), 'last');
check(`${hashSuite} ignore an unknown sub-tab`, PaneHash.sub('#backups/nope', 'backups', hashIds), null);
check(`${hashSuite} ignore another pane's sub-tab`, PaneHash.sub('#timer/last', 'backups', hashIds), null);
check(`${hashSuite} ignore a bare pane hash`, PaneHash.sub('#backups', 'backups', hashIds), null);
check(`${hashSuite} ignore a hash with an extra segment`, PaneHash.sub('#backups/last/x', 'backups', hashIds), null);
check(`${hashSuite} ignore an empty hash`, PaneHash.sub('', 'backups', hashIds), null);

finish();

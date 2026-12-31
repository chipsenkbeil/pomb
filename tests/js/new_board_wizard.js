const src = require('fs').readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const helpersAt = src.indexOf('  const WIZARD_STEP = ');
const helpersEnd = src.indexOf('  function wireTokenCreatedDialog(', helpersAt);
const pageAt = src.indexOf('  const NAME_MAX_CHARS = ');
const pageEnd = src.indexOf("  pages['new-board-templates']", pageAt);
if (helpersAt < 0 || helpersEnd < helpersAt) throw new Error('wizard helpers not found');
if (pageAt < 0 || pageEnd < pageAt) throw new Error('new board code not found');

const { check, finish } = require('./support/check.js');

const elements = {};
const element = (id) => {
  if (!elements[id]) {
    elements[id] = {
      id,
      value: '',
      hidden: false,
      checked: false,
      textContent: '',
      children: [],
      focused: 0,
      options: [],
      addEventListener: (type, fn) => { elements[id][type] = fn; },
      appendChild: (child) => { elements[id].children.push(child); },
      focus: () => { elements[id].focused += 1; },
    };
  }
  return elements[id];
};
const panel = (step) => ({ hidden: false, getAttribute: () => step });
const mark = (step) => {
  const on = {};
  return {
    hidden: false,
    on,
    getAttribute: () => step,
    classList: { toggle: (name, force) => { on[name] = force; } },
  };
};
const stepNames = ['type', 'name', 'layout', 'columns'];
const panels = stepNames.map(panel);
const marks = stepNames.map(mark);
const layoutHandlers = [];
const layoutRadio = { addEventListener: (type, fn) => { layoutHandlers.push(fn); } };
let typePicked = 'board';
const preview = { cloneNode: () => ({ cloned: true }) };
let layoutCard = { closest: () => ({ querySelector: () => preview }) };
const document = {
  getElementById: (id) => element(id),
  querySelector: (selector) => {
    if (selector.includes('nb-type')) return { value: typePicked };
    return selector.includes('template_id') ? layoutCard : null;
  },
  querySelectorAll: (selector) => {
    if (selector === '[data-nb-step]') return panels;
    if (selector === '[data-nb-indicator]') return marks;
    if (selector === 'input[name="template_id"]') return [layoutRadio];
    return selector.includes('nb-type') ? [{ addEventListener: (type, fn) => { element('type')[type] = fn; } }] : [];
  },
};
const window = { location: { href: '' }, WipGuard: { run: (send) => send(false), withForce: (payload) => payload } };
const pages = {};
eval(src.slice(helpersAt, helpersEnd) + src.slice(pageAt, pageEnd));

const board = wizardSteps('board');
const dashboard = wizardSteps('dashboard');
check('board type has four steps', board, ['type', 'name', 'layout', 'columns']);
check('dashboard type has two steps', dashboard, ['type', 'name']);

check('next and back walk the steps, there and back', [wizardNext(board, 'type'), wizardBack(board, 'name')], ['name', 'type']);
check('next goes forward through the middle', wizardNext(board, 'layout'), 'columns');
check('next stops at the last board step', wizardNext(board, 'columns'), 'columns');
check('next stops at the last dashboard step', wizardNext(dashboard, 'name'), 'name');
check('back goes backward from the last step', wizardBack(board, 'columns'), 'layout');
check('back stops at the first step', wizardBack(board, 'type'), 'type');
check('a dashboard walks back to type', wizardBack(dashboard, 'name'), 'type');
check('next from a step the flow lacks restarts', wizardNext(dashboard, 'columns'), 'type');
check('back from a step the flow lacks restarts', wizardBack(dashboard, 'layout'), 'type');

pages['new-board']();

const shown = () => panels.filter((p) => !p.hidden).map((p) => p.getAttribute());
const click = (id) => elements[id].click();
const press = (key) => elements['nb-name'].keydown({ key });

check('the page opens on the type step', shown(), ['type']);
check('the first step has no Back', elements['nb-back'].hidden, true);
check('the first step has Next', elements['nb-next'].hidden, false);
check('the first step has no Create', elements['nb-create'].hidden, true);
check('the indicator marks the type step', marks.map((m) => m.on['nb-step-on']), [true, false, false, false]);

click('nb-next');
check('Next opens the name step', shown(), ['name']);
check('the name step has Back', elements['nb-back'].hidden, false);
check('the name step focuses the name field', elements['nb-name'].focused, 1);

elements['nb-name'].value = '   ';
click('nb-next');
check('Next refuses an empty name', elements['nb-error'].textContent, 'Board name is required.');
check('an empty name stays on the name step', shown(), ['name']);
check('the refusal shows the error', elements['nb-error'].hidden, false);
click('nb-back');
check('Back hides the refusal', elements['nb-error'].hidden, true);
click('nb-next');

elements['nb-name'].value = 'a'.repeat(101);
click('nb-next');
check('Next refuses an over-long name', elements['nb-error'].textContent, 'Board name must be 1-100 characters.');
check('an over-long name stays on the name step', shown(), ['name']);

elements['nb-name'].value = '\u{1F600}'.repeat(100);
press('Enter');
check('Enter on a board name presses Next', shown(), ['layout']);
check('a name of 100 characters passes', elements['nb-error'].hidden, true);
check('Enter on a board name creates nothing', window.location.href, '');

elements['nb-copy-radio'].checked = true;
layoutHandlers.forEach((handler) => handler());
check('picking a copy takes the name typed so far', elements['nb-copy-name'].value, '\u{1F600}'.repeat(100));
elements['nb-copy-board'].options = [{ textContent: 'Alpha' }, { textContent: 'Beta' }];
const pickCopy = (index) => {
  elements['nb-copy-board'].selectedIndex = index;
  elements['nb-copy-board'].change();
};
pickCopy(1);
check('picking another board to copy keeps the name typed on the name step',
  elements['nb-copy-name'].value, '\u{1F600}'.repeat(100));
elements['nb-copy-name'].value = 'My own';
pickCopy(0);
check('picking another board to copy keeps a name typed into the copy name',
  elements['nb-copy-name'].value, 'My own');
elements['nb-copy-name'].value = ' ';
pickCopy(1);
check('picking another board to copy fills a blank copy name from that board',
  elements['nb-copy-name'].value, 'Beta copy');
pickCopy(0);
check('picking another board to copy replaces a name the page filled',
  elements['nb-copy-name'].value, 'Alpha copy');
elements['nb-copy-name'].value = '  ';
click('nb-next');
check('Next refuses an empty copy name', elements['nb-error'].textContent, 'Name of copy is required.');
check('an empty copy name stays on the layout step', shown(), ['layout']);
elements['nb-copy-name'].value = 'Copy';
click('nb-next');
check('a copy name opens the columns step', shown(), ['columns']);
check('a copy says it keeps the columns', elements['nb-columns'].textContent,
  'The copy keeps the columns of the board you picked.');

elements['nb-copy-radio'].checked = false;
click('nb-back');
click('nb-next');
check('the columns step shows the picked layout columns', elements['nb-columns'].children, [{ cloned: true }]);
check('the last board step has no Next', elements['nb-next'].hidden, true);
check('the last board step has Create', elements['nb-create'].hidden, false);

layoutCard = null;
click('nb-back');
click('nb-next');
check('a layout with no columns says so', elements['nb-columns'].textContent, 'This layout starts with no columns.');

click('nb-back');
check('Back returns to the layout step', shown(), ['layout']);
check('Back from layout hides Create', elements['nb-create'].hidden, true);

typePicked = 'dashboard';
click('nb-back');
click('nb-back');
elements.type.change();
check('a dashboard hides the layout and columns markers', marks.map((m) => m.hidden), [false, false, true, true]);
click('nb-next');
check('a dashboard name step is its last', shown(), ['name']);
check('a dashboard name step shows Create', elements['nb-create'].hidden, false);
check('a dashboard name step has no Next', elements['nb-next'].hidden, true);
elements['nb-name'].value = '';
press('Enter');
check('Enter on a dashboard name presses Create', elements['nb-error'].textContent, 'Dashboard name is required.');

finish();

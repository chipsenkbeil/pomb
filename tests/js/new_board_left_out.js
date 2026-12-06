const src = require('fs').readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf('  const NAME_MAX_CHARS = ');
const end = src.indexOf("  pages['new-board-templates']", start);
if (start < 0 || end < start) throw new Error('new board code not found');

const { check, finish } = require('./support/check.js');

const elements = {};
const element = (id) => {
  if (!elements[id]) {
    elements[id] = {
      id,
      value: '',
      disabled: false,
      hidden: true,
      href: '',
      textContent: '',
      options: [],
      checked: false,
      addEventListener: (type, fn) => { elements[id][type] = fn; },
    };
  }
  return elements[id];
};
const document = {
  getElementById: (id) => (id === 'nb-copy-radio' ? null : element(id)),
  querySelector: () => null,
  querySelectorAll: () => [],
};
const window = {
  location: { href: '' },
  WipGuard: {
    run: (send) => send(false),
    withForce: (payload) => payload,
  },
};
const pages = {};
let reply = {};
global.fetch = () => Promise.resolve({ ok: true, json: () => Promise.resolve(reply) });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const helpersAt = src.indexOf('  const WIZARD_STEP = ');
const code = src.slice(helpersAt, src.indexOf('  function wireTokenCreatedDialog(', helpersAt)) + src.slice(start, end);
const copyLeftOutText = eval(`${code}; copyLeftOutText`);
eval(code);
pages['new-board']();

check('copy_left_out_text is empty when nothing was left out', copyLeftOutText(0), '');
check('copy_left_out_text is empty with no count', copyLeftOutText(undefined), '');
check('copy_left_out_text names one task', copyLeftOutText(1), '1 task was left out of the copy');
check('copy_left_out_text names the count', copyLeftOutText(5), '5 tasks were left out of the copy');

const create = async (body) => {
  reply = body;
  element('nb-name').value = 'Copy';
  elements['nb-create'].click();
  await settle();
};

(async () => {
  await create({ id: 'b 1', tasks_left_out: 5 });
  check('a copy that left tasks out stays on the page', window.location.href, '');
  check('a copy that left tasks out shows the notice', elements['nb-notice'].hidden, false);
  check('the notice words the count', elements['nb-notice-text'].textContent, '5 tasks were left out of the copy. ');
  check('the notice links to the new board', elements['nb-notice-link'].href, '/b/b%201');
  check('a second create is off after the notice', elements['nb-create'].disabled, true);

  elements['nb-notice'].hidden = true;
  elements['nb-create'].disabled = false;
  await create({ id: 'b 2', tasks_left_out: 0 });
  check('a copy that left nothing out redirects', window.location.href, '/b/b%202');
  check('a copy that left nothing out shows no notice', elements['nb-notice'].hidden, true);
  finish();
})();

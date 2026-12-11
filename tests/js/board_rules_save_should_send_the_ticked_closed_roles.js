const source = require('fs').readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = source.indexOf("  pages['board-settings-rules']");
const stop = source.indexOf("\n  pages['board-settings-labels']");
if (start < 0 || stop < start) throw new Error('column rules page not found');

const template = require('fs').readFileSync(process.argv[2].replace(/static\/app\.js$/, 'templates/board_settings.html'), 'utf8');
if (!template.includes('id="br-form"') || !template.includes('class="br-closed"')) {
  throw new Error('the rules form does not carry the closed switch');
}

const node = (props) => {
  const self = { dataset: {}, hidden: false, ...props };
  self.addEventListener = (type, handler) => { self.listeners = { ...self.listeners, [type]: handler }; };
  self.getAttribute = () => 'b1';
  self.querySelectorAll = () => [];
  self.querySelector = () => null;
  return self;
};
const role = (id, closed) => {
  const self = node({ dataset: { roleId: id } });
  const closedBox = node({ checked: closed });
  self.querySelector = (selector) => (selector === '.br-closed' ? closedBox : null);
  return self;
};

const sent = [];
const roles = [role('r1', true), role('r2', false), role('r3', true)];
const form = node({});
form.querySelectorAll = (selector) => (selector === '.br-role' ? roles : []);
form.requestSubmit = () => { form.listeners.submit({ preventDefault: () => {} }); };
const elements = {
  'br-form': form,
  'br-error': node({}),
  'br-saved': node({}),
  'br-locked': node({ value: 'lock' }),
  'br-standard': node({}),
};
const document = {
  getElementById: (id) => elements[id],
  querySelector: () => node({}),
};
const window = { location: { reload: () => {} } };
const fetch = (url, options) => {
  sent.push({ url, options });
  return new Promise(() => {});
};
const pages = {};
eval(source.slice(start, stop));
pages['board-settings-rules']();

let failures = 0;
const expect = (name, got, want) => {
  const ok = JSON.stringify(got) === JSON.stringify(want);
  if (!ok) failures++;
  console.log((ok ? 'PASS ' : 'FAIL ') + name + (ok ? '' : ': got ' + JSON.stringify(got) + ' want ' + JSON.stringify(want)));
};

form.listeners.submit({ preventDefault: () => {} });
expect('board_rules_save_should_send_the_ticked_closed_roles sends the ticked roles', JSON.parse(sent[0].options.body).closed_roles, ['r1', 'r3']);
elements['br-standard'].listeners.click();
expect('board_rules_save_should_send_the_ticked_closed_roles sends no closed roles on a restore', 'closed_roles' in JSON.parse(sent[1].options.body), false);

process.exit(failures ? 1 : 0);

const source = require('fs').readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = source.indexOf("  pages['board-settings-rules']");
const stop = source.indexOf("\n  pages['board-settings-labels']");
if (start < 0 || stop < start) throw new Error('column rules page not found');

const template = require('fs').readFileSync(process.argv[2].replace(/static\/app\.js$/, 'templates/board_settings.html'), 'utf8');
const fieldset = template.match(/<fieldset class="([^"]*)" data-column-id=/);
if (!fieldset) throw new Error('no column fieldset in the template');
const forbidden = template.match(/<input type="checkbox" class="(br-forbidden-field)"/);
if (!forbidden) throw new Error('no forbidden field checkbox in the template');

const node = (classes, data, props, children) => {
  const self = { classes, dataset: data || {}, children: children || [], listeners: {}, hidden: false };
  Object.keys(props || {}).forEach((key) => { self[key] = props[key]; });
  self.addEventListener = (type, handler) => { self.listeners[type] = handler; };
  self.getAttribute = (name) => (name === 'data-board-id' ? 'b1' : null);
  self.matches = (selector) => {
    const parts = selector.split(':');
    if (self.classes.split(' ').indexOf(parts[0].slice(1)) < 0) return false;
    return parts[1] !== 'checked' || self.checked === true;
  };
  self.querySelectorAll = (selector) => {
    let hits = [];
    self.children.forEach((child) => {
      if (child.matches(selector)) hits.push(child);
      hits = hits.concat(child.querySelectorAll(selector));
    });
    return hits;
  };
  self.querySelector = (selector) => self.querySelectorAll(selector)[0] || null;
  return self;
};
const checkbox = (cls, value, checked) => node(cls, {}, { value, checked });

const column = (id, required, forbiddenBoxes) => node(fieldset[1], { columnId: id }, {}, [
  node('br-sections', {}, { value: '' }),
  node('br-min', {}, { value: '' }),
  node('br-max', {}, { value: '' }),
  checkbox('br-outcomes-locked', 'on', false),
].concat(required, forbiddenBoxes));

const form = node('', {}, {}, [
  column('ready',
    [checkbox('br-field', 'due', true)],
    [checkbox(forbidden[1], 'action', true), checkbox(forbidden[1], 'due', false)]),
  column('backlog', [], [checkbox(forbidden[1], 'action', false)]),
]);
form.requestSubmit = () => {};

const elements = {
  'br-form': form,
  'br-error': node('', {}, {}),
  'br-saved': node('', {}, {}),
  'br-locked': node('', {}, { value: '' }),
  'br-standard': node('', {}, {}),
};
const sent = [];
const document = {
  getElementById: (id) => elements[id],
  querySelector: () => node('', {}, {}),
};
const window = { location: { reload: () => {} } };
const fetch = (url, options) => {
  sent.push({ url, options });
  return new Promise(() => {});
};
const pages = {};
eval(source.slice(start, stop));
pages['board-settings-rules']();

const { check, finish } = require('./support/check.js');

form.listeners.submit({ preventDefault: () => {} });
check('Save rules sends one request', sent.length, 1);
if (sent.length) {
  const body = JSON.parse(sent[0].options.body);
  check('Save rules sends the ticked forbidden fields of a column', body.columns.ready.forbidden_fields, ['action']);
  check('Save rules keeps the required fields apart from the forbidden ones', body.columns.ready.fields, ['due']);
  check('Save rules sends an empty list when none is ticked', body.columns.backlog.forbidden_fields, []);
}
finish();

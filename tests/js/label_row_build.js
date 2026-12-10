const { check, finish } = require('./support/check.js');
const source = require('fs').readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = source.indexOf("  pages['board-settings-labels']");
const stop = source.indexOf("\n  pages['board-settings-groups']");
if (start < 0 || stop < start) throw new Error('labels page not found');

const node = (classes, children) => {
  const self = { classes, children: children || [], dataset: {}, attrs: {}, listeners: {}, hidden: false, textContent: '', value: '', parent: null };
  self.children.forEach((child) => { child.parent = self; });
  self.has = (cls) => self.classes.split(' ').includes(cls);
  self.setAttribute = (name, value) => { self.attrs[name] = value; };
  self.getAttribute = (name) => self.attrs[name];
  self.addEventListener = (type, handler) => { self.listeners[type] = handler; };
  self.appendChild = (child) => { child.parent = self; self.children.push(child); };
  self.querySelectorAll = (selector) => {
    let found = [];
    self.children.forEach((child) => {
      if (child.has(selector.slice(1))) found.push(child);
      found = found.concat(child.querySelectorAll(selector));
    });
    return found;
  };
  self.querySelector = (selector) => self.querySelectorAll(selector)[0] || null;
  return self;
};
const templateRow = () => node('bl-row', [
  node('bl-name'),
  node('bl-cards'),
  node('', [node('bl-highlight', [node('bl-on'), node('bl-color')])]),
  node('', [node('bl-remove')]),
]);
const prepared = templateRow();
prepared.dataset.cards = '0';
prepared.querySelector('.bl-color').hidden = true;
prepared.cloneNode = () => {
  const copy = templateRow();
  copy.dataset.cards = prepared.dataset.cards;
  copy.querySelector('.bl-color').hidden = prepared.querySelector('.bl-color').hidden;
  return copy;
};

const section = node('', []);
section.attrs = { 'data-board-id': 'b1', 'data-palette': '#111111,#222222' };
const body = node('', []);
const addForm = node('', []);
const addName = node('', []);
addName.value = ' idea ';
const elements = {
  'bl-section': section,
  'bl-rows': body,
  'bl-error': node('', []),
  'bl-saved': node('', []),
  'bl-show-all': node('', []),
  'bl-row-template': { content: { querySelector: () => prepared } },
  'bl-add': addForm,
  'bl-add-name': addName,
};
const document = { getElementById: (id) => elements[id] };
const fetch = () => Promise.resolve({ ok: true });
const pages = {};
eval(source.slice(start, stop));
pages['board-settings-labels']();

addForm.listeners.submit({ preventDefault: () => {} });
const row = body.children[0];
check('label_row_build adds one row for the new label', body.children.length, 1);
check('label_row_build sets the label and the zero card count', [row.dataset.label, row.dataset.cards], ['idea', '0']);
check('label_row_build writes the name into the name cell', row.querySelector('.bl-name').textContent, 'idea');
check('label_row_build labels the highlight box', row.querySelector('.bl-on').attrs['aria-label'], 'Highlight idea');
check('label_row_build labels the colour input', row.querySelector('.bl-color').attrs['aria-label'], 'idea color');
check('label_row_build labels the remove button', row.querySelector('.bl-remove').attrs['aria-label'], 'Remove idea');
check('label_row_build takes the first palette colour and keeps the input hidden', [row.querySelector('.bl-color').value, row.querySelector('.bl-color').hidden], ['#111111', true]);

addName.value = 'second';
addForm.listeners.submit({ preventDefault: () => {} });
check('label_row_build takes the next palette colour for the next row', body.children[1].querySelector('.bl-color').value, '#222222');
finish();

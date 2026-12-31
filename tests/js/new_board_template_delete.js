const src = require('fs').readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf("  pages['new-board-templates']");
const end = src.indexOf('  var TokenForm = ', start);
if (start < 0 || end < start) throw new Error('new board templates code not found');

const { check, finish } = require('./support/check.js');

const code = src.slice(start, end);
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

let reloads = 0;
const window = { location: { reload: () => { reloads++; } } };
let deleteReply = () => Promise.resolve({ ok: true });
global.fetch = () => deleteReply();

const world = (spec) => {
  const state = { clicked: [], events: [] };
  const simple = {
    checked: false,
    dispatchEvent: (event) => { state.events.push(event.type); },
  };
  const elements = {
    'nb-error': { hidden: true, textContent: '' },
    'tpl-confirm-dialog': { hidden: true, addEventListener: () => {} },
    'tpl-confirm-ok': {
      focus: () => {},
      addEventListener: (type, fn) => { elements['tpl-confirm-ok'].click = fn; },
    },
    'nb-simple-radio': simple,
  };
  const buttons = [];
  const chips = [];
  const panels = [];
  const all = {
    getAttribute: () => '',
    classList: { contains: () => false },
    remove: () => {},
    click: () => { state.clicked.push('all'); },
  };
  chips.push(all);
  spec.forEach((panelSpec) => {
    const cards = [];
    const panel = {
      removed: false,
      getAttribute: () => panelSpec.label,
      querySelector: () => cards[0] || null,
      remove: () => { panel.removed = true; },
    };
    const chip = {
      removed: false,
      getAttribute: () => panelSpec.label,
      classList: { contains: (name) => name === 'nb-chip-on' && panelSpec.on },
      remove: () => { chip.removed = true; },
      click: () => { state.clicked.push(panelSpec.label); },
    };
    panelSpec.cards.forEach((cardSpec) => {
      const radio = { checked: Boolean(cardSpec.selected) };
      const card = {
        id: cardSpec.id,
        radio,
        querySelector: () => radio,
        closest: () => panel,
        remove: () => { cards.splice(cards.indexOf(card), 1); },
      };
      cards.push(card);
      if (!cardSpec.template) return;
      const button = {
        id: cardSpec.id,
        getAttribute: () => cardSpec.id,
        closest: () => card,
        addEventListener: (type, fn) => { button.click = fn; },
      };
      buttons.push(button);
    });
    panel.cards = cards;
    panels.push(panel);
    chips.push(chip);
  });
  const document = {
    getElementById: (id) => elements[id],
    querySelectorAll: (selector) => {
      if (selector === '[data-delete-template]') return buttons;
      if (selector === '[data-nb-chip]') return chips;
      return [];
    },
  };
  const pages = {};
  eval(code);
  pages['new-board-templates']();
  const remove = async (id) => {
    buttons.find((button) => button.id === id).click({ preventDefault: () => {}, stopImmediatePropagation: () => {} });
    state.dialogOpened = elements['tpl-confirm-dialog'].hidden === false;
    elements['tpl-confirm-ok'].click();
    state.dialogClosed = elements['tpl-confirm-dialog'].hidden === true;
    await settle();
  };
  return { state, elements, simple, panels, chips, remove };
};

const ids = (panel) => panel.cards.map((card) => card.id);

(async () => {
  let w = world([
    { label: 'General', on: false, cards: [{ id: 'simple', selected: false }, { id: 't1', template: true, selected: true }, { id: 't2', template: true }] },
  ]);
  w.elements['nb-error'].hidden = false;
  await w.remove('t1');
  check('template.delete.should.patch.in.place removes the card', ids(w.panels[0]), ['simple', 't2']);
  check('template.delete.should.patch.in.place never reloads', reloads, 0);
  check('template.delete.should.patch.in.place opened the dialog', w.state.dialogOpened, true);
  check('template.delete.should.patch.in.place closed the dialog', w.state.dialogClosed, true);
  check('a successful delete hides nb-error', w.elements['nb-error'].hidden, true);
  check('template.delete.should.select.the.simple.board checks the radio', w.simple.checked, true);
  check('template.delete.should.select.the.simple.board dispatches change', w.state.events, ['change']);
  check('a card that still has siblings keeps its panel', w.panels[0].removed, false);
  check('a card that still has siblings keeps its chip', w.chips[1].removed, false);

  w = world([
    { label: 'General', on: false, cards: [{ id: 'simple', selected: true }, { id: 't1', template: true }] },
  ]);
  await w.remove('t1');
  check('deleting an unselected card leaves the selection', w.simple.checked, false);
  check('deleting an unselected card dispatches no change', w.state.events, []);

  w = world([
    { label: 'General', on: false, cards: [{ id: 'simple' }] },
    { label: 'Yours', on: true, cards: [{ id: 't1', template: true }] },
  ]);
  await w.remove('t1');
  check('template.delete.should.hide.the.emptied.panel removes the panel', w.panels[1].removed, true);
  check('template.delete.should.hide.the.emptied.panel removes the chip', w.chips[2].removed, true);
  check('template.delete.should.hide.the.emptied.panel clicks All for an active chip', w.state.clicked, ['all']);
  check('an emptied panel leaves the other panel', w.panels[0].removed, false);

  w = world([
    { label: 'General', on: true, cards: [{ id: 'simple' }] },
    { label: 'Yours', on: false, cards: [{ id: 't1', template: true }] },
  ]);
  await w.remove('t1');
  check('template.delete.should.hide.the.emptied.panel removes the panel of an inactive chip', w.panels[1].removed, true);
  check('template.delete.should.hide.the.emptied.panel leaves All alone for an inactive chip', w.state.clicked, []);

  w = world([
    { label: 'Yours', on: true, cards: [{ id: 't1', template: true }, { id: 'copy' }] },
  ]);
  await w.remove('t1');
  check('the copy card keeps a panel', w.panels[0].removed, false);
  check('the copy card keeps its chip', w.chips[1].removed, false);

  for (const [name, reply] of [
    ['a refused delete', () => Promise.resolve({ ok: false })],
    ['a failed request', () => Promise.reject(new Error('down'))],
  ]) {
    deleteReply = reply;
    w = world([
      { label: 'Yours', on: true, cards: [{ id: 't1', template: true, selected: true }] },
    ]);
    await w.remove('t1');
    check(`template.delete.failure.should.keep.the.card after ${name}`, ids(w.panels[0]), ['t1']);
    check(`template.delete.failure.should.keep.the.card shows the error after ${name}`, w.elements['nb-error'].textContent, 'Could not delete the template.');
    check(`template.delete.failure.should.keep.the.card unhides nb-error after ${name}`, w.elements['nb-error'].hidden, false);
    check(`template.delete.failure.should.keep.the.card keeps the selection after ${name}`, w.simple.checked, false);
    check(`template.delete.failure.should.keep.the.card keeps the panel after ${name}`, w.panels[0].removed, false);
  }
  finish();
})();

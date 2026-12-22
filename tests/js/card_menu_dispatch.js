const { block } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const loaderSrc = 'let cardMenu = null;\n' + block(
  '  const loadCardMenu = ',
  "\n    .catch((err) => console.error('card menu failed to load', err));\n",
);
const routeSrc = block('    const routeCardMenu = ', '\n    };\n');

const build = (deps) => new Function(
  'deps',
  'const { importCardMenu, isSelected, selectedCards, openBulkMenu } = deps;\n' +
  'let epicHoverTried = true;\nlet hoveredAct = "x";\nlet cardMenuCard = null;\n' +
  loaderSrc + routeSrc +
  'return { load: loadCardMenu, route: routeCardMenu, state: () => ({ epicHoverTried, hoveredAct, cardMenuCard }) };',
)(deps);

const setup = (over = {}) => {
  const log = { opened: [], bulk: [], mounted: [] };
  const crate = {
    default: async () => {},
    mount: (bridge) => log.mounted.push(bridge),
    open_menu: (card, x, y) => log.opened.push({ card, x, y }),
  };
  const page = build({
    importCardMenu: async () => crate,
    isSelected: () => false,
    selectedCards: () => [],
    openBulkMenu: (x, y) => log.bulk.push({ x, y }),
    ...over,
  });
  return { page, log };
};

const flush = () => new Promise((resolve) => setImmediate(resolve));

const run = async () => {
  const card = { id: 'card-1' };
  const bridge = { marker: 'bridge' };

  let one = setup();
  await one.page.load(bridge);
  await flush();
  one.page.route(card, 10, 20);
  check('single_card: the card and its point go to the crate', one.log.opened, [{ card, x: 10, y: 20 }]);
  check('single_card: the bulk menu stays shut', one.log.bulk, []);
  check('single_card: the crate is mounted with the bridge', one.log.mounted, [bridge]);
  const state = one.page.state();
  check('single_card: the epic hover state resets', [state.epicHoverTried, state.hoveredAct, state.cardMenuCard], [false, null, card]);

  one = setup({ isSelected: () => true, selectedCards: () => [card, { id: 'card-2' }] });
  await one.page.load(bridge);
  await flush();
  one.page.route(card, 5, 6);
  check('multi_selection: the bulk menu opens at the point', one.log.bulk, [{ x: 5, y: 6 }]);
  check('multi_selection: the crate opens nothing', one.log.opened, []);

  one = setup({ isSelected: () => true, selectedCards: () => [card] });
  await one.page.load(bridge);
  await flush();
  one.page.route(card, 1, 2);
  check('one_selected: a selection of one goes to the crate', [one.log.opened.length, one.log.bulk.length], [1, 0]);

  const before = setup();
  let threw = null;
  try {
    before.page.route(card, 3, 4);
  } catch (err) {
    threw = String(err);
  }
  check('before_load: a right-click opens nothing and throws nothing', [threw, before.log.opened, before.log.bulk], [null, [], []]);
  check('before_load: the card is not remembered', before.page.state().cardMenuCard, null);

  one = setup({ isSelected: () => false, selectedCards: () => [card, { id: 'card-2' }] });
  await one.page.load(bridge);
  await flush();
  one.page.route(card, 9, 10);
  check('unselected_card: a card outside the selection goes to the crate', [one.log.opened.length, one.log.bulk.length], [1, 0]);

  const errors = [];
  const realError = console.error;
  const runFailing = async (over) => {
    errors.length = 0;
    console.error = (...args) => errors.push(args[0]);
    try {
      const failing = setup(over);
      await failing.page.load(bridge);
      await flush();
      let thrown = null;
      try {
        failing.page.route(card, 7, 8);
      } catch (err) {
        thrown = String(err);
      }
      return [thrown, failing.log.opened];
    } finally {
      console.error = realError;
    }
  };
  const failed = await runFailing({ importCardMenu: async () => { throw new Error('offline'); } });
  check('failed_import: the failure is logged once', errors, ['card menu failed to load']);
  check('failed_import: a right-click opens nothing and throws nothing', failed, [null, []]);

  const crate = { default: async () => { throw new Error('bad wasm'); }, mount: () => {}, open_menu: () => {} };
  const rejected = await runFailing({ importCardMenu: async () => crate });
  check('failed_init: the failure is logged once', errors, ['card menu failed to load']);
  check('failed_init: a right-click opens nothing and throws nothing', rejected, [null, []]);

  finish();
};

run();

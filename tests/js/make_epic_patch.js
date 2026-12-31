const { slice, block } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');
const { loadApiJson } = require('./support/api_json.js');

const settle = () => new Promise((resolve) => setImmediate(() => setImmediate(() => setImmediate(resolve))));

const response = (ok, body) => ({ ok, text: () => Promise.resolve(body), json: () => Promise.resolve(JSON.parse(body)) });

const patchSrc = [
  block('  function cardEstimateMinutes(card) {'),
  block('  function refreshBoardCard(taskId, onTotals, strict) {'),
  slice('  function formatColumnHours', '  const refreshGroupCounts'),
  block('  function syncWarningLine(th, warn, overdue) {'),
  slice('  const cardTotals', '  const fragmentPlacement'),
  slice('  const applyColumnTotals', '  // Applies what the closed modal edited'),
  block('  function linkError(message) {'),
  block('  function linkFailure(err, fallback) {'),
  block('  function epicRequest(path, method, body, verb) {'),
  block('  function subtaskProblem(sub, linking, err) {'),
  block('  function turnSubtaskIntoChild(epicId, sub) {'),
  block('  function makeEpicProblems(problems) {'),
  block('  function makeEpic(id, picked, finish) {'),
  block('  function startMakeEpic(id, name, finish) {'),
  block('  function makeCardEpic(task) {'),
].join('\n');

const makeCard = (spec) => ({
  dataset: { taskId: spec.id, estimateMinutes: String(spec.minutes), ...(spec.epic ? { kind: 'epic' } : {}) },
  closest: () => ({ dataset: { columnId: 'col1' } }),
  replaceWith(fresh) { world.card = fresh; },
});

let world = null;

const makeHeader = () => {
  const th = {
    dataset: { taskCount: '3', estimateMinutes: '90', overdueCount: '0' },
    count: { textContent: '' },
    badge: { textContent: '', dataset: {}, classList: { toggle: () => {} } },
    classList: { toggle: () => {} },
    line: null,
    querySelector: (selector) => {
      if (selector === '.columnHeader-count') return th.count;
      if (selector === '.columnHeader-countBadge') return th.badge;
      return null;
    },
    appendChild: (el) => { th.line = el; },
  };
  return th;
};

const load = (options) => {
  world = {
    card: makeCard({ id: 'c1', minutes: 30 }),
    header: makeHeader(),
    calls: [],
    toasts: [],
    placed: [],
    lanes: 0,
    marks: 0,
    reloads: 0,
    idleReloads: 0,
    epicLoads: 0,
    failPlace: false,
  };
  const SUBS = [{ id: 's1', name: 'Write docs' }, { id: 's2', name: 'Add tests' }, { id: 's3', name: 'Ship it' }];
  const converts = options.converts;
  const links = options.links;
  const fetch = (path, init) => {
    const method = (init && init.method) || 'GET';
    world.calls.push(method + ' ' + path);
    if (path === '/api/tasks/c1/card') {
      return Promise.resolve(response(true, JSON.stringify({ id: 'c1', minutes: 30, epic: true })));
    }
    if (path === '/api/tasks/c1' && method === 'GET') return Promise.resolve(response(true, JSON.stringify({ id: 'c1', subtasks: SUBS })));
    if (path.endsWith('/convert')) return Promise.resolve(converts.shift());
    if (path.endsWith('/links')) return Promise.resolve(links.shift());
    return Promise.resolve(response(true, '{}'));
  };
  const window = { location: { reload: () => { world.reloads += 1; } } };
  const BoardChrome = {
    epicsLoaded: options.epicsLoaded === true,
    refreshMarks: () => { world.marks += 1; },
    loadEpics: () => { world.epicLoads += 1; },
  };
  window.BoardChrome = BoardChrome;
  const document = {
    querySelector: (selector) => {
      if (/^\.task-card\[data-task-id=/.test(selector)) return world.card;
      if (/^\.columnHeader\[data-column-id=/.test(selector)) return world.header;
      return null;
    },
    querySelectorAll: () => [],
    createElement: () => {
      const holder = { querySelector: () => holder.card };
      Object.defineProperty(holder, 'innerHTML', { set: (html) => { holder.card = makeCard(JSON.parse(html)); } });
      return holder;
    },
  };
  const stubs = {
    world,
    fetch,
    window,
    BoardChrome,
    document,
    BoardLive: { reloadWhenIdle: () => { world.idleReloads += 1; } },
    cssEscape: (value) => value,
    CARD_KIND: { EPIC: 'epic' },
    refreshGroupCounts: () => {},
    refreshLaneCounts: () => { world.lanes += 1; },
    paintSelection: () => {},
    applyCardSecState: () => {},
    toast: (message) => { world.toasts.push(message); },
    fetchJson: (path) => fetch(path).then((res) => res.json()),
    apiJson: loadApiJson((...args) => fetch(...args)),
    withWip: (send) => send(false),
    withForce: (body) => body,
    WIP_DECLINED: new Error('declined'),
    showMakeEpicDialog: (name, subs, onConfirm) => onConfirm(options.picked.map((id) => SUBS.find((sub) => sub.id === id))),
    placeBoardCard: (id) => {
      world.placed.push(id);
      return world.failPlace ? Promise.reject(new Error('refused')) : Promise.resolve();
    },
  };
  const body = [patchSrc, 'return { makeCardEpic };'].join('\n');
  world.run = new Function(...Object.keys(stubs), body)(...Object.values(stubs)).makeCardEpic;
  return world;
};

const run = async () => {
  let w = load({
    picked: ['s1', 's3'],
    epicsLoaded: true,
    converts: [response(true, '{"id":"n1"}'), response(true, '{"id":"n3"}')],
    links: [response(true, '{}'), response(true, '{}')],
  });
  w.run({ id: 'c1', name: 'Column limits' });
  await settle();
  check('make_epic_should_refresh_the_card_without_reload: refreshes the card once and reloads nothing',
    [w.calls.filter((call) => call === 'GET /api/tasks/c1/card').length, w.reloads, w.idleReloads], [1, 0, 0]);
  check('make_epic_should_place_each_new_child_card: places each created card in order', w.placed, ['n1', 'n3']);
  check('make_epic_should_uncount_the_epic: the column loses one card', [w.header.dataset.taskCount, w.header.count.textContent], ['2', '2']);
  check('make_epic_should_take_the_epic_estimate_out_of_its_column: the column loses the card minutes', w.header.dataset.estimateMinutes, '60');
  check('make_epic_should_refresh_the_lane_counts: lane counts recounted and marks refreshed', [w.lanes > 0, w.marks > 0], [true, true]);
  check('make_epic_should_toast_the_problems: a clean run toasts nothing', w.toasts, []);
  check('make_epic_should_reload_the_epic_list: a loaded epic list is loaded again', w.epicLoads, 1);

  w = load({
    picked: ['s1', 's2', 's3'],
    converts: [response(false, '{"message":"the column refuses the card"}'), response(true, '{"id":"n2"}'), response(true, '{"id":"n3"}')],
    links: [response(false, ''), response(true, '{}')],
  });
  w.run({ id: 'c1', name: 'Column limits' });
  await settle();
  check('make_epic_should_toast_the_problems: the problems text reaches one toast', w.toasts, [
    'These subtasks could not become cards and stay subtasks: "Write docs" (the column refuses the card). ' +
    'These became cards in the same column but are not in the epic: "Add tests".',
  ]);
  check('make_epic_should_place_a_child_whose_link_failed: the unlinked card is placed and named', [w.placed, w.toasts[0].indexOf('"Add tests"') >= 0], [['n2', 'n3'], true]);
  check('make_epic_should_not_reload_after_a_partial_failure: no reload of any kind', [w.reloads, w.idleReloads], [0, 0]);
  check('make_epic_should_reload_the_epic_list: an unloaded epic list is left alone', w.epicLoads, 0);

  w = load({
    picked: ['s1', 's2'],
    converts: [response(true, '{"id":"n1"}'), response(false, '{"message":"locked"}')],
    links: [response(true, '{}')],
  });
  w.failPlace = true;
  w.run({ id: 'c1', name: 'Column limits' });
  await settle();
  check('make_epic_should_not_reload_after_a_partial_failure: a refused placement reloads once when idle, never at once',
    [w.reloads, w.idleReloads, w.placed, w.toasts], [0, 1, ['n1'], ['These subtasks could not become cards and stay subtasks: "Add tests" (locked).']]);

  finish();
};

run();

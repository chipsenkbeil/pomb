const fs = require('fs');
const src = fs.readFileSync(process.argv[2], 'utf8');
const { ColumnHistory, LocalTime, ReportChart, ReportFile, ReportRange, escapeHtml, isoDate } = require('../../static/pure.js');
LocalTime.use({ hour12: true });
const { check, finish } = require('./support/check.js');

const block = (start) => {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  const to = src.indexOf('\n  })();', from) + '\n  })();'.length;
  return src.slice(from, to);
};

const SELECTS = ['mc-period', 'mc-target-column', 'mc-user', 'mc-color', 'mc-label',
  'mc-count-column', 'mc-count-user', 'mc-count-color', 'mc-count-label'];

function setup() {
  const els = {};
  const runs = { n: 0 };
  const makeEl = (id) => {
    const el = {
      id, hidden: false, checked: false, type: 'text', textContent: '', innerHTML: '',
      selectedIndex: 0, listeners: {}, parentNode: { contains: () => false }, contains: () => false,
      addEventListener(name, fn) { this.listeners[name] = fn; },
      appendChild(opt) { this.options.push(opt); },
    };
    let value = '';
    if (SELECTS.indexOf(id) >= 0) {
      el.options = [];
      Object.defineProperty(el, 'value', {
        get: () => value,
        set: (v) => {
          value = v;
          el.selectedIndex = Math.max(0, el.options.findIndex((o) => o.value === v));
        },
      });
      if (id !== 'mc-period' && id !== 'mc-target-column') el.options.push({ value: '', text: 'Any' });
    } else {
      el.value = '';
    }
    if (id === 'mc-basis-title') {
      let hidden = true;
      Object.defineProperty(el, 'hidden', {
        get: () => hidden,
        set: (v) => {
          hidden = v;
          if (!v) runs.n++;
        },
      });
    }
    return el;
  };
  const document = {
    getElementById(id) {
      if (!els[id]) els[id] = makeEl(id);
      return els[id];
    },
    createElement: () => {
      const opt = { value: '' };
      Object.defineProperty(opt, 'textContent', { get: () => opt.text, set: (v) => { opt.text = v; } });
      return opt;
    },
    addEventListener() {},
  };
  ['30', '60', '90', '6m', '12m', 'custom'].forEach((v) => document.getElementById('mc-period').options.push({ value: v, text: v }));
  document.getElementById('mc-period').value = '30';
  document.getElementById('mc-count-mode-fixed').checked = true;
  document.getElementById('mc-custom').hidden = true;
  document.getElementById('mc-more-wrap').hidden = true;

  let config = null;
  const ReportTools = { mount: (c) => { config = c; } };
  let deliver = null;
  const apiJson = () => new Promise((resolve) => {
    deliver = () => resolve({ ok: true, json: () => Promise.resolve(board) });
  });
  const when = new Date().toISOString();
  const moved = (id) => ({ id, column_id: 'done', completed_at: when, member_ids: ['u1'], color_id: 'red', labels: ['bug'],
    history: [{ kind: 'moved', detail: 'Moved from To do to Done', created_at: when }] });
  const board = {
    columns: [{ id: 'todo', name: 'To do' }, { id: 'done', name: 'Done' }],
    users: [{ id: 'u1', username: 'ann' }],
    colors: [{ id: 'red', label: 'Red', value: '#f00' }],
    tasks: [moved('a'), moved('b'), moved('c'), moved('d'), moved('e'), moved('f'),
      { id: 'g', column_id: 'todo', color_id: 'red', member_ids: ['u1'], labels: ['bug'] }],
  };
  eval(block('  var ReportBreakdown = (function () {'));
  eval(block('  var MonteCarloPage = (function () {'));
  MonteCarloPage.init('b1', 'done');
  return { els, runs, config: () => config, deliver: () => deliver(), el: (id) => document.getElementById(id) };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

const saved = {
  period: '90', from: '2026-01-01', to: '2026-02-01', target: 'done', user: 'u1', color: 'red', label: 'bug',
  start: '2026-12-01', mode: 'board', count: '7', countColumn: 'todo', countUser: 'u1', countColor: 'red', countLabel: 'bug',
};

(async () => {
  const a = setup();
  a.deliver();
  await flush();
  a.config().applyFilters(saved);
  const got = a.config().getFilters();
  check('bookmark restores the form: values round trip', got, saved);
  check('bookmark restores the form: custom row stays hidden for a preset period', a.el('mc-custom').hidden, true);
  check('bookmark restores the form: the board count mode is checked', [a.el('mc-count-mode-board').checked, a.el('mc-count-mode-fixed').checked], [true, false]);
  check('bookmark restores the form: the start date turns into a date input', a.el('mc-start-date').type, 'date');
  check('bookmark restores the form: a basis filter opens the more options', [a.el('mc-more').checked, a.el('mc-more-wrap').hidden], [true, false]);
  check('bookmark restores the form: the forecast runs once', a.runs.n, 1);
  check('bookmark restores the form: the forecast is shown', /Forecast to complete 1 task/.test(a.el('mc-headline').textContent), true);

  a.config().applyFilters({ period: 'custom', from: '2026-03-01', to: '2026-03-09', mode: 'fixed', count: '3', start: 'Today' });
  check('bookmark restores the form: a custom period shows the date row', [a.el('mc-custom').hidden, a.el('mc-from').value], [false, '2026-03-01']);
  check('bookmark restores the form: the fixed count is set', [a.el('mc-count-fixed').value, a.el('mc-task-count').textContent], ['3', '3']);
  check('bookmark restores the form: a text start date reads Today', [a.el('mc-start-date').type, a.el('mc-start-date').value], ['text', 'Today']);

  a.config().applyFilters({ target: 'gone', user: 'nobody', period: '60' });
  check('a value naming a missing option is skipped', [a.el('mc-target-column').value, a.el('mc-user').value, a.el('mc-period').value], ['done', 'u1', '60']);

  const b = setup();
  b.config().applyFilters(saved);
  check('values applied before the data wait: nothing runs', [b.runs.n, b.el('mc-period').value], [0, '30']);
  b.deliver();
  await flush();
  check('values applied before the data arrive are applied once it does', b.config().getFilters(), saved);
  check('values applied before the data arrive run the forecast once', b.runs.n, 1);

  finish();
})();

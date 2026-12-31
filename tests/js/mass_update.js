const { check, finish } = require('./support/check.js');
const { isoDate, previewCell, CARD_KIND, BULK_ACT } =require('../../static/pure.js');
const { block, slice } = require('./support/slice.js');
const prelude = require('./support/report_prelude.js');
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const { fn } = prelude.extractors(src);
const accountPrefs = prelude.accountPrefs(1);
eval(fn('  function daysIntoWeek(d) {'));
eval(fn('  function isoDay(d) {'));
eval(fn('  function parseDueAt(s) {'));
eval(fn('  function periodToRange(preset'));
const dateMatchesFrom = src.indexOf('    DUE_CHOICE: Object.freeze({');
const dateMatchesEnd = src.indexOf('\n    },\n', src.indexOf('    dateMatches: function (value, dueAt, dueDone, at) {')) + '\n    },\n'.length;
if (dateMatchesFrom < 0 || dateMatchesEnd < dateMatchesFrom) throw new Error('dateMatches not found');
const dueChrome = eval('({' + src.slice(dateMatchesFrom, dateMatchesEnd) + '})');
const withForceFrom = src.indexOf('  const withForce = ') + '  const withForce = '.length;
const withForce = eval(src.slice(withForceFrom, src.indexOf(';\n', withForceFrom)));
const massUpdateSrc = block('  var MassUpdate = (function () {', '\n  })();');

const dayOffset = (days) => {
  const d = new Date();
  d.setDate(d.getDate() + days);
  return d;
};
const dayStr = (days) => isoDate(dayOffset(days));
const dueOn = (days) => dayStr(days) + 'T12:00:00';
const STEP_NAMES = ['filter', 'select', 'action', 'preview'];

const makeEl = (tag) => {
  const el = {
    tag, value: '', hidden: false, disabled: false, checked: false, selected: false,
    textContent: '', className: '', options: [], children: [], dataset: {}, handlers: {},
    lastChild: null,
    appendChild(child) {
      if (child.tag === 'option') {
        el.options.push(child);
        if (el.options.length === 1) el.value = child.value;
      }
      el.children.push(child);
      el.lastChild = child;
    },
    addEventListener(name, fn) { el.handlers[name] = fn; },
    setAttribute() {},
    focus() {},
  };
  Object.defineProperty(el, 'innerHTML', {
    get() { return ''; },
    set() { el.options = []; el.children = []; el.lastChild = null; },
  });
  return el;
};

const lists = {};

const listFor = (columnId, swimlaneId) => {
  const key = columnId + '/' + swimlaneId;
  if (!lists[key]) {
    const list = { dataset: { columnId, swimlaneId }, cards: [], querySelectorAll: () => list.cards };
    if (columnId === 'c2') list.dataset.doneColumn = 'true';
    lists[key] = list;
  }
  return lists[key];
};

const makeCard = (id, columnId, extra, swimlaneId = 'l1') => {
  const list = listFor(columnId, swimlaneId);
  const dataset = Object.assign({ taskId: id, taskName: 'Card ' + id, colorValue: 'red', labels: '[]' }, extra);
  const card = {
    dataset,
    closest: () => list,
    remove() {
      card.removed = true;
      list.cards.splice(list.cards.indexOf(card), 1);
    },
  };
  list.cards.push(card);
  return card;
};

const fixtureCards = () => [
  makeCard('a', 'c1', { labels: '["bug"]', dueAt: dueOn(-10), dueDone: '0' }),
  makeCard('b', 'c1', { colorValue: 'blue', labels: '["ui"]' }, 'l2'),
  makeCard('c', 'c2', { groupDay: dayStr(0) }),
  makeCard('d', 'c2', { colorValue: 'green', groupDay: dayStr(-40) }),
  makeCard('e', 'c3', { colorValue: 'blue', labels: '["bug","ui"]', dueAt: dueOn(30), dueDone: '0' }),
];

const zeroTotals = () => ({ count: 0, minutes: 0, overdue: 0 });
const flushTicks = () => new Promise((resolve) => { setImmediate(resolve); });

const load = (withWip = (send) => send(false), options = {}) => {
  const els = {};
  const sections = {};
  STEP_NAMES.forEach((name) => { sections[name] = makeEl('section'); });
  Object.keys(lists).forEach((key) => { delete lists[key]; });
  const cards = fixtureCards();
  if (options.epic) cards.push(makeCard('epic1', 'c1', { kind: 'epic', colorValue: 'gold' }));
  for (let i = 0; i < (options.extra || 0); i += 1) cards.push(makeCard('x' + i, 'c1', { colorValue: 'gold' }));
  ['c3/l2', 'c4/l1'].forEach((key) => listFor(key.split('/')[0], key.split('/')[1]));
  const headers = [
    { dataset: { columnId: 'c1', columnName: 'Todo', isDone: '0', clearsBlockers: '0' } },
    { dataset: { columnId: 'c2', columnName: 'Done', isDone: '1', clearsBlockers: '0' } },
    { dataset: { columnId: 'c3', columnName: 'Doing', isDone: '0', clearsBlockers: '0' } },
    { dataset: { columnId: 'c4', columnName: 'Review', isDone: '0', clearsBlockers: '1' } },
  ];
  const swatches = [{ dataset: { value: 'red', label: 'Red', id: 'k1' } }, { dataset: { value: 'blue', label: 'Blue', id: 'k2' } }];
  const document = {
    getElementById: (id) => { if (!els[id]) els[id] = makeEl('div'); return els[id]; },
    createElement: (tag) => makeEl(tag),
    querySelector: (sel) => {
      const m = /data-mu-step="(\w+)"/.exec(sel);
      return m ? sections[m[1]] : null;
    },
    querySelectorAll: (sel) => {
      if (sel === '.task-card') return cards.filter((card) => !card.removed);
      if (sel === '.task-card[data-kind="epic"]') return cards.filter((card) => card.dataset.kind === 'epic' && !card.removed);
      if (sel === '.card-ico-links') return cards.filter((card) => card.links && !card.removed).map((card) => ({ closest: () => card }));
      if (sel === '#column-headers-row .columnHeader') return headers;
      if (sel.indexOf('#board-colors') === 0) return swatches;
      return [];
    },
  };
  const calls = [];
  const pending = [];
  const api = (path, method, body) => {
    calls.push({ path, method, body });
    return new Promise((resolve) => { pending.push(resolve); });
  };
  const fetchJson = () => Promise.resolve(hooks.columns);
  const boardId = () => 'b1';
  const boardNameFor = () => 'Board';
  const confirms = [];
  const showConfirmDialog = (...args) => { confirms.push(args); };
  const log = {
    reloads: 0, idleReloads: 0, holds: 0, released: 0, refreshes: [], swaps: [], totals: [], funnels: 0, marks: 0,
    strict: [], selections: [], anchors: [], refolds: 0, laneCounts: 0, removed: [],
  };
  let selectedIds = cards.map((card) => card.dataset.taskId).concat('off-page');
  let selectionAnchor = options.anchor || null;
  const setSelection = (ids, anchor) => {
    selectedIds = ids;
    if (anchor !== undefined) selectionAnchor = anchor;
    log.selections.push(ids.slice());
    log.anchors.push(anchor);
  };
  const refreshLaneCounts = () => { log.laneCounts += 1; };
  const cardEstimateMinutes = (card) => parseInt(card.dataset.estimateMinutes, 10) || 0;
  const removeBoardCard = (id) => {
    log.removed.push(id);
    return Promise.resolve();
  };
  const window = { location: { reload() { log.reloads += 1; } } };
  const hooks = { refresh: () => Promise.resolve(), swap: () => {}, columns: [], timerTask: null };
  const TimerUI = { get state() { return hooks.timerTask ? { taskId: hooks.timerTask, phase: 'work' } : { taskId: null, phase: 'idle' }; } };
  window.TimerUI = TimerUI;
  const BoardLive = {
    hold() {
      log.holds += 1;
      return () => { log.released += 1; };
    },
    reloadWhenIdle() { log.idleReloads += 1; },
  };
  const BoardChrome = Object.assign({}, dueChrome, {
    syncEpicFunnels() { log.funnels += 1; },
    refreshMarks() { log.marks += 1; },
    refold() { log.refolds += 1; },
  });
  const RelationPhrases = { phrase: (kind) => kind };
  const boardCardById = (id) => cards.find((card) => card.dataset.taskId === id && !card.removed) || null;
  const cellList = (column, lane) => lists[column + '/' + lane] || null;
  const cardTotals = (card) => {
    if (card.dataset.kind === 'epic') return zeroTotals();
    return { count: 1, minutes: parseInt(card.dataset.estimateMinutes, 10) || 0, overdue: card.dataset.overdue === '1' ? 1 : 0 };
  };
  const refreshBulkCards = (ids, onTotals, strict) => {
    log.refreshes.push(ids.slice());
    log.strict.push(strict === true);
    return hooks.refresh(ids, onTotals);
  };
  const swapCell = (column, lane) => {
    log.swaps.push([column, lane]);
    hooks.swap(column, lane);
    return Promise.resolve();
  };
  const applyColumnTotals = (column, delta) => { log.totals.push([column, delta.count, delta.minutes, delta.overdue]); };
  eval(fn('  function cssEscape(s) {'));
  const appFn = (name, next) => eval('(' + slice('  const ' + name + ' = ', next).replace('  const ' + name + ' = ', '').trim().replace(/;$/, '') + ')');
  const leaveBoardCard = appFn('leaveBoardCard', '  const countBoardCard');
  const negateTotals = appFn('negateTotals', '  const fragmentPlacement');
  const mu = eval('(function () {' + massUpdateSrc + '\n return MassUpdate; })()');
  const byId = (id) => document.getElementById(id);
  const click = (id) => byId(id).handlers.click();
  const rows = () => byId('mu-list').children.map((row) => row.children[0]);
  const rowIds = () => rows().map((box) => box.dataset.taskId);
  const flush = flushTicks;
  const respondWith = (index, res) => pending[index](res);
  const respond = (index, tasks) => respondWith(index, {
    ok: true,
    text: () => Promise.resolve(JSON.stringify({ tasks })),
  });
  mu.open();
  return { byId, click, rows, rowIds, flush, respond, respondWith, calls, sections, confirms, log, hooks, cards, anchor: () => selectionAnchor, open: mu.open };
};

const filtered = (setup) => {
  const page = load();
  setup(page);
  page.click('mu-next');
  return page.rowIds();
};

let current = '';
const verify = (name, got, want) => check(current + ' ' + name, got, want);

const FILLS = {
  color: (p) => { p.byId('mu-set-color').value = 'k2'; },
  labels: (p) => { p.byId('mu-labels-add').value = 'fresh'; },
  subtasks: (p) => {
    p.byId('mu-sub-name').value = 'Write it';
    p.click('mu-sub-add');
  },
  due_dates: (p) => { p.byId('mu-dd-date').value = dayStr(5); },
  relations: (p) => {
    p.byId('mu-rel-kind').value = 'blocks';
    p.byId('mu-rel-target').value = 'c';
    p.click('mu-rel-add');
  },
  delete: () => {},
};

const startApply = async (page, action, fill = FILLS[action]) => {
  page.click('mu-next');
  page.click('mu-next');
  page.byId('mu-action').value = action;
  fill(page);
  page.click('mu-next');
  page.respond(page.calls.length - 1, []);
  await page.flush();
  page.click('mu-apply');
  page.confirms[page.confirms.length - 1][3]();
};

const applyAccepted = async (page, action, fill) => {
  await startApply(page, action, fill);
  page.respond(page.calls.length - 1, []);
  await page.flush();
};

const moveTo = (column) => (p) => { p.byId('mu-move-column').value = column; };
const sizeCards = (page, sizes) => Object.keys(sizes).forEach((id) => {
  const card = page.cards.find((other) => other.dataset.taskId === id);
  card.dataset.estimateMinutes = String(sizes[id][0]);
  if (sizes[id][1]) card.dataset.overdue = '1';
});
const arrive = (id, column, lane, minutes, overdue) => makeCard(id, column, { estimateMinutes: String(minutes), overdue: overdue ? '1' : '0' }, lane);
const removedIds = (page) => page.cards.filter((card) => card.removed).map((card) => card.dataset.taskId);
const linkCards = (page, ids) => ids.forEach((id) => { page.cards.find((card) => card.dataset.taskId === id).links = true; });
const blueCards = (page) => { page.byId('mu-color').value = 'blue'; };
const reloadCounts = (page) => [page.log.reloads, page.log.idleReloads];

const tests = {
  mass_update_should_list_every_card_with_no_filter: () => {
    verify('all', filtered(() => {}), ['a', 'b', 'c', 'd', 'e']);
  },

  mass_update_should_narrow_by_columns_and_by_period_in_done_columns: () => {
    verify('columns', filtered((p) => { p.byId('mu-columns').options[0].selected = true; }), ['a', 'b']);
    verify('two columns', filtered((p) => {
      p.byId('mu-columns').options[0].selected = true;
      p.byId('mu-columns').options[2].selected = true;
    }), ['a', 'b', 'e']);
    verify('period only limits done columns', filtered((p) => { p.byId('mu-period').value = 'this-month'; }), ['a', 'b', 'c', 'e']);
    verify('columns and period', filtered((p) => {
      p.byId('mu-columns').options[1].selected = true;
      p.byId('mu-period').value = 'this-month';
    }), ['c']);
  },

  mass_update_should_narrow_by_color: () => {
    verify('match', filtered((p) => { p.byId('mu-color').value = 'blue'; }), ['b', 'e']);
    verify('non-match', filtered((p) => { p.byId('mu-color').value = 'purple'; }), []);
  },

  mass_update_should_narrow_by_label: () => {
    verify('match', filtered((p) => { p.byId('mu-label').value = 'bug'; }), ['a', 'e']);
    verify('non-match', filtered((p) => { p.byId('mu-label').value = 'missing'; }), []);
  },

  mass_update_should_list_the_labels_cards_carry_sorted_once: () => {
    const page = load();
    verify('options', page.byId('mu-label').options.map((o) => o.value), ['all', 'bug', 'ui']);
  },

  mass_update_should_offer_no_member_filter: () => {
    verify('a member value narrows nothing', filtered((p) => { p.byId('mu-member').value = 'u2'; }), ['a', 'b', 'c', 'd', 'e']);
    const page = load();
    verify('no member options', page.byId('mu-member').options.length, 0);
  },

  mass_update_should_narrow_by_due_state: () => {
    verify('has match', filtered((p) => { p.byId('mu-due').value = 'has'; }), ['a', 'e']);
    verify('none match', filtered((p) => { p.byId('mu-due').value = 'none'; }), ['b', 'c', 'd']);
    verify('overdue match', filtered((p) => { p.byId('mu-due').value = 'overdue'; }), ['a']);
  },

  mass_update_should_narrow_by_due_before_and_after_a_day: () => {
    verify('before match', filtered((p) => {
      p.byId('mu-due').value = 'before';
      p.byId('mu-due-day').value = dayStr(20);
    }), ['a']);
    verify('before non-match', filtered((p) => {
      p.byId('mu-due').value = 'before';
      p.byId('mu-due-day').value = dayStr(-20);
    }), []);
    verify('after match', filtered((p) => {
      p.byId('mu-due').value = 'after';
      p.byId('mu-due-day').value = dayStr(20);
    }), ['e']);
    verify('after non-match', filtered((p) => {
      p.byId('mu-due').value = 'after';
      p.byId('mu-due-day').value = dayStr(60);
    }), []);
    verify('no day matches nothing', filtered((p) => { p.byId('mu-due').value = 'before'; }), []);
  },

  mass_update_should_show_the_due_day_field_only_for_before_and_after: () => {
    const page = load();
    const seen = ['all', 'before', 'after', 'has'].map((value) => {
      page.byId('mu-due').value = value;
      page.byId('mu-due').handlers.change();
      return page.byId('mu-due-day-field').hidden;
    });
    verify('hidden', seen, [true, false, false, true]);
  },

  mass_update_should_combine_filters: () => {
    verify('color and label', filtered((p) => {
      p.byId('mu-color').value = 'blue';
      p.byId('mu-label').value = 'bug';
    }), ['e']);
  },

  mass_update_should_pick_every_match_and_disable_next_when_none_picked: () => {
    const page = load();
    page.click('mu-next');
    verify('picked', page.rows().map((box) => box.checked), [true, true, true, true, true]);
    verify('count', page.byId('mu-count').textContent, '5 tasks match your filter, 5 selected');
    page.click('mu-clear-all');
    verify('next disabled', page.byId('mu-next').disabled, true);
    page.click('mu-select-all');
    verify('next enabled', page.byId('mu-next').disabled, false);
  },

  mass_update_should_show_the_selected_count: () => {
    const page = load();
    page.byId('mu-color').value = 'blue';
    page.click('mu-next');
    verify('all picked', page.byId('mu-count').textContent, '2 tasks match your filter, 2 selected');
    const box = page.rows()[0];
    box.checked = false;
    page.byId('mu-list').handlers.change({ target: { closest: () => box } });
    verify('one unpicked', page.byId('mu-count').textContent, '2 tasks match your filter, 1 selected');
    page.click('mu-clear-all');
    verify('none picked', page.byId('mu-count').textContent, '2 tasks match your filter, 0 selected');
  },

  mass_update_should_keep_the_choices_when_previous_is_pressed: () => {
    const page = load();
    page.byId('mu-color').value = 'blue';
    page.click('mu-next');
    const box = page.rows()[0];
    box.checked = false;
    page.byId('mu-list').handlers.change({ target: { closest: () => box } });
    page.click('mu-next');
    verify('on action', page.sections.action.hidden, false);
    page.click('mu-prev');
    verify('back on select', page.sections.select.hidden, false);
    verify('picked kept', page.rows().map((row) => [row.dataset.taskId, row.checked]), [['b', false], ['e', true]]);
    page.click('mu-prev');
    verify('back on filter', page.sections.filter.hidden, false);
    verify('prev hidden on first step', page.byId('mu-prev').hidden, true);
    verify('filter kept', page.byId('mu-color').value, 'blue');
    page.click('mu-next');
    verify('picked survive a round trip', page.rows().map((row) => [row.dataset.taskId, row.checked]), [['b', false], ['e', true]]);
  },

  mass_update_should_reset_the_picks_when_the_filter_changes: () => {
    const page = load();
    page.byId('mu-color').value = 'blue';
    page.click('mu-next');
    page.rows()[0].checked = false;
    page.byId('mu-list').handlers.change({ target: { closest: () => page.rows()[0] } });
    page.click('mu-prev');
    page.byId('mu-color').value = 'red';
    page.click('mu-next');
    verify('rows', page.rows().map((row) => [row.dataset.taskId, row.checked]), [['a', true], ['c', true]]);
  },

  mass_update_should_send_a_dry_run_and_render_the_preview: async () => {
    const page = load();
    page.byId('mu-color').value = 'blue';
    page.click('mu-next');
    page.click('mu-next');
    page.byId('mu-move-column').value = 'c2';
    page.click('mu-next');
    verify('apply disabled while waiting', page.byId('mu-apply').disabled, true);
    verify('request', page.calls.map((c) => [c.path, c.method, c.body.dry_run, c.body.action, c.body.task_ids, c.body.column_id]),
      [['/api/boards/b1/tasks/bulk', 'POST', true, 'move', ['b', 'e'], 'c2']]);
    page.respond(0, [{ name: 'Card b', before: 'Todo', after: 'Done' }, { name: 'Card e', before: null, after: 'Done' }]);
    await page.flush();
    verify('count', page.byId('mu-preview-count').textContent, '2 tasks will be updated');
    verify('rows', page.byId('mu-preview-body').children.map((row) => row.children.map((cell) => cell.textContent)),
      [['Card b', 'Todo', 'Done'], ['Card e', previewCell(null), 'Done']]);
    verify('apply enabled', page.byId('mu-apply').disabled, false);
  },

  mass_update_should_skip_a_task_the_action_would_not_change: async () => {
    const page = load();
    page.byId('mu-color').value = 'blue';
    page.click('mu-next');
    page.click('mu-next');
    page.byId('mu-move-column').value = 'c2';
    page.click('mu-next');
    page.respond(0, [{ name: 'Card b', before: 'Todo', after: 'Done' }, { name: 'Card e', before: 'Done', after: 'Done' }]);
    await page.flush();
    verify('count', page.byId('mu-preview-count').textContent, '1 task will be updated, 1 task is skipped');
  },

  mass_update_should_count_every_task_of_a_delete_preview: async () => {
    const page = load();
    page.click('mu-next');
    page.click('mu-next');
    page.byId('mu-action').value = 'delete';
    page.click('mu-next');
    page.respond(0, [{ name: 'Card a', before: 'Todo', after: 'Todo' }, { name: 'Card b', before: 'Todo', after: 'Todo' }]);
    await page.flush();
    verify('count', page.byId('mu-preview-count').textContent, '2 tasks will be deleted');
  },

  mass_update_confirm_should_set_the_button_class_on_every_call: () => {
    const button = { textContent: '', className: 'btn btn-danger' };
    const els = {
      'confirm-title': {},
      'confirm-message': {},
      'confirm-dialog': {},
      'confirm-ok': button,
    };
    button.cloneNode = () => ({ className: button.className, addEventListener() {}, focus() {} });
    button.parentNode = { replaceChild(fresh) { els['confirm-ok'] = fresh; } };
    const document = { getElementById: (id) => els[id] };
    eval(fn('  function showConfirmDialog(title, message'));
    showConfirmDialog('T', 'M', 'Go', () => {}, 'btn-success');
    verify('given', els['confirm-ok'].className, 'btn btn-success');
    els['confirm-ok'].parentNode = button.parentNode;
    els['confirm-ok'].cloneNode = () => ({ className: 'btn btn-success', addEventListener() {}, focus() {} });
    showConfirmDialog('T', 'M', 'Go', () => {});
    verify('default', els['confirm-ok'].className, 'btn btn-danger');
  },

  mass_update_confirm_should_use_the_success_style_except_for_delete: async () => {
    const confirmFor = async (action) => {
      const page = load();
      page.click('mu-next');
      page.click('mu-next');
      page.byId('mu-action').value = action;
      page.byId('mu-move-column').value = 'c2';
      page.click('mu-next');
      page.respond(0, [{ name: 'Card a', before: 'Todo', after: 'Done' }]);
      await page.flush();
      page.click('mu-apply');
      verify(action + ' dialogs', page.confirms.length, 1);
      return page.confirms[0][4];
    };
    verify('update', await confirmFor('move'), 'btn-success');
    verify('delete', await confirmFor('delete'), undefined);
  },

  mass_update_should_send_force_only_on_the_retry: async () => {
    const sendOffThenOn = (send) => send(false).then(() => send(true));
    const page = load(sendOffThenOn);
    page.byId('mu-color').value = 'blue';
    page.click('mu-next');
    page.click('mu-next');
    page.byId('mu-move-column').value = 'c2';
    page.click('mu-next');
    page.respond(0, []);
    await page.flush();
    page.respond(1, [{ name: 'Card b', before: 'Todo', after: 'Done' }, { name: 'Card e', before: null, after: 'Done' }]);
    await page.flush();
    verify('bodies', page.calls.map((c) => [c.body.dry_run, c.body.action, c.body.task_ids, c.body.column_id, 'force' in c.body, c.body.force]),
      [[true, 'move', ['b', 'e'], 'c2', false, null], [true, 'move', ['b', 'e'], 'c2', true, true]]);
    verify('count', page.byId('mu-preview-count').textContent, '2 tasks will be updated');
    verify('apply enabled', page.byId('mu-apply').disabled, false);
  },

  mass_update_should_drop_a_dry_run_answer_after_the_user_left_the_preview: async () => {
    const page = load();
    page.click('mu-next');
    page.click('mu-next');
    page.byId('mu-move-column').value = 'c2';
    page.click('mu-next');
    page.click('mu-prev');
    page.respond(0, [{ name: 'Card a', before: 'Todo', after: 'Done' }]);
    await page.flush();
    verify('on action', page.sections.action.hidden, false);
    verify('no rows', page.byId('mu-preview-body').children.length, 0);
    verify('count untouched', page.byId('mu-preview-count').textContent, '0 tasks will be updated');
    verify('apply still disabled', page.byId('mu-apply').disabled, true);
  },

  mass_update_should_drop_an_older_dry_run_answer_after_a_newer_request: async () => {
    const page = load();
    page.click('mu-next');
    page.click('mu-next');
    page.byId('mu-move-column').value = 'c2';
    page.click('mu-next');
    page.click('mu-prev');
    page.click('mu-next');
    verify('two requests', page.calls.length, 2);
    page.respond(1, [{ name: 'Card new', before: 'Todo', after: 'Done' }]);
    await page.flush();
    page.respond(0, [{ name: 'Card old', before: 'Todo', after: 'Done' }, { name: 'Card old 2', before: 'Todo', after: 'Done' }]);
    await page.flush();
    verify('newest answer wins', page.byId('mu-preview-body').children.map((row) => row.children[0].textContent), ['Card new']);
    verify('count', page.byId('mu-preview-count').textContent, '1 task will be updated');
  },

  mass_update_should_return_to_the_action_step_with_the_refusal_message: async () => {
    const page = load();
    page.click('mu-next');
    page.click('mu-next');
    page.byId('mu-move-column').value = 'c2';
    page.click('mu-next');
    page.respondWith(0, { ok: false, text: () => Promise.resolve(JSON.stringify({ message: 'Nope' })) });
    await page.flush();
    verify('back on action', page.sections.action.hidden, false);
    verify('error shown', page.byId('mu-error').textContent, 'Nope');
    verify('apply disabled', page.byId('mu-apply').disabled, true);
  },

  mass_update_should_refuse_the_preview_without_a_target_column: () => {
    const page = load();
    page.click('mu-next');
    page.click('mu-next');
    page.byId('mu-move-column').value = '';
    page.click('mu-next');
    verify('back on action', page.sections.action.hidden, false);
    verify('error', page.byId('mu-error').textContent, 'Choose a column to move the tasks to.');
    verify('nothing sent', page.calls.length, 0);
  },

  mass_update_should_refresh_the_cards_after_a_colour_apply: async () => {
    const page = load();
    blueCards(page);
    await applyAccepted(page, 'color');
    verify('refreshed', page.log.refreshes, [['b', 'e']]);
    verify('reloads', reloadCounts(page), [0, 0]);
    verify('swaps', page.log.swaps, []);
  },

  mass_update_should_update_the_column_totals_after_a_due_date_apply: async () => {
    const page = load();
    page.hooks.refresh = (ids, onTotals) => {
      onTotals('c1', { count: 0, minutes: 0, overdue: -1 });
      onTotals('c3', { count: 0, minutes: 0, overdue: 1 });
      return Promise.resolve();
    };
    await applyAccepted(page, 'due_dates');
    verify('refreshed', page.log.refreshes, [['a', 'b', 'c', 'd', 'e']]);
    verify('totals', page.log.totals, [['c1', 0, 0, -1], ['c3', 0, 0, 1]]);
    verify('reloads', reloadCounts(page), [0, 0]);
  },

  mass_update_should_refresh_the_link_targets_after_a_relations_apply: async () => {
    const page = load(undefined, { epic: true });
    blueCards(page);
    await applyAccepted(page, 'relations');
    verify('request', page.calls[1].body.add_links, [{ kind: 'blocks', target_id: 'c' }]);
    verify('picked, targets and epics', page.log.refreshes, [['b', 'e', 'c', 'epic1']]);
    verify('reloads', reloadCounts(page), [0, 0]);
  },

  mass_update_should_refresh_the_cards_after_a_labels_apply: async () => {
    const page = load();
    page.byId('mu-label').value = 'bug';
    await applyAccepted(page, 'labels');
    verify('refreshed', page.log.refreshes, [['a', 'e']]);
    verify('marks', page.log.marks, 1);
    verify('reloads', reloadCounts(page), [0, 0]);
  },

  mass_update_should_refresh_the_cards_after_a_subtasks_apply: async () => {
    const page = load();
    blueCards(page);
    await applyAccepted(page, 'subtasks');
    verify('request', page.calls[1].body.add_subtasks, ['Write it']);
    verify('refreshed', page.log.refreshes, [['b', 'e']]);
    verify('reloads', reloadCounts(page), [0, 0]);
  },

  mass_update_should_keep_the_dialog_and_reload_nothing_when_the_apply_is_refused: async () => {
    const page = load();
    blueCards(page);
    await startApply(page, 'color');
    page.respondWith(1, { ok: false, text: () => Promise.resolve(JSON.stringify({ message: 'Nope' })) });
    await page.flush();
    verify('error', page.byId('mu-error').textContent, 'Nope');
    verify('dialog', page.byId('mass-update-dialog').hidden, false);
    verify('on action', page.sections.action.hidden, false);
    verify('nothing refreshed', page.log.refreshes, []);
    verify('reloads', reloadCounts(page), [0, 0]);
    verify('hold released', [page.log.holds, page.log.released], [1, 1]);
  },

  mass_update_should_close_the_dialog_and_reset_after_a_successful_apply: async () => {
    const page = load();
    blueCards(page);
    await applyAccepted(page, 'color');
    verify('dialog', page.byId('mass-update-dialog').hidden, true);
    page.click('mu-apply');
    verify('no request left to apply', page.confirms.length, 1);
    page.open();
    blueCards(page);
    await startApply(page, 'color');
    verify('applies again', page.confirms.length, 2);
  },

  mass_update_should_hold_board_live_while_the_patch_runs: async () => {
    const page = load();
    blueCards(page);
    let finish = null;
    page.hooks.refresh = () => new Promise((resolve) => { finish = resolve; });
    await startApply(page, 'color');
    verify('held while posting', [page.log.holds, page.log.released], [1, 0]);
    page.respond(1, []);
    await page.flush();
    verify('held while patching', [page.log.holds, page.log.released], [1, 0]);
    finish();
    await page.flush();
    verify('released after the patch', [page.log.holds, page.log.released], [1, 1]);
  },

  mass_update_should_reload_when_idle_when_the_patch_throws: async () => {
    const page = load();
    blueCards(page);
    page.hooks.refresh = () => Promise.reject(new Error('patch failed'));
    await applyAccepted(page, 'color');
    verify('reloads', reloadCounts(page), [0, 1]);
    verify('no error shown', page.byId('mu-error').textContent, '');
    verify('dialog', page.byId('mass-update-dialog').hidden, true);
    verify('hold released', [page.log.holds, page.log.released], [1, 1]);
  },

  mass_update_should_cap_the_refreshes_in_flight: async () => {
    let inFlight = 0;
    let peak = 0;
    const seen = [];
    const waiting = [];
    const boardCardById = () => ({});
    const refreshBoardCard = (id, onTotals, strict) => {
      seen.push([id, onTotals, strict]);
      inFlight += 1;
      peak = Math.max(peak, inFlight);
      return new Promise((resolve) => { waiting.push(() => { inFlight -= 1; resolve(); }); });
    };
    const refreshBulkCards = eval('(function () {' + slice('  function refreshBulkCards', '  function bulkColor') + '\n return refreshBulkCards; })()');
    const ids = Array.from({ length: 10 }, (unused, i) => 'id' + i);
    const onTotals = () => {};
    const done = refreshBulkCards(ids, onTotals, true);
    await flushTicks();
    verify('first wave', [seen.length, peak], [6, 6]);
    while (waiting.length) {
      waiting.shift()();
      await flushTicks();
    }
    await done;
    verify('every id refreshed', seen.map((entry) => entry[0]), ids);
    verify('peak', peak, 6);
    verify('totals handed on', seen.every((entry) => entry[1] === onTotals), true);
    verify('strict handed on', seen.every((entry) => entry[2] === true), true);
  },

  mass_update_should_reject_a_strict_card_refresh_that_cannot_fetch_the_card: async () => {
    let fetch = () => Promise.resolve({ ok: false });
    const document = { querySelector: () => null };
    const cssEscape = (s) => s;
    const applyColumnTotals = () => {};
    const refreshBoardCard = eval('(function () {' + slice('  function refreshBoardCard(', '  // A saved entry') + '\n return refreshBoardCard; })()');
    const outcome = (strict) => refreshBoardCard('t1', undefined, strict).then(() => 'resolved', () => 'rejected');
    verify('refused answer, strict', await outcome(true), 'rejected');
    verify('refused answer, lenient', await outcome(false), 'resolved');
    fetch = () => Promise.reject(new Error('offline'));
    verify('network error, strict', await outcome(true), 'rejected');
    verify('network error, lenient', await outcome(false), 'resolved');
  },

  mass_update_should_swap_the_touched_cells_above_the_threshold: async () => {
    const page = load(undefined, { extra: 50 });
    await applyAccepted(page, 'color');
    verify('no card refresh', page.log.refreshes, []);
    verify('one swap per cell', page.log.swaps, [['c1', 'l1'], ['c1', 'l2'], ['c2', 'l1'], ['c3', 'l1']]);
    verify('reloads', reloadCounts(page), [0, 0]);
  },

  mass_update_should_refresh_the_cards_at_exactly_the_threshold: async () => {
    const page = load(undefined, { extra: 45 });
    await applyAccepted(page, 'color');
    verify('refreshed once', page.log.refreshes.length, 1);
    verify('no swaps', page.log.swaps, []);
  },

  mass_update_should_swap_the_cells_one_task_above_the_threshold: async () => {
    const page = load(undefined, { extra: 46 });
    await applyAccepted(page, 'color');
    verify('no card refresh', page.log.refreshes, []);
    verify('swapped', page.log.swaps.length, 4);
  },

  mass_update_should_refresh_the_targets_of_removed_relations: async () => {
    const page = load();
    blueCards(page);
    const removeLink = (p) => {
      p.byId('mu-rel-remove').options = [{ value: JSON.stringify({ kind: 'blocks', target_id: 'd' }), selected: true }];
    };
    await applyAccepted(page, 'relations', removeLink);
    verify('request', page.calls[1].body.remove_links, [{ kind: 'blocks', target_id: 'd' }]);
    verify('picked and removed targets', page.log.refreshes, [['b', 'e', 'd']]);
  },

  mass_update_should_release_the_hold_and_keep_the_dialog_when_the_post_fails: async () => {
    let sends = 0;
    const page = load((send) => (++sends === 1 ? send(false) : Promise.reject(new Error('offline'))));
    blueCards(page);
    await startApply(page, 'color');
    await page.flush();
    verify('error', page.byId('mu-error').textContent, 'Could not apply the update.');
    verify('dialog', page.byId('mass-update-dialog').hidden, false);
    verify('hold released', [page.log.holds, page.log.released], [1, 1]);
    verify('reloads', reloadCounts(page), [0, 0]);
  },

  mass_update_should_sync_funnels_and_marks_once: async () => {
    const page = load();
    page.hooks.refresh = (ids, onTotals) => {
      ids.forEach(() => onTotals('c1', zeroTotals()));
      return Promise.resolve();
    };
    await applyAccepted(page, 'color');
    verify('funnels', page.log.funnels, 1);
    verify('marks', page.log.marks, 1);
  },

  mass_update_should_apply_the_column_totals_once_per_column: async () => {
    const page = load();
    page.hooks.refresh = (ids, onTotals) => {
      onTotals('c1', { count: 0, minutes: 10, overdue: -1 });
      onTotals('c1', { count: 0, minutes: 5, overdue: 0 });
      onTotals('c1', { count: 0, minutes: 0, overdue: -1 });
      onTotals('c2', { count: 0, minutes: 0, overdue: 1 });
      onTotals('c2', { count: 0, minutes: -5, overdue: 1 });
      return Promise.resolve();
    };
    await applyAccepted(page, 'due_dates');
    verify('one call per column', page.log.totals, [['c1', 0, 15, -2], ['c2', 0, -5, 2]]);
  },

  mass_update_should_apply_the_swapped_cell_totals_above_the_threshold: async () => {
    const page = load(undefined, { extra: 50 });
    page.hooks.swap = (column, lane) => {
      if (column === 'c3' && lane === 'l1') {
        lists['c3/l1'].cards[0].dataset.overdue = '1';
        lists['c3/l1'].cards[0].dataset.estimateMinutes = '30';
      }
    };
    await applyAccepted(page, 'color');
    verify('totals', page.log.totals, [['c1', 0, 0, 0], ['c2', 0, 0, 0], ['c3', 0, 30, 1]]);
  },

  mass_update_should_remove_only_the_cards_that_changed_column: async () => {
    const page = load();
    await applyAccepted(page, 'move', moveTo('c3'));
    verify('removed', removedIds(page), ['a', 'b', 'c', 'd']);
    verify('one selection write', page.log.selections, [['e', 'off-page']]);
    verify('one refold', page.log.refolds, 1);
    verify('one lane recount', page.log.laneCounts, 1);
    verify('no per-card removal', page.log.removed, []);
    verify('reloads', reloadCounts(page), [0, 0]);
  },

  mass_update_should_swap_the_old_done_cell_when_a_card_leaves_it: async () => {
    const page = load();
    page.byId('mu-columns').options[1].selected = true;
    await applyAccepted(page, 'move', moveTo('c1'));
    verify('removed', removedIds(page), ['c', 'd']);
    verify('target cell then the old Done cell, once each', page.log.swaps, [['c1', 'l1'], ['c2', 'l1']]);
  },

  mass_update_should_apply_the_column_totals_once_per_column_after_a_move: async () => {
    const page = load();
    sizeCards(page, { a: [10, true], b: [20], c: [5], d: [7], e: [3] });
    page.hooks.swap = (column, lane) => {
      if (column === 'c3' && lane === 'l1') {
        arrive('a', 'c3', 'l1', 10, true);
        arrive('c', 'c3', 'l1', 5);
        arrive('d', 'c3', 'l1', 7);
      }
      if (column === 'c3' && lane === 'l2') arrive('b', 'c3', 'l2', 20);
    };
    await applyAccepted(page, 'move', moveTo('c3'));
    verify('one call per column', page.log.totals, [['c1', -2, -30, -1], ['c2', -2, -12, 0], ['c3', 4, 42, 1]]);
  },

  mass_update_should_not_count_a_removed_card_twice: async () => {
    const page = load();
    page.byId('mu-label').value = 'bug';
    sizeCards(page, { a: [10, true], e: [3] });
    page.hooks.swap = (column, lane) => {
      if (column === 'c2' && lane === 'l1') {
        arrive('a', 'c2', 'l1', 10, true);
        arrive('e', 'c2', 'l1', 3);
      }
    };
    await applyAccepted(page, 'move', moveTo('c2'));
    verify('removed', removedIds(page), ['a', 'e']);
    verify('each column once', page.log.totals, [['c1', -1, -10, -1], ['c3', -1, -3, 0], ['c2', 2, 13, 1]]);
    verify('no per-card removal', page.log.removed, []);
  },

  mass_update_should_remove_the_cards_moved_to_another_board: async () => {
    const page = load();
    blueCards(page);
    sizeCards(page, { b: [20], e: [3] });
    await applyAccepted(page, 'move', (p) => {
      p.byId('mu-move-board').value = 'b2';
      p.byId('mu-move-column').value = 'x9';
    });
    verify('removed', removedIds(page), ['b', 'e']);
    verify('one selection write', page.log.selections, [['a', 'c', 'd', 'off-page']]);
    verify('one refold', page.log.refolds, 1);
    verify('no swaps', page.log.swaps, []);
    verify('totals', page.log.totals, [['c1', -1, -20, 0], ['c3', -1, -3, 0]]);
    verify('no link refresh between plain columns', page.log.refreshes, []);
    verify('no per-card removal', page.log.removed, []);
  },

  mass_update_should_swap_one_cell_per_target_column_and_lane: async () => {
    const page = load();
    await applyAccepted(page, 'move', moveTo('c1'));
    verify('swaps', page.log.swaps, [['c1', 'l1'], ['c1', 'l2'], ['c2', 'l1']]);
  },

  mass_update_should_refresh_the_link_cards_after_a_move_into_a_done_column: async () => {
    const page = load();
    page.byId('mu-label').value = 'bug';
    ['a', 'c', 'd'].forEach((id) => { page.cards.find((card) => card.dataset.taskId === id).links = true; });
    await applyAccepted(page, 'move', moveTo('c2'));
    verify('link cards still on the page', page.log.refreshes[0], ['c', 'd']);
    verify('reloads', reloadCounts(page), [0, 0]);
  },

  mass_update_should_refresh_the_link_cards_after_a_move_into_a_clears_blockers_column: async () => {
    const page = load();
    page.byId('mu-label').value = 'bug';
    page.cards.find((card) => card.dataset.taskId === 'c').links = true;
    await applyAccepted(page, 'move', moveTo('c4'));
    verify('refreshed', page.log.refreshes[0], ['c']);
  },

  mass_update_should_refresh_the_link_cards_after_a_move_out_of_a_done_column: async () => {
    const page = load();
    page.byId('mu-columns').options[1].selected = true;
    page.cards.find((card) => card.dataset.taskId === 'e').links = true;
    await applyAccepted(page, 'move', moveTo('c1'));
    verify('refreshed', page.log.refreshes[0], ['e']);
  },

  mass_update_should_refresh_the_link_cards_after_a_move_to_a_done_column_of_another_board: async () => {
    const page = load();
    page.hooks.columns = [{ id: 'x9', name: 'Finished', is_done: true, clears_blockers: false }];
    page.byId('mu-move-board').value = 'b2';
    page.byId('mu-move-board').handlers.change();
    await page.flush();
    blueCards(page);
    page.cards.find((card) => card.dataset.taskId === 'c').links = true;
    await applyAccepted(page, 'move', moveTo('x9'));
    verify('removed', removedIds(page), ['b', 'e']);
    verify('refreshed', page.log.refreshes[0], ['c']);
  },

  mass_update_should_refresh_the_epic_parents_and_sync_once: async () => {
    const page = load(undefined, { epic: true });
    page.byId('mu-label').value = 'bug';
    page.cards.find((card) => card.dataset.taskId === 'c').links = true;
    await applyAccepted(page, 'move', moveTo('c2'));
    verify('links then epics', page.log.refreshes, [['c'], ['epic1']]);
    verify('funnels', page.log.funnels, 1);
    verify('marks', page.log.marks, 1);
  },

  mass_update_should_not_reload_after_a_move: async () => {
    const page = load();
    await applyAccepted(page, 'move', moveTo('c3'));
    verify('reloads', reloadCounts(page), [0, 0]);
    verify('hold released', [page.log.holds, page.log.released], [1, 1]);
    const broken = load();
    broken.hooks.swap = () => { throw new Error('cell failed'); };
    await applyAccepted(broken, 'move', moveTo('c3'));
    verify('a throwing patch reloads when idle', reloadCounts(broken), [0, 1]);
  },

  mass_update_should_patch_nothing_when_the_move_is_refused: async () => {
    const untouched = (page) => [removedIds(page), page.log.selections, page.log.refolds, page.log.swaps, page.log.totals, page.log.funnels, reloadCounts(page)];
    const refused = load();
    await startApply(refused, 'move', moveTo('c3'));
    refused.respondWith(1, { ok: false, text: () => Promise.resolve(JSON.stringify({ message: 'Nope' })) });
    await refused.flush();
    verify('refused', untouched(refused), [[], [], 0, [], [], 0, [0, 0]]);
    let sends = 0;
    const declined = load((send) => (++sends === 1 ? send(false) : Promise.resolve(null)));
    await startApply(declined, 'move', moveTo('c3'));
    await declined.flush();
    verify('declined at the wip prompt', untouched(declined), [[], [], 0, [], [], 0, [0, 0]]);
  },

  mass_update_should_remove_the_deleted_cards: async () => {
    const page = load();
    blueCards(page);
    await applyAccepted(page, 'delete');
    verify('removed', removedIds(page), ['b', 'e']);
    verify('one selection write', page.log.selections, [['a', 'c', 'd', 'off-page']]);
    verify('one refold', page.log.refolds, 1);
    verify('one lane recount', page.log.laneCounts, 1);
    verify('no per-card removal', page.log.removed, []);
  },

  mass_update_should_drop_deleted_ids_that_are_off_the_page_from_the_selection: async () => {
    const page = load();
    await startApply(page, 'delete');
    page.cards[0].remove();
    page.respond(page.calls.length - 1, []);
    await page.flush();
    verify('one selection write without any deleted id', page.log.selections, [['off-page']]);
  },

  mass_update_should_pass_a_null_anchor_when_the_anchor_card_is_deleted: async () => {
    const deleted = load(undefined, { anchor: 'b' });
    blueCards(deleted);
    await applyAccepted(deleted, 'delete');
    verify('anchor passed', deleted.log.anchors, [null]);
    verify('anchor cleared', deleted.anchor(), null);
    const kept = load(undefined, { anchor: 'a' });
    blueCards(kept);
    await applyAccepted(kept, 'delete');
    verify('anchor left alone', kept.log.anchors, [undefined]);
    verify('anchor kept', kept.anchor(), 'a');
  },

  mass_update_should_apply_the_column_totals_once_per_column_after_a_delete: async () => {
    const page = load();
    sizeCards(page, { a: [10, true], b: [20], c: [5], d: [7], e: [3] });
    await applyAccepted(page, 'delete');
    verify('one call per column', page.log.totals, [['c1', -2, -30, -1], ['c2', -2, -12, 0], ['c3', -1, -3, 0]]);
    verify('no per-card removal', page.log.removed, []);
  },

  mass_update_should_leave_epics_out_of_the_delete_totals: async () => {
    const page = load(undefined, { epic: true });
    sizeCards(page, { a: [10, true], b: [20], epic1: [99, true] });
    await applyAccepted(page, 'delete');
    verify('removed with the epic', removedIds(page).indexOf('epic1') !== -1, true);
    verify('totals without the epic', page.log.totals, [['c1', -2, -30, -1], ['c2', -2, 0, 0], ['c3', -1, 0, 0]]);
  },

  mass_update_should_swap_the_old_done_cell_after_a_delete: async () => {
    const page = load();
    page.byId('mu-columns').options[1].selected = true;
    await applyAccepted(page, 'delete');
    verify('removed', removedIds(page), ['c', 'd']);
    verify('swapped once', page.log.swaps, [['c2', 'l1']]);
    const plain = load();
    blueCards(plain);
    await applyAccepted(plain, 'delete');
    verify('no swap for plain cells', plain.log.swaps, []);
  },

  mass_update_should_refresh_the_link_cards_after_a_delete: async () => {
    const page = load();
    blueCards(page);
    linkCards(page, ['a', 'b', 'd']);
    await applyAccepted(page, 'delete');
    verify('link cards still on the page', page.log.refreshes[0], ['a', 'd']);
    verify('a failed fetch rejects the refresh', page.log.strict, [true, true]);
  },

  mass_update_should_refresh_the_epic_parents_after_a_delete: async () => {
    const page = load(undefined, { epic: true });
    blueCards(page);
    linkCards(page, ['a']);
    await applyAccepted(page, 'delete');
    verify('links then epics', page.log.refreshes, [['a'], ['epic1']]);
    verify('reloads', reloadCounts(page), [0, 0]);
  },

  mass_update_should_sync_funnels_and_marks_once_after_a_delete: async () => {
    const page = load();
    linkCards(page, ['a', 'c']);
    await applyAccepted(page, 'delete');
    verify('funnels', page.log.funnels, 1);
    verify('marks', page.log.marks, 1);
  },

  mass_update_should_reload_when_idle_after_deleting_the_timed_card: async () => {
    const timed = load();
    blueCards(timed);
    timed.hooks.timerTask = 'e';
    await applyAccepted(timed, 'delete');
    verify('removed', removedIds(timed), ['b', 'e']);
    verify('reloads', reloadCounts(timed), [0, 1]);
    const other = load();
    blueCards(other);
    other.hooks.timerTask = 'a';
    await applyAccepted(other, 'delete');
    verify('a timer on a kept card reloads nothing', reloadCounts(other), [0, 0]);
  },

  mass_update_should_reload_when_idle_after_deleting_an_epic: async () => {
    const page = load(undefined, { epic: true });
    await applyAccepted(page, 'delete');
    verify('removed with the epic', removedIds(page).indexOf('epic1') !== -1, true);
    verify('reloads', reloadCounts(page), [0, 1]);
  },

  mass_update_should_not_reload_after_a_delete: async () => {
    const page = load();
    blueCards(page);
    await applyAccepted(page, 'delete');
    verify('removed', removedIds(page), ['b', 'e']);
    verify('reloads', reloadCounts(page), [0, 0]);
    verify('hold released', [page.log.holds, page.log.released], [1, 1]);
  },

  mass_update_should_reload_when_idle_when_a_swap_or_link_refresh_fails: async () => {
    const swapping = load();
    swapping.byId('mu-columns').options[1].selected = true;
    swapping.hooks.swap = () => { throw new Error('cell failed'); };
    await applyAccepted(swapping, 'delete');
    verify('removed before the swap failed', removedIds(swapping), ['c', 'd']);
    verify('a failing swap reloads once', reloadCounts(swapping), [0, 1]);
    const linking = load();
    blueCards(linking);
    linkCards(linking, ['a']);
    linking.hooks.refresh = () => Promise.reject(new Error('refresh failed'));
    await applyAccepted(linking, 'delete');
    verify('removed before the refresh failed', removedIds(linking), ['b', 'e']);
    verify('a failing link refresh reloads once', reloadCounts(linking), [0, 1]);
  },

  mass_update_should_patch_nothing_when_the_delete_is_refused: async () => {
    const page = load();
    await startApply(page, 'delete');
    page.respondWith(1, { ok: false, text: () => Promise.resolve(JSON.stringify({ message: 'Nope' })) });
    await page.flush();
    verify('removed', removedIds(page), []);
    verify('selection', page.log.selections, []);
    verify('refolds', page.log.refolds, 0);
    verify('swaps', page.log.swaps, []);
    verify('refreshes', page.log.refreshes, []);
    verify('totals', page.log.totals, []);
    verify('funnels', page.log.funnels, 0);
    verify('reloads', reloadCounts(page), [0, 0]);
  },
};

const run = async () => {
  for (const name of Object.keys(tests)) {
    try {
      current = name;
      await tests[name]();
    } catch (e) {
      check(name + ' threw', e.stack, null);
    }
  }
  finish();
};

run();

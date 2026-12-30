const { CARD_KIND } = require('../../static/pure.js');
const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const onEndStart = 'onEnd: function (evt) {';
const onEndEnd = '}).catch(function () { window.location.reload(); });';
const onEndText = slice(onEndStart, onEndEnd) + onEndEnd + '\n}';
const secText = slice('var CARD_SEC_DEFAULTS', 'function refreshCardSecStates');

const names = [
  'window', 'document', 'localStorage', 'CARD_KIND', 'moveWithWip', 'markDoneTarget',
  'foldUnderPointer', 'droppedOnCollapsedStrip', 'cardEstimateMinutes', 'declineMove', 'refuseMove',
  'reloadWithRefusal', 'paintSelection', 'updateColumnCount', 'refreshLaneCounts', 'dragging', 'dragGroup',
];
const build = new Function(...names, secText + '\nreturn ({ ' + onEndText + ' });');

const DEFAULT_HIDDEN = { description: true, duedates: false, subtasks: false };
const SECTIONS = Object.keys(DEFAULT_HIDDEN);

function freshCard(id) {
  const bodies = {};
  SECTIONS.forEach((sec) => { bodies[sec] = { hidden: DEFAULT_HIDDEN[sec] }; });
  return {
    bodies,
    getAttribute: (name) => (name === 'data-task-id' ? id : null),
    querySelector: (sel) => {
      const m = /^\[data-sec-body="(\w+)"\]$/.exec(sel);
      return m ? bodies[m[1]] || null : null;
    },
  };
}

function hiddenOf(card) {
  const out = {};
  SECTIONS.forEach((sec) => { out[sec] = card.bodies[sec].hidden; });
  return out;
}

async function drag({ stored = {}, html = 'fresh', fresh = null, doneTarget = false, toColumn = 'c1' }) {
  const state = { reloads: 0, counts: [], replacedWith: null, moves: 0 };
  const store = { ...stored };
  const card = {
    dataset: { taskId: 't1', kind: '' },
    replaceWith: (f) => { state.replacedWith = f; },
  };
  const list = (columnId, done) => ({
    dataset: { columnId },
    closest: () => (done ? {} : null),
    querySelectorAll: () => [card],
  });
  const fromList = list('c1', false);
  const toList = list(toColumn, doneTarget);
  const window = {
    setTimeout: () => 0,
    location: { reload: () => { state.reloads++; } },
  };
  const document = {
    createElement: () => {
      const tmp = {};
      Object.defineProperty(tmp, 'innerHTML', {
        set: () => { tmp.firstElementChild = fresh; },
      });
      return tmp;
    },
  };
  const localStorage = { getItem: (k) => (k in store ? store[k] : null) };
  const moveWithWip = () => {
    state.moves++;
    return Promise.resolve({ ok: true, text: () => Promise.resolve(html) });
  };
  const noop = () => {};
  const handler = build(window, document, localStorage, CARD_KIND, moveWithWip, noop,
    () => null, () => false, () => 0, noop, noop, noop, noop,
    (col, n) => { state.counts.push([col, n]); }, noop, false, null);
  const result = handler.onEnd({ item: card, from: fromList, to: toList, oldDraggableIndex: 0, newDraggableIndex: 0 });
  await new Promise((r) => setImmediate(r));
  return { state, card, result };
}

const key = (id) => 'pomb.cardsec.' + id;

(async () => {
  {
    const fresh = freshCard('t1');
    const { state, result } = await drag({
      fresh,
      stored: {
        [key('t1')]: JSON.stringify({ description: true }),
        [key('t2')]: JSON.stringify({ subtasks: false, duedates: false, description: true }),
      },
    });
    check('drag_swap_should_keep_an_opened_section_open: the stored description is shown',
      hiddenOf(fresh), { description: false, duedates: false, subtasks: false });
    check('drag_swap_should_keep_an_opened_section_open: the fresh card replaced the old one', state.replacedWith === fresh, true);
    check('drag_swap_should_keep_an_opened_section_open: no reload', state.reloads, 0);
    check('drag_swap_should_keep_an_opened_section_open: onEnd returns nothing', result, undefined);
  }
  {
    const fresh = freshCard('t1');
    const { state } = await drag({
      fresh,
      stored: {
        [key('t1')]: JSON.stringify({ subtasks: false, duedates: false }),
        [key('t2')]: JSON.stringify({ subtasks: true, duedates: true, description: true }),
      },
    });
    check('drag_swap_should_keep_a_folded_section_folded: the stored folds are hidden',
      hiddenOf(fresh), { description: true, duedates: true, subtasks: true });
    check('drag_swap_should_keep_a_folded_section_folded: the fresh card replaced the old one', state.replacedWith === fresh, true);
    check('drag_swap_should_keep_a_folded_section_folded: no reload', state.reloads, 0);
  }
  {
    const fresh = freshCard('t1');
    const { state } = await drag({
      fresh,
      toColumn: 'c2',
      stored: {
        [key('t1')]: JSON.stringify({ description: true, subtasks: false }),
        [key('t2')]: JSON.stringify({ duedates: false }),
      },
    });
    check('drag_swap_should_keep_the_section_state_after_a_column_move: the stored state is applied',
      hiddenOf(fresh), { description: false, duedates: false, subtasks: true });
    check('drag_swap_should_keep_the_section_state_after_a_column_move: both column counts change',
      state.counts, [['c1', -1], ['c2', 1]]);
    check('drag_swap_should_keep_the_section_state_after_a_column_move: the fresh card replaced the old one',
      state.replacedWith === fresh, true);
    check('drag_swap_should_keep_the_section_state_after_a_column_move: no reload', state.reloads, 0);
  }
  {
    const { state } = await drag({ fresh: null, html: '', stored: { [key('t1')]: JSON.stringify({ description: true }) } });
    check('drag_swap_should_not_throw_for_an_empty_fragment: nothing replaces the card', state.replacedWith, null);
    check('drag_swap_should_not_throw_for_an_empty_fragment: no reload, so no error reached the catch', state.reloads, 0);
    check('drag_swap_should_not_throw_for_an_empty_fragment: the move was sent once', state.moves, 1);
  }
  {
    const fresh = freshCard('t1');
    const { state } = await drag({
      fresh,
      stored: { [key('t1')]: '{not json', [key('t2')]: JSON.stringify({ description: true }) },
    });
    check('drag_swap_should_use_the_defaults_for_a_corrupt_stored_state: the card keeps the server default',
      hiddenOf(fresh), DEFAULT_HIDDEN);
    check('drag_swap_should_use_the_defaults_for_a_corrupt_stored_state: the fresh card replaced the old one',
      state.replacedWith === fresh, true);
    check('drag_swap_should_use_the_defaults_for_a_corrupt_stored_state: no reload', state.reloads, 0);
  }
  {
    const fresh = freshCard('t1');
    const { state } = await drag({
      fresh,
      doneTarget: true,
      stored: { [key('t1')]: JSON.stringify({ description: true }) },
    });
    check('drag_swap_should_reload_without_section_state_for_a_done_crossing: the board reloads once', state.reloads, 1);
    check('drag_swap_should_reload_without_section_state_for_a_done_crossing: the card is not swapped',
      state.replacedWith, null);
    check('drag_swap_should_reload_without_section_state_for_a_done_crossing: no section state applied',
      hiddenOf(fresh), DEFAULT_HIDDEN);
  }
  finish();
})();

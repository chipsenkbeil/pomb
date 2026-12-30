const { slice } = require('./support/slice.js');
const { check, finish } = require('./support/check.js');

const src = slice('  function afterTimeEntrySaved(', '  const boardCardById');

const makeWorld = ({ modal = false, board = true, logOpen = false } = {}) => {
  const world = { refreshed: [], marked: [], logs: 0, logReloads: 0, reloads: 0, dirty: false };
  const stubs = {
    document: {
      querySelector: (selector) => (selector === '.board-wrap' && board ? {} : null),
      getElementById: (id) => (id === 'timer-log-overlay' ? { hidden: !logOpen } : null),
    },
    window: { location: { reload: () => { world.reloads += 1; } } },
    modalTaskId: () => (modal ? 'M' : null),
    markModalEdit: (id) => { world.marked.push(id); },
    refreshModalLog: () => { world.logs += 1; },
    refreshBoardCard: (id) => { world.refreshed.push(id); },
    TimerLogPage: { reload: () => { world.logReloads += 1; } },
  };
  const body = [
    'let modalDirty = false;',
    src,
    'return { afterTimeEntrySaved, dirty: () => modalDirty };',
  ].join('\n');
  const built = new Function(...Object.keys(stubs), body)(...Object.values(stubs));
  world.run = (ids, logShown) => {
    built.afterTimeEntrySaved(ids, logShown);
    world.dirty = built.dirty();
    return world;
  };
  return world;
};

const outcome = (w) => [w.refreshed, w.marked, w.logs, w.logReloads, w.reloads, w.dirty];

check('time_entry_should_refresh_the_card_on_a_board', outcome(makeWorld().run(['A'], false)), [['A'], [], 0, 0, 0, false]);
check('time_entry_should_refresh_the_old_and_new_card_once', outcome(makeWorld().run(['A', 'B'], false)), [['A', 'B'], [], 0, 0, 0, false]);
check('time_entry_should_refresh_a_card_once_when_the_task_is_unchanged', outcome(makeWorld().run(['A', 'A'], false)), [['A'], [], 0, 0, 0, false]);
check('time_entry_should_refresh_a_card_once_when_ids_differ_in_type', outcome(makeWorld().run([1, '1'], false)), [['1'], [], 0, 0, 0, false]);
check('time_entry_should_reload_the_log_when_it_is_open_and_not_flagged', outcome(makeWorld({ logOpen: true }).run(['A'], false)), [[], [], 0, 1, 0, false]);
check('time_entry_should_reload_a_page_without_a_board', outcome(makeWorld({ board: false }).run(['A'], false)), [[], [], 0, 0, 1, false]);
check('time_entry_should_reload_the_log_when_it_is_showing', outcome(makeWorld().run(['A', 'B'], true)), [[], [], 0, 1, 0, false]);
check('time_entry_should_mark_the_modal_when_it_is_open', outcome(makeWorld({ modal: true }).run(['A', 'B'], true)), [[], ['A', 'B'], 1, 0, 0, true]);

finish();

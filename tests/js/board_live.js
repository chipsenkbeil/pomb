const { boardEventPlan, heldBoardPlan } = require('../../static/pure.js');

const { check, finish } = require('./support/check.js');

const cards = { t1: 'c1', t2: 'c2' };
const plan = (parts) => ({ refresh: [], reload: false, insert: [], move: [], remove: [], ...parts });

check('plan_should_refresh_an_updated_card',
  boardEventPlan([{ kind: 'task_updated', task_id: 't1', column_id: 'c1' }], cards), plan({ refresh: ['t1'] }));
check('plan_should_refresh_a_commented_card_once',
  boardEventPlan([{ kind: 'comment_added', task_id: 't2', column_id: 'c2' }, { kind: 'task_updated', task_id: 't2', column_id: 'c2' }], cards),
  plan({ refresh: ['t2'] }));
check('plan_should_skip_a_move_this_page_made',
  boardEventPlan([{ kind: 'task_moved', task_id: 't1', column_id: 'c1', from_column_id: 'c2' }], cards), plan({}));
check('plan_should_move_a_card_to_another_column',
  boardEventPlan([{ kind: 'task_moved', task_id: 't1', column_id: 'c2', from_column_id: 'c1' }], cards),
  plan({ move: ['t1'] }));
check('plan_should_insert_an_added_task',
  boardEventPlan([{ kind: 'task_added', task_id: 't9', column_id: 'c1' }], cards), plan({ insert: ['t9'] }));
check('plan_should_keep_an_insert_through_a_later_update',
  boardEventPlan([{ kind: 'task_added', task_id: 't9', column_id: 'c1' }, { kind: 'task_updated', task_id: 't9', column_id: 'c1' }], cards),
  plan({ insert: ['t9'] }));
check('plan_should_insert_nothing_for_an_added_task_the_page_holds',
  boardEventPlan([{ kind: 'task_added', task_id: 't1', column_id: 'c1' }], cards), plan({}));
check('plan_should_insert_a_card_moved_in_from_off_the_page',
  boardEventPlan([{ kind: 'task_moved', task_id: 't9', column_id: 'c1', from_column_id: 'c3' }], cards),
  plan({ insert: ['t9'] }));
check('plan_should_remove_a_deleted_card_on_the_page',
  boardEventPlan([{ kind: 'task_deleted', task_id: 't1', column_id: 'c1' }], cards), plan({ remove: ['t1'] }));
check('plan_should_remove_a_card_moved_off_the_board',
  boardEventPlan([{ kind: 'task_moved', task_id: 't1', from_column_id: 'c1' }], cards), plan({ remove: ['t1'] }));
check('plan_should_drop_an_insert_for_a_card_deleted_in_the_same_batch',
  boardEventPlan([{ kind: 'task_added', task_id: 't9', column_id: 'c1' }, { kind: 'task_deleted', task_id: 't9', column_id: 'c1' }], cards),
  plan({}));
check('plan_should_move_a_card_once_for_two_moves',
  boardEventPlan([
    { kind: 'task_moved', task_id: 't1', column_id: 'c2', from_column_id: 'c1' },
    { kind: 'task_moved', task_id: 't1', column_id: 'c3', from_column_id: 'c2' },
  ], cards),
  plan({ move: ['t1'] }));
check('plan_should_list_a_moved_then_deleted_card_in_both',
  boardEventPlan([
    { kind: 'task_moved', task_id: 't1', column_id: 'c2', from_column_id: 'c1' },
    { kind: 'task_deleted', task_id: 't1', column_id: 'c2' },
  ], cards),
  plan({ move: ['t1'], remove: ['t1'] }));
check('plan_should_plan_nothing_for_a_deleted_card_off_the_page',
  boardEventPlan([{ kind: 'task_deleted', task_id: 'zz', column_id: 'c1' }], cards), plan({}));
check('plan_should_ignore_an_unknown_card',
  boardEventPlan([{ kind: 'task_updated', task_id: 'zz', column_id: 'c1' }, { kind: 'comment_added', task_id: 'zz', column_id: 'c1' }], cards),
  plan({}));
check('plan_should_merge_refresh_and_insert',
  boardEventPlan([{ kind: 'task_updated', task_id: 't1', column_id: 'c1' }, { kind: 'task_added', task_id: 't9', column_id: 'c1' }], cards),
  plan({ refresh: ['t1'], insert: ['t9'] }));
check('plan_should_not_reload_for_a_placement',
  [
    boardEventPlan([{ kind: 'task_added', task_id: 't9', column_id: 'c1' }], cards).reload,
    boardEventPlan([{ kind: 'task_moved', task_id: 't1', column_id: 'c2' }], cards).reload,
    boardEventPlan([{ kind: 'task_deleted', task_id: 't1', column_id: 'c1' }], cards).reload,
  ],
  [false, false, false]);
check('plan_should_give_nothing_for_an_empty_list', boardEventPlan([], cards), plan({}));

check('held_plan_should_dedupe_a_card_named_in_two_batches',
  heldBoardPlan([plan({ insert: ['t9'] }), plan({ insert: ['t9'], refresh: ['t1'] })], cards),
  plan({ insert: ['t9'], refresh: ['t1'] }));
check('held_plan_should_move_a_card_the_page_holds',
  heldBoardPlan([plan({ move: ['t1'] }), plan({ move: ['t1'] })], cards), plan({ move: ['t1'] }));
check('held_plan_should_let_a_place_after_a_remove_decide_by_fetch',
  heldBoardPlan([plan({ remove: ['t1'] }), plan({ insert: ['t1'] })], cards), plan({ move: ['t1'] }));
check('held_plan_should_skip_a_remove_and_a_refresh_for_a_card_off_the_page',
  heldBoardPlan([plan({ remove: ['zz'], refresh: ['yy'] })], cards), plan({}));
check('held_plan_should_not_refresh_a_card_it_places',
  heldBoardPlan([plan({ refresh: ['t1'] }), plan({ move: ['t1'] })], cards), plan({ move: ['t1'] }));
check('held_plan_should_not_refresh_a_card_it_removes',
  heldBoardPlan([plan({ refresh: ['t1'] }), plan({ remove: ['t1'] })], cards), plan({ remove: ['t1'] }));

finish();

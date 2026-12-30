const { boardEventPlan } = require('../../static/pure.js');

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
  plan({ reload: true, move: ['t1'] }));
check('plan_should_insert_an_added_task',
  boardEventPlan([{ kind: 'task_added', task_id: 't9', column_id: 'c1' }], cards), plan({ reload: true, insert: ['t9'] }));
check('plan_should_keep_an_insert_through_a_later_update',
  boardEventPlan([{ kind: 'task_added', task_id: 't9', column_id: 'c1' }, { kind: 'task_updated', task_id: 't9', column_id: 'c1' }], cards),
  plan({ reload: true, insert: ['t9'] }));
check('plan_should_insert_nothing_for_an_added_task_the_page_holds',
  boardEventPlan([{ kind: 'task_added', task_id: 't1', column_id: 'c1' }], cards), plan({}));
check('plan_should_insert_a_card_moved_in_from_off_the_page',
  boardEventPlan([{ kind: 'task_moved', task_id: 't9', column_id: 'c1', from_column_id: 'c3' }], cards),
  plan({ reload: true, insert: ['t9'] }));
check('plan_should_remove_a_deleted_card_on_the_page',
  boardEventPlan([{ kind: 'task_deleted', task_id: 't1', column_id: 'c1' }], cards), plan({ reload: true, remove: ['t1'] }));
check('plan_should_remove_a_card_moved_off_the_board',
  boardEventPlan([{ kind: 'task_moved', task_id: 't1', from_column_id: 'c1' }], cards), plan({ reload: true, remove: ['t1'] }));
check('plan_should_drop_an_insert_for_a_card_deleted_in_the_same_batch',
  boardEventPlan([{ kind: 'task_added', task_id: 't9', column_id: 'c1' }, { kind: 'task_deleted', task_id: 't9', column_id: 'c1' }], cards),
  plan({}));
check('plan_should_move_a_card_once_for_two_moves',
  boardEventPlan([
    { kind: 'task_moved', task_id: 't1', column_id: 'c2', from_column_id: 'c1' },
    { kind: 'task_moved', task_id: 't1', column_id: 'c3', from_column_id: 'c2' },
  ], cards),
  plan({ reload: true, move: ['t1'] }));
check('plan_should_plan_nothing_for_a_deleted_card_off_the_page',
  boardEventPlan([{ kind: 'task_deleted', task_id: 'zz', column_id: 'c1' }], cards), plan({}));
check('plan_should_ignore_an_unknown_card',
  boardEventPlan([{ kind: 'task_updated', task_id: 'zz', column_id: 'c1' }, { kind: 'comment_added', task_id: 'zz', column_id: 'c1' }], cards),
  plan({}));
check('plan_should_merge_refresh_and_reload',
  boardEventPlan([{ kind: 'task_updated', task_id: 't1', column_id: 'c1' }, { kind: 'task_added', task_id: 't9', column_id: 'c1' }], cards),
  plan({ refresh: ['t1'], reload: true, insert: ['t9'] }));
check('plan_should_reload_while_it_lists_a_placement',
  [
    boardEventPlan([{ kind: 'task_added', task_id: 't9', column_id: 'c1' }], cards).reload,
    boardEventPlan([{ kind: 'task_moved', task_id: 't1', column_id: 'c2' }], cards).reload,
    boardEventPlan([{ kind: 'task_deleted', task_id: 't1', column_id: 'c1' }], cards).reload,
  ],
  [true, true, true]);
check('plan_should_give_nothing_for_an_empty_list', boardEventPlan([], cards), plan({}));

finish();

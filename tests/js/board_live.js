const { boardEventPlan } = require('../../static/pure.js');

const { check, finish } = require('./support/check.js');

const cards = { t1: 'c1', t2: 'c2' };

check('plan_should_refresh_an_updated_card',
  boardEventPlan([{ kind: 'task_updated', task_id: 't1', column_id: 'c1' }], cards), { refresh: ['t1'], reload: false });
check('plan_should_refresh_a_commented_card_once',
  boardEventPlan([{ kind: 'comment_added', task_id: 't2', column_id: 'c2' }, { kind: 'task_updated', task_id: 't2', column_id: 'c2' }], cards),
  { refresh: ['t2'], reload: false });
check('plan_should_skip_a_move_this_page_made',
  boardEventPlan([{ kind: 'task_moved', task_id: 't1', column_id: 'c1', from_column_id: 'c2' }], cards), { refresh: [], reload: false });
check('plan_should_reload_for_a_foreign_move',
  boardEventPlan([{ kind: 'task_moved', task_id: 't1', column_id: 'c2', from_column_id: 'c1' }], cards), { refresh: [], reload: true });
check('plan_should_reload_for_an_added_task',
  boardEventPlan([{ kind: 'task_added', task_id: 't9', column_id: 'c1' }], cards), { refresh: [], reload: true });
check('a deleted card on the page reloads the board',
  boardEventPlan([{ kind: 'task_deleted', task_id: 't1', column_id: 'c1' }], cards), { refresh: [], reload: true });
check('a deleted card off the page plans nothing',
  boardEventPlan([{ kind: 'task_deleted', task_id: 'zz', column_id: 'c1' }], cards), { refresh: [], reload: false });
check('plan_should_ignore_an_unknown_card',
  boardEventPlan([{ kind: 'task_updated', task_id: 'zz', column_id: 'c1' }, { kind: 'comment_added', task_id: 'zz', column_id: 'c1' }], cards),
  { refresh: [], reload: false });
check('plan_should_merge_refresh_and_reload',
  boardEventPlan([{ kind: 'task_updated', task_id: 't1', column_id: 'c1' }, { kind: 'task_added', task_id: 't9', column_id: 'c1' }], cards),
  { refresh: ['t1'], reload: true });
check('plan_should_give_nothing_for_an_empty_list', boardEventPlan([], cards), { refresh: [], reload: false });

finish();

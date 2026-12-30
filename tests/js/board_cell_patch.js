const { check, finish } = require('./support/check.js');
const { fragment, freshPage, plan, settle } = require('./board_live_patch.js');

const notPlaceable = (id, column) => fragment(id, column, 's1', '', 60, { placeable: '0' });

const run = async () => {
  let w = freshPage();
  w.cellReplies['c2|s1'] = '<swapped c2>';
  w.replies.t1 = notPlaceable('t1', 'c2');
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  check('apply_should_swap_the_cell_for_a_placement_that_is_not_placeable',
    [w.list('c2', 's1').innerHTML, w.cellFetched, w.counts, w.order('c1', 's1'), w.reloads],
    ['<swapped c2>', ['c2|s1'], [['c1', -1, -60], ['c2', 1, 60]], ['t2'], 0]);

  w = freshPage();
  w.cellReplies['c3|s1'] = '<swapped c3>';
  w.BoardLive.apply(plan({ remove: ['d1'] }));
  await settle();
  const removed = [w.list('c3', 's1').innerHTML, w.cellFetched, w.counts, w.reloads];
  w = freshPage();
  w.cellReplies['c3|s1'] = '<swapped c3>';
  w.BoardLive.apply(plan(), [{ kind: 'task_deleted', task_id: 'd1', column_id: 'c3' }]);
  await settle();
  const deleted = [w.list('c3', 's1').innerHTML, w.cellFetched, w.counts, w.reloads];
  w = freshPage();
  w.list('c1', 's1').dataset.sorted = '1';
  w.cellReplies['c1|s1'] = '<swapped c1>';
  w.BoardLive.apply(plan({ remove: ['t2'] }));
  await settle();
  const sorted = [w.list('c1', 's1').innerHTML, w.cellFetched, w.counts, w.reloads];
  check('apply_should_swap_the_cell_when_a_card_leaves_a_done_list',
    [removed, deleted, sorted],
    [
      ['<swapped c3>', ['c3|s1'], [['c3', -1, -10]], 0],
      ['<swapped c3>', ['c3|s1'], [['c3', -1, -10]], 0],
      ['<swapped c1>', ['c1|s1'], [['c1', -1, -30]], 0],
    ]);

  w = freshPage();
  const folded = w.list('c2', 's1');
  w.cellReplies['c2|s1'] = '<swapped c2>';
  w.replies.t1 = notPlaceable('t1', 'c2');
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  check('apply_should_keep_the_list_element_and_its_hidden_state',
    [w.list('c2', 's1') === folded, folded.hidden, w.lists.length],
    [true, true, 3]);

  const paged = [];
  for (const filtering of [true, false]) {
    w = freshPage();
    w.filtering = filtering;
    w.cellReplies['c3|s1'] = '<swapped c3>';
    w.BoardLive.apply(plan({ remove: ['d1'] }));
    await settle();
    paged.push([w.paged, w.filters, w.refolds]);
  }
  check('apply_should_page_a_done_list_under_a_filter', paged, [[[['c3', false]], 1, 3], [[], 0, 2]]);

  w = freshPage();
  w.cellReplies['c3|s1'] = '<swapped c3>';
  w.replies.d1 = fragment('d1', 'c1', 's1', '', 10);
  w.BoardLive.apply(plan({ move: ['d1'] }));
  await settle();
  check('apply_should_swap_the_old_done_cell_when_a_card_moves_out',
    [w.cellFetched, w.order('c1', 's1'), w.order('c3', 's1'), w.counts, w.reloads],
    [['c3|s1'], ['d1', 't1', 't2'], [], [['c3', -1, -10], ['c1', 1, 10]], 0]);

  w = freshPage();
  w.list('c1', 's1').dataset.sorted = '1';
  w.cellReplies['c1|s1'] = '<swapped c1>';
  w.replies.t1 = notPlaceable('t1', 'c1');
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  check('apply_should_swap_a_sorted_cell_once_when_a_card_stays_in_it',
    [w.cellFetched, w.reloads],
    [['c1|s1'], 0]);

  w = freshPage();
  w.cellReplies['c3|s1'] = '<swapped c3>';
  w.cellReplies['c2|s1'] = '<swapped c2>';
  w.replies.d1 = notPlaceable('d1', 'c2');
  w.BoardLive.apply(plan({ move: ['d1'] }));
  await settle();
  check('apply_should_swap_both_cells_when_a_card_moves_out_of_a_done_cell_to_an_unplaceable_one',
    [w.cellFetched, w.list('c2', 's1').innerHTML, w.list('c3', 's1').innerHTML, w.reloads],
    [['c2|s1', 'c3|s1'], '<swapped c2>', '<swapped c3>', 0]);

  w = freshPage();
  w.cellReplies['c2|s1'] = '<swapped c2>';
  w.replies.t1 = notPlaceable('t1', 'c2');
  w.onCell = () => { w.lists.splice(w.lists.indexOf(w.list('c2', 's1')), 1); };
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  check('apply_should_reload_when_the_cell_list_has_gone', [w.cellFetched, w.reloads], [['c2|s1'], 1]);

  w = freshPage();
  w.cellReplies['c2|s1'] = '<swapped c2>';
  w.replies.t1 = notPlaceable('t1', 'c2');
  w.onCell = () => { w.setDragging(true); };
  w.BoardLive.apply(plan({ move: ['t1'] }));
  await settle();
  w.onCell = null;
  w.setDragging(false);
  w.clock.advance(10000);
  await settle();
  check('apply_should_fetch_the_cell_again_when_a_drag_began_before_it_arrived',
    [w.cellFetched, w.list('c2', 's1').innerHTML, w.reloads],
    [['c2|s1', 'c2|s1'], '<swapped c2>', 0]);

  const failures = [];
  for (const reply of [500, 404]) {
    w = freshPage();
    w.cellReplies['c2|s1'] = reply;
    w.replies.t1 = notPlaceable('t1', 'c2');
    w.BoardLive.apply(plan({ move: ['t1'] }));
    await settle();
    failures.push(w.reloads);
  }
  check('apply_should_reload_when_the_cell_fetch_fails', failures, [1, 1]);

  finish();
};

run();

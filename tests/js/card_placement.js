const { cardInsertIndex } = require('../../static/pure.js');

const { check, finish } = require('./support/check.js');

const ids = ['a', 'b', 'c'];

check('placement_should_follow_the_card_it_comes_after', cardInsertIndex(ids, 'b'), 2);
check('placement_should_start_the_list_when_none_precedes', cardInsertIndex(ids, ''), 0);
check('placement_should_give_minus_one_when_the_card_before_is_missing', cardInsertIndex(ids, 'zz'), -1);

finish();

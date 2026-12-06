const { markdownToolbarEdit } = require('../../static/pure.js');

const { check, finish } = require('./support/check.js');

const edit = (text, start, end, action) => markdownToolbarEdit(text, start, end, action);
const at = (value, start, end) => ({ value, start, end });

check('bold_wraps_the_selection_in_asterisks', edit('a word b', 2, 6, 'bold'), at('a **word** b', 4, 8));
check('italic_wraps_the_selection_in_underscores', edit('a word b', 2, 6, 'italic'), at('a _word_ b', 3, 7));

check('an_empty_selection_gets_placeholder_text_for_bold', edit('ab', 1, 1, 'bold'), at('a**bold text**b', 3, 12));
check('an_empty_selection_gets_placeholder_text_for_italic', edit('', 0, 0, 'italic'), at('_italic text_', 1, 12));
check('an_empty_selection_gets_placeholder_text_for_link', edit('', 0, 0, 'link'), at('[link text](https://)', 1, 10));

check('heading_and_link_edit_the_line_and_the_selection_link', edit('see docs', 4, 8, 'link'), at('see [docs](https://)', 5, 9));
check('heading_and_link_edit_the_line_and_the_selection_caret_line', edit('one\ntwo', 5, 5, 'heading'), at('one\n## two', 8, 8));
check('heading_and_link_edit_the_line_and_the_selection_every_line', edit('a\nb', 0, 3, 'heading'), at('## a\n## b', 3, 9));

check('a_list_marks_the_first_line_at_offset_zero', edit('\nx', 0, 0, 'list'), at('- \nx', 2, 2));
check('a_list_marks_every_selected_line', edit('a\nb\nc', 0, 3, 'list'), at('- a\n- b\nc', 2, 7));
check('an_unknown_action_leaves_the_text_and_selection', edit('a', 0, 1, 'nope'), at('a', 0, 1));

finish();

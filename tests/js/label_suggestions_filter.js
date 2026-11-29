const { labelSuggestionsMatching } = require('../../static/pure.js');

const { check, finish } = require('./support/check.js');

const labels = ['Bug', 'bugfix', 'Docs', 'urgent'];

check('label_suggestions_should_filter_as_you_type_ignoring_case',
  labelSuggestionsMatching(labels, 'BUG'), ['Bug', 'bugfix']);
check('label_suggestions_should_filter_as_you_type_by_substring',
  labelSuggestionsMatching(labels, 'rge'), ['urgent']);
check('label_suggestions_should_filter_as_you_type_to_nothing',
  labelSuggestionsMatching(labels, 'zzz'), []);
check('label_suggestions_should_filter_as_you_type_trimming_spaces',
  labelSuggestionsMatching(labels, ' docs '), ['Docs']);
check('label_suggestions_should_filter_as_you_type_show_all_when_cleared',
  labelSuggestionsMatching(labels, ''), labels);

finish();

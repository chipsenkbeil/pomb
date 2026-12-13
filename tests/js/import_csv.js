const { parseCsv, importRowsFromTable } = require('../../static/pure.js');

const { check, finish } = require('./support/check.js');

check('csv_quoted_fields_keep_commas_quotes_and_newlines',
  parseCsv('a,"b,c","say ""hi""","line1\nline2"\nx,y,z,w'),
  [['a', 'b,c', 'say "hi"', 'line1\nline2'], ['x', 'y', 'z', 'w']]);
check('csv_a_quoted_empty_cell_stays_empty_and_blank_lines_are_skipped',
  parseCsv('a,"",c\n\n,,\nd,e,f\n'),
  [['a', '', 'c'], ['d', 'e', 'f']]);
check('csv_reads_crlf_and_drops_the_byte_order_mark',
  parseCsv('﻿Task,Column\r\nOne,Todo\r\nTwo,Done'),
  [['Task', 'Column'], ['One', 'Todo'], ['Two', 'Done']]);
check('csv_reads_a_lone_carriage_return_as_a_row_end',
  parseCsv('a,b\rc,d'),
  [['a', 'b'], ['c', 'd']]);
check('csv_keeps_a_carriage_return_inside_quotes',
  parseCsv('"a\r\nb",c'),
  [['a\r\nb', 'c']]);

const header = [
  'Number',
  'Task',
  'Description',
  'Column',
  'Swimlane',
  'Color',
  'Labels',
  'Due date',
  'Estimate (h)',
  'Points',
  'Size (pomodori)',
];

check('export_headers_map_to_the_import_fields',
  importRowsFromTable([
    header,
    ['7', 'Write docs', 'Some\ntext', 'To do', 'Main', 'Red', 'a, b', '2026-12-01 09:30 AM', '1.5', '3', '2'],
  ]),
  {
    rows: [{
      name: 'Write docs',
      description: 'Some\ntext',
      column: 'To do',
      swimlane: 'Main',
      color: 'Red',
      labels: ['a', 'b'],
      due_at: '2026-12-01 09:30',
      estimate_hours: 1.5,
      points: 3,
    }],
    error: '',
  });
check('export_due_dates_read_back_as_24_hour_times',
  importRowsFromTable([
    ['Task', 'Due date'],
    ['a', '2026-12-01 12:05 AM'],
    ['b', '2026-12-01 12:05 PM (Done)'],
    ['c', '2026-12-01 11:59 PM'],
    ['d', '2026-12-01'],
  ]),
  {
    rows: [
      { name: 'a', due_at: '2026-12-01 00:05' },
      { name: 'b', due_at: '2026-12-01 12:05' },
      { name: 'c', due_at: '2026-12-01 23:59' },
      { name: 'd', due_at: '2026-12-01' },
    ],
    error: '',
  });
check('export_headers_leave_empty_cells_out_and_keep_the_name',
  importRowsFromTable([
    ['Task', 'Description', 'Labels', 'Estimate (h)', 'Points', 'Due date'],
    ['  Plain  ', '', ' , ', '', 'abc'],
    ['Short'],
  ]),
  { rows: [{ name: 'Plain' }, { name: 'Short' }], error: '' });
check('export_descriptions_keep_their_whitespace_and_blank_ones_are_left_out',
  importRowsFromTable([
    ['Task', 'Description'],
    ['a', '  indented\n'],
    ['b', '   '],
  ]),
  { rows: [{ name: 'a', description: '  indented\n' }, { name: 'b' }], error: '' });
check('export_headers_ignore_surrounding_spaces_and_keep_the_first_duplicate',
  importRowsFromTable([[' Task ', 'Task', 'Number'], ['first', 'second', '1']]),
  { rows: [{ name: 'first' }], error: '' });
check('export_rows_with_an_empty_task_keep_their_other_cells',
  importRowsFromTable([['Task', 'Description'], ['', 'desc']]),
  { rows: [{ name: '', description: 'desc' }], error: '' });
check('export_headers_ignore_unknown_columns_and_unrelated_case',
  importRowsFromTable([['task', 'Task', 'Number'], ['x', 'Real', '1']]),
  { rows: [{ name: 'Real' }], error: '' });
check('export_headers_ignore_object_prototype_names',
  importRowsFromTable([['constructor', 'Task'], ['x', 'Real']]),
  { rows: [{ name: 'Real' }], error: '' });

check('pomb_export_carries_responsible_and_subtasks',
  importRowsFromTable([
    ['Task', 'Responsible', 'Subtasks'],
    ['Ship it', 'alex', '[X] Write\n[  ] Review\n[  ] Deploy'],
  ]),
  {
    rows: [{
      name: 'Ship it',
      responsible: 'alex',
      subtasks: '[X] Write\n[  ] Review\n[  ] Deploy',
    }],
    error: '',
  });
check('a_members_column_is_left_out_of_the_rows',
  importRowsFromTable([
    ['Task', 'Members'],
    ['Ship it', 'sam, alex'],
  ]),
  { rows: [{ name: 'Ship it' }], error: '' });
check('a_blank_responsible_cell_sends_no_responsible',
  importRowsFromTable([
    ['Task', 'Responsible', 'Subtasks'],
    ['Blank', '  ', ''],
    ['Short'],
  ]),
  { rows: [{ name: 'Blank' }, { name: 'Short' }], error: '' });

const refused = (message) => ({ rows: [], error: message });
check('a_file_without_a_task_column_is_refused',
  importRowsFromTable([['Name', 'Column'], ['One', 'Todo']]),
  refused('This file has no Task column, so it is not a Pomb export.'));
check('a_file_with_no_content_is_refused', importRowsFromTable([]),
  refused('This file has no Task column, so it is not a Pomb export.'));
check('a_file_with_only_a_header_is_refused', importRowsFromTable([['Task', 'Column']]),
  refused('This file has no tasks to import.'));

const roundTrip = importRowsFromTable(parseCsv('﻿Task,Labels,Points\r\n"Q, ""A""","x, y",2\r\n'));
check('an_exported_file_reads_back_to_the_same_values', roundTrip,
  { rows: [{ name: 'Q, "A"', labels: ['x', 'y'], points: 2 }], error: '' });

finish();

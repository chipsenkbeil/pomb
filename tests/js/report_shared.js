// The helpers every report page shares: the default target column and the owner options. Run with
// node against static/app.js; exits 1 on any failure:
//   node tests/js/report_shared.js static/app.js
const src = require('fs').readFileSync(process.argv[2], 'utf8');
const { block } = require('./support/report_prelude.js').extractors(src);
const { ReportLanes, ReportRange, escapeHtml } = require('../../static/pure.js');
eval(block('  var ReportFilter = (function () {'));

const { check, finish } = require('./support/check.js');

const todo = { id: 'todo', is_done: false };
const doing = { id: 'doing', is_done: false };
const done = { id: 'done', is_done: true };
const archive = { id: 'archive', is_done: true };
check('the first done column is the default target', ReportRange.defaultTarget([todo, done, archive]), 'done');
check('with no done column the last column is the default', ReportRange.defaultTarget([todo, doing]), 'doing');
check('with no columns the default target is empty', ReportRange.defaultTarget([]), '');

const data = {
  users: [{ id: 'u1', username: 'ana' }, { id: 'u2', username: 'bo' }],
  tasks: [
    { owner: { holder: { kind: 'agent', name: 'zed' } } },
    { owner: { holder: { kind: 'human', id: 'u1' } } },
    { owner: { holder: { kind: 'agent', name: 'builder' } } },
    { owner: { holder: { kind: 'agent', name: 'zed' } } },
    { owner: null },
  ],
};
check('owner options list everyone then the sorted agents', ReportFilter.ownerOptions(data), [
  { value: '', text: 'Show all' },
  { value: 'unassigned', text: 'Unassigned' },
  { value: 'u:u1', text: 'ana' },
  { value: 'u:u2', text: 'bo' },
  { value: 'a:builder', text: 'builder' },
  { value: 'a:zed', text: 'zed' },
]);
check('a board with no tasks or users still offers the two fixed choices', ReportFilter.ownerOptions({}).map((o) => o.value),
  ['', 'unassigned']);
check('the owner control is the user filter over those options', ReportFilter.ownerControl(data),
  { id: 'user', label: 'User', value: '', options: ReportFilter.ownerOptions(data) });
check('the holder and owner prefix constants are frozen',
  [Object.isFrozen(ReportFilter.HOLDER), Object.isFrozen(ReportFilter.OWNER_PREFIX)], [true, true]);
check('the constants hold the wire values', [ReportFilter.HOLDER.AGENT, ReportFilter.OWNER_PREFIX.HUMAN, ReportFilter.OWNER_PREFIX.AGENT],
  ['agent', 'u:', 'a:']);

finish();

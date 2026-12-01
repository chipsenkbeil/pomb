// Frozen: the board the throughput and cumulative flow goldens were captured from.
function created(name, columnId, at) {
  var e = { kind: 'created', detail: 'Task created in ' + name, created_at: at };
  if (columnId) e.column_id = columnId;
  return e;
}
function moved(from, to, columnId, at) {
  var e = { kind: 'moved', detail: 'Moved from ' + from + ' to ' + to, created_at: at };
  if (columnId) e.column_id = columnId;
  return e;
}
function task(id, columnId, createdAt, extra, history) {
  var t = {
    id: id, column_id: columnId, created_at: createdAt, completed_at: null, color_id: null, labels: [],
    member_ids: [], owner: null, estimate_hours: null, points: null, history: history,
  };
  Object.keys(extra).forEach(function (k) { t[k] = extra[k]; });
  return t;
}
var human = function (id) { return { holder: { kind: 'human', id: id } }; };
var agent = function (name) { return { holder: { kind: 'agent', token_id: null, name: name } }; };

var fixture = {
  columns: [
    { id: 'todo', name: 'To do', former_names: [], is_done: false },
    { id: 'doing', name: 'Doing', former_names: ['In progress'], is_done: false },
    { id: 'review', name: 'Review', former_names: ['Check'], is_done: false },
    { id: 'done', name: 'Done', former_names: [], is_done: true },
  ],
  colors: [
    { id: 'red', value: 'red', label: 'Urgent', background_hex: '#ef4444' },
    { id: 'c1', value: 'custom1', label: '', background_hex: '#123456' },
    { id: 'blue', value: 'blue', label: '', background_hex: '#3b82f6' },
  ],
  users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bob' }],
  tasks: [
    task('t1', 'done', '2026-09-01T14:00:00Z', {
      color_id: 'red', labels: ['x', 'y'], member_ids: ['u1'], owner: human('u1'), estimate_hours: 2, points: 3,
      completed_at: '2026-10-05T16:00:00Z',
    }, [created('To do', 'todo', '2026-09-01T14:00:00Z'), moved('To do', 'Doing', 'doing', '2026-09-10T15:00:00Z'),
      moved('Doing', 'Review', 'review', '2026-09-20T15:00:00Z'), moved('Review', 'Done', 'done', '2026-10-05T16:00:00Z')]),
    task('t2', 'done', '2026-08-20T12:00:00Z', {
      color_id: 'blue', labels: ['x'], owner: agent('builder'), estimate_hours: 0.1, points: 1,
      completed_at: '2026-10-31T04:59:59Z',
    }, [created('To do', 'todo', '2026-08-20T12:00:00Z'), moved('To do', 'Done', 'done', '2026-10-31T04:59:59Z')]),
    task('t3', 'done', '2026-10-20T12:00:00Z', { estimate_hours: 0.2, completed_at: '2026-11-01T05:00:00Z' },
      [created('To do', 'todo', '2026-10-20T12:00:00Z'), moved('To do', 'Done', 'done', '2026-11-01T05:00:00Z')]),
    task('t4', 'todo', '2026-10-01T12:00:00Z', { color_id: 'red', labels: ['y'], member_ids: ['u2'], estimate_hours: 0.3 },
      [created('To do', 'todo', '2026-10-01T12:00:00Z'), moved('To do', 'Done', 'done', '2026-10-10T12:00:00Z'),
        moved('Done', 'To do', 'todo', '2026-10-12T12:00:00Z'), moved('To do', 'Done', 'done', '2026-10-20T12:00:00Z')]),
    task('t5', 'done', '2026-09-15T12:00:00Z', { labels: ['x'], member_ids: ['u1', 'u2'], estimate_hours: 4, points: 5 },
      [created('In progress', null, '2026-09-15T12:00:00Z'), moved('In progress', 'Check', null, '2026-09-25T12:00:00Z'),
        moved('Check', 'Done', null, '2026-10-02T12:00:00Z')]),
    task('t6', 'todo', '2026-10-15T12:00:00Z', {}, []),
    task('t7', 'gone', '2026-09-01T12:00:00Z', { labels: ['y'], estimate_hours: 1 },
      [created('Temp', 'gone', '2026-09-01T12:00:00Z'), moved('Temp', 'Temp2', 'gone', '2026-09-05T12:00:00Z')]),
    task('t8', 'done', '2026-08-25T12:00:00Z', { color_id: 'c1', estimate_hours: 0.7 },
      [created('Legacy', null, '2026-08-25T12:00:00Z'), moved('Legacy', 'Done', 'done', '2026-09-02T12:00:00Z')]),
    task('t9', 'done', '2026-10-01T12:00:00Z', { labels: ['x', 'y'], estimate_hours: 1.1 },
      [created('Ready to Get', null, '2026-10-01T12:00:00Z'),
        { kind: 'moved', detail: 'Moved from X to Y', column_id: 'done', created_at: 'nope' },
        { kind: 'moved', detail: 'Moved from NoSeparator', column_id: 'done', created_at: '2026-10-02T12:00:00Z' },
        { kind: 'renamed', detail: 'Moved from A to B', column_id: 'done', created_at: '2026-10-03T12:00:00Z' },
        moved('Ready to Get', 'Done', 'done', '2026-10-15T09:00:00Z')]),
    task('t10', 'review', '2026-09-01T12:00:00Z', { color_id: 'c1', labels: ['y'], member_ids: ['u2'], owner: human('u2'), estimate_hours: 1.5, points: 2 },
      [created('To do', 'todo', '2026-09-01T12:00:00Z'), moved('To do', 'Doing', 'doing', '2026-09-05T12:00:00Z'),
        moved('Doing', 'Review', 'review', '2026-09-30T12:00:00Z')]),
    task('t11', 'done', '2026-10-25T12:00:00Z', { labels: ['x'], estimate_hours: 0.25 },
      [moved('Doing', 'Done', 'done', '2026-10-27T12:00:00Z'), created('To do', 'todo', '2026-10-25T12:00:00Z'),
        moved('To do', 'Doing', 'doing', '2026-10-26T12:00:00Z')]),
    task('t12', 'done', '2026-02-20T12:00:00Z', { color_id: 'blue', estimate_hours: 1, points: 1 },
      [created('To do', 'todo', '2026-02-20T12:00:00Z'), moved('To do', 'Done', 'done', '2026-03-08T05:59:59Z')]),
    task('t13', 'done', '2026-02-20T12:00:00Z', { color_id: 'blue', member_ids: ['u1'], owner: human('u1'), estimate_hours: 2 },
      [created('To do', 'todo', '2026-02-20T12:00:00Z'), moved('To do', 'Done', 'done', '2026-03-08T06:00:00Z')]),
    task('t14', 'done', '2026-10-01T12:00:00Z', { labels: ['x'], estimate_hours: 3, points: 8 },
      [created('To do', 'todo', '2026-10-01T12:00:00Z'), moved('To do', 'Done', 'done', '2026-10-06T12:00:00Z'),
        moved('Done', 'Doing', 'doing', '2026-10-07T12:00:00Z'), moved('Doing', 'Done', 'done', '2026-10-09T12:00:00Z')]),
    task('t15', 'done', '2026-10-01T12:00:00Z', { color_id: 'red', estimate_hours: 0.5 },
      [created('To do', 'todo', '2026-10-01T12:00:00Z'), moved('To do', 'Review', 'review', '2026-10-08T12:00:00Z')]),
    task('t16', 'doing', 'bad', { estimate_hours: -2 }, []),
  ],
};

module.exports = { fixture: fixture };

const shared = require('./support/slice.js');
const block = (start) => shared.block(start, '\n  })();');
const { ReportLanes, escapeHtml } = require('../../static/pure.js');
eval(block('  var ReportFilter = (function () {'));

const { check, finish } = require('./support/check.js');

const fakeHost = () => {
  const host = {
    handlers: {},
    html: '',
    boxes: [],
    whens: [],
    addEventListener(type, fn) { this.handlers[type] = fn; },
    querySelectorAll(selector) { return selector === '[data-when]' ? this.whens : this.boxes; },
    get innerHTML() { return this.html; },
    set innerHTML(html) {
      this.html = html;
      this.boxes = Array.from(html.matchAll(/<input type="checkbox" data-control="([^"]*)" value="([^"]*)"( checked)?>/g), (m) => ({
        value: m[2], checked: Boolean(m[3]), getAttribute: () => m[1],
      }));
      this.whens = Array.from(html.matchAll(/<label data-when="([^"]*)" data-when-value="([^"]*)"( hidden)?>/g), (m) => ({
        hidden: Boolean(m[3]), getAttribute: (name) => (name === 'data-when' ? m[1] : m[2]),
      }));
    },
  };
  return host;
};

const change = (host, id, value) => host.handlers.change({ target: { getAttribute: () => id, type: 'select-one', value } });
const tick = (host, box) => host.handlers.change({ target: { getAttribute: () => box.getAttribute(), type: 'checkbox' } });
const press = (host, attribute, id) => host.handlers.click({
  target: { hasAttribute: (name) => name === attribute, getAttribute: () => id },
});
const ticked = (host) => host.boxes.map((b) => b.checked);

const data = {
  users: [{ id: 'u1', username: 'ann' }, { id: 'u2', username: 'bob' }],
  colors: [{ id: 'c1', value: '#f00', label: 'Red' }, { id: 'c2', value: '#0f0', label: '' }],
  tasks: [
    { id: 'a', color_id: 'c1', labels: ['x', 'y'] },
    { id: 'b', color_id: 'c2', labels: ['x'] },
    { id: 'c', color_id: null, labels: [] },
    { id: 'd', labels: ['y'] },
  ],
};
const controls = ReportFilter.taskControls(data);
check('control ids', controls.map((c) => c.id), ['color', 'labels', 'labelMode']);
check('color without a label shows its value', controls[0].options[2].text, '#0f0');
check('labels are listed once, sorted', controls[1].options.map((o) => o.value), ['x', 'y']);

const reloads = [];
const host = fakeHost();
const state = ReportFilter.open(host, controls, (values) => reloads.push(values), () => {});
check('opening renders once with the default values', reloads.length, 1);
check('panel has a Reload button', /data-reload/.test(host.html), true);
check('panel has Select all and Clear all for labels',
  /data-select-all="labels"/.test(host.html) && /data-clear-all="labels"/.test(host.html), true);

change(host, 'color', 'c2');
host.boxes[0].checked = true;
tick(host, host.boxes[0]);
check('a changed control applies nothing', reloads.length, 1);
check('the applied values stay at their defaults', state.applied().color, '');
press(host, 'data-reload');
check('Reload applies once', reloads.length, 2);
check('Reload applies the draft', [reloads[1].color, reloads[1].labels], ['c2', ['x']]);

press(host, 'data-select-all', 'labels');
check('Select all ticks every box', ticked(host), [true, true]);
check('Select all applies nothing', [reloads.length, state.applied().labels], [2, ['x']]);
press(host, 'data-reload');
check('Reload after Select all applies every option', reloads[2].labels, ['x', 'y']);
press(host, 'data-clear-all', 'labels');
check('Clear all unticks every box', ticked(host), [false, false]);
press(host, 'data-reload');
check('Reload after Clear all applies none', reloads[3].labels, []);

host.boxes[1].checked = true;
tick(host, host.boxes[1]);
press(host, 'data-reload');
check('a checkbox change drafts the checked values', reloads[4].labels, ['y']);

const seen = [];
const wired = fakeHost();
ReportFilter.open(wired, controls, (values) => seen.push(values.color), () => {});
change(wired, 'color', 'c1');
check('a select change applies nothing', seen, ['']);
press(wired, 'data-reload');
check('the Reload button applies the change', seen, ['', 'c1']);

const conditional = [
  { id: 'mode', label: 'Mode', value: 'a', options: [{ value: 'a', text: 'A' }, { value: 'b', text: 'B' }] },
  { id: 'extra', label: 'Extra', type: 'date', value: '', when: { id: 'mode', value: 'b' } },
];
const dependent = fakeHost();
ReportFilter.open(dependent, conditional, () => {}, () => {});
check('a control that waits for another starts hidden', dependent.whens.map((w) => w.hidden), [true]);
change(dependent, 'mode', 'b');
check('picking the awaited value shows the control', dependent.whens.map((w) => w.hidden), [false]);
change(dependent, 'mode', 'a');
check('picking another value hides it again', dependent.whens.map((w) => w.hidden), [true]);

const odd = ReportFilter.taskControls({ users: [], colors: [], tasks: [{ labels: ['a"b<'] }] });
const escaped = fakeHost();
ReportFilter.open(escaped, odd, () => {}, () => {});
check('option values are escaped', /value="a&quot;b&lt;"/.test(escaped.html), true);
const none = fakeHost();
ReportFilter.open(none, ReportFilter.taskControls({ tasks: [] }), () => {}, () => {});
check('no labels shows an empty note and no Select all', /rf-empty/.test(none.html) && !/data-select-all/.test(none.html), true);

const failed = [];
ReportFilter.open(null, controls, () => { throw new Error('boom'); }, (err) => failed.push(err.message));
check('a render error is reported', failed, ['boom']);

const applied = [];
const drawn = fakeHost();
const bookmarked = ReportFilter.open(drawn, controls, (values) => applied.push(values), () => {});
const before = drawn.html;
bookmarked.apply({ color: 'c2', labels: ['x', 'gone'], labelMode: 'nope', user: 'u2', unknown: 'ignored' });
check('apply reloads once', applied.length, 2);
check('apply sets a known option', applied[1].color, 'c2');
check('apply drops options the board no longer has', applied[1].labels, ['x']);
check('apply keeps the value of an unknown option out', applied[1].labelMode, 'and');
check('apply ignores a key no control has', ['unknown' in applied[1], 'user' in applied[1]], [false, false]);
check('apply redraws the panel with the new value', drawn.html !== before && /value="c2" selected/.test(drawn.html), true);
check('apply ticks the boxes of the kept labels', ticked(drawn), [true, false]);
bookmarked.apply({ color: 5 });
check('apply ignores a value of the wrong type', applied[2].color, 'c2');

const agentOwner = (name) => ({ holder: { kind: 'agent', name } });
const withEpic = {
  users: [{ id: 'u1', username: 'ann' }],
  colors: [],
  tasks: [
    { id: 'w', labels: ['work'], owner: agentOwner('worker') },
    { id: 'e', kind: 'epic', labels: ['only-epic', 'work'], owner: agentOwner('epic-agent') },
    { id: 'n', kind: 'task', labels: ['plain'] },
  ],
};
const optionValues = (options) => options.map((o) => o.value);
check('report_filter_should_leave_epics_out: workTasks drops the epic and keeps the rest in order',
  ReportFilter.workTasks(withEpic).map((t) => t.id), ['w', 'n']);
check('report_filter_should_leave_epics_out: no tasks gives an empty list', ReportFilter.workTasks({}), []);
check('report_filter_should_leave_epics_out: the label list holds no label only an epic holds',
  optionValues(ReportFilter.labelControls(withEpic)[0].options), ['plain', 'work']);
check('report_filter_should_leave_epics_out: the user list holds no agent only an epic holds',
  optionValues(ReportFilter.ownerOptions(withEpic)), ['', 'unassigned', 'u:u1', 'a:worker']);
check('report_filter_should_leave_epics_out: the task controls list neither',
  [optionValues(ReportFilter.taskControls(withEpic)[1].options), optionValues(ReportFilter.ownerControl(withEpic).options)],
  [['plain', 'work'], ['', 'unassigned', 'u:u1', 'a:worker']]);

finish();

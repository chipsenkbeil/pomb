const src = require('fs').readFileSync(process.argv[2], 'utf8');
function fn(start) {
  const from = src.indexOf(start);
  if (from < 0) throw new Error(start + ' not found');
  return src.slice(from, src.indexOf('\n  }\n', from) + '\n  }\n'.length);
}

const { check, finish } = require('./support/check.js');

function flush() {
  return new Promise((resolve) => { setImmediate(resolve); });
}

function response(ok, body, status) {
  return { ok: ok, status: status, text: () => Promise.resolve(body) };
}

let calls, confirms, refreshes, replies, boxes, modalDirty, fields, taskId, onRefresh;
const accountPrefs = { hour12: true };
let ownerPanelRefusal = null;

function reset() {
  taskId = 't 1';
  onRefresh = null;
  calls = [];
  confirms = [];
  refreshes = 0;
  replies = [];
  boxes = {};
  modalDirty = false;
  fields = { 'tm-seat-name': { value: '  docs  ' }, 'tm-seat-role': { value: 'reviewer' } };
}

const document = {
  getElementById: function (id) {
    if (fields[id]) return fields[id];
    if (!boxes[id]) boxes[id] = { textContent: '', hidden: true };
    return boxes[id];
  },
};
function modalTaskId() { return taskId; }
function refreshModal() {
  refreshes++;
  if (onRefresh) onRefresh();
  return Promise.resolve();
}
function errorMessage(text) {
  try { return JSON.parse(text).message || text; } catch (e) { return text; }
}
function fetch(path, init) {
  calls.push({ path: path, method: init.method, headers: init.headers, body: init.body });
  const reply = replies.length ? replies.shift() : response(true, '');
  return reply instanceof Error ? Promise.reject(reply) : Promise.resolve(reply);
}
function showConfirmDialog(title, message, okLabel, onConfirm) {
  confirms.push({ title: title, okLabel: okLabel, ok: onConfirm });
}
eval(fn('  function localizeTimestamps(message) {'));
eval(fn('  function showOwnerPanelError(boxId, message) {'));
eval(fn('  function api(path, method, data, extra, signal) {'));
eval(fn('  function ownerPanelSend(spec) {'));
const actFrom = src.indexOf('  const OWNER_ACT = Object.freeze(');
if (actFrom < 0) throw new Error('OWNER_ACT not found');
const actEnd = src.indexOf('\n  });\n', actFrom) + '\n  });'.length;
const OWNER_ACT = eval(src.slice(actFrom, actEnd).replace('const OWNER_ACT = ', ''));
eval(fn('  function ownerPanelSpec(button) {'));
eval(fn('  function runOwnerPanelAction(button) {'));
eval(fn('  function toggleSeatsFold(button) {'));
eval(fn('  function wireOwnerPanel(overlay) {'));

function button(attrs) {
  return { getAttribute: (name) => name in attrs ? attrs[name] : null };
}

async function main() {
  reset();
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take', 'data-over': '1', 'data-live-agent': '1' }));
  check('take_over_should_ask_once_only_for_a_live_agent_lease', confirms.length, 1);
  check('take_over_should_send_nothing_before_the_answer', calls.length, 0);
  confirms[0].ok();
  await flush();
  check('take_over_should_send_after_the_answer', calls.map((c) => [c.path, c.method, c.body]),
    [['/api/tasks/t%201/owner', 'POST', '{"take_over":true}']]);
  check('take_over_should_refresh_the_modal', [refreshes, modalDirty], [1, true]);

  reset();
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take', 'data-over': '1' }));
  check('take_over_should_not_ask_without_a_live_agent_lease', [confirms.length, calls.length], [0, 1]);
  await runOwnerPanelAction(button({ 'data-owner-act': 'seat-take', 'data-over': '1', 'data-live-agent': '1', 'data-seat': 'code' }));
  check('take_over_should_ask_once_for_a_live_agent_seat', [confirms.length, calls.length], [1, 1]);

  reset();
  await runOwnerPanelAction(button({ 'data-owner-act': 'ask-again' }));
  check('panel_should_call_the_seat_api_from_ask_again', calls.map((c) => [c.path, c.method, c.body]),
    [['/api/tasks/t%201/seats/ask-again', 'POST', '{}']]);

  reset();
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take', 'data-ttl': '14400' }));
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take' }));
  await runOwnerPanelAction(button({ 'data-owner-act': 'release', 'data-fence': '7' }));
  check('panel_should_send_the_ttl_of_a_timed_take', [calls[0].body, calls[1].body],
    ['{"take_over":false,"ttl_seconds":14400}', '{"take_over":false}']);
  check('panel_should_send_the_fence_with_a_release', [calls[2].path, calls[2].headers['If-Owner-Fence']],
    ['/api/tasks/t%201/owner/release', '7']);

  reset();
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take' }));
  check('panel_should_send_no_lease_on_a_plain_take', [calls[0].path, calls[0].body],
    ['/api/tasks/t%201/owner', '{"take_over":false}']);

  reset();
  await runOwnerPanelAction(button({ 'data-owner-act': 'seat-take', 'data-seat': 'code' }));
  check('panel_should_send_no_lease_on_a_seat_take', [calls[0].path, calls[0].body],
    ['/api/tasks/t%201/seats/take', '{"take_over":false,"seat":"code"}']);

  reset();
  await runOwnerPanelAction(button({ 'data-owner-act': 'seat-add' }));
  await runOwnerPanelAction(button({ 'data-owner-act': 'seat-drop', 'data-seat': 'code review' }));
  check('panel_should_add_and_drop_a_seat_on_the_card', calls.map((c) => [c.path, c.method, c.body]),
    [['/api/tasks/t%201/seats', 'POST', '{"name":"docs","role":"reviewer"}'],
     ['/api/tasks/t%201/seats?name=code%20review', 'DELETE', undefined]]);

  reset();
  replies.push(response(false, '{"message":"seat held"}'));
  await runOwnerPanelAction(button({ 'data-owner-act': 'seat-take', 'data-seat': 'code' }));
  check('panel_should_show_the_refusal_of_a_seat_take', [boxes['tm-seat-error'].textContent, boxes['tm-seat-error'].hidden, refreshes],
    ['seat held', false, 0]);

  reset();
  onRefresh = () => {
    boxes = {};
    wireOwnerPanel({ querySelectorAll: () => [] });
  };
  replies.push(response(false, '{"message":"held by agents until later"}', 409));
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take' }));
  check('panel_should_reload_after_a_conflict',
    [refreshes, modalDirty, boxes['tm-owner-error'].textContent, boxes['tm-owner-error'].hidden, ownerPanelRefusal],
    [1, true, 'held by agents until later', false, null]);
  boxes = {};
  wireOwnerPanel({ querySelectorAll: () => [] });
  check('panel_should_show_a_conflict_only_once', document.getElementById('tm-owner-error').hidden, true);

  reset();
  replies.push(response(false, '', 409));
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take' }));
  check('panel_should_name_a_conflict_with_no_body', [boxes['tm-owner-error'].textContent, refreshes],
    ['Could not take the card.', 1]);

  reset();
  replies.push(response(false, '{"message":"held"}', 409));
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take' }));
  boxes = {};
  wireOwnerPanel({ querySelectorAll: () => [] });
  check('panel_should_drop_a_conflict_when_the_reload_fails', document.getElementById('tm-owner-error').hidden, true);

  reset();
  ownerPanelRefusal = { id: 'other task', boxId: 'tm-owner-error', message: 'held' };
  wireOwnerPanel({ querySelectorAll: () => [] });
  check('panel_should_not_show_a_conflict_of_another_task', [document.getElementById('tm-owner-error').hidden, ownerPanelRefusal],
    [true, null]);

  reset();
  const lease = '2026-12-14T10:30:00Z';
  const refusal = '{"message":"held until ' + lease + ' by agent"}';
  const shown = [true, false].map((hour12) => {
    accountPrefs.hour12 = hour12;
    showOwnerPanelError('tm-owner-error', 'held until ' + lease + ' by agent');
    return boxes['tm-owner-error'].textContent;
  });
  check('panel_should_format_the_lease_end_by_the_clock', [shown[0] !== shown[1], /[AP]M/i.test(shown[1]), shown[1].includes(lease)],
    [true, false, false]);
  accountPrefs.hour12 = false;
  replies.push(response(false, refusal, 400));
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take' }));
  const day = new Date(lease).toLocaleString(undefined, { hour12: false });
  check('panel_should_format_the_lease_end', [boxes['tm-owner-error'].textContent, boxes['tm-owner-error'].textContent.includes(lease)],
    ['held until ' + day + ' by agent', false]);
  accountPrefs.hour12 = true;
  showOwnerPanelError('tm-owner-error', 'held until 2026-13-45T99:99:99Z');
  check('panel_should_keep_a_timestamp_it_cannot_read', boxes['tm-owner-error'].textContent, 'held until 2026-13-45T99:99:99Z');

  reset();
  replies.push(response(false, '{"message":"server broke"}', 500));
  await runOwnerPanelAction(button({ 'data-owner-act': 'owner-take' }));
  const afterStatus = [boxes['tm-owner-error'].textContent, refreshes, modalDirty];
  replies.push(new Error('offline'));
  await runOwnerPanelAction(button({ 'data-owner-act': 'release', 'data-fence': '2' }));
  check('panel_should_not_reload_after_other_failures',
    [afterStatus, boxes['tm-owner-error'].textContent, refreshes, modalDirty, ownerPanelRefusal],
    [['server broke', 0, false], 'Could not release the card.', 0, false, null]);

  boxes['tm-seat-rows'] = { hidden: true };
  const attrs = { 'aria-controls': 'tm-seat-rows', 'aria-expanded': 'false' };
  const fold = { getAttribute: (name) => attrs[name], setAttribute: (name, value) => { attrs[name] = value; } };
  toggleSeatsFold(fold);
  check('seats_fold_should_toggle_the_rows', [boxes['tm-seat-rows'].hidden, attrs['aria-expanded']], [false, 'true']);
  toggleSeatsFold(fold);
  check('seats_fold_should_close_the_rows_again', [boxes['tm-seat-rows'].hidden, attrs['aria-expanded']], [true, 'false']);

  finish();
}
main();

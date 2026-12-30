const { slice: sliceTo, block } = require('./support/slice.js');
const refusalSrc = sliceTo('  function refusalMessage(res) {', '  function timerJson');
const finishSrc = sliceTo('  const finishRestore = (res, id, row) => {', '\n  };\n') + '\n  };\n';
const openBinSrc = sliceTo('    openBin: function () {', '\n    },\n') + '\n    }';
const liveConstants = sliceTo('  const BOARD_LIVE_WAIT_SECS', '  const BoardLive = {');
const liveSrc = block('  const BoardLive = {', '\n  };\n');

const { check, finish } = require('./support/check.js');

const element = (tag) => {
  const el = {
    tagName: tag,
    parent: null,
    children: [],
    className: '',
    textContent: '',
    hidden: false,
    appendChild: (child) => { child.parent = el; el.children.push(child); return child; },
    addEventListener: (type, fn) => { el[type] = fn; },
    remove: () => {
      if (el.parent) el.parent.children = el.parent.children.filter((child) => child !== el);
    },
  };
  return el;
};

const flush = () => new Promise((resolve) => setImmediate(resolve));

const jsonRes = (status, body) => ({
  ok: status < 400,
  status: status,
  text: () => Promise.resolve(JSON.stringify(body)),
});

const task = (id) => ({ id: id, name: 'Task ' + id, location: 'A', deleted_by: 'me', deleted_at: 0, unrestorable_after: 0, restores_to: 'Todo' });

const load = (restore, options = {}) => {
  const place = options.place || (() => Promise.resolve());
  const state = { toasts: [], reloads: 0, buttons: [], restores: [], placed: [], intervals: [] };
  const els = { 'bin-dialog': element('div'), 'bin-note': element('p'), 'bin-table': element('table'), 'bin-rows': element('tbody') };
  const document = {
    getElementById: (id) => els[id],
    createElement: (tag) => {
      const el = element(tag);
      state.buttons.push(el);
      return el;
    },
    querySelector: () => (els['bin-dialog'].hidden ? null : {}),
  };
  const bin = {
    retention_days: 30,
    permanent_delete: false,
    tasks: (options.ids || ['t1']).map(task),
  };
  const boardId = () => 'b1';
  const accountPrefs = { hour12: false };
  const toast = (title, message) => { state.toasts.push([title, message]); };
  const window = {
    location: { reload: () => { state.reloads++; } },
    setInterval: (fn) => { state.intervals.push(fn); return state.intervals.length; },
    clearInterval: (id) => { state.intervals[id - 1] = () => {}; },
  };
  const dragging = false;
  const apiJson = () => Promise.resolve({ ok: true, json: () => Promise.resolve(bin) });
  const showConfirmDialog = (title, message, label, onConfirm) => onConfirm();
  const api = (path) => {
    state.restores.push(path);
    return restore();
  };
  const withWip = (send) => send(false);
  const placeBoardCard = (id) => {
    state.placed.push(id);
    return place();
  };
  const BoardLive = eval('(() => {' + liveConstants + liveSrc + '\nreturn BoardLive; })()');
  const finishRestore = eval('(() => {' + refusalSrc + finishSrc + '\nreturn finishRestore; })()');
  state.chrome = eval('({' + openBinSrc + '})');
  state.els = els;
  state.tick = () => state.intervals.slice().forEach((fn) => fn());
  state.click = async () => {
    state.chrome.openBin();
    await flush();
    const restoreBtn = state.buttons.filter((b) => b.textContent === 'Restore')[0];
    restoreBtn.click();
    await flush();
  };
  return state;
};

(async () => {
  let page = load(() => Promise.resolve(jsonRes(200, {})));
  await page.click();
  check('an ok restore posts to the restore path', page.restores, ['/api/bin/t1/restore']);
  check('restore_should_place_the_card_without_a_reload: placed by id', page.placed, ['t1']);
  check('restore_should_place_the_card_without_a_reload: no reload', page.reloads, 0);
  check('an ok restore shows no toast', page.toasts, []);
  check('restore_should_remove_the_restored_row: last row gone', page.els['bin-rows'].children.length, 0);
  check('restore_should_remove_the_restored_row: empty note', page.els['bin-note'].textContent, 'The recycle bin is empty.');
  check('restore_should_remove_the_restored_row: table hidden', page.els['bin-table'].hidden, true);
  check('an ok restore keeps the dialog open', page.els['bin-dialog'].hidden, false);

  page = load(() => Promise.resolve(jsonRes(200, {})), { ids: ['t1', 't2'] });
  await page.click();
  check('restore_should_remove_the_restored_row: other row stays', page.els['bin-rows'].children.length, 1);
  check('restore_should_remove_the_restored_row: note and table stay', [page.els['bin-note'].textContent, page.els['bin-table'].hidden], ['Deleted tasks can be restored for 30 days.', false]);

  page = load(() => Promise.resolve(jsonRes(422, { message: 'Todo is full' })));
  await page.click();
  check('restore_should_toast_a_refusal_and_place_nothing: column rule', [page.toasts, page.placed, page.els['bin-rows'].children.length], [[['Could not restore the task.', 'Todo is full']], [], 1]);
  check('a column-rule refusal does not reload', page.reloads, 0);

  page = load(() => Promise.resolve(jsonRes(403, { message: 'The board is locked' })));
  await page.click();
  check('restore_should_toast_a_refusal_and_place_nothing: lock', [page.toasts, page.placed, page.els['bin-rows'].children.length], [[['Could not restore the task.', 'The board is locked']], [], 1]);
  check('a lock refusal does not reload', page.reloads, 0);

  page = load(() => Promise.reject(new Error('network down')));
  await page.click();
  check('restore_should_toast_a_refusal_and_place_nothing: network', [page.toasts, page.placed, page.els['bin-rows'].children.length], [[['Could not restore the task.', undefined]], [], 1]);
  check('a network failure does not reload', page.reloads, 0);

  page = load(() => Promise.resolve(jsonRes(200, {})), { place: () => Promise.reject(new Error('card fetch failed')) });
  await page.click();
  check('restore_should_wait_for_the_open_bin_dialog_before_a_reload: waits while open', page.reloads, 0);
  page.tick();
  check('restore_should_wait_for_the_open_bin_dialog_before_a_reload: still waits on a tick', page.reloads, 0);
  page.els['bin-dialog'].hidden = true;
  page.tick();
  check('restore_should_wait_for_the_open_bin_dialog_before_a_reload: reloads once closed', page.reloads, 1);

  finish();
})();

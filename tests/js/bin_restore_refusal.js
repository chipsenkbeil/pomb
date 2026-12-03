const src = require('fs').readFileSync(process.argv[2], 'utf8');
const sliceTo = (from, to) => {
  const a = src.indexOf(from);
  if (a < 0) throw new Error(from + ' not found');
  const b = src.indexOf(to, a);
  if (b < 0) throw new Error(to + ' not found');
  return src.slice(a, b);
};
const refusalSrc = sliceTo('  function refusalMessage(res) {', '  function reloadWithRefusal');
const finishSrc = sliceTo('  const finishRestore = (res) => {', '\n  };\n') + '\n  };\n';
const openBinSrc = sliceTo('    openBin: function () {', '\n    },\n') + '\n    }';

const { check, finish } = require('./support/check.js');

const element = (tag) => {
  const el = {
    tagName: tag,
    children: [],
    className: '',
    textContent: '',
    hidden: false,
    appendChild: (child) => { el.children.push(child); return child; },
    addEventListener: (type, fn) => { el[type] = fn; },
    remove: () => {},
  };
  return el;
};

const flush = () => new Promise((resolve) => setImmediate(resolve));

const jsonRes = (status, body) => ({
  ok: status < 400,
  status: status,
  text: () => Promise.resolve(JSON.stringify(body)),
});

const load = (restore) => {
  const state = { toasts: [], reloads: 0, buttons: [], restores: [] };
  const els = { 'bin-dialog': element('div'), 'bin-note': element('p'), 'bin-table': element('table'), 'bin-rows': element('tbody') };
  const document = {
    getElementById: (id) => els[id],
    createElement: (tag) => {
      const el = element(tag);
      state.buttons.push(el);
      return el;
    },
  };
  const bin = {
    retention_days: 30,
    permanent_delete: false,
    tasks: [{ id: 't1', name: 'Task', location: 'A', deleted_by: 'me', deleted_at: 0, unrestorable_after: 0, restores_to: 'Todo' }],
  };
  const boardId = () => 'b1';
  const accountPrefs = { hour12: false };
  const toast = (title, message) => { state.toasts.push([title, message]); };
  const window = { location: { reload: () => { state.reloads++; } } };
  const apiJson = () => Promise.resolve({ ok: true, json: () => Promise.resolve(bin) });
  const showConfirmDialog = (title, message, label, onConfirm) => onConfirm();
  const api = (path) => {
    state.restores.push(path);
    return restore();
  };
  const withWip = (send) => send(false);
  const finishRestore = eval('(() => {' + refusalSrc + finishSrc + '\nreturn finishRestore; })()');
  state.chrome = eval('({' + openBinSrc + '})');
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
  check('an ok restore reloads once', page.reloads, 1);
  check('an ok restore shows no toast', page.toasts, []);

  page = load(() => Promise.resolve(jsonRes(422, { message: 'Todo is full' })));
  await page.click();
  check('a column-rule refusal shows the rule message under the title', page.toasts, [['Could not restore the task.', 'Todo is full']]);
  check('a column-rule refusal does not reload', page.reloads, 0);

  page = load(() => Promise.resolve(jsonRes(403, { message: 'The board is locked' })));
  await page.click();
  check('a lock refusal shows the lock message under the title', page.toasts, [['Could not restore the task.', 'The board is locked']]);
  check('a lock refusal does not reload', page.reloads, 0);

  page = load(() => Promise.reject(new Error('network down')));
  await page.click();
  check('a network failure shows the plain title', page.toasts, [['Could not restore the task.', undefined]]);
  check('a network failure does not reload', page.reloads, 0);

  finish();
})();

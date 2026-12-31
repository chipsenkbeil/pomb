const { check, finish } = require('./support/check.js');
const { slice, block } = require('./support/slice.js');
const { heldBoardPlan } = require('../../static/pure.js');

const settle = () => new Promise((resolve) => setImmediate(resolve));

const constants = slice('  const BOARD_LIVE_WAIT_SECS', '  const BoardLive = {');
const liveSrc = block('  const BoardLive = {', '\n  };\n');
const patchSrc = slice('  function initChangeBoardOwner(', '\n  // ---------- swimlanes');
const marksSrc = slice('    bindColumnMarks: function (marks) {', '    refreshMarks: function () {');

const unref = (fn, ms) => {
  const timer = setTimeout(fn, ms);
  timer.unref();
  return timer;
};

const makeWorld = (options = {}) => {
  const world = {
    log: [],
    reloads: 0,
    band: !!options.band,
    lanes: ['l1', 'l2'],
    order: ['c1', 'c2'],
    heads: {},
    cells: {},
    cards: [],
    elements: {},
    refuse: options.refuse || '',
    fetchOk: options.fetchOk !== false,
    extraRow: !!options.extraRow,
    moveFails: !!options.moveFails,
    chrome: options.labels ? { columnLabels: { c1: 'bug' } } : undefined,
    names: { c1: 'One', c2: 'Two', c3: 'Three' },
  };
  const log = (line) => world.log.push(line);

  const head = (id, name) => ({
    dataset: { columnId: id, columnName: name, isBlocked: '0', taskCount: '0' },
    replaceWith: (next) => {
      world.heads[id] = next;
      log('head-swap:' + id);
    },
    remove: () => {
      delete world.heads[id];
      log('head-drop:' + id);
    },
    querySelectorAll: () => [],
  });
  const cell = (id, lane) => ({
    dataset: { columnId: id, swimlaneId: lane },
    replaceWith: (next) => {
      world.cells[id + '|' + lane] = next;
      log('cell-swap:' + id + '|' + lane);
    },
    remove: () => {
      delete world.cells[id + '|' + lane];
      log('cell-drop:' + id + '|' + lane);
    },
    querySelectorAll: () => [],
  });
  world.order.forEach((id) => {
    world.heads[id] = head(id, world.names[id]);
    world.lanes.forEach((lane) => { world.cells[id + '|' + lane] = cell(id, lane); });
  });

  const element = (id) => {
    if (!world.elements[id]) {
      world.elements[id] = {
        value: '',
        checked: false,
        hidden: true,
        focus: () => {},
        appendChild: (node) => {
          if (id === 'column-headers-row') log('head-append:' + node.dataset.columnId);
        },
        querySelector: () => null,
        querySelectorAll: () => [],
      };
    }
    return world.elements[id];
  };

  const fragment = (id) => ({
    head: head(id, world.names[id] || id),
    cells: world.lanes.map((lane) => cell(id, lane)),
  });

  const attr = (selector, name) => {
    const found = new RegExp('\\[' + name + '="([^"]*)"\\]').exec(selector);
    return found ? found[1] : null;
  };
  const query = (selector, all) => {
    const column = attr(selector, 'data-column-id');
    const lane = attr(selector, 'data-swimlane-id');
    let found = null;
    if (selector === '.columnHeader-bandRow') found = world.band ? [{}] : [];
    else if (selector === '.board-table tbody tr.swimlane-row') found = world.lanes.concat(world.extraRow ? ['extra'] : []).map(() => ({}));
    else if (selector === '#column-headers-row .columnHeader') found = world.order.map((id) => world.heads[id]);
    else if (selector.startsWith('.columnHeader[')) found = world.heads[column] ? [world.heads[column]] : [];
    else if (selector.startsWith('td.board-cell[') && lane !== null) found = world.cells[column + '|' + lane] ? [world.cells[column + '|' + lane]] : [];
    else if (selector.startsWith('td.board-cell[')) found = world.lanes.map((l) => world.cells[column + '|' + l]).filter(Boolean);
    else if (selector.startsWith('.task-list[data-column-id') && selector.endsWith('.task-card[data-task-id]')) found = world.cards;
    if (found === null) found = [];
    return all ? found : (found[0] || null);
  };

  const document = {
    body: { appendChild: () => {} },
    getElementById: element,
    querySelector: (selector) => query(selector, false),
    querySelectorAll: (selector) => query(selector, true),
    createElement: (tag) => {
      if (tag === 'template') {
        const holder = {};
        Object.defineProperty(holder, 'innerHTML', {
          set: (html) => {
            const made = fragment(String(html).slice('html:'.length));
            holder.content = {
              querySelector: () => made.head,
              querySelectorAll: () => made.cells,
            };
          },
        });
        return holder;
      }
      const made = {
        dataset: {},
        clicks: {},
        parentNode: null,
        addEventListener: (type, fn) => { made.clicks[type] = fn; },
        querySelector: (selector) => {
          made.found = made.found || {};
          made.found[selector] = made.found[selector] || {
            checked: false,
            value: '',
            style: {},
            focus: () => {},
            addEventListener: (type, fn) => { made.found[selector].clicks = { [type]: fn }; },
          };
          return made.found[selector];
        },
      };
      Object.defineProperty(made, 'innerHTML', { set: () => { world.overlay = made; } });
      return made;
    },
  };

  const response = (body) => ({
    ok: true,
    json: () => Promise.resolve(body),
    text: () => Promise.resolve(''),
  });
  const window = {
    setTimeout: unref,
    clearTimeout,
    setInterval: setInterval,
    clearInterval,
    location: { reload: () => { world.reloads += 1; } },
    BoardChrome: world.chrome,
  };
  const stubs = {
    window,
    BoardChrome: world.chrome,
    document,
    dragging: false,
    fetch: (url) => {
      log('fetch:' + url);
      const id = url.split('/')[5];
      return Promise.resolve({ ok: world.fetchOk, status: 500, text: () => Promise.resolve('html:' + id) });
    },
    api: (url, method) => {
      log('api:' + method + ' ' + url);
      const res = response({ id: 'c3' });
      res.ok = !(world.refuse && (method + ' ' + url).includes(world.refuse));
      return Promise.resolve(res);
    },
    drained: (res) => res,
    toast: (message) => log('toast:' + message),
    cssEscape: (value) => value,
    escapeHtml: (value) => value,
    boardId: () => 'b1',
    modalTaskId: () => '',
    refreshOpenModal: () => {},
    refreshBoardCard: () => {},
    removeBoardCard: (id) => log('remove:' + id),
    placeBoardCard: (id) => log('place:' + id),
    heldBoardPlan,
    boardEventPlan: () => ({}),
    laneRow: (lane) => (world.lanes.includes(lane)
      ? { appendChild: (node) => log('cell-append:' + node.dataset.columnId + '|' + lane) }
      : null),
    columnOrder: () => world.order.slice(),
    applyColumnOrder: (order) => log('order:' + order.join(',')),
    syncColumnCounts: () => {},
    initTaskSortable: () => {},
    refreshLaneCounts: () => {},
    refreshCardSecStates: () => {},
    finishBoardPatch: () => log('finish'),
    setSelection: () => {},
    selectedIds: [],
    boardCardById: () => null,
    moveWithWip: (taskId) => {
      log('move:' + taskId);
      return Promise.resolve({ ok: !world.moveFails });
    },
  };
  const body = constants + liveSrc + '\n' + patchSrc +
    '\nreturn { BoardLive, deleteColumn, doAddColumn, openEditColumnDialog, doSaveColumn };';
  Object.assign(world, new Function(...Object.keys(stubs), body)(...Object.values(stubs)));
  world.element = element;
  return world;
};

const patched = (world) => world.log.filter((line) => /^(fetch|head|cell|order|finish)/.test(line));
const placed = (world) => world.log.filter((line) => /^(head|cell|order|finish)/.test(line));

const clickDelete = (world) => {
  world.overlay.found['#dc-ok'].clicks.click();
};

const run = async () => {
  let world = makeWorld();
  world.element('ac-name').value = 'Three';
  world.element('add-column-dialog').hidden = false;
  world.doAddColumn();
  await settle();
  check('column_add_should_insert_the_column_without_reload', {
    log: world.log,
    reloads: world.reloads,
    hidden: world.element('add-column-dialog').hidden,
  }, {
    log: [
      'api:POST /api/columns',
      'fetch:/api/boards/b1/columns/c3/fragment',
      'head-append:c3',
      'cell-append:c3|l1',
      'cell-append:c3|l2',
      'order:c1,c2,c3',
      'finish',
    ],
    reloads: 0,
    hidden: true,
  });

  world = makeWorld();
  world.openEditColumnDialog('c1');
  world.doSaveColumn();
  await settle();
  check('column_save_should_swap_the_column_without_reload', {
    log: world.log,
    reloads: world.reloads,
    hidden: world.element('edit-column-dialog').hidden,
  }, {
    log: [
      'api:PATCH /api/columns/c1',
      'fetch:/api/boards/b1/columns/c1/fragment',
      'head-swap:c1',
      'cell-swap:c1|l1',
      'cell-swap:c1|l2',
      'finish',
    ],
    reloads: 0,
    hidden: true,
  });

  world = makeWorld();
  world.deleteColumn('c1');
  clickDelete(world);
  await settle();
  check('column_delete_should_remove_the_column_without_reload', {
    log: world.log,
    reloads: world.reloads,
  }, {
    log: [
      'api:DELETE /api/columns/c1',
      'cell-drop:c1|l1',
      'cell-drop:c1|l2',
      'head-drop:c1',
      'finish',
    ],
    reloads: 0,
  });

  world = makeWorld();
  world.heads.c1.dataset.taskCount = '1';
  world.cards = [{ dataset: { taskId: 't1' }, closest: () => ({ dataset: { swimlaneId: 'l1' } }) }];
  world.deleteColumn('c1');
  world.overlay.querySelector('#dc-move-check').checked = true;
  world.overlay.querySelector('#dc-target').value = 'c2';
  clickDelete(world);
  world.BoardLive.apply({ refresh: [], reload: false, insert: [], move: ['t1'], remove: [] }, []);
  await settle();
  check('column_delete_echo_should_not_reload_or_place_into_the_gone_column', {
    log: world.log,
    reloads: world.reloads,
  }, {
    log: [
      'move:t1',
      'api:DELETE /api/columns/c1',
      'cell-drop:c1|l1',
      'cell-drop:c1|l2',
      'head-drop:c1',
      'finish',
      'fetch:/api/boards/b1/columns/c2/fragment',
      'head-swap:c2',
      'cell-swap:c2|l1',
      'cell-swap:c2|l2',
      'finish',
      'place:t1',
    ],
    reloads: 0,
  });

  world = makeWorld({ band: true });
  world.element('ac-name').value = 'Three';
  world.doAddColumn();
  await settle();
  check('column_add_should_reload_for_a_band_row', { reloads: world.reloads, patched: patched(world) }, { reloads: 1, patched: [] });

  world = makeWorld({ band: true });
  world.openEditColumnDialog('c1');
  world.doSaveColumn();
  await settle();
  check('column_save_should_reload_for_a_band_row', { reloads: world.reloads, patched: patched(world) }, { reloads: 1, patched: [] });

  world = makeWorld({ band: true });
  world.deleteColumn('c1');
  clickDelete(world);
  await settle();
  check('column_delete_should_reload_for_a_band_row', { reloads: world.reloads, patched: patched(world) }, { reloads: 1, patched: [] });

  world = makeWorld();
  world.openEditColumnDialog('c1');
  world.element('ec-blocked').checked = true;
  world.doSaveColumn();
  await settle();
  check('column_save_should_reload_when_the_blocked_flag_changes', { reloads: world.reloads, patched: patched(world) }, { reloads: 1, patched: [] });

  world = makeWorld();
  world.openEditColumnDialog('c1');
  world.element('ec-gate-pending').checked = true;
  world.doSaveColumn();
  await settle();
  check('column_save_should_reload_when_the_gate_flag_changes', { reloads: world.reloads, patched: patched(world) }, { reloads: 1, patched: [] });

  world = makeWorld({ extraRow: true });
  world.openEditColumnDialog('c1');
  world.doSaveColumn();
  await settle();
  check('column_patch_should_reload_when_the_page_rows_do_not_match', { reloads: world.reloads, placed: placed(world) }, { reloads: 1, placed: [] });

  world = makeWorld({ fetchOk: false });
  world.openEditColumnDialog('c1');
  world.doSaveColumn();
  await settle();
  check('column_patch_should_reload_when_the_fragment_fetch_fails', { reloads: world.reloads, placed: placed(world) }, { reloads: 1, placed: [] });

  world = makeWorld({ refuse: 'PATCH' });
  world.openEditColumnDialog('c1');
  world.doSaveColumn();
  await settle();
  check('column_save_should_only_toast_when_the_server_refuses', {
    log: world.log,
    reloads: world.reloads,
    hidden: world.element('edit-column-dialog').hidden,
  }, {
    log: ['api:PATCH /api/columns/c1', 'toast:Could not save column.'],
    reloads: 0,
    hidden: false,
  });

  world = makeWorld({ refuse: 'DELETE' });
  world.deleteColumn('c1');
  clickDelete(world);
  await settle();
  check('column_delete_should_only_toast_when_the_server_refuses', {
    log: world.log,
    reloads: world.reloads,
    holds: world.BoardLive.holds,
  }, {
    log: ['api:DELETE /api/columns/c1', 'toast:Could not delete column.'],
    reloads: 0,
    holds: 0,
  });

  world = makeWorld({ refuse: 'columns/c3/move' });
  world.element('ac-name').value = 'Three';
  world.element('ac-position-label').hidden = false;
  world.element('ac-position').value = 'beginning';
  world.doAddColumn();
  await settle();
  check('column_add_should_reload_when_the_move_is_refused', { reloads: world.reloads, placed: placed(world) }, { reloads: 1, placed: [] });

  world = makeWorld({ moveFails: true });
  world.heads.c1.dataset.taskCount = '1';
  world.cards = [{ dataset: { taskId: 't1' }, closest: () => ({ dataset: { swimlaneId: 'l1' } }) }];
  world.deleteColumn('c1');
  world.overlay.querySelector('#dc-move-check').checked = true;
  world.overlay.querySelector('#dc-target').value = 'c2';
  clickDelete(world);
  await settle();
  check('column_delete_should_release_the_hold_when_a_move_fails', {
    log: world.log,
    holds: world.BoardLive.holds,
    reloads: world.reloads,
  }, {
    log: ['move:t1', 'toast:Could not move tasks.'],
    holds: 0,
    reloads: 0,
  });

  world = makeWorld({ labels: true });
  world.deleteColumn('c1');
  clickDelete(world);
  await settle();
  check('column_delete_should_forget_the_column_label_filter', world.chrome.columnLabels, {});

  const buttons = ['bug', 'idea'].map((label) => {
    const button = { dataset: { markLabel: label }, active: null, pressed: null };
    button.classList = { toggle: (name, on) => { button.active = on; } };
    button.setAttribute = (name, value) => { button.pressed = value; };
    return button;
  });
  const marks = {
    closest: () => ({ dataset: { columnId: 'c1' } }),
    querySelectorAll: () => buttons,
    addEventListener: () => {},
  };
  const chrome = new Function('return {' + marksSrc + '};')();
  chrome.columnLabels = { c1: 'bug' };
  chrome.bindColumnMarks(marks);
  check('column_marks_should_paint_the_active_label_when_bound', buttons.map((b) => [b.active, b.pressed]), [[true, 'true'], [false, 'false']]);

  finish();
};

run();

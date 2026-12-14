const fs = require('fs');
const { boardEventPlan } = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');
const { slice } = require('./support/slice.js');
const { makeModalPage, loadModalRefresh, loadBoardLiveApply, settle } = require('./support/modal_page.js');

const screen = (task, panel) => ({ task, panel, fields: [{ id: 'modal-comment-input', value: '' }] });

const run = async () => {
  const page = makeModalPage();
  const modal = loadModalRefresh(page);
  const board = loadBoardLiveApply(modal);
  page.replies.t1 = screen('t1', 'Comments: 2 first note, Pomb AI reply');
  page.replies.t2 = screen('t2', 'Comments: 1 other card');
  const onPage = { t1: 'c1', t2: 'c2' };

  page.show(screen('t1', 'Comments: 1 first note'));
  page.type('modal-comment-input', 'draft', 2);
  const other = [{ kind: 'comment_added', task_id: 't2', column_id: 'c2' }];
  board.live.apply(boardEventPlan(other, onPage), other);
  await settle();
  check('an event for another card fetches nothing', page.fetched, []);
  check('the board card of the other event is still refreshed', board.boardRefreshes, ['t2']);
  check('the open panel is left alone', page.panel, 'Comments: 1 first note');
  check('the typed text is left alone', page.field('modal-comment-input').value, 'draft');

  page.close();
  const own = [{ kind: 'comment_added', task_id: 't1', column_id: 'c1' }];
  board.live.apply(boardEventPlan(own, onPage), own);
  await settle();
  check('no open modal fetches nothing', page.fetched, []);

  page.show(screen('t1', 'Comments: 1 first note'));
  page.editorOpen = true;
  await modal.refreshOpenModal('t1');
  check('an open description editor fetches nothing', page.fetched, []);
  page.editorOpen = false;
  const editors = {
    'an open question composer': 'data-qc-form',
    'an open comment edit box': 'tm-comment-edit-input',
    'an open subtask edit box': 'tm-subtask-edit',
    'an open new-child row': 'data-new-child-row',
  };
  for (const [name, marker] of Object.entries(editors)) {
    page.openEditors = [marker];
    await modal.refreshOpenModal('t1');
    check(name + ' fetches nothing', page.fetched, []);
  }
  page.openEditors = [];
  modal.setSubview(true);
  await modal.refreshOpenModal('t1');
  check('an open sub-view fetches nothing', page.fetched, []);
  modal.setSubview(false);
  check('the panel never changed', page.panel, 'Comments: 1 first note');

  page.gate = new Promise((release) => { page.release = release; });
  const pending = modal.refreshOpenModal('t1');
  page.show(screen('t2', 'Comments: 1 other card'));
  page.release();
  await pending;
  check('a reply for a card the owner left is dropped', page.panel, 'Comments: 1 other card');
  check('the dropped reply wires nothing', page.wired, 0);

  page.gate = new Promise((release) => { page.release = release; });
  const closing = modal.refreshOpenModal('t2');
  page.close();
  page.release();
  await closing;
  check('a reply for a closed modal is dropped', page.panel, '');
  check('the closed modal wires nothing', page.wired, 0);

  page.gate = undefined;
  page.show(screen('t1', 'Comments: 1 first note'));
  for (const refuse of ['status', 'network']) {
    page.fetched.length = 0;
    page.refuse = refuse;
    await modal.refreshOpenModal('t1');
    check('a ' + refuse + ' failure asks once', page.fetched, ['/api/tasks/t1/modal']);
    check('a ' + refuse + ' failure leaves the panel as it was', page.panel, 'Comments: 1 first note');
    check('a ' + refuse + ' failure wires nothing', page.wired, 0);
  }

  const src = fs.readFileSync(process.argv[2], 'utf8');
  check('refreshOpenModal has one call site', src.match(/refreshOpenModal\(/g).length, 1);
  const body = slice('  const refreshOpenModal', '  var modalSubviewOpen');
  check('refreshOpenModal asks for the modal html once', body.match(/fetchModalHtml\(/g).length, 1);
  check('refreshOpenModal starts no timer', /setTimeout|setInterval/.test(body), false);

  finish();
};

run();

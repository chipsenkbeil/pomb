const { check, finish } = require('./support/check.js');
const { makeModalPage, loadModalRefresh } = require('./support/modal_page.js');

const fieldsOf = (name, extra) => [
  { id: 'modal-name', value: name },
  { id: 'modal-comment-input', value: '' },
  { id: 'modal-subtask-input', value: '', type: 'text' },
  { id: 'tm-picker-input', value: '', type: 'search' },
  { id: '', value: '', type: 'text', question: 'c9' },
  { id: 'modal-chat-input', value: '' },
].concat(extra || []);

const run = async () => {
  const page = makeModalPage();
  const modal = loadModalRefresh(page);
  modal.setTab('comments');
  modal.setDirty(true);
  page.show({
    task: 't1',
    panel: 'Comments: 1 first note',
    fields: fieldsOf('Card'),
    buttons: ['tm-tab-comments'],
    scrollers: 3,
  });
  page.scrollers.forEach((el, i) => { el.scrollTop = 10 * (i + 1); });
  page.fields[4].value = 'Other: ship it';
  page.type('modal-chat-input', 'a half-typed question', 6);
  page.type('modal-comment-input', 'half a reply', 4);
  page.replies.t1 = {
    task: 't1',
    panel: 'Comments: 2 first note, Pomb AI reply',
    fields: fieldsOf('Card renamed by an agent'),
    buttons: ['tm-tab-comments'],
    scrollers: 3,
  };

  await modal.refreshOpenModal('t1');

  check('the open panel shows the new comment', page.panel, 'Comments: 2 first note, Pomb AI reply');
  check('one fetch of the modal html', page.fetched, ['/api/tasks/t1/modal']);
  check('the redrawn modal is wired again', page.wired, 1);
  const box = page.field('modal-comment-input');
  check('the typed text is still in the comment box', box.value, 'half a reply');
  check('the caret is where the owner left it', [box.selectionStart, box.selectionEnd], [4, 4]);
  check('the comment box keeps focus', page.active === box, true);
  check('the typed text is still in the chat box', page.field('modal-chat-input').value, 'a half-typed question');
  check('a typed answer in a question form survives', page.fields[4].value, 'Other: ship it');
  check('a box the owner did not touch shows the fresh text', page.field('modal-name').value, 'Card renamed by an agent');
  check('every scroll position is kept', page.scrollers.map((el) => el.scrollTop), [10, 20, 30]);
  check('the unsaved-changes flag is kept', modal.dirty(), true);
  check('the comment box is fitted to its text', page.fits, 1);

  page.type('modal-name', 'Owner rename', 6);
  page.type('modal-subtask-input', 'one more step', 3);
  page.type('tm-picker-input', 'zzz', 3);
  page.replies.t1 = {
    task: 't1',
    panel: 'Comments: 3 first note, Pomb AI reply, second reply',
    fields: [{ id: 'modal-name', value: 'Another agent rename' }, { id: 'modal-comment-input', value: '' }],
    buttons: [],
    scrollers: 3,
  };
  await modal.refreshOpenModal('t1');
  check('a typed title survives a second refresh', page.field('modal-name').value, 'Owner rename');
  check('the second refresh redraws the panel', page.panel, 'Comments: 3 first note, Pomb AI reply, second reply');
  check('the comment text survives the second refresh too', page.field('modal-comment-input').value, 'half a reply');
  check('a typed box the reply no longer has is dropped quietly', page.field('modal-subtask-input'), undefined);

  page.replies.t1.fields = fieldsOf('Fresh name');
  page.replies.t1.buttons = ['tm-tab-comments'];
  page.show(page.replies.t1);
  page.type('tm-picker-input', 'zzz', 3);
  await modal.refreshOpenModal('t1');
  check('a search box is not restored', page.field('tm-picker-input').value, '');

  page.active = page.field('modal-name');
  page.replies.t1.fields = fieldsOf('Newest name');
  await modal.refreshOpenModal('t1');
  check('a focused box the owner never typed in keeps focus', page.active === page.field('modal-name'), true);
  check('that box shows the fresh text', page.field('modal-name').value, 'Newest name');

  page.active = page.buttons['tm-tab-comments'];
  await modal.refreshOpenModal('t1');
  check('a focused tab keeps focus', page.active === page.buttons['tm-tab-comments'], true);

  const commentFits = page.fits;
  modal.setTab('chat');
  await modal.refreshOpenModal('t1');
  check('a redraw on the Chat tab fits the chat box', [page.chatFits, page.fits], [1, commentFits]);

  modal.setDirty(false);
  await modal.refreshOpenModal('t1');
  check('a clean modal stays clean', modal.dirty(), false);

  finish();
};

run();

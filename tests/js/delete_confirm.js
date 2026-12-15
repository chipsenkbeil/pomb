const { check, finish } = require('./support/check.js');
const { block } = require('./support/slice.js');
var headers = {
  todo: { dataset: { isDone: '0' } },
  finished: { dataset: { isDone: '1' } },
  Done: { dataset: { isDone: '0' } },
};
var document = {
  querySelector: function (selector) {
    var id = /data-column-id="([^"]*)"/.exec(selector)[1];
    return headers[id] || null;
  },
};
function cssEscape(s) { return String(s); }
eval(block('  function deleteConfirmMessage('));

function cardIn(columnId) {
  return { closest: function () { return { dataset: { columnId: columnId } }; } };
}

var plain = 'Delete "Ship it"?';
check('a done column warns', deleteConfirmMessage('Ship it', cardIn('finished')),
  plain + ' It stays in the Recycle bin for 30 days.');
check('another column keeps the plain confirm', deleteConfirmMessage('Ship it', cardIn('todo')), plain);
check('a column named Done that is not a done column keeps the plain confirm',
  deleteConfirmMessage('Ship it', cardIn('Done')), plain);
check('no card keeps the plain confirm', deleteConfirmMessage('Ship it', null), plain);
finish();

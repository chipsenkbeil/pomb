const { check, finish } = require('./support/check.js');
const { slice } = require('./support/slice.js');

const body = slice('function openBulkMenu(x, y) {', 'function bulkSubmenuButton(');

function openWith(empty) {
  const selectors = [];
  const placed = [];
  const menu = {
    querySelector(sel) {
      selectors.push(sel);
      return empty ? null : {};
    },
  };
  const document = { getElementById: (id) => (id === 'bulk-ctx-menu' ? menu : null) };
  const open = new Function(
    'selectedCards', 'placeMenu', 'document',
    'var bulkCards = [];\n' + body + '\nreturn openBulkMenu;'
  )(() => [{}], () => placed.push(1), document);
  open(3, 4);
  return { selectors, placed };
}

const viewer = openWith(true);
check('bulk_menu_open_should_leave_an_empty_menu_closed', viewer.placed.length, 0);

const editor = openWith(false);
check('bulk_menu_open_should_place_a_menu_that_has_buttons', editor.placed.length, 1);
check('bulk_menu_open_should_look_only_for_the_act_buttons', editor.selectors, ['[data-bulk-act]']);

finish();

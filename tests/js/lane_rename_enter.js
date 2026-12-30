var src = require('fs').readFileSync(process.argv[2], 'utf8');
const { slice } = require('./support/slice.js');

var toasts = [];
var patches = [];
var nameValue = '';
var dialog = { hidden: false };
var description = { value: '' };
var editLaneId = 'lane1';
var editLaneLimits = [];
var editLaneDescription = '';
var document = {
  getElementById: function (id) {
    if (id === 'le-name') return { value: nameValue };
    if (id === 'le-description') return description;
    return dialog;
  },
};
function toast(msg) { toasts.push(msg); }
function api() { return Promise.resolve({ ok: true }); }
function drained(res) { return res; }
function applyLaneEdit(id, patch) { patches.push([id, patch.name]); }
eval(slice('  function doSaveLane() {', '\n  function refreshLaneCounts'));
eval(slice('  function onLaneNameKeydown(', '\n  }\n') + '\n  }\n');

const { check, finish } = require('./support/check.js');
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
function press(key) {
  var prevented = false;
  onLaneNameKeydown({ key: key, preventDefault: function () { prevented = true; } });
  return prevented;
}

(async () => {
  nameValue = '  Ops  ';
  check('Enter in the rename name field is consumed', press('Enter'), true);
  await settle();
  check('lane_edit_should_save_on_enter_after_the_save_settles', patches, [['lane1', 'Ops']]);
  check('Enter in the rename name field closes the dialog', dialog.hidden, true);

  patches.length = 0; dialog.hidden = false; nameValue = '   ';
  press('Enter');
  await settle();
  check('Enter with an empty name shows the toast', toasts, ['Swimlane name is required.']);
  check('Enter with an empty name saves nothing', patches, []);
  check('Enter with an empty name keeps the dialog open', dialog.hidden, false);

  toasts.length = 0; nameValue = 'Ops';
  check('Enter while composing is not consumed', (function () {
    var prevented = false;
    onLaneNameKeydown({ key: 'Enter', isComposing: true, preventDefault: function () { prevented = true; } });
    return prevented;
  })(), false);
  await settle();
  check('Enter while composing saves nothing', patches, []);
  check('Enter with keyCode 229 is not consumed', (function () {
    var prevented = false;
    onLaneNameKeydown({ key: 'Enter', keyCode: 229, preventDefault: function () { prevented = true; } });
    return prevented;
  })(), false);
  await settle();
  check('Enter with keyCode 229 saves nothing', patches, []);

  check('another key is not consumed', press('a'), false);
  await settle();
  check('another key saves nothing', patches, []);

  check('the name field is wired to the handler',
    /getElementById\('le-name'\)\.addEventListener\('keydown', onLaneNameKeydown\)/.test(src), true);

  finish();
})();

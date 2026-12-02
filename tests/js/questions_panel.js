const fs = require('fs');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf("  pages['questions'] = () => {");
const stop = src.indexOf('\n  };\n', start);
if (start < 0 || stop < start) throw new Error('questions handler not found');
const handlerSrc = src.slice(start, stop + '\n  };\n'.length);

const { check, finish } = require('./support/check.js');

const pages = {};
const removed = [];
let rowsLeft = 0;
let boardsLeft = 1;
let clickListener = null;
let submitListener = null;
const list = {
  addEventListener: (type, handler) => {
    if (type === 'click') clickListener = handler;
    if (type === 'submit') submitListener = handler;
  },
  querySelector: () => (boardsLeft > 0 ? {} : null),
};
const empty = { hidden: true };
const error = { hidden: true, textContent: '' };
const elementsById = { 'questions-boards': list, 'questions-empty': empty, 'questions-error': error };
const document = { getElementById: (id) => elementsById[id] };

const controls = [{ disabled: false }, { disabled: false }];
const section = {
  querySelectorAll: () => new Array(rowsLeft),
  remove: () => { removed.push('section'); boardsLeft = 0; },
};
const panel = {
  previousElementSibling: { remove: () => { removed.push('row'); } },
  closest: (selector) => (selector === '[data-questions-board]' ? section : null),
  remove: () => { removed.push('panel'); },
};
const block = {
  querySelectorAll: () => controls,
  closest: (selector) => (selector === '[data-question-panel]' ? panel : null),
  getAttribute: (name) => (name === 'data-question-task' ? 't1' : null),
};

const sent = [];
let reply = { ok: true };
const fetch = (url, options) => {
  sent.push({ url, options });
  return Promise.resolve(reply);
};
eval(handlerSrc);
pages['questions']();

const settle = () => new Promise((resolve) => setImmediate(resolve));
const choiceTarget = (disabled) => ({
  closest: (selector) => {
    if (selector === '[data-question-open]') return null;
    if (selector === '[data-question-choice]') {
      return {
        disabled,
        getAttribute: (name) => (name === 'data-question-comment' ? 'c1' : '2'),
        closest: (inner) => (inner === '.tm-question' ? block : null),
      };
    }
    return null;
  },
});
const otherForm = (text) => {
  const el = {
    closest: (selector) => (selector === '[data-question-form]' ? el : selector === '.tm-question' ? block : null),
    getAttribute: () => 'c1',
    querySelector: () => ({ value: text }),
  };
  return el;
};

(async () => {
  const attrs = {};
  const nextRow = { hidden: true };
  const opener = {
    closest: (selector) => (selector === 'tr' ? { nextElementSibling: nextRow } : null),
    setAttribute: (name, value) => { attrs[name] = value; },
  };
  const openTarget = { closest: (selector) => (selector === '[data-question-open]' ? opener : null) };
  clickListener({ target: openTarget });
  check('the Answer button shows the panel and marks itself expanded', [nextRow.hidden, attrs['aria-expanded']], [false, 'true']);
  clickListener({ target: openTarget });
  check('a second click on the Answer button hides the panel again', [nextRow.hidden, attrs['aria-expanded']], [true, 'false']);

  clickListener({ target: choiceTarget(true) });
  await settle();
  check('a disabled choice sends nothing', sent.length, 0);

  rowsLeft = 1;
  clickListener({ target: choiceTarget(false) });
  check('questions_panel_should_post_the_chosen_answer: the controls lock while the answer posts', controls.map((c) => c.disabled), [true, true]);
  await settle();
  check('questions_panel_should_post_the_chosen_answer: it posts to the answer url', sent[0].url, '/api/tasks/t1/comments/c1/answer');
  check('questions_panel_should_post_the_chosen_answer: it uses POST', sent[0].options.method, 'POST');
  check('questions_panel_should_post_the_chosen_answer: it sends the choice number', JSON.parse(sent[0].options.body), { choice: 2 });
  check('questions_panel_should_post_the_chosen_answer: only the row and panel leave a board that keeps other questions', removed, ['row', 'panel']);
  check('questions_panel_should_post_the_chosen_answer: the empty state stays hidden while questions remain', empty.hidden, true);

  removed.length = 0;
  rowsLeft = 0;
  clickListener({ target: choiceTarget(false) });
  await settle();
  check('questions_panel_should_post_the_chosen_answer: the board section leaves with its last question', removed, ['row', 'panel', 'section']);
  check('questions_panel_should_post_the_chosen_answer: the empty state shows when the last question leaves', empty.hidden, false);

  const form = otherForm('  later  ');
  let prevented = 0;
  submitListener({ target: form, preventDefault: () => { prevented++; } });
  await settle();
  check('questions_panel_should_post_the_other_text: the submit stops the browser submitting the form', prevented, 1);
  check('questions_panel_should_post_the_other_text: it sends the trimmed text as the answer', JSON.parse(sent[2].options.body), { other: 'later' });

  submitListener({ target: otherForm('   '), preventDefault: () => {} });
  await settle();
  check('a blank Other text sends nothing', sent.length, 3);

  removed.length = 0;
  reply = { ok: false, status: 409 };
  clickListener({ target: choiceTarget(false) });
  await settle();
  check('a refused answer keeps the row and unlocks the controls', [removed, controls.map((c) => c.disabled)], [[], [false, false]]);
  check('a refused answer shows the error', [error.hidden, error.textContent], [false, 'Could not save the answer: HTTP 409']);
  finish();
})();

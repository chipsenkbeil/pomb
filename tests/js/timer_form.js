const fs = require('fs');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf('  function wireTimerForm(');
const end = src.indexOf('\n  }\n', start) + '\n  }\n'.length;
if (start < 0 || end < start) throw new Error('wireTimerForm not found');

const { check, finish } = require('./support/check.js');

const lines = {
  'timer-saved': { hidden: true, textContent: '' },
  'timer-error': { hidden: true, textContent: '' },
};
const document = { getElementById: (id) => lines[id] };
eval(src.slice(start, end));

function makeForm(values) {
  const form = { listeners: {}, elements: {} };
  Object.keys(values).forEach((name) => { form.elements[name] = { value: values[name] }; });
  form.addEventListener = (type, handler) => { form.listeners[type] = handler; };
  return form;
}

function submit(form, jsonRequest) {
  let prevented = 0;
  const failed = (element, prefix) => (ex) => {
    element.textContent = prefix + ex.message;
    element.hidden = false;
  };
  wireTimerForm(form, jsonRequest, failed);
  form.listeners.submit({ preventDefault: () => { prevented++; } });
  return prevented;
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

(async () => {
  const typed = {
    pomodoro_minutes: '25',
    short_break_minutes: '5',
    long_break_minutes: '15',
    long_break_every: '4',
    interrupt_reasons: 'Phone call\n\n  Meeting  \n',
  };

  const sent = [];
  const form = makeForm(typed);
  const prevented = submit(form, (method, url, body) => {
    sent.push([method, url, body]);
    return Promise.resolve({});
  });
  check('timer.form.should.put.the.lengths.and.reasons: the page post is prevented', prevented, 1);
  check('timer.form.should.put.the.lengths.and.reasons: one PUT goes to /api/settings', sent.map((s) => [s[0], s[1]]), [['PUT', '/api/settings']]);
  check('timer.form.should.put.the.lengths.and.reasons: the lengths go as numbers and the reasons as trimmed lines', sent[0][2], {
    pomodoro_minutes: 25,
    short_break_minutes: 5,
    long_break_minutes: 15,
    long_break_every: 4,
    interrupt_reasons: ['Phone call', 'Meeting'],
  });
  check('timer.form.should.put.the.lengths.and.reasons: the Saved line stays hidden until the save lands', lines['timer-saved'].hidden, true);
  await settle();
  check('timer.form.should.put.the.lengths.and.reasons: the Saved line shows after the save', lines['timer-saved'].hidden, false);

  form.listeners.submit({ preventDefault: () => {} });
  check('timer.form.should.put.the.lengths.and.reasons: the next submit hides the Saved line', lines['timer-saved'].hidden, true);
  await settle();

  const refusedForm = makeForm(typed);
  lines['timer-saved'].hidden = true;
  submit(refusedForm, () => Promise.reject(new Error('long_break_every is too high')));
  await settle();
  check('timer.form.should.show.the.refusal: the error line shows the refusal text', lines['timer-error'].textContent, 'Could not save the timer settings: long_break_every is too high');
  check('timer.form.should.show.the.refusal: the error line is visible', lines['timer-error'].hidden, false);
  check('timer.form.should.show.the.refusal: no Saved line shows', lines['timer-saved'].hidden, true);
  check('timer.form.should.show.the.refusal: the typed values stay', [refusedForm.elements.pomodoro_minutes.value, refusedForm.elements.interrupt_reasons.value], ['25', typed.interrupt_reasons]);

  refusedForm.listeners.submit({ preventDefault: () => {} });
  check('timer.form.should.show.the.refusal: the next submit hides the old error', lines['timer-error'].hidden, true);
  await settle();

  finish();
})();

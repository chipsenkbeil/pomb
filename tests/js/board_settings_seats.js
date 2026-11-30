const fs = require('fs');
const src = fs.readFileSync('static/pages.js', 'utf8');
const start = src.indexOf("  pages['board-settings-seats'] = function () {");
const end = src.indexOf('\n  };\n', start) + '\n  };\n'.length;
if (start < 0 || end < start) throw new Error('board-settings-seats page not found');

const pages = {};
const listeners = {};
const elements = {};
const element = (id) => {
  if (!elements[id]) {
    elements[id] = {
      id,
      value: '',
      hidden: true,
      textContent: '',
      addEventListener: (type, fn) => { listeners[`${id}:${type}`] = fn; },
    };
  }
  return elements[id];
};
const row = (name, role) => ({ dataset: { seatName: name, seatRole: role } });
const rows = [row('code', 'reviewer'), row('verify', 'verifier')];
const table = element('seat-table');
table.querySelectorAll = () => rows;
const document = {
  querySelector: () => ({ dataset: { boardId: 'b 1' } }),
  getElementById: element,
};
const sent = [];
const waiting = [];
global.window = { location: { reload: () => { global.reloaded = true; } } };
global.fetch = (url, options) => {
  sent.push({ url, options });
  return new Promise((resolve) => {
    waiting.push((reply) => resolve(reply));
  });
};
eval(src.slice(start, end));
pages['board-settings-seats']();

const { check, finish } = require('./support/check.js');
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const removeClick = (target, disabled) => {
  const button = { disabled, closest: (selector) => (selector === 'tr' ? target : button) };
  listeners['seat-table:click']({ target: { closest: (selector) => (selector === '.seat-remove' ? button : null) } });
};

const name = element('seat-name');
const role = element('seat-role');
const error = element('seat-error');

name.value = '   ';
listeners['seat-add:click']();
check('a blank name sends no request', sent.length, 0);
check('a blank name shows the refusal', error.textContent, 'A seat needs a name.');
check('a blank name unhides the error', error.hidden, false);

name.value = ' test ';
role.value = 'reviewer';
listeners['seat-add:click']();
check('add hides the earlier error', error.hidden, true);
check('add sends one PUT to the board seats', [sent.length, sent[0].url, sent[0].options.method], [1, '/api/boards/b%201/seats', 'PUT']);
check('add sends the current rows plus the new seat', JSON.parse(sent[0].options.body), {
  seats: [
    { name: 'code', role: 'reviewer' },
    { name: 'verify', role: 'verifier' },
    { name: 'test', role: 'reviewer' },
  ],
});
waiting.shift()({ ok: true });

settle().then(() => {
  check('a saved add reloads the page', global.reloaded, true);
  removeClick(rows[0], true);
  check('a disabled remove button sends nothing', sent.length, 1);
  removeClick(rows[0], false);
  check('remove sends the rows that are left', JSON.parse(sent[1].options.body), {
    seats: [{ name: 'verify', role: 'verifier' }],
  });
  waiting.shift()({ ok: false, text: () => Promise.resolve(JSON.stringify({ message: 'seat "verify" is listed twice' })) });
  return settle();
}).then(() => {
  check('a refused save shows the server message', error.textContent, 'seat "verify" is listed twice');
  check('a refused save unhides the error', error.hidden, false);
  finish();
});

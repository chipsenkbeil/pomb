const fs = require('fs');
const src = fs.readFileSync('static/pages.js', 'utf8');
const start = src.indexOf("  pages['board-settings-new-task-position'] = function () {");
const end = src.indexOf('\n  };\n', start) + '\n  };\n'.length;
if (start < 0 || end < start) throw new Error('board-settings-new-task-position page not found');

const { check, finish } = require('./support/check.js');
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const build = (checked, before = 'Bottom of column') => {
  const pages = {};
  const listeners = {};
  const elements = {};
  const element = (id) => {
    if (!elements[id]) {
      elements[id] = {
        id,
        hidden: true,
        textContent: '',
        addEventListener: (type, fn) => { listeners[`${id}:${type}`] = fn; },
      };
    }
    return elements[id];
  };
  const overlay = element('ntp-overlay');
  overlay.hidden = false;
  overlay.querySelector = () => ({ value: checked });
  const position = element('ntp-value');
  position.textContent = before;
  const error = element('ntp-error');
  const document = {
    querySelector: () => ({ getAttribute: (name) => (name === 'data-board-id' ? 'b 1' : null) }),
    getElementById: element,
  };
  const state = { sent: [], waiting: [], reloaded: false, fail: false };
  const window = { location: { reload: () => { state.reloaded = true; } } };
  const fetch = (url, options) => {
    state.sent.push({ url, options });
    if (state.fail) return Promise.reject(new Error('offline'));
    return new Promise((resolve) => { state.waiting.push(resolve); });
  };
  eval(src.slice(start, end));
  pages['board-settings-new-task-position']();
  const click = () => listeners['ntp-save:click']();
  return { state, error, overlay, position, click };
};

const message = 'Could not save the position of new tasks.';

const saved = build('top');
saved.error.hidden = false;
saved.click();
check('new task position save should patch in place and send top', JSON.parse(saved.state.sent[0].options.body), { new_tasks_at_top: true });
check('new task position save should patch in place and hide the earlier error', saved.error.hidden, true);
saved.state.waiting.shift()({ ok: true });

const bottom = build('bottom', 'Top of column');
bottom.click();
check('new task position save should patch in place and send bottom', JSON.parse(bottom.state.sent[0].options.body), { new_tasks_at_top: false });
bottom.state.waiting.shift()({ ok: true });

const refused = build('top');
refused.click();
refused.state.waiting.shift()({ ok: false });

const rejected = build('top');
rejected.state.fail = true;
rejected.click();

settle().then(() => {
  check('new task position save should patch in place', [saved.position.textContent, saved.overlay.hidden, saved.state.reloaded], ['Top of column', true, false]);
  check('new task position save should patch in place from top to bottom', [bottom.position.textContent, bottom.overlay.hidden, bottom.state.reloaded], ['Bottom of column', true, false]);
  check('new task position refused save should patch nothing', [refused.position.textContent, refused.overlay.hidden, refused.state.reloaded, refused.error.textContent, refused.error.hidden], ['Bottom of column', false, false, message, false]);
  check('new task position rejected save should patch nothing', [rejected.position.textContent, rejected.overlay.hidden, rejected.state.reloaded, rejected.error.textContent, rejected.error.hidden], ['Bottom of column', false, false, message, false]);
  finish();
});

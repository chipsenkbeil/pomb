const fs = require('fs');
const src = fs.readFileSync('static/pages.js', 'utf8');
const start = src.indexOf("  pages['board-settings-estimate-unit'] = function () {");
const end = src.indexOf('\n  };\n', start) + '\n  };\n'.length;
if (start < 0 || end < start) throw new Error('board-settings-estimate-unit page not found');

const { check, finish } = require('./support/check.js');
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const build = () => {
  const pages = {};
  const listeners = {};
  const elements = {};
  const element = (id) => {
    if (!elements[id]) {
      elements[id] = {
        id,
        hidden: true,
        textContent: '',
        dataset: {},
        addEventListener: (type, fn) => { listeners[`${id}:${type}`] = fn; },
      };
    }
    return elements[id];
  };
  const value = element('estimate-unit-value');
  value.textContent = 'Hours';
  const button = element('estimate-unit-switch');
  button.textContent = 'Switch to points';
  button.dataset.points = '1';
  const error = element('estimate-unit-error');
  const document = {
    querySelector: () => ({ dataset: { boardId: 'b 1' } }),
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
  pages['board-settings-estimate-unit']();
  const click = () => listeners['estimate-unit-switch:click']();
  const shown = () => [value.textContent, button.textContent, button.dataset.points];
  return { state, error, click, shown };
};

const unchanged = ['Hours', 'Switch to points', '1'];
const message = 'Could not switch the estimation unit.';

const saved = build();
saved.error.hidden = false;
saved.click();
check('estimate unit save should patch in place and send points', JSON.parse(saved.state.sent[0].options.body), { estimate_in_points: true });
check('estimate unit save should patch in place and hide the earlier error', saved.error.hidden, true);
saved.state.waiting.shift()({ ok: true });

const refused = build();
refused.click();
refused.state.waiting.shift()({ ok: false });

const rejected = build();
rejected.state.fail = true;
rejected.click();

settle().then(() => {
  check('estimate unit save should patch in place', [saved.shown(), saved.state.reloaded], [['Points', 'Switch to hours', '0'], false]);
  check('estimate unit refused save should patch nothing', [refused.shown(), refused.state.reloaded, refused.error.textContent, refused.error.hidden], [unchanged, false, message, false]);
  check('estimate unit rejected save should patch nothing', [rejected.shown(), rejected.state.reloaded, rejected.error.textContent, rejected.error.hidden], [unchanged, false, message, false]);

  saved.click();
  check('estimate unit two switches should flip back and send hours', JSON.parse(saved.state.sent[1].options.body), { estimate_in_points: false });
  saved.state.waiting.shift()({ ok: true });
  return settle();
}).then(() => {
  check('estimate unit two switches should flip back', [saved.shown(), saved.state.reloaded], [unchanged, false]);
  finish();
});

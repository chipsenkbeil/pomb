const fs = require('fs');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf('  const CommitUrl = {');
const page = src.indexOf("  pages['board-settings-commit-url'] = () => {");
const end = src.indexOf('\n  };\n', page) + '\n  };\n'.length;
if (start < 0 || page < start || end < page) throw new Error('board-settings-commit-url not found');

const { check, finish } = require('./support/check.js');

const LOADED = 'https://git.example.com/commit/{hash}';
const SAVED = 'https://forge.example.org/c/{hash}';

const node = () => {
  const el = { dataset: {}, listeners: {}, hidden: true, value: '', textContent: '' };
  el.addEventListener = (type, handler) => { el.listeners[type] = handler; };
  el.focus = () => {};
  return el;
};
const elements = {};
const ids = [
  'commit-url-dialog',
  'commit-url-input',
  'commit-url-error',
  'commit-url-label',
  'commit-url-edit',
  'commit-url-cancel',
  'commit-url-save',
];
ids.forEach((id) => { elements[id] = node(); });
const document = {
  getElementById: (id) => elements[id],
  querySelector: () => ({ dataset: { boardId: 'b1' } }),
};
const fetch = (url, options) => Promise.resolve({
  ok: true,
  json: () => Promise.resolve({ commit_url_template: JSON.parse(options.body).commit_url_template }),
});
const pages = {};
eval(src.slice(start, end));

const input = elements['commit-url-input'];
const edit = () => elements['commit-url-edit'].listeners.click({ preventDefault: () => {} });
const cancel = () => elements['commit-url-cancel'].listeners.click();
const settle = () => new Promise((resolve) => setImmediate(resolve));

(async () => {
  input.value = LOADED;
  pages['board-settings-commit-url']();

  edit();
  input.value = 'https://abandoned.example.net/{hash}';
  cancel();
  check('commit_url_cancel_should_restore_the_saved_template: Cancel hides the dialog', elements['commit-url-dialog'].hidden, true);
  edit();
  check('commit_url_cancel_should_restore_the_saved_template: the input shows the loaded template after Cancel', input.value, LOADED);
  cancel();

  input.value = SAVED;
  elements['commit-url-save'].listeners.click();
  await settle();
  check('commit_url_cancel_should_restore_the_saved_template: a save writes the label', elements['commit-url-label'].textContent, SAVED);

  edit();
  input.value = 'https://abandoned.example.net/{hash}';
  cancel();
  edit();
  check('commit_url_cancel_should_restore_the_saved_template: the input shows the newly saved template after a later Cancel', input.value, SAVED);

  finish();
})();

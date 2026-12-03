const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

const { check, finish } = require('./support/check.js');

const makeEl = (tag) => ({
  tag,
  children: [],
  attrs: {},
  style: {},
  hidden: false,
  setAttribute(k, v) { this.attrs[k] = v; },
  getAttribute(k) { return this.attrs[k]; },
  appendChild(c) { this.children.push(c); },
  closest() { return null; },
  getBoundingClientRect() { return { right: 0, bottom: 0, top: 0 }; },
  offsetWidth: 0,
  offsetHeight: 0,
});
const spans = ['\u{1F680}', '\u{1F9EA}'].map((ch) => {
  const s = makeEl('span');
  s.setAttribute('data-emoji', ch);
  return s;
});
const asked = [];
const body = makeEl('body');
const document = {
  body,
  createElement: makeEl,
  querySelectorAll: (sel) => { asked.push(sel); return spans; },
};
const window = { innerWidth: 800, innerHeight: 600 };
const closeAllTmMenus = () => {};

const { toggleEmojiPop, getPop } = eval('(() => {' + slice('  var emojiPop = null;', '  var pendingCommentDraft') + 'return { toggleEmojiPop, getPop: () => emojiPop };})()');

toggleEmojiPop(makeEl('button'));
const pop = getPop();
check('the picker reads the modal list', asked, ['#tm-reaction-emoji [data-emoji]']);
check('one button per listed emoji', pop.children.length, 2);
check('the buttons carry the listed emoji', pop.children.map((b) => b.textContent), ['\u{1F680}', '\u{1F9EA}']);
finish();

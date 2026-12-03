const fs = require('fs');
const vm = require('vm');
const { check, finish } = require('./support/check.js');

const pure = fs.readFileSync('static/pure.js', 'utf8');
const pages = fs.readFileSync('static/pages.js', 'utf8');

const TASK_SETTINGS = [
  'board-settings-due-time',
  'board-settings-default-member',
  'board-settings-estimate-unit',
  'board-settings-numbering',
  'board-settings-seats',
  'board-settings-new-task-position',
];

const WIRED = {
  'board-settings-due-time': ['due-time-edit:click', 'due-time-save:click'],
  'board-settings-default-member': ['default-member-edit:click', 'default-member-save:click'],
  'board-settings-estimate-unit': ['estimate-unit-switch:click'],
  'board-settings-numbering': ['numbering-activate:click', 'numbering-wizard-next:click', 'numbering-rename:click'],
  'board-settings-seats': ['seat-add:click', 'seat-table:click'],
  'board-settings-new-task-position': ['ntp-edit:click', 'ntp-save:click'],
};

const load = (scripts) => {
  const listeners = [];
  const errors = [];
  const elements = {};
  const node = (id) => {
    if (!elements[id]) {
      elements[id] = {
        id,
        dataset: { boardId: 'b1', serverOffsetSecs: '0', points: '0' },
        hidden: true,
        value: '09:00',
        textContent: '',
        addEventListener: (type) => { listeners.push(id + ':' + type); },
        getAttribute: () => 'b1',
        focus: () => {},
        querySelector: () => node(id + '>q'),
        querySelectorAll: () => [],
      };
    }
    return elements[id];
  };
  const document = {
    getElementById: node,
    querySelector: () => node('page'),
    querySelectorAll: (selector) => (selector === '[data-page]' ? TASK_SETTINGS.map((page) => ({ dataset: { page } })) : []),
    addEventListener: () => {},
  };
  const sandbox = {
    document,
    window: { addEventListener: () => {} },
    location: {},
    console: { error: (...args) => { errors.push(args.map(String).join(' ')); } },
  };
  vm.createContext(sandbox);
  scripts.forEach((script) => vm.runInContext(script, sandbox));
  return { listeners, errors };
};

const ordered = load([pure, pages]);
check('pure.js before pages.js raises no page error', ordered.errors, []);
TASK_SETTINGS.forEach((page) => {
  WIRED[page].forEach((wire) => {
    check('each task settings handler wires ' + wire, ordered.listeners.includes(wire), true);
  });
});

const broken = load([pages]);
check('a throwing page is named in the error log', broken.errors.some((line) => line.includes('board-settings-due-time')), true);
TASK_SETTINGS.slice(1).forEach((page) => {
  WIRED[page].forEach((wire) => {
    check('a throwing page leaves the rest wired for ' + wire, broken.listeners.includes(wire), true);
  });
});
check('a throwing page wires nothing of its own', broken.listeners.includes('due-time-edit:click'), false);

finish();

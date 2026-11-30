const fs = require('fs');
const src = fs.readFileSync('static/pages.js', 'utf8');
const formStart = src.indexOf('  var TokenForm = {');
const formEnd = src.indexOf('\n  };\n', formStart) + '\n  };\n'.length;
const helpersStart = src.indexOf('  function pickerEl(');
const helpersEnd = src.indexOf('  function pickerTrigger(');
const mountStart = src.indexOf('  function mountPermissionPicker(');
const mountEnd = src.indexOf('  const TabKeys = {', mountStart);
if (formStart < 0 || formEnd < formStart) throw new Error('TokenForm not found');
if (helpersStart < 0 || helpersEnd < helpersStart) throw new Error('picker helpers not found');
if (mountStart < 0 || mountEnd < mountStart) throw new Error('mountPermissionPicker not found');

class Node {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.own = '';
    this.dataset = {};
    this.className = '';
    this.classList = { add: () => {} };
  }
  get textContent() {
    return this.own + this.children.map((child) => child.textContent).join('');
  }
  set textContent(value) {
    this.own = value;
    this.children = [];
  }
  appendChild(child) {
    this.children.push(child);
    return child;
  }
  setAttribute() {}
  addEventListener() {}
}
const document = {
  createElement: (tag) => new Node(tag),
  createElementNS: (ns, tag) => new Node(tag),
  createTextNode: (text) => {
    const node = new Node('#text');
    node.own = text;
    return node;
  },
};
let pickerMenu = null;
eval(src.slice(formStart, formEnd));
eval(src.slice(helpersStart, helpersEnd));
eval(src.slice(mountStart, mountEnd));

const { check, finish } = require('./support/check.js');

const catalog = [
  { name: 'boards.read', group: 'boards', description: 'See boards.', presets: ['read'], required: true },
  { name: 'tasks.read', group: 'tasks', description: 'Read tasks.', presets: ['read'] },
];

const mounted = (...options) => {
  const root = new Node('div');
  root.id = 'picker';
  const picker = mountPermissionPicker(root, catalog, [], ...options);
  picker.start(['tasks.read']);
  return root.textContent;
};

const withoutMenu = mounted({ actAs: false });
const withMenu = mounted();
const withTrueMenu = mounted({ actAs: true });

check('role_picker_act_as_false_hides_the_menu: no Act as text', withoutMenu.indexOf('Act as') >= 0, false);
check('role_picker_act_as_false_hides_the_menu: the Permissions heading stays', withoutMenu.indexOf('Permissions') >= 0, true);
check('role_picker_act_as_false_hides_the_menu: the Add permissions button stays', withoutMenu.indexOf('Add permissions') >= 0, true);
check('role_picker_act_as_absent_keeps_the_menu: Act as text shows', withMenu.indexOf('Act as') >= 0, true);
check('role_picker_act_as_absent_keeps_the_menu: the Permissions heading shows', withMenu.indexOf('Permissions') >= 0, true);
check('role_picker_act_as_absent_keeps_the_menu: the Add permissions button shows', withMenu.indexOf('Add permissions') >= 0, true);
check('role_picker_act_as_true_keeps_the_menu: Act as text shows', withTrueMenu.indexOf('Act as') >= 0, true);

const leavesCatalog = catalog.concat([
  { name: 'tasks.create', group: 'tasks', description: 'Create tasks.', presets: ['work'] },
  { name: 'boards.create', group: 'boards', description: 'Make boards.', presets: ['lead'] },
]);
const reviewer = { id: 'r1', name: 'reviewer', permissions: ['tasks.read'] };
const mountedFor = (...options) => {
  const root = new Node('div');
  root.id = 'picker';
  const picker = mountPermissionPicker(root, leavesCatalog, [reviewer], ...options);
  picker.start(['boards.read', 'tasks.read']);
  return root.textContent;
};
const asked = ['tasks.read', 'tasks.create', 'boards.create'];
check('role_picker_leaves_hint: a requested set shows what the role leaves out',
  mountedFor({ requested: asked }).indexOf('Role reviewer leaves out: Create tasks, Make boards.') >= 0, true);
check('role_picker_leaves_hint: no requested set shows no leaves hint',
  mountedFor().indexOf('leaves out') >= 0, false);
check('role_picker_leaves_hint: a request the role covers shows no leaves hint',
  mountedFor({ requested: ['tasks.read'] }).indexOf('leaves out') >= 0, false);

const roleCardMounts = src.split("mountPermissionPicker(card.querySelector('.role-picker'), catalog, [], { actAs: false })").length - 1;
const freshCardMounts = src.split("mountPermissionPicker(freshCard.querySelector('.role-picker'), catalog, [], { actAs: false })").length - 1;
check('role_picker_act_as_role_cards_opt_out: the existing role cards pass actAs false', roleCardMounts, 1);
check('role_picker_act_as_role_cards_opt_out: the new role card passes actAs false', freshCardMounts, 1);

finish();

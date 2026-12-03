const fs = require('fs');
const src = fs.readFileSync('static/pages.js', 'utf8');
const start = src.indexOf('  var TokenForm = {');
const end = src.indexOf('\n  };\n', start) + '\n  };\n'.length;
if (start < 0 || end < start) throw new Error('TokenForm not found');
eval(src.slice(start, end));

const { check, finish } = require('./support/check.js');

const doc = {
  createElement: (tag) => {
    const node = { tag: tag, children: [], listeners: {}, className: '', textContent: '' };
    node.appendChild = (child) => { node.children.push(child); };
    node.addEventListener = (name, listener) => { node.listeners[name] = listener; };
    Object.defineProperty(node, 'textContent', {
      get: () => node.text || '',
      set: (value) => { node.text = value; if (value === '') node.children = []; },
    });
    return node;
  },
};
const box = doc.createElement('div');
let loads = 0;
const retry = () => { loads += 1; };

check('token_form_load_failure: the permissions message names the failure',
  TokenForm.loadFailure('permissions', new Error('HTTP 500')),
  'Could not load permissions: HTTP 500.');
check('token_form_load_failure: the boards message names the failure',
  TokenForm.loadFailure('boards', new Error('HTTP 503')),
  'Could not load boards: HTTP 503.');

TokenForm.showLoadFailure(doc, box, 'boards', new Error('HTTP 503'), retry);
TokenForm.showLoadFailure(doc, box, 'boards', new Error('HTTP 502'), retry);
check('token_form_load_failure: a second failure replaces the message and the button',
  box.children.map((child) => child.tag), ['p', 'button']);
check('token_form_load_failure: the box shows the newest failure',
  box.children[0].textContent, 'Could not load boards: HTTP 502.');
check('token_form_load_failure: the button reads Retry',
  box.children[1].textContent, 'Retry');
box.children[1].listeners.click();
check('token_form_load_failure: a click on Retry runs the loader again', loads, 1);
finish();

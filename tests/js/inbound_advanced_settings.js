const fs = require('fs');
const src = fs.readFileSync('static/pages.js', 'utf8');
const pageStart = src.indexOf("  pages['board-settings-inbound'] = () => {");
const pageEnd = src.indexOf('\n  };\n', pageStart) + '\n  };\n'.length;
const requestStart = src.indexOf('  function webhookRequest(method, url, body) {');
const requestEnd = src.indexOf('\n  }\n', requestStart) + '\n  }\n'.length;
if (pageStart < 0 || requestStart < 0) throw new Error('board-settings-inbound page not found');

const pages = {};
const listeners = {};
const elements = {};
const element = (id) => {
  if (!elements[id]) {
    elements[id] = {
      id,
      value: '',
      checked: false,
      hidden: true,
      textContent: '',
      selectedIndex: 0,
      options: [],
      selectedOptions: [],
      querySelectorAll: () => [],
      focus: () => {},
      select: () => {},
      addEventListener: (type, fn) => { listeners[`${id}:${type}`] = fn; },
    };
  }
  return elements[id];
};
const rowListeners = {};
const row = {
  dataset: {
    inboundId: 'a 1',
    name: 'Support',
    colorId: '',
    labels: '[]',
    subtasks: '[]',
    addSender: 'false',
    attachmentAllow: JSON.stringify(['*.pdf', 'scan*']),
    attachmentDeny: JSON.stringify(['*.exe']),
    htmlLineBreaks: 'true',
    htmlOverText: 'false',
  },
  querySelector: (selector) => ({
    addEventListener: (type, fn) => { rowListeners[`${selector}:${type}`] = fn; },
  }),
};
const document = {
  getElementById: element,
  querySelectorAll: () => [row],
};
const sent = [];
global.fetch = (url, options) => {
  sent.push({ url, options });
  return Promise.resolve({ ok: true, status: 200, text: () => Promise.resolve('') });
};
const window = { location: { origin: 'https://pomb.test', reload: () => {} } };
eval(src.slice(requestStart, requestEnd) + src.slice(pageStart, pageEnd));
pages['board-settings-inbound']();

const { check, finish } = require('./support/check.js');
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

rowListeners['.ib-settings:click']();
check('dialog_should_fill_the_advanced_controls: the whitelist shows one pattern per line', element('ib-settings-allow').value, '*.pdf\nscan*');
check('dialog_should_fill_the_advanced_controls: the blacklist shows one pattern per line', element('ib-settings-deny').value, '*.exe');
check('dialog_should_fill_the_advanced_controls: the line breaks switch is on', element('ib-settings-line-breaks').checked, true);
check('dialog_should_fill_the_advanced_controls: the HTML first switch is off', element('ib-settings-html-first').checked, false);
check('dialog_should_fill_the_advanced_controls: the dialog is shown', element('ib-settings-overlay').hidden, false);

Object.assign(row.dataset, { attachmentAllow: '[]', attachmentDeny: '[]', htmlLineBreaks: 'false', htmlOverText: 'true' });
rowListeners['.ib-settings:click']();
check('dialog_should_replace_the_controls_of_the_previous_row: the whitelist is emptied', element('ib-settings-allow').value, '');
check('dialog_should_replace_the_controls_of_the_previous_row: the blacklist is emptied', element('ib-settings-deny').value, '');
check('dialog_should_replace_the_controls_of_the_previous_row: the line breaks switch is off', element('ib-settings-line-breaks').checked, false);
check('dialog_should_replace_the_controls_of_the_previous_row: the HTML first switch is on', element('ib-settings-html-first').checked, true);

element('ib-settings-allow').value = ' *.pdf \r\n\r\n   \nreport*\n';
element('ib-settings-deny').value = '';
element('ib-settings-line-breaks').checked = true;
element('ib-settings-html-first').checked = false;
listeners['ib-settings-save:click']();

check('save_should_send_the_advanced_fields: one PATCH goes to the address', sent.map((call) => [call.options.method, call.url]), [['PATCH', '/api/inbound-addresses/a%201']]);
const body = JSON.parse(sent[0].options.body);
check('save_should_send_the_advanced_fields: the whitelist is split on lines, trimmed, blanks dropped', body.attachment_allow, ['*.pdf', 'report*']);
check('save_should_send_the_advanced_fields: an empty blacklist sends an empty list', body.attachment_deny, []);
check('save_should_send_the_advanced_fields: the line breaks switch is sent', body.html_line_breaks, true);
check('save_should_send_the_advanced_fields: the HTML first switch is sent', body.html_over_text, false);
check('save_should_send_the_advanced_fields: the task settings still go along', [body.subtasks, body.add_sender], [[], false]);
check('save_should_send_the_advanced_fields: no member preset goes along', 'member_id' in body, false);

settle().then(finish);

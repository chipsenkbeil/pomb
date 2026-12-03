const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

let docState = {};
const nodes = {};
for (const id of ['document-dialog', 'doc-versions', 'doc-text', 'doc-name', 'doc-suffix', 'doc-download', 'doc-history']) {
  nodes[id] = { hidden: true, value: '', textContent: '', href: '' };
}
const document = { getElementById: (id) => nodes[id] };
eval(slice('  const docSuffix = ', '  function docRender(') +
  slice('  function docOpenDialog(', '  function newDocument(') +
  '\nglobalThis.docSuffix = docSuffix;\nglobalThis.docBase = docBase;\nglobalThis.docOpenDialog = docOpenDialog;');

const { check, finish } = require('./support/check.js');

const open = (name, attachmentId) => {
  docState = { taskId: 't1', attachmentId, text: '', name };
  docOpenDialog();
  return [nodes['doc-suffix'].textContent, nodes['doc-name'].value];
};

check('md_document_should_show_md: the suffix is .md', docSuffix('notes.md', true), '.md');
check('md_document_should_show_md: the base drops .md', docBase('notes.md'), 'notes');
check('md_document_should_show_md: the dialog shows .md and the bare name', open('notes.md', 'a1'), ['.md', 'notes']);
check('md_document_should_show_md: only the last dot counts', docBase('v1.2.md'), 'v1.2');
check('txt_document_should_show_txt: the suffix is .txt', docSuffix('plan.txt', true), '.txt');
check('txt_document_should_show_txt: the base drops .txt', docBase('plan.txt'), 'plan');
check('txt_document_should_show_txt: the dialog shows .txt and the bare name', open('plan.txt', 'a2'), ['.txt', 'plan']);
check('new_document_should_show_txt: a new document gets .txt', docSuffix('', false), '.txt');
check('new_document_should_show_txt: the dialog shows .txt and an empty name', open('', null), ['.txt', '']);
check('document_suffix_should_be_empty_for_a_leading_dot: no suffix', docSuffix('.env', true), '');
check('document_suffix_should_be_empty_for_whitespace_after_the_dot: no suffix', docSuffix('a. b', true), '');
check('document_suffix_should_be_empty_without_a_dot: the name stays whole', open('README', 'a3'), ['', 'README']);
finish();

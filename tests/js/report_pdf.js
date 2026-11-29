const { ReportFile } = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');

const jpeg = Uint8Array.from([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0x4a, 0x46, 0x49, 0x46, 0x00, 0x0a, 0x0d, 0x28, 0x29, 0x5c, 0xff, 0xd9]);
const bytes = ReportFile.pdfImageBytes('Burndown (week) 1', jpeg, 800, 400);
const text = Buffer.from(bytes).toString('latin1');

check('the file is a Uint8Array', bytes instanceof Uint8Array, true);
check('the header names PDF 1.4', text.startsWith('%PDF-1.4\n'), true);
check('the trailer ends the file', text.endsWith('%%EOF\n'), true);

const start = Number(/startxref\n(\d+)\n%%EOF\n$/.exec(text)[1]);
check('startxref points at the xref table', text.slice(start, start + 5), 'xref\n');

const count = Number(/^xref\n0 (\d+)\n/.exec(text.slice(start))[1]);
const entries = text.slice(start).split('\n').slice(2, 2 + count);
check('the xref table lists every object and the free head', entries.length, count);
check('the free head entry', entries[0], '0000000000 65535 f ');
check('the trailer size matches the table', text.includes('/Size ' + count + ' '), true);
entries.slice(1).forEach((entry, i) => {
  const offset = Number(entry.slice(0, 10));
  const label = (i + 1) + ' 0 obj\n';
  check('xref offset ' + (i + 1) + ' points at its object', text.slice(offset, offset + label.length), label);
  check('xref entry ' + (i + 1) + ' is in use', entry.slice(10), ' 00000 n ');
});

check('the image object is flagged', text.includes('/Subtype /Image'), true);
check('the image uses DCTDecode', text.includes('/Filter /DCTDecode'), true);
check('the image size is recorded', text.includes('/Width 800 /Height 400'), true);

const imageHead = '/Length ' + jpeg.length + ' >>\nstream\n';
const at = text.indexOf(imageHead);
check('the image stream /Length is the JPEG length', at > 0, true);
const dataAt = at + imageHead.length;
check('the image bytes sit unchanged in the stream', Array.from(bytes.slice(dataAt, dataAt + jpeg.length)), Array.from(jpeg));
check('the stream ends right after the JPEG', text.slice(dataAt + jpeg.length, dataAt + jpeg.length + 17), '\nendstream\nendobj');

check('the title is in the text with its parentheses escaped', text.includes('(Burndown \\(week\\) 1) Tj'), true);
check('the page draws the image', text.includes('/Im1 Do'), true);

const objectBody = (n) => {
  const head = n + ' 0 obj\n';
  const from = text.indexOf('\n' + head) + 1 + head.length;
  return text.slice(from, text.indexOf('\nendobj\n', from));
};
const ref = (pattern) => Number(pattern.exec(text)[1]);
check('the root names the catalog', objectBody(ref(/\/Root (\d+) 0 R/)).startsWith('<< /Type /Catalog'), true);
check('the page tree kid is a page', objectBody(ref(/\/Kids \[(\d+) 0 R\]/)).startsWith('<< /Type /Page '), true);
check('the image resource names the image object', objectBody(ref(/\/Im1 (\d+) 0 R/)).includes('/Subtype /Image'), true);
const content = objectBody(ref(/\/Contents (\d+) 0 R/));
check('the contents object draws the image', content.includes('/Im1 Do'), true);
const body = content.slice(content.indexOf('stream\n') + 7, content.lastIndexOf('endstream'));
check('the content stream /Length is its byte count', Number(/\/Length (\d+)/.exec(content)[1]), body.length);

check('an ordinary image fills the page width', text.includes('q 512.00 0 0 256.00 50 474.00 cm /Im1 Do Q'), true);
const tall = Buffer.from(ReportFile.pdfImageBytes('Tall', jpeg, 100, 4000)).toString('latin1');
check('a tall image is shrunk in both directions under the title', tall.includes('q 17.00 0 0 680.00 50 50.00 cm /Im1 Do Q'), true);
const plain = Buffer.from(ReportFile.pdfImageBytes('Café 日本', jpeg, 800, 400)).toString('latin1');
check('characters outside ASCII become question marks in the title', plain.includes('(Caf? ??) Tj'), true);

finish();

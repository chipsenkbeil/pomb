var fs = require('fs');
var src = fs.readFileSync('static/pages.js', 'utf8');
var start = src.indexOf('  var TokenSort = {');
var end = src.indexOf('\n  };\n', start) + '\n  };\n'.length;
if (start < 0 || end < start) throw new Error('TokenSort not found');
eval(src.slice(start, end));

const { check, finish } = require('./support/check.js');

function row(id, name, token, scope, created, lastUsed, expires) {
  return { id: id, name: name, token: token, scope: scope, created: created, last_used: lastUsed, expires: expires };
}
var rows = [
  row('a', 'beta', 'pomb_b…2222', 'write', '200', '', '3000'),
  row('b', 'Alpha', 'pomb_a…9999', 'read', '1000', '500', ''),
  row('c', 'gamma', 'pomb_c…1111', 'admin', '30', '90', '40'),
  row('d', 'delta', 'pomb_d…5555', 'read', '4', '', ''),
];
function ids(column, direction) {
  return TokenSort.order(rows, column, direction).map(function (r) { return r.id; });
}

check('name ascending ignores case', ids('name', 'ascending'), ['b', 'a', 'd', 'c']);
check('name descending', ids('name', 'descending'), ['c', 'd', 'a', 'b']);
check('token ascending', ids('token', 'ascending'), ['b', 'a', 'c', 'd']);
check('token descending', ids('token', 'descending'), ['d', 'c', 'a', 'b']);
check('scope ascending keeps ties in order', ids('scope', 'ascending'), ['c', 'b', 'd', 'a']);
check('scope descending keeps ties in order', ids('scope', 'descending'), ['a', 'b', 'd', 'c']);
check('created sorts as numbers', ids('created', 'ascending'), ['d', 'c', 'a', 'b']);
check('created descending', ids('created', 'descending'), ['b', 'a', 'c', 'd']);
check('never used sorts last ascending', ids('last_used', 'ascending'), ['c', 'b', 'a', 'd']);
check('never used sorts last descending', ids('last_used', 'descending'), ['b', 'c', 'a', 'd']);
check('never expires sorts last ascending', ids('expires', 'ascending'), ['c', 'a', 'b', 'd']);
check('never expires sorts last descending', ids('expires', 'descending'), ['a', 'c', 'b', 'd']);
check('order leaves the input untouched', rows.map(function (r) { return r.id; }), ['a', 'b', 'c', 'd']);
check('a first click sorts ascending', TokenSort.toggle(null, 'name'), { column: 'name', direction: 'ascending' });
check('a second click reverses',
  TokenSort.toggle({ column: 'name', direction: 'ascending' }, 'name'), { column: 'name', direction: 'descending' });
check('a third click goes back',
  TokenSort.toggle({ column: 'name', direction: 'descending' }, 'name'), { column: 'name', direction: 'ascending' });
check('another column starts ascending',
  TokenSort.toggle({ column: 'name', direction: 'descending' }, 'scope'), { column: 'scope', direction: 'ascending' });
check('the columns match the table', TokenSort.columns, ['name', 'token', 'scope', 'created', 'last_used', 'last_client', 'expires']);

function node(id, parent, name, created) {
  return { id: id, parent: parent, name: name, token: '', scope: '', created: created, last_used: '', last_client: '', expires: '' };
}
const family = [
  node('k1', 'r2', 'zed-kid', '5'),
  node('r1', '', 'beta', '30'),
  node('g1', 'k1', 'grandkid', '1'),
  node('r2', '', 'alpha', '20'),
  node('k2', 'r2', 'amy-kid', '9'),
  node('k3', 'r1', 'only-kid', '7'),
];
function grouped(column, direction) {
  return TokenSort.group(family, column, direction).map((r) => r.id);
}

check('TokenSort.group keeps children under their parent by name',
  grouped('name', 'ascending'), ['r2', 'k2', 'k1', 'g1', 'r1', 'k3']);
check('TokenSort.group sorts roots and siblings descending',
  grouped('name', 'descending'), ['r1', 'k3', 'r2', 'k1', 'g1', 'k2']);
check('TokenSort.group sorts children by the same numeric column',
  grouped('created', 'ascending'), ['r2', 'k1', 'g1', 'k2', 'r1', 'k3']);
check('TokenSort.group treats a row with an unknown parent as a root',
  TokenSort.group([node('x', 'gone', 'x', '1'), node('y', '', 'y', '2')], 'name', 'ascending').map((r) => r.id), ['x', 'y']);
check('TokenSort.group leaves the input untouched', family.map((r) => r.id), ['k1', 'r1', 'g1', 'r2', 'k2', 'k3']);

finish();

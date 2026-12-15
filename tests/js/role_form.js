const fs = require('fs');
const { check, finish } = require('./support/check.js');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf('const RoleForm = ') + 'const RoleForm = '.length;
const end = src.indexOf('\n  };\n', start) + '\n  }'.length;
if (start < 'const RoleForm = '.length || end < start) throw new Error('RoleForm not found');
const RoleForm = eval('(' + src.slice(start, end) + ')');

const suite = 'role_form_should_keep_catalog_order';

const catalog = [{ name: 'cards.read' }, { name: 'cards.write' }, { name: 'boards.read' }];

check(`${suite}: the held permissions follow the catalog, not the pick order`,
  RoleForm.body('x', catalog, ['boards.read', 'cards.read']).permissions, ['cards.read', 'boards.read']);
check(`${suite}: the name is trimmed`, RoleForm.body('  reviewer \n', catalog, []).name, 'reviewer');
check(`${suite}: a held name outside the catalog is dropped`,
  RoleForm.body('x', catalog, ['nope', 'cards.write']).permissions, ['cards.write']);
check(`${suite}: nothing held gives an empty list`, RoleForm.body('x', catalog, []).permissions, []);

const missingSuite = 'role_form_should_add_the_missing_permissions';

check(`${missingSuite}: the missing names follow the stored ones`,
  RoleForm.withMissing(['cards.read'], ['boards.read', 'cards.write']), ['cards.read', 'boards.read', 'cards.write']);
check(`${missingSuite}: a name held and missing is not repeated`,
  RoleForm.withMissing(['cards.read', 'boards.read'], ['boards.read']), ['cards.read', 'boards.read']);
check(`${missingSuite}: an empty missing list returns the stored list`,
  RoleForm.withMissing(['cards.read'], ['']), ['cards.read']);
check(`${missingSuite}: an empty stored name is dropped`,
  RoleForm.withMissing([''], ['boards.read']), ['boards.read']);

finish();

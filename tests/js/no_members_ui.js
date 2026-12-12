const { check, finish } = require('./support/check.js');
const fs = require('fs');
const path = require('path');

const app = fs.readFileSync(process.argv[2], 'utf8');
const sources = {
  'app.js': app,
  'pure.js': fs.readFileSync(path.join(path.dirname(process.argv[2]), 'pure.js'), 'utf8'),
  'pages.js': fs.readFileSync(path.join(path.dirname(process.argv[2]), 'pages.js'), 'utf8'),
};

Object.keys(sources).forEach((name) => {
  ['memberIds', 'member_ids', 'member-ids', 'assign-members', 'default-member'].forEach((word) => {
    check('no_members_ui_should_leave_' + word + '_out_of_' + name, sources[name].includes(word), false);
  });
});

finish();

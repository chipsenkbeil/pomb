const { block: fn } = require('./support/slice.js');

const { check, finish } = require('./support/check.js');

eval(fn('  function refusalMessage(res) {'));

const response = (body) => ({ ok: false, text: () => Promise.resolve(body) });

(async () => {
  check('a JSON refusal gives its message', await refusalMessage(response('{"message":"column is full"}')), 'column is full');
  check('a plain-text refusal gives its body', await refusalMessage(response('not allowed')), 'not allowed');

  finish();
})();

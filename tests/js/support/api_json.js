const { slice } = require('./slice.js');

const loadApiJson = (fetchFn = (...args) => globalThis.fetch(...args)) => {
  const code = slice('  function api(path', '  // read the response body');
  return new Function('fetch', code + '\nreturn apiJson;')(fetchFn);
};

module.exports = { loadApiJson };

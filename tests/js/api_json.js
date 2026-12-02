const src = require('fs').readFileSync(process.argv[2], 'utf8');
const slice = (from, to) => {
  const start = src.indexOf(from);
  const end = src.indexOf(to, start);
  if (start < 0 || end < start) { console.log('FAIL not found: ' + from); process.exit(1); }
  return src.slice(start, end);
};

const calls = [];
const fetch = (path, init) => { calls.push({ path, init }); return Promise.resolve({ ok: true }); };
const apiJson = eval(slice("  function api(path", "  // read the response body") + "\napiJson;");

const { check, finish } = require('./support/check.js');
const suite = 'api_json: ';

apiJson('/api/tasks', 'POST', { name: 'Card' });
const posted = calls[0];
check(suite + 'the path is kept', posted.path, '/api/tasks');
check(suite + 'the method is kept', posted.init.method, 'POST');
check(suite + 'Accept asks for JSON', posted.init.headers.Accept, 'application/json');
check(suite + 'Content-Type is JSON', posted.init.headers['Content-Type'], 'application/json');
check(suite + 'the body is stringified', posted.init.body, '{"name":"Card"}');

apiJson('/api/tasks/1', 'DELETE');
check(suite + 'no data sends no body', calls[1].init.body, undefined);

apiJson('/api/tasks', 'POST', { a: 1 }, { 'X-Extra': 'yes' });
check(suite + 'extra headers are added', calls[2].init.headers['X-Extra'], 'yes');
check(suite + 'extra headers keep Accept', calls[2].init.headers.Accept, 'application/json');

const bodyOf = (name) => {
  const start = src.indexOf('  function ' + name + '(');
  const end = src.indexOf('\n  }\n', start);
  return src.slice(start, end);
};
['createNewChild', 'postEpic', 'epicRequest'].forEach((name) => {
  const text = bodyOf(name);
  check(suite + name + ' calls apiJson', /\bapiJson\(/.test(text), true);
  check(suite + name + ' no longer calls fetch', /\bfetch\(/.test(text), false);
});

const groupOne = [
  "apiJson('/api/boards/' + encodeURIComponent(board) + '/reports/time-in-column?task=' + encodeURIComponent(id), 'GET')",
  "sidebarFoldLoad = apiJson('/api/settings', 'GET')",
  "apiJson('/api/tasks/' + encodeURIComponent(id), 'PATCH', patch)",
  "apiJson('/api/boards/' + encodeURIComponent(board) + '/epics', 'GET')",
  "apiJson('/api/settings', 'GET')\n        .then(function (r) { if (!r.ok) throw new Error('HTTP ' + r.status); return r.json(); })\n        .then(function (s) {\n          self.settings = s;",
  "return apiJson(url, 'GET')\n        .then(function (res) { return jsonIfJson(res); })\n        .then(function (body) {\n          if (!body || !body.items)",
  "apiJson('/api/timer/settings', 'GET')",
  "return apiJson('/api/timer/status', 'GET')",
  "apiJson('/api/timer/today', 'GET')",
  "apiJson('/api/timer/status', 'GET')\n          .then(function (res) { return jsonIfJson(res); })\n          .then(function (status) {\n            var count",
];
groupOne.forEach((call) => {
  const at = src.indexOf(call);
  const name = suite + 'api_json_should_move_group_one ' + call.split('\n')[0];
  check(name + ' uses apiJson', at >= 0, true);
  const before = src.slice(Math.max(0, at - 40), at + call.indexOf('apiJson'));
  check(name + ' has no fetch', /\bfetch\(/.test(before), false);
});

const groupTwo = [
  "apiJson('/api/settings', 'GET')\n        .then(function (res) { return jsonIfJson(res); })\n        .then(function (s) { if (s) self.settings = s; cb(); });",
  "apiJson('/api/time/entries/' + encodeURIComponent(entryId), 'GET')",
  "return apiJson(url, 'GET')\n      .then(function (res) {\n        if (!res.ok) throw new Error('HTTP ' + res.status);",
  "return apiJson('/api/settings', 'PUT', { spent_bookmarks: list })",
  "return apiJson(url, method, data).then((res) => {",
  "return apiJson('/api/boards/' + encodeURIComponent(boardId) + '/fields', 'GET')",
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET')\n          .then(function (resp) {",
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET').then(function (r) {\n        if (!r.ok) throw new Error('HTTP ' + r.status);\n        return r.json();\n      }).then(function (data) {\n        fillFilters(data, 'rb-');",
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET').then(function (r) {\n        if (!r.ok) throw new Error('HTTP ' + r.status);\n        return r.json();\n      }).then(function (data) {\n        var state = ReportFilter.open(qs('report-filter'), controls(data, new Date())",
  "return apiJson(url, method, body).then(function (r) {",
];
groupTwo.forEach((call) => {
  const at = src.indexOf(call);
  const name = suite + 'api_json_should_move_group_two ' + call.split('\n')[0];
  check(name + ' uses apiJson', at >= 0, true);
  const before = src.slice(Math.max(0, at - 40), at + call.indexOf('apiJson'));
  check(name + ' has no fetch', /\bfetch\(/.test(before), false);
});

const groupThree = [
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET').then(function (r) {\n        if (!r.ok) throw new Error('HTTP ' + r.status);\n        return r.json();\n      }).then(function (data) {\n        var state = ReportFilter.open(",
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET').then((r) => {\n        if (!r.ok) throw new Error('HTTP ' + r.status);\n        return r.json();\n      }).then((data) => {\n        const state = ReportFilter.open(qs('report-filter'), controls(data, new Date()), (values) => {\n          load(reportParams(values), {\n            render: (report) => draw(report, values.lines),",
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET').then(function (r) {\n        if (!r.ok) throw new Error('HTTP ' + r.status);\n        return r.json();\n      }).then(function (data) {\n        var legend = ",
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET').then(function (r) {\n        if (!r.ok) throw new Error('HTTP ' + r.status);\n        return r.json();\n      }).then(function (data) {\n        ReportFilter.open(qs('report-filter'), controls(data, new Date()), function (values) {\n          load(reportParams(values), {\n            render: (report) => show(report, values.valueType),",
  "const fetchJson = (url) => apiJson(url, 'GET')",
  "return apiJson('/api/boards/' + encodeURIComponent(boardId) + '/history' +\n        (appliedQuery ? '?' + appliedQuery : ''), 'GET')",
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET').then(function (r) {\n        if (!r.ok) throw new Error('HTTP ' + r.status);\n        return r.json();\n      }).then(function (board) {",
  "apiJson(feedsBase(), 'POST', { label: text })",
  "apiJson(feedsBase() + '/' + encodeURIComponent(id), 'DELETE')",
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET').then(function (r) {\n        if (!r.ok) throw new Error('HTTP ' + r.status);\n        return r.json();\n      }).then(function (data) {\n        lastData = data;\n        var sel = qs('mc-target-column');",
];
groupThree.forEach((call) => {
  const at = src.indexOf(call);
  const name = suite + 'api_json_should_move_group_three ' + call.split('\n')[0];
  check(name + ' uses apiJson', at >= 0, true);
  const before = src.slice(Math.max(0, at - 40), at + call.indexOf('apiJson'));
  check(name + ' has no fetch', /\bfetch\(/.test(before), false);
});

const groupFour = [
  "apiJson('/api/boards/' + encodeURIComponent(boardId) + '/export-data', 'GET').then(function (r) {\n        if (!r.ok) throw new Error('HTTP ' + r.status);\n        return r.json();\n      }).then(function (data) {\n        fill(qs('tic-columns')",
  "return apiJson('/api/boards/' + encodeURIComponent(board) + '/epics', 'GET')",
  "apiJson('/api/boards/' + encodeURIComponent(id) + '/bin', 'GET')",
  "return apiJson('/api/notifications/' + id + '/read', 'POST')",
  "return apiJson(url, 'GET')",
  "return apiJson('/api/notifications/read', 'POST')",
  "return apiJson('/api/notifications/' + id, 'DELETE')",
  "return apiJson('/api/notifications', 'DELETE')",
  "apiJson('/api/notifications?limit=1', 'GET')",
  "apiJson('/api/search?limit=' + this.SEARCH_LIMIT_HITS + '&q=' + encodeURIComponent(query.q), 'GET')",
  "apiJson('/api/tasks/' + encodeURIComponent(hit.task_id), 'GET')",
];
groupFour.forEach((call) => {
  const at = src.indexOf(call);
  const name = suite + 'api_json_should_move_group_four ' + call.split('\n')[0];
  check(name + ' uses apiJson', at >= 0, true);
  const before = src.slice(Math.max(0, at - 40), at + call.indexOf('apiJson'));
  check(name + ' has no fetch', /\bfetch\(/.test(before), false);
});

finish();

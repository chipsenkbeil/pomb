process.env.TZ = 'America/Chicago';
const fs = require('fs');
const src = fs.readFileSync(process.argv[2].replace(/app\.js$/, 'pages.js'), 'utf8');
const start = src.indexOf("  pages['board-settings-due-time'] = function () {");
const end = src.indexOf('\n  };\n', start) + '\n  };\n'.length;
if (start < 0 || end < start) throw new Error('board-settings-due-time not found');

const { LocalTime } = require('../../static/pure.js');
const { check, finish } = require('./support/check.js');

LocalTime.use({ hour12: true });

function node() {
  const el = { dataset: {}, listeners: {}, hidden: true, value: '', textContent: '' };
  el.addEventListener = (type, handler) => { el.listeners[type] = handler; };
  el.focus = () => {};
  return el;
}
const elements = {};
['due-time-dialog', 'due-time-input', 'due-time-error', 'due-time-label', 'due-time-edit',
  'due-time-cancel', 'due-time-save'].forEach((id) => { elements[id] = node(); });
const document = {
  getElementById: (id) => elements[id],
  querySelector: () => ({ dataset: { boardId: 'b1' } }),
};
const requests = [];
const fetch = (url, options) => {
  requests.push([url, JSON.parse(options.body)]);
  return Promise.resolve({
    ok: true,
    json: () => Promise.resolve({ due_time: JSON.parse(options.body).due_time }),
  });
};
const pages = {};
eval(src.slice(start, end));

const zoneMinutes = -new Date().getTimezoneOffset();
const wallOf = (serverMinutes) => {
  const total = (((serverMinutes + zoneMinutes) % 1440) + 1440) % 1440;
  return [Math.floor(total / 60), total % 60];
};
const hhmm = (wall) => String(wall[0]).padStart(2, '0') + ':' + String(wall[1]).padStart(2, '0');
const clock = (wall) => ((wall[0] % 12) || 12) + ':' + String(wall[1]).padStart(2, '0') + ' ' + (wall[0] < 12 ? 'AM' : 'PM');

const settle = () => new Promise((resolve) => setImmediate(resolve));

(async () => {
  elements['due-time-input'].value = '09:00';
  elements['due-time-input'].dataset.serverOffsetSecs = '0';
  pages['board-settings-due-time']();
  const nine = wallOf(9 * 60);
  check('the dialog opens on the server time in the browser zone', elements['due-time-input'].value, hhmm(nine));

  elements['due-time-input'].value = '07:30';
  elements['due-time-save'].listeners.click();
  await settle();
  const wanted = (7 * 60 + 30) - zoneMinutes;
  const server = (((wanted % 1440) + 1440) % 1440);
  check('a save sends the server wall time', requests, [[
    '/api/boards/b1/config',
    { due_time: String(Math.floor(server / 60)).padStart(2, '0') + ':' + String(server % 60).padStart(2, '0') },
  ]]);
  check('a save writes the label as typed', elements['due-time-label'].textContent, clock([7, 30]));
  check('a save closes the dialog', elements['due-time-dialog'].hidden, true);

  finish();
})();

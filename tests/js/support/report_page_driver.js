const { loadApiJson } = require('./api_json.js');

const CHECKBOX = /<input type="checkbox" data-control="([^"]*)" value="([^"]*)"( checked)?>/g;
const OPTION = /<option value="([^"]*)"( selected)?>([^<]*)<\/option>/g;
const WHEN = /<label data-when="([^"]*)" data-when-value="([^"]*)"( hidden)?>/g;
const VIEW = { width: 720, height: 300, padLeft: 46, padRight: 32 };
const SVG_RECT = { left: 100, top: 50, width: 360, height: 160 };
const HOST_RECT = { left: 90, top: 40, width: 400, height: 200 };

const flush = () => new Promise((resolve) => setImmediate(resolve));

const reply = (status, body = {}) => ({
  ok: status >= 200 && status < 300,
  status,
  json: () => Promise.resolve(body),
  text: () => Promise.resolve(typeof body === 'string' ? body : JSON.stringify(body)),
});

const hangingReply = (signal) => new Promise((resolve, reject) => {
  signal.addEventListener('abort', () => reject(new Error('aborted')));
});

const queryOf = (url) => {
  const params = new URL(url, 'http://pomb.test').searchParams;
  params.delete('tz');
  return Object.fromEntries(params);
};

const controlIds = (html) => {
  const ids = [];
  for (const m of html.matchAll(/data-(?:control|multi)="(\w+)"/g)) {
    if (ids[ids.length - 1] !== m[1]) ids.push(m[1]);
  }
  return ids;
};

const element = () => {
  const listeners = {};
  const el = {
    textContent: '',
    innerHTML: '',
    hidden: false,
    style: {},
    offsetWidth: 100,
    listeners,
    addEventListener: (type, fn) => { (listeners[type] = listeners[type] || []).push(fn); },
    fire: (type, event) => (listeners[type] || []).forEach((fn) => fn.call(el, event)),
    querySelector: () => null,
    querySelectorAll: () => [],
  };
  return el;
};

const selectElement = () => {
  const select = element();
  select.value = '';
  select.options = [];
  select.appendChild = (option) => { select.options.push(option); };
  return select;
};

const svgOf = (markup) => {
  const svg = element();
  const attrs = {};
  const line = markup.includes('chart-crosshair') ? { setAttribute: (name, value) => { attrs[name] = value; } } : null;
  svg.getBoundingClientRect = () => SVG_RECT;
  svg.querySelector = (selector) => (selector === '.chart-crosshair' ? line : null);
  svg.crosshairAttrs = line ? attrs : null;
  return svg;
};

const chartHost = () => {
  const host = element();
  let html = '';
  let svg = null;
  let tip = null;
  Object.defineProperty(host, 'innerHTML', {
    get: () => html,
    set: (value) => {
      html = value;
      svg = value.includes('<svg') ? svgOf(value) : null;
      tip = null;
    },
  });
  host.appendChild = (child) => { tip = child; };
  host.getBoundingClientRect = () => HOST_RECT;
  host.querySelector = (selector) => {
    if (selector === 'svg') return svg;
    return selector === '.chart-tip' ? tip : null;
  };
  host.point = (px, py) => svg.fire('pointermove', {
    clientX: SVG_RECT.left + px * SVG_RECT.width / VIEW.width,
    clientY: SVG_RECT.top + py * SVG_RECT.height / VIEW.height,
  });
  host.hoverPoint = (index, count) => {
    const inner = VIEW.width - VIEW.padLeft - VIEW.padRight;
    host.point(VIEW.padLeft + (count <= 1 ? inner / 2 : (index / (count - 1)) * inner), 100);
    return tip.innerHTML;
  };
  host.hoverAway = () => host.point(0, 0);
  host.leave = () => svg.fire('pointerleave', {});
  host.crosshair = () => svg.crosshairAttrs;
  host.tip = () => tip;
  return host;
};

const filterHost = () => {
  const host = element();
  let html = '';
  let boxes = [];
  let whens = [];
  Object.defineProperty(host, 'innerHTML', {
    get: () => html,
    set: (value) => {
      html = value;
      boxes = Array.from(value.matchAll(CHECKBOX), (m) => ({
        type: 'checkbox', value: m[2], checked: Boolean(m[3]),
        getAttribute: (name) => (name === 'data-control' ? m[1] : null),
      }));
      whens = Array.from(value.matchAll(WHEN), (m) => ({
        hidden: Boolean(m[3]),
        getAttribute: (name) => (name === 'data-when' ? m[1] : m[2]),
      }));
    },
  });
  host.querySelectorAll = (selector) => {
    if (selector === 'input[type="checkbox"]') return boxes;
    return selector === '[data-when]' ? whens : [];
  };
  const press = (attribute, id) => host.fire('click', {
    target: {
      hasAttribute: (name) => name === attribute,
      getAttribute: (name) => (name === attribute ? id : null),
    },
  });
  host.pick = (id, value) => host.fire('change', {
    target: { type: 'select-one', value, getAttribute: (name) => (name === 'data-control' ? id : null) },
  });
  host.toggle = (id, value) => {
    const box = boxes.find((b) => b.getAttribute('data-control') === id && b.value === value);
    box.checked = !box.checked;
    host.fire('change', { target: box });
  };
  host.clearAll = (id) => press('data-clear-all', id);
  host.selectAll = (id) => press('data-select-all', id);
  host.reload = () => {
    press('data-reload', '');
    return flush();
  };
  host.pickers = () => whens;
  host.select = (id) => {
    const found = new RegExp('<select id="rf-' + id + '" data-control="' + id + '">(.*?)</select>').exec(html);
    if (!found) return null;
    const options = Array.from(found[1].matchAll(OPTION), (m) => ({ value: m[1], text: m[3], selected: Boolean(m[2]) }));
    const chosen = options.find((o) => o.selected);
    return {
      value: chosen ? chosen.value : null,
      options: options.map((o) => ({ value: o.value, text: o.text })),
      values: options.map((o) => o.value),
      texts: options.map((o) => o.text),
    };
  };
  host.input = (id) => {
    const found = new RegExp('>([^<>]*)<input type="(date|number)" id="rf-' + id + '" data-control="' + id +
      '"([^>]*) value="([^"]*)">').exec(html);
    if (!found) return null;
    const max = /max="([^"]*)"/.exec(found[3]);
    return { label: found[1], type: found[2], max: max ? max[1] : null, value: found[4] };
  };
  host.boxes = (id) => boxes.filter((b) => b.getAttribute('data-control') === id).map((b) => b.value);
  host.checked = (id) => boxes.filter((b) => b.getAttribute('data-control') === id && b.checked).map((b) => b.value);
  return host;
};

const createButton = (key) => {
  const attrs = { 'data-series': key, 'aria-pressed': 'true' };
  const button = element();
  button.getAttribute = (name) => attrs[name];
  button.setAttribute = (name, value) => { attrs[name] = value; };
  button.click = () => button.fire('click', {});
  return button;
};

const createWorld = ({ data, series = [], selects = [] }) => {
  const elements = {};
  const requests = [];
  const signals = [];
  const saved = [];
  const buttons = series.map(createButton);
  const elementById = (id) => {
    if (!elements[id]) {
      if (id === 'report-filter') elements[id] = filterHost();
      else if (id.endsWith('-chart')) elements[id] = chartHost();
      else if (selects.includes(id)) elements[id] = selectElement();
      else elements[id] = element();
    }
    return elements[id];
  };
  const world = { elements, requests, signals, saved, element: elementById, exportData: reply(200, data), report: reply(200), tools: null };
  world.document = {
    getElementById: elementById,
    createElement: element,
    querySelectorAll: (selector) => (selector === '[data-series]' ? buttons : []),
    querySelector: (selector) => {
      const found = /^\[data-series="([^"]*)"\]$/.exec(selector);
      return found ? buttons.find((b) => b.getAttribute('data-series') === found[1]) || null : null;
    },
  };
  world.fetch = (url, init = {}) => {
    requests.push(url);
    signals.push(init.signal);
    const answer = url.endsWith('/export-data') ? world.exportData : world.report;
    return typeof answer === 'function' ? answer(init.signal, url) : Promise.resolve(answer);
  };
  world.apiJson = loadApiJson(world.fetch);
  world.ReportTools = { mount: (options) => { world.tools = options; } };
  world.install = () => {
    globalThis.document = world.document;
    globalThis.apiJson = world.apiJson;
    globalThis.ReportTools = world.ReportTools;
    globalThis.saveBlob = (name, blob) => { saved.push({ name, blob }); };
  };
  world.reportUrls = () => requests.filter((url) => url.includes('/reports/'));
  world.queries = () => world.reportUrls().map(queryOf);
  world.lastQuery = () => world.queries().slice(-1)[0];
  world.lastPath = () => world.reportUrls().slice(-1)[0].split('?')[0];
  world.lastSignal = () => signals[signals.length - 1];
  world.filter = () => elementById('report-filter');
  world.button = (key) => buttons.find((b) => b.getAttribute('data-series') === key);
  return world;
};

const ticks = (svg) => Array.from(svg.matchAll(/class="chart-tick">([^<]*)<\/text>/g), (m) => m[1]);

const titles = (svg) => Array.from(svg.matchAll(/<title>([^<]*)<\/title>/g), (m) => m[1]);

const count = (text, pattern) => (text.match(pattern) || []).length;

const tipOf = (html) => ({
  title: (/chart-tip-title">([^<]*)</.exec(html) || [])[1],
  rows: Array.from(html.matchAll(/chart-tip-label">([^<]*)<\/span><strong>([^<]*)<\/strong>/g),
    (m) => ({ label: m[1], value: m[2] })),
});

module.exports = {
  flush, reply, hangingReply, queryOf, controlIds, element, selectElement, createWorld, ticks, titles, count, tipOf,
};

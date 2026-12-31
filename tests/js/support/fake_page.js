const fakePage = () => {
  const page = { active: null, live: {}, fetched: {}, sent: [] };

  page.element = (id, attrs = {}, html = '') => {
    const el = { id, attrs: { ...attrs }, parent: null, children: {}, onHtml: null };
    let inner = html;
    Object.defineProperty(el, 'innerHTML', {
      get: () => inner,
      set: (value) => {
        inner = value;
        if (el.onHtml) el.onHtml(value);
      },
    });
    Object.defineProperty(el, 'attributes', {
      get: () => Object.keys(el.attrs).map((name) => ({ name, value: el.attrs[name] })),
    });
    el.hasAttribute = (name) => name in el.attrs;
    el.setAttribute = (name, value) => { el.attrs[name] = String(value); };
    el.removeAttribute = (name) => { delete el.attrs[name]; };
    el.contains = (node) => !!node && (node === el || node.parent === el);
    el.focus = () => { page.active = el; };
    el.querySelectorAll = (selector) => el.children[selector] || [];
    return el;
  };

  page.document = {
    getElementById: (id) => page.live[id] || null,
    get activeElement() { return page.active; },
  };

  page.DOMParser = class {
    parseFromString(html) {
      const found = page.fetched[html] || {};
      return { getElementById: (id) => found[id] || null };
    }
  };

  page.fetch = (status, html) => (url, options) => {
    page.sent.push({ url, options });
    return Promise.resolve({ ok: status < 400, status, text: () => Promise.resolve(html) });
  };

  return page;
};

const settled = (promise) => promise.then(() => ({ rejected: false }), (ex) => ({ rejected: true, message: ex.message }));

module.exports = { fakePage, settled };

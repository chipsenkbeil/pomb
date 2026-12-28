const EVENTS = ['load', 'error', 'abort', 'loadend'];
const UPLOAD_EVENTS = ['progress'];

const listen = (handlers, allowed, type, fn) => {
  if (!allowed.includes(type)) throw new Error('fake xhr: unsupported event ' + type);
  if (handlers[type]) throw new Error('fake xhr: second listener for ' + type);
  handlers[type] = fn;
};

const fakeXhr = (respond, sent) => class FakeXhr {
  constructor() {
    this.handlers = {};
    this.uploadHandlers = {};
    this.upload = { addEventListener: (type, fn) => listen(this.uploadHandlers, UPLOAD_EVENTS, type, fn) };
    this.requestHeaders = {};
    this.opened = false;
  }

  open(method, url) {
    this.method = method;
    this.url = url;
    this.opened = true;
  }

  setRequestHeader(key, value) {
    if (!this.opened) throw new Error('fake xhr: setRequestHeader before open');
    this.requestHeaders[key] = value;
  }

  addEventListener(type, fn) {
    listen(this.handlers, EVENTS, type, fn);
  }

  getResponseHeader(key) {
    return (this.reply.headers || {})[key] || null;
  }

  send(body) {
    if (!this.opened) throw new Error('fake xhr: send before open');
    sent.push({ url: this.url, method: this.method, headers: this.requestHeaders, body });
    Promise.resolve().then(() => {
      let reply;
      try {
        reply = respond(this);
      } catch (error) {
        this.handlers.error();
        this.handlers.loadend();
        return;
      }
      if (reply.abort) {
        this.handlers.abort();
        this.handlers.loadend();
        return;
      }
      this.reply = reply;
      this.status = reply.status;
      this.responseText = reply.text === undefined ? '' : reply.text;
      (reply.progress || []).forEach(([loaded, total]) => {
        this.uploadHandlers.progress({ lengthComputable: true, loaded, total });
      });
      this.handlers.load();
      this.handlers.loadend();
    });
  }
};

module.exports = { fakeXhr };

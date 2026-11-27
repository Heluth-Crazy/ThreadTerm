import {isBrowserPrivateFrame, validateBrowserDesktopRequest, validateBrowserDesktopResult} from '@threadterm/protocol';

// A port owns every in-flight request. Never replay registrations or actions on a new port.
export class AgentRuntime {
  constructor(connect, targets, changed, schedule = (fn, delay) => setTimeout(fn, delay)) {
    Object.assign(this, {connect, targets, changed, schedule});
    this.pending = new Map();
    this.frames = new Set();
    this.disconnects = new Set();
    this.status = 'connecting';
    this.delay = 500;
  }
  onBrowserFrame(fn) { this.frames.add(fn); return () => this.frames.delete(fn); }
  onBrowserDisconnect(fn) { this.disconnects.add(fn); return () => this.disconnects.delete(fn); }
  onEvent() { return () => {}; } // Workspace scope is revalidated by the runtime at each call.
  snapshot() { return this.targets(); }

  start() {
    if (this.port) return;
    const port = this.connect();
    this.port = port;
    const timer = setTimeout(() => this.drop(port, 'runtime_offline'), 8000);
    this.handshakeTimer = timer;
    port.onDisconnect.addListener(() => {
      clearTimeout(timer);
      const message = chrome.runtime.lastError?.message || '';
      this.drop(port, /not found|forbidden|not registered/i.test(message) ? 'host_missing' : 'runtime_offline');
    });
    port.onMessage.addListener(frame => {
      if (port !== this.port) return;
      try {
        if (frame.ok === false) return this.drop(port, frame.code);
        if (frame.ready === true && this.status !== 'ready') {
          clearTimeout(timer);
          this.status = 'ready'; this.delay = 500; this.changed(); return;
        }
        if (this.status !== 'ready') throw Error();
        if (isBrowserPrivateFrame(frame)) {
          if (!this.epoch || frame.params.runtimeEpoch !== this.epoch) throw Error();
          for (const fn of this.frames) fn(frame);
          return;
        }
        const pending = this.pending.get(frame.id);
        if (!pending || frame.v !== 1) throw Error();
        if (!frame.error) {
          validateBrowserDesktopResult(pending.method, frame.result);
          if (pending.method === 'browser.attach' || pending.method === 'browser.registerTab') {
            const epoch = frame.result.runtimeEpoch;
            if (this.epoch && this.epoch !== epoch) throw Error();
            this.epoch = epoch;
          }
        }
        clearTimeout(pending.timer); this.pending.delete(frame.id);
        if (frame.error) pending.reject(Error(frame.error.code));
        else pending.resolve(frame.result);
      } catch { this.drop(port, 'handshake'); }
    });
    port.postMessage({command:'connectBrowser'});
  }
  drop(port, reason) {
    if (this.port !== port) return;
    clearTimeout(this.handshakeTimer);
    this.port = undefined; this.epoch = undefined; this.status = reason;
    port.disconnect();
    for (const pending of this.pending.values()) { clearTimeout(pending.timer); pending.reject(Error(reason)); }
    this.pending.clear();
    for (const fn of this.disconnects) fn(Error(reason));
    this.changed();
    this.schedule(() => this.start(), this.delay);
    this.delay = Math.min(30_000, this.delay * 2);
  }
  async browserRequest(method, params) {
    validateBrowserDesktopRequest(method, params);
    const port = this.port;
    if (!port || this.status !== 'ready' || (method.startsWith('browser.desktop.') && params.runtimeEpoch !== this.epoch)) throw Error('runtime_offline');
    if (this.pending.size >= (method.startsWith('browser.desktop.') ? 64 : 48)) throw Error('browser_busy');
    const id = crypto.randomUUID();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => this.drop(port, 'runtime_offline'), 8000);
      this.pending.set(id, {method, resolve, reject, timer});
      try { port.postMessage({v:1,id,method,params}); } catch { this.drop(port, 'runtime_offline'); }
    });
  }
}

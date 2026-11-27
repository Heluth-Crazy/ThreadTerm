import {BrowserAgentController} from '../../desktop/src/browser/agentController.ts';
import {AgentRuntime} from './agent-runtime.js';
import {documentPoint} from './agent-coordinates.js';
import {screenshot} from './agent-capture.js';
import {native} from './common.js';
import {displayPath, sameCanonicalScope} from '../../renderer/src/projectScope.ts';

const byChrome = new Map(), bySource = new Map();
const popup = chrome.runtime.getURL('popup.html');
let lastStatus;
const changed = () => {
  // Tool progress updates can be frequent. Only wake the popup for a displayed change.
  const current = JSON.stringify(state());
  if (current === lastStatus) return;
  lastStatus = current;
  chrome.runtime.sendMessage({type:'agent.changed'}).catch(() => {});
};
const runtime = new AgentRuntime(() => chrome.runtime.connectNative('com.threadterm.page_comments'),
  () => native('shareTargets'), changed);

async function pickerTargets() {
  const {workspaces,sessions} = await runtime.snapshot();
  return workspaces.map(w => ({...w,root:displayPath(w.root), sessions:sessions.filter(s =>
    s.projectId === w.projectId && sameCanonicalScope(s.root || w.projectRoot,w.root))}));
}

const controller = new BrowserAgentController(runtime, {
  chromeDebugger:true, actionCapability:() => true,
  externalWorkspace:id => bySource.get(id)?.workspace.id,
  getTab:id => bySource.get(id)?.tab,
  canControl(id) {
    const record = bySource.get(id);
    return !!record?.active && record.visible;
  },
  changed,
  async navigate(id, url) {
    const record = bySource.get(id);
    if (!record || record.closed) throw Error('changed');
    const navigation = chrome.tabs.update(record.tabId, {url});
    record.navigating = true;
    controller.navigationAdmitted(id,true);
    try { await navigation; return {sharingRevoked:true}; }
    finally { void close(record); }
  }
});

// The Chrome debugger is attached once per explicit share. These leases give
// the shared executor its normal exclusive per-operation CDP session semantics.
function adapter(record) {
  const listeners = new Map();
  let lease = 0, leased = false, runtimeEnabled = false, reset = Promise.resolve();
  const send = (method, params) => chrome.debugger.sendCommand({tabId:record.tabId}, method, params);
  return {
    isAttached:() => leased && !record.closed,
    attach() {
      if (leased || record.closed || !record.attached) throw Error('changed');
      lease++; leased = true;
    },
    detach() {
      leased = false;
      if (runtimeEnabled && !record.closed) reset = send('Runtime.disable').catch(() => stop(record));
      runtimeEnabled = false;
    },
    async sendCommand(method, params) {
      const captured = lease;
      await reset;
      if (lease !== captured || !leased || record.closed) throw Error('changed');
      if (method === 'DOM.getNodeForLocation') {
        const {cssVisualViewport} = await send('Page.getLayoutMetrics');
        if (lease !== captured || !leased || record.closed) throw Error('changed');
        params = documentPoint(params,cssVisualViewport);
      }
      if (method === 'Runtime.enable') runtimeEnabled = true;
      return send(method, params);
    },
    on(name, fn) {
      if (!listeners.has(name)) listeners.set(name, new Set());
      listeners.get(name).add(fn);
    },
    removeListener(name, fn) { listeners.get(name)?.delete(fn); },
    emit(name, ...args) { for (const fn of listeners.get(name) || []) fn(...args); }
  };
}

function close(record) {
  if (record.closing) return record.closing;
  record.closed = true;
  bySource.delete(record.id);
  record.closing = (async () => {
    await record.attaching?.catch(() => {});
    if (record.attached) await chrome.debugger.detach({tabId:record.tabId}).catch(() => {});
    record.attached = false;
    record.debug.emit('detach');
    controller.nativeDestroyed(record.tab.contents);
    if (byChrome.get(record.tabId) === record) byChrome.delete(record.tabId);
    changed();
  })();
  return record.closing;
}

function stop(record) {
  if (record.closed || record.navigating) return record.closing;
  controller.invalidate(record.id, 'Chrome tab sharing ended.', true);
  return close(record);
}

runtime.onBrowserDisconnect(() => { for (const record of byChrome.values()) stop(record); });
chrome.debugger.onDetach.addListener(({tabId}) => {
  const record = byChrome.get(tabId);
  if (record) { record.attached = false; stop(record); }
});
chrome.tabs.onRemoved.addListener(tabId => { const record = byChrome.get(tabId); if (record) stop(record); });
chrome.tabs.onActivated.addListener(({windowId,tabId}) => {
  for (const record of byChrome.values()) if (record.windowId === windowId) record.active = record.tabId === tabId;
});
chrome.windows.onBoundsChanged.addListener(window => {
  for (const record of byChrome.values()) {
    if (record.windowId === window.id) record.visible = window.state !== 'minimized';
  }
});
chrome.tabs.onUpdated.addListener((tabId, change) => {
  const record = byChrome.get(tabId);
  if (!record) return;
  if (change.status === 'loading' || change.url && change.url !== record.tab.document.url) stop(record);
  else if (change.title) record.tab.title = change.title;
});
chrome.debugger.onEvent.addListener((target, method, params) => {
  const record = byChrome.get(target.tabId);
  if (!record || record.closed || target.sessionId) return;
  if (((method === 'Page.frameStartedLoading' || method === 'Page.frameStartedNavigating' || method === 'Page.navigatedWithinDocument')
      && params.frameId === record.frameId) || (method === 'Page.frameNavigated' && !params.frame.parentId)) {
    stop(record); return;
  }
  record.debug.emit('message', undefined, method, params);
});

async function share(message) {
  const {tabId, url, level, workspaceId, sessionId, revision} = message;
  if (runtime.status !== 'ready') throw Error(runtime.status);
  if (!['read','control'].includes(level) || !/^https?:\/\//.test(url)) throw Error('unavailable');
  const port = runtime.port;
  const active = await chrome.tabs.get(tabId);
  if (!active.active || active.url !== url || active.status !== 'complete' || active.incognito) throw Error('changed');
  const targets = await runtime.snapshot();
  const workspace = targets.workspaces.find(w => w.id === workspaceId && w.revision === revision);
  const session = level === 'control' && targets.sessions.find(s => s.id === sessionId && s.projectId === workspace?.projectId);
  if (!workspace || level === 'control' && !session) throw Error('target_changed');
  if (byChrome.has(tabId) || port !== runtime.port) throw Error('changed');
  const record = {id:'chrome-tab:'+crypto.randomUUID(), tabId, windowId:active.windowId, active:true, workspace, session, level, closed:false};
  record.debug = adapter(record);
  const document = {sourceTabId:record.id, viewGeneration:1, documentGeneration:1, navigationEpoch:1,
    url, available:true, loaded:true};
  record.tab = {title:active.title || url, document,
    get canCaptureScreenshot() { return record.visible; },
    contents:{debugger:record.debug, isDestroyed:() => record.closed},
    captureScreenshot: async fence => {
      const verify = async () => {
        const {frameTree:{frame}} = await chrome.debugger.sendCommand({tabId}, 'Page.getFrameTree');
        if (record.closed || !record.visible || frame.id !== record.frameId || frame.loaderId !== record.loaderId
            || frame.url !== fence.url || frame.securityOrigin !== fence.origin) throw Error('changed');
      };
      await verify();
      const result = await screenshot((method,params) => chrome.debugger.sendCommand({tabId},method,params), fence);
      await verify();
      return result;
    }};
  byChrome.set(tabId, record); bySource.set(record.id, record);
  const check = () => { if (record.closed || runtime.port !== port) throw Error('changed'); };
  try {
    record.attaching = chrome.debugger.attach({tabId}, '1.3').then(() => {record.attached = true;});
    await record.attaching; check();
    await chrome.debugger.sendCommand({tabId}, 'Page.enable'); check();
    const {frameTree:{frame}} = await chrome.debugger.sendCommand({tabId}, 'Page.getFrameTree'); check();
    if (frame.url !== url || frame.securityOrigin !== new URL(url).origin || !frame.loaderId) throw Error('changed');
    record.frameId = frame.id; record.loaderId = frame.loaderId;
    record.visible = (await chrome.windows.get(active.windowId)).state !== 'minimized'; check();
    const latest = await chrome.tabs.get(tabId); check();
    if (!latest.active || latest.url !== url || latest.status !== 'complete') throw Error('changed');
    await controller.share({tabId:record.id,level,workspace:{id:workspace.id,revision,...(level === 'control' ? {sessionId} : {})},
      expected:{viewGeneration:1,documentGeneration:1,navigationEpoch:1,grantEpoch:0}});
    check(); record.shared = true; changed();
  } catch (error) {
    stop(record); await close(record); throw error;
  }
}

function state() {
  return {status:runtime.status, shares:[...byChrome.values()].filter(r => r.shared && !r.closed && !r.navigating)
    .map(r => ({id:r.id,tabId:r.tabId,title:r.tab.title,origin:new URL(r.tab.document.url).origin,
      workspace:r.workspace.name,project:r.workspace.project,root:r.workspace.root,level:r.level,session:r.session?.title}))};
}
chrome.runtime.onMessage.addListener((message,sender,reply) => {
  if (sender.url !== popup || !['agent.state','agent.targets','agent.share','agent.stop'].includes(message.type)) return;
  const run = async () => {
    if (message.type === 'agent.targets') return pickerTargets();
    if (message.type === 'agent.share') await share(message);
    if (message.type === 'agent.stop') { const record = bySource.get(message.id); if (record) await stop(record); }
    return state();
  };
  run().then(result => reply({ok:true,result}), error => reply({ok:false,code:error.message}));
  return true;
});
runtime.start();
chrome.alarms.onAlarm.addListener(alarm => { if (alarm.name === 'agent-reconnect') runtime.start(); });
chrome.alarms.create('agent-reconnect', {periodInMinutes:1});

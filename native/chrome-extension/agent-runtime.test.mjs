import test from 'node:test';
import assert from 'node:assert/strict';
import {documentPoint} from './agent-coordinates.js';
import {AgentRuntime} from './agent-runtime.js';

function fakePort() {
  const event = () => ({addListener(fn) {this.emit = fn;}});
  return {onMessage:event(),onDisconnect:event(),sent:[],postMessage(f) {this.sent.push(f);},disconnect() {}};
}
test('disconnect rejects in-flight calls, fences old replies and reconnects without replay', async () => {
  const ports = [], scheduled = [];
  const runtime = new AgentRuntime(() => {const port = fakePort(); ports.push(port); return port;},
    async () => ({}), () => {}, fn => scheduled.push(fn));
  runtime.start();
  const [first] = ports;
  first.onMessage.emit({ready:true});
  await assert.rejects(runtime.browserRequest('runtime.shutdown',{}));
  const pending = runtime.browserRequest('browser.attach',{workspaceId:'w',workspaceRevision:1,viewId:'v',viewGeneration:1});
  assert.equal(first.sent.length,2);
  first.onMessage.emit({ok:false,code:'runtime_offline'});
  await assert.rejects(pending,/runtime_offline/);
  scheduled.shift()();
  const second = ports[1];
  assert.deepEqual(second.sent,[{command:'connectBrowser'}]);
  first.onMessage.emit({v:1,id:first.sent[1].id,result:{}});
  second.onMessage.emit({ready:true});
  assert.equal(runtime.status,'ready');
  assert.equal(runtime.epoch,undefined);
});


test('only confirmed attachments receive matching runtime notifications', async () => {
  const port = fakePort(), seen = [];
  const runtime = new AgentRuntime(() => port,async () => ({}),() => {},() => {});
  runtime.onBrowserFrame(frame => seen.push(frame));
  runtime.start(); port.onMessage.emit({ready:true});
  const attached = runtime.browserRequest('browser.attach',{workspaceId:'workspace',workspaceRevision:1,viewId:'view',viewGeneration:1});
  const attachment = {runtimeEpoch:'current',attachmentId:'attachment',attachmentGeneration:1,viewGeneration:1};
  port.onMessage.emit({v:1,id:port.sent.at(-1).id,result:attachment});
  assert.deepEqual(await attached,attachment);
  const params = {...attachment,operationId:'current:1',workerGeneration:'worker',reason:'browser_cancelled'};
  port.onMessage.emit({method:'browser.cancel',params});
  assert.equal(seen.length,1);
  port.onMessage.emit({method:'browser.cancel',params:{...params,runtimeEpoch:'old'}});
  assert.equal(seen.length,1);
  assert.equal(runtime.status,'handshake');
});


test('ref hit tests use document scroll offsets and reject offscreen or pinch-zoomed points', () => {
  const viewport = {pageX:12.5,pageY:274,clientWidth:1280,clientHeight:720,scale:1};
  const point = {x:53,y:701,includeUserAgentShadowDOM:false};
  assert.deepEqual(documentPoint(point,viewport),{...point,x:66,y:975});
  assert.throws(() => documentPoint({...point,y:720},viewport));
  assert.throws(() => documentPoint(point,{...viewport,scale:2}));
});

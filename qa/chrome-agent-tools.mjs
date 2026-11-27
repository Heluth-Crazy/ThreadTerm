// Real Chrome toolbar, native host and isolated runtime using the scripted Codex MCP peer.
import assert from 'node:assert/strict';
import {spawn,execFileSync} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {createServer} from 'node:http';
import {mkdir,mkdtemp,writeFile,readFile,copyFile,cp,rm} from 'node:fs/promises';
import {dirname,join,resolve} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';
import {chromium} from '@playwright/test';
import {connectPeer} from './pipe-client.mjs';

const root = resolve(import.meta.dirname,'..'), base = 'D:/project/ThreadTerm/tt-qa-temp/chrome-bridge/agent-tools';
await mkdir(base,{recursive:true});
const scratch = await mkdtemp(join(base,'run-')), path = name => join(scratch,name);
const bin = path('bin'), work = path('project'), dataDir = path('data'), home = path('home');
const pipe = '\\\\.\\pipe\\tt-chrome-tools-'+randomUUID(), host = join(bin,'threadterm-chrome-host.exe');
const events = path('events.jsonl'), fixture = path('fixture'), extension = join(root,'native/chrome-extension');
const env = {SystemRoot:process.env.SystemRoot, ComSpec:process.env.ComSpec, PATHEXT:process.env.PATHEXT,
  Path:[bin,dirname(process.execPath),join(process.env.SystemRoot,'System32')].join(';'),
  HOME:home,USERPROFILE:home,APPDATA:home,LOCALAPPDATA:home,CODEX_HOME:join(home,'.codex'),TMP:scratch,TEMP:scratch,
  THREADTERM_V3_PIPE:pipe,THREADTERM_V3_DATA:dataDir,THREADTERM_QA_PROVIDER_BIN:bin,THREADTERM_V3_PLUGIN_DIRS:path('plugins'),
  THREADTERM_QA_BROWSER_EVENTS:events,THREADTERM_QA_BROWSER_CWD:work};
const register = script => execFileSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',
  join(root,'native/chrome-host',script+'-host.ps1'),'-Executable',host,'-TestingOnly'],{windowsHide:true});
async function until(fn,label,ms=30000) {
  let last;
  for (const end = Date.now()+ms; Date.now()<end;) {
    try { const value = await fn(); if (value) return value; } catch(error) { last = error; }
    await sleep(100);
  }
  throw Error(label,{cause:last});
}
const html = `<!doctype html><title>Browser agent fixture</title><h1>Browser agent fixture</h1>
<button onclick="document.body.dataset.clicked='yes'">Click target</button>
<label>Name<input onkeydown="if(event.key==='Enter')document.body.dataset.enter='yes'"></label>
<label>Choice<select><option value="a">Alpha</option><option value="b">Beta</option></select></label>
<div style="height:120vh"></div><button onmouseover="document.body.dataset.hover='yes'">Hover target</button>
<script>console.info('CHROME_FIXTURE_READY')</script>`;
const server = createServer((_req,res) => {res.writeHead(200,{'Content-Type':'text/html'});res.end(html);});
let context, peer, proc, worker, inspectPopup, registered = false;
try {
  for (const dir of [bin,work,dataDir,home]) await mkdir(dir);
  await copyFile(join(root,'native/chrome-host/target/debug/threadterm-chrome-host.exe'),host);
  await writeFile(join(bin,'host-config.json'),JSON.stringify({pipeBase:pipe,dataDir}));
  await cp(join(root,'qa/fixtures/browser-agent-reads'),fixture,{recursive:true});
  const mcpPath = join(fixture,'mcp.cjs'), source = await readFile(mcpPath,'utf8');
  const marker = 'const value = data(result); if (value.tabs';
  assert.ok(source.includes(marker));
  await writeFile(mcpPath,source.replace(marker,"log('fixture.result',{id:control.id,tool:step.tool,value:data(result),isError:result.isError}); "+marker));
  await writeFile(join(bin,'codex.cmd'),'@"'+process.execPath+'" "'+join(fixture,'codex.cjs')+'" %*\r\n');
  await writeFile(events,'');
  await new Promise(done => server.listen(0,'127.0.0.1',done));
  const url = 'http://127.0.0.1:'+server.address().port+'/';
  const launch = () => spawn(join(root,'runtime/target-qa/debug/threadterm-v3-runtime.exe'),[],{cwd:work,env,windowsHide:true,stdio:'ignore'});
  proc = launch();
  peer = await until(() => connectPeer(pipe+'-control'),'isolated runtime startup',90000);
  const clientId = await peer.auth((await readFile(join(dataDir,'runtime.credential'),'utf8')).trim(),'qa-chrome-tools');
  const request = (method,params) => peer.request(method,params,30000);
  const project = await request('project.add',{path:work,name:'Chrome QA',operationId:randomUUID()});
  const workspace = await request('workspace.save',{projectId:project.id,name:'QA workspace',layout:{kind:'pane',id:'main',tabs:[],activeTabId:null},expectedRevision:0,operationId:randomUUID()});
  await until(async () => (await request('provider.list',{})).some(p => p.id === 'codex' && p.chat),'fake provider');
  const session = await request('session.create',{projectId:project.id,cwd:work,provider:'codex',mode:'chat',title:'Chrome tools QA',operationId:randomUUID()});
  const {leaseEpoch} = await request('session.claim',{sessionId:session.id,clientId});
  await request('chat.connect',{sessionId:session.id,leaseEpoch,operationId:randomUUID()});
  async function turn(id,steps, owner = session.id, epoch = leaseEpoch) {
    await until(async () => {
      const current = (await request('runtime.snapshot',{})).sessions.find(row => row.id === owner);
      return current && current.activity?.state !== 'running';
    },'previous turn settled');
    await request('session.renew',{sessionId:owner,leaseEpoch:epoch});
    await request('chat.send',{sessionId:owner,leaseEpoch:epoch,text:'qa-browser '+JSON.stringify({id,steps}),operationId:randomUUID()});
    return until(async () => {
      const rows = (await readFile(events,'utf8')).trim().split(/\r?\n/).filter(Boolean).map(JSON.parse).filter(r => r.detail.id === id);
      if (!rows.some(r => r.event === 'turn.result')) return;
      return rows.filter(r => r.event === 'fixture.result').map(r => r.detail);
    },'provider MCP turn '+id);
  }
  register('register'); registered = true;
  context = await chromium.launchPersistentContext(path('profile'),{executablePath:chromium.executablePath(),env,headless:true,locale:'en-US',deviceScaleFactor:process.argv.includes('--hidpi') ? 2 : 1,
    args:['--lang=en-US','--enable-unsafe-extension-debugging','--disable-extensions-except='+extension,'--load-extension='+extension]});
  const page = context.pages()[0]; await page.goto(url);
  worker = context.serviceWorkers()[0] || await context.waitForEvent('serviceworker');
  const cdp = await context.browser().newBrowserCDPSession();
  const targets = async type => (await cdp.send('Target.getTargets',{filter:[{type}]})).targetInfos;
  const target = (await targets('tab')).find(t => t.url === url);
  await cdp.send('Extensions.triggerAction',{id:new URL(worker.url()).host,targetId:target.targetId});
  const popup = await until(async () => (await targets('page')).find(t => t.url.endsWith('/popup.html')),'toolbar popup');
  const {sessionId} = await cdp.send('Target.attachToTarget',{targetId:popup.targetId,flatten:false});
  let sequence = 0;
  async function ui(expression) {
    const id = ++sequence;
    const response = new Promise((done,fail) => {
      const timer = setTimeout(() => {cdp.off('Target.receivedMessageFromTarget',listener);fail(Error('popup timed out'));},5000);
      const listener = event => {
        if (event.sessionId !== sessionId) return;
        const frame = JSON.parse(event.message); if (frame.id !== id) return;
        clearTimeout(timer); cdp.off('Target.receivedMessageFromTarget',listener);
        if (frame.error || frame.result.exceptionDetails) fail(Error(JSON.stringify(frame.error || frame.result.exceptionDetails)));
        else done(frame.result.result.value);
      };
      cdp.on('Target.receivedMessageFromTarget',listener);
    });
    await cdp.send('Target.sendMessageToTarget',{sessionId,message:JSON.stringify({id,method:'Runtime.evaluate',params:{expression,returnByValue:true,awaitPromise:true}})});
    return response;
  }
  inspectPopup = () => ui("(async()=>({bridge:(await chrome.runtime.sendMessage({type:'agent.state'})).result,status:document.querySelector('#agent-status')?.textContent}))()");
  async function share(level) {
    await until(async () => {
      const text = await ui("document.querySelector('#agent-status').textContent");
      if (text && !await ui("!!document.querySelector('#share:enabled')")) throw Error(text);
      return ui("!!document.querySelector('#share:enabled')");
    },'Share button');
    assert.equal(await ui(`document.querySelector('#workspace').value`),workspace.id);
    await ui(`document.querySelector('#level').value='${level}';document.querySelector('#level').dispatchEvent(new Event('change'));true`);
    if (level === 'control') assert.equal(await ui("document.querySelector('#control-chat').value"),session.id);
    await ui("document.querySelector('#share').click();true");
    await until(async () => {
      const text = await ui("document.querySelector('#agent-status').textContent");
      if (text) throw Error(text);
      return ui("document.querySelector('#shares')?.textContent.includes('Chrome QA')");
    },level+' grant',5000);
  }
  const stop = async () => {
    await ui("document.querySelector('#shares button').click();true");
    await until(() => ui("!document.querySelector('#shares button')"),'revocation');
  };
  const tool = (name,args={}) => ({tool:name,target:'last',arguments:args});
  const list = {tool:'browser_list_tabs'};
  await share('read');
  const tabId = await ui("(async()=> (await chrome.runtime.sendMessage({type:'agent.state'})).result.shares[0].tabId)()");
  const debuggerAttached = () => worker.evaluate(async tabId => {
    try { await chrome.debugger.sendCommand({tabId},'Page.getFrameTree'); return true; }
    catch { return false; }
  },tabId);
  assert.equal(await debuggerAttached(),true);
  const [listed,read] = await turn('read',[list,tool('browser_snapshot')]);
  assert.equal(listed.value.tabs[0].shareLevel,'read'); assert.match(read.value.outline,/Click target/);
  function ref(outline,label) {
    const role = label === 'Name' ? 'textbox' : label === 'Choice' ? 'combobox' : 'button';
    const line = outline.split('\n').find(row => row.trimStart().startsWith(role+' '+JSON.stringify(label)+' ['));
    assert.match(line || '',/\[ref-[^\]]+\]/);
    return /\[(ref-[^\]]+)\]/.exec(line)[1];
  }
  const [denied] = await turn('read-denied',[tool('browser_click',{ref:ref(read.value.outline,'Click target')})]);
  assert.equal(denied.isError,true); assert.equal(await page.locator('body').getAttribute('data-clicked'),null);
  await stop();
  assert.equal(await debuggerAttached(),false);
  const [empty,stale] = await turn('revoked',[list,tool('browser_snapshot')]);
  assert.equal(empty.value.tabs.length,0); assert.equal(stale.isError,true);
  console.log('PASS worktree read, refused action, explicit revocation and stale handle');
  await share('control');
  const [control,snap,screen,messages] = await turn('control',[list,tool('browser_snapshot'),tool('browser_screenshot'),tool('browser_console_messages')]);
  assert.equal(control.value.tabs[0].shareLevel,'control');
  const rows = (await readFile(events,'utf8')).trim().split(/\r?\n/).map(JSON.parse);
  const image = rows.find(row => row.event === 'mcp.result' && row.detail.id === 'control' && row.detail.tool === 'browser_screenshot')?.detail.image;
  assert.ok(image?.bytes > 0 && image.bytes <= 512 * 1024);
  assert.ok(Math.max(screen.value.width,screen.value.height) <= 1600 && screen.value.provenance.thumbnail);
  assert.ok(messages.value.entries.some(row => row.text.includes('CHROME_FIXTURE_READY')));
  const other = await request('session.create',{projectId:project.id,cwd:work,provider:'codex',mode:'chat',title:'Other conversation',operationId:randomUUID()});
  const otherLease = await request('session.claim',{sessionId:other.id,clientId});
  await request('chat.connect',{sessionId:other.id,leaseEpoch:otherLease.leaseEpoch,operationId:randomUUID()});
  const [otherList,otherRead] = await turn('conversation-scope',[list,
    {tool:'browser_snapshot',arguments:{tabId:control.value.tabs[0].tabId}}],other.id,otherLease.leaseEpoch);
  assert.equal(otherList.value.tabs.length,0); assert.equal(otherRead.isError,true);
  const r = label => ref(snap.value.outline,label);
  const results = await turn('actions',[tool('browser_click',{ref:r('Click target')}),tool('browser_type',{ref:r('Name'),text:'Bridge works'}),
    tool('browser_press_key',{ref:r('Name'),key:'Enter'}),tool('browser_select_option',{ref:r('Choice'),values:['b']}),tool('browser_press_key',{ref:r('Click target'),key:'End'})]);
  assert.equal(results.length,5);
  for (const row of results) assert.equal(row.value.outcome,'completed',JSON.stringify(row));
  await page.waitForFunction(() => document.querySelector('button:last-of-type').getBoundingClientRect().bottom <= innerHeight);
  const [hover] = await turn('hover',[tool('browser_hover',{ref:r('Hover target')})]);
  assert.equal(hover.value.outcome,'completed',JSON.stringify(hover));
  assert.deepEqual(await page.evaluate(() => [document.body.dataset.clicked,document.querySelector('input').value,document.body.dataset.enter,
    document.querySelector('select').value,document.body.dataset.hover,scrollY>0]),['yes','Bridge works','yes','b','yes',true]);
  const [navigation] = await turn('navigate',[tool('browser_navigate',{url:url+'next'})]);
  assert.equal(navigation.value.navigation?.sharingRevoked,true,JSON.stringify(navigation));
  await page.waitForURL(url+'next');
  assert.equal((await turn('ended',[list]))[0].value.tabs.length,0);
  console.log('PASS all ten MCP tools, visible page effects, scroll via ref and navigation revocation');
  await ui("globalThis.fixtureOldPopup=true;setTimeout(() => location.reload(),0);true");
  await until(() => ui("!globalThis.fixtureOldPopup && !!document.querySelector('#agent-heading')?.textContent"),'reloaded toolbar');
  await share('read');
  // Chrome for Testing can use either the test registry key or Chrome's key.
  // Match the executable AND the process ancestry to this isolated browser.
  const {processInfo} = await cdp.send('SystemInfo.getProcessInfo');
  const browserPid = processInfo.find(p => p.type === 'browser')?.id;
  assert.ok(Number.isSafeInteger(browserPid) && browserPid > 0);
  const lookup = `
    $rows = @(Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,ExecutablePath)
    $byId = @{}; foreach ($row in $rows) { $byId[[int]$row.ProcessId] = $row }
    foreach ($row in $rows) {
      if ($row.ExecutablePath -notin @($env:FIXTURE_HOST,$env:BUILT_HOST)) { continue }
      $parent = [int]$row.ParentProcessId
      for ($i=0; $i -lt 16 -and $parent -gt 0; $i++) {
        if ($parent -eq [int]$env:FIXTURE_BROWSER_PID) { $row.ProcessId; break }
        $parent = [int]$byId[$parent].ParentProcessId
      }
    }`;
  const pid = Number(execFileSync('powershell.exe',['-NoProfile','-Command',lookup],
    {env:{...process.env,FIXTURE_HOST:host,BUILT_HOST:join(root,'native/chrome-host/target/debug/threadterm-chrome-host.exe'),
      FIXTURE_BROWSER_PID:String(browserPid)},encoding:'utf8',windowsHide:true}).trim());
  assert.ok(Number.isSafeInteger(pid) && pid > 0,'unique host launched by the isolated Chrome process');
  process.kill(pid);
  await until(() => ui("(async()=>{const r=await chrome.runtime.sendMessage({type:'agent.state'});return !r.result.shares.length && r.result.status==='ready' && !!document.querySelector('#share:enabled')})()"),'host reconnect');
  assert.equal(await debuggerAttached(),false);
  await share('read');
  console.log('PASS native host exit revokes and reconnects to the still-running runtime');
  peer.close(); peer = undefined;
  const exited = new Promise(done => proc.once('exit',done)); proc.kill(); await exited;
  await until(() => ui("(async()=>{const r=await chrome.runtime.sendMessage({type:'agent.state'});return r.result.status==='runtime_offline' && !r.result.shares.length && !!document.querySelector('#agent-status').textContent})()"),'offline status and revocation');
  proc = launch();
  await until(() => ui("!!document.querySelector('#share:enabled')"),'fresh relay after runtime restart');
  assert.equal(await ui("document.querySelector('#shares').children.length"),0);
  assert.equal(await debuggerAttached(),false);
  console.log('PASS runtime disconnect and clean reconnect without restored grants');
} catch (error) {
  console.error('Isolated popup state',await inspectPopup?.().catch(() => undefined));
  throw error;
} finally {
  try { await context?.close(); } finally {
    server.close(); peer?.close();
    if (proc && proc.exitCode === null && proc.signalCode === null) { const ended = new Promise(done => proc.once('exit',done)); proc.kill(); await ended; }
    if (registered) register('unregister');
    assert.equal(dirname(scratch),resolve(base)); await rm(scratch,{recursive:true,force:true,maxRetries:5,retryDelay:250});
  }
}

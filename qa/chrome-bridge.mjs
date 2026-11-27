import assert from 'node:assert/strict';
import {spawn,spawnSync,execFileSync} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {createServer} from 'node:http';
import {copyFileSync,existsSync,mkdirSync,mkdtempSync,readFileSync,writeFileSync} from 'node:fs';
import {dirname,join,resolve} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';
import {crc32,deflateSync} from 'node:zlib';
import {chromium} from '@playwright/test';
import {connectPeer} from './pipe-client.mjs';

const root=resolve(import.meta.dirname,'..'), base='D:/project/ThreadTerm/tt-qa-temp/chrome-bridge';
mkdirSync(base,{recursive:true});
const scratch=mkdtempSync(join(base,'run-')), data=join(scratch,'data'), work=join(scratch,'work'), bin=join(scratch,'bin'), home=join(scratch,'home');
for(const path of [data,work,bin,home]) mkdirSync(path);
const pipe='\\\\.\\pipe\\tt-chrome-qa-'+randomUUID(), runtime=join(root,'runtime/target-qa/debug/threadterm-v3-runtime.exe'), builtHost=join(root,'native/chrome-host/target/debug/threadterm-chrome-host.exe');
const host=join(bin,'threadterm-chrome-host.exe'), extension=join(root,'native/chrome-extension');
assert.ok(existsSync(runtime) && existsSync(builtHost),'build isolated runtime and host first');
copyFileSync(builtHost,host);
writeFileSync(join(bin,'host-config.json'),JSON.stringify({pipeBase:pipe,dataDir:data}));
writeFileSync(join(bin,'codex.cmd'),'@"'+process.execPath+'" "'+join(root,'qa/fixtures/browser-plugins/fake-codex-browser.cjs')+'" %*\r\n');
const env={SystemRoot:process.env.SystemRoot,ComSpec:process.env.ComSpec,PATHEXT:process.env.PATHEXT,
  Path:[bin,dirname(process.execPath),join(process.env.SystemRoot,'System32')].join(';'),
  HOME:home,USERPROFILE:home,LOCALAPPDATA:home,APPDATA:home,CODEX_HOME:join(home,'.codex'),TEMP:scratch,TMP:scratch,
  THREADTERM_QA_PROVIDER_BIN:bin,THREADTERM_V3_DATA:data,THREADTERM_V3_PIPE:pipe,THREADTERM_V3_USER_DATA:join(scratch,'electron'),
  THREADTERM_V3_PLUGIN_DIRS:join(scratch,'plugins')};
function native(command,params={}) {
  const data=Buffer.from(JSON.stringify({command,...params})), header=Buffer.alloc(4);header.writeUInt32LE(data.length);
  const result=spawnSync(host,[],{env,input:Buffer.concat([header,data]),windowsHide:true,timeout:12000});
  assert.equal(result.status,0,result.error?.message);
  assert.equal(result.stdout.readUInt32LE(),result.stdout.length-4);
  return JSON.parse(result.stdout.subarray(4));
}
function png() {
  const chunk=(name,payload)=>{const body=Buffer.concat([Buffer.from(name),payload]), out=Buffer.alloc(body.length+8);out.writeUInt32BE(payload.length);body.copy(out,4);out.writeUInt32BE(crc32(body),out.length-4);return out;};
  return Buffer.concat([Buffer.from('89504e470d0a1a0a','hex'),chunk('IHDR',Buffer.from('00000001000000010806000000','hex')),chunk('IDAT',deflateSync(Buffer.from([0,30,80,150,255]))),chunk('IEND',Buffer.alloc(0))]).toString('base64');
}
async function until(action,label,ms=20000) {
  let last;
  for(const end=Date.now()+ms; Date.now()<end;){try{const result=await action();if(result)return result;}catch(error){last=error;}await sleep(120);}
  throw new Error(label,{cause:last});
}
let peer,runtimeProcess,server,context,app,registered=false;
const registration=script=>execFileSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',join(root,'native/chrome-host',script+'-host.ps1'),'-Executable',host,'-TestingOnly'],{windowsHide:true});
try {
  assert.equal(native('status').code,'runtime_offline');
  assert.equal(native('runtime.shutdown').code,'unsupported');
  runtimeProcess=spawn(runtime,[],{cwd:work,env,windowsHide:true,stdio:'ignore'});
  peer=await until(()=>connectPeer(pipe+'-control'),'isolated pipe unavailable',90000);
  const clientId=await peer.auth(readFileSync(join(data,'runtime.credential'),'utf8').trim(),'qa-owner');
  const project=await peer.request('project.add',{path:work,name:'Chrome fixture',operationId:randomUUID()});
  await until(async()=>(await peer.request('provider.list')).some(p=>p.id==='codex' && p.chat),'fixture Codex provider');
  const session=await peer.request('session.create',{projectId:project.id,cwd:work,provider:'codex',mode:'chat',title:'Chrome QA',operationId:randomUUID()});
  const sessionId=session.id, lease=await peer.request('session.claim',{sessionId,clientId});
  assert.equal(native('status').ok,true);
  assert.ok(native('listSessions').result.sessions.some(row=>row.id===sessionId));
  const id=randomUUID(), image=png(), pick={url:'https://example.test',title:'Fixture',viewport:{width:480,height:320},target:{type:'area',elements:[],rect:{x:3,y:4,width:5,height:6}}};
  const note={sessionId,id,body:'Isolated crop',png:image,pick};
  assert.equal(native('addComment',{...note,sessionId:randomUUID()}).code,'session_gone');
  assert.deepEqual(native('addComment',note),{ok:true,result:{id}});
  await peer.nextEvent(msg=>msg.event==='state.changed' && msg.data?.draftId==='chrome:'+id);
  const pending=async()=>(await peer.request('reviewDrafts.list',{scopeProjectId:'chrome-composer',scopeRoot:sessionId})).drafts;
  const draft=(await pending()).find(r=>r.draft.id===id)?.draft;
  assert.equal(draft.body,note.body);assert.equal(draft.provenance.sessionId,sessionId);
  const asset=await peer.request('attachment.read',{assetId:draft.shot.id});
  assert.equal(asset.chunk,image);assert.equal(asset.eof,true);assert.equal(resolve(asset.hostPath),join(data,'attachments',id,'page-comment.png'));
  assert.equal((await peer.request('session.renew',{sessionId,leaseEpoch:lease.leaseEpoch})).leaseEpoch,lease.leaseEpoch);
  console.log('PASS native frames, second client without lease, draft event, scoped note, exact image bytes and retained owner lease');
  if(process.argv.includes('--browser')) {
    registration('register');registered=true;
    server=createServer((_req,res)=>{res.setHeader('content-type','text/html');res.end('<!doctype html><title>Picker QA</title><style>body{height:1800px}button{position:absolute;top:760px;left:100px;width:120px;height:60px;background:rgb(22,152,66);border:0}</style><button id="target">QA</button>');});
    await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
    context=await chromium.launchPersistentContext(join(scratch,'chromium'),{executablePath:chromium.executablePath(),env,headless:true,deviceScaleFactor:2,viewport:{width:800,height:600},
      args:['--force-device-scale-factor=2','--enable-unsafe-extension-debugging','--disable-extensions-except='+extension,'--load-extension='+extension]});
    const page=context.pages()[0], url='http://127.0.0.1:'+server.address().port+'/';
    await page.goto(url);await page.evaluate(()=>window.scrollTo(0,500));
    const worker=context.serviceWorkers()[0] || await context.waitForEvent('serviceworker');
    const extensionId=new URL(worker.url()).host;
    const cdp=await context.browser().newBrowserCDPSession();
    const targets=async(type)=>(await cdp.send('Target.getTargets',{filter:[{type}]})).targetInfos;
    const tab=(await targets('tab')).find(target=>target.url===url);
    await cdp.send('Extensions.triggerAction',{id:extensionId,targetId:tab.targetId});
    const popup=await until(async()=>(await targets('page')).find(target=>target.url.endsWith('/popup.html')),'toolbar popup');
    const attachment=await cdp.send('Target.attachToTarget',{targetId:popup.targetId,flatten:false});
    const popupResult=new Promise((resolve,reject)=>{
      cdp.on('Target.receivedMessageFromTarget',event=>{
        if(event.sessionId!==attachment.sessionId) return;
        const reply=JSON.parse(event.message);
        if(reply.id!==1)return;
        if(reply.error || reply.result?.exceptionDetails)reject(new Error(JSON.stringify(reply.error||reply.result.exceptionDetails)));
        else resolve();
      });
    });
    const message=JSON.stringify({id:1,method:'Runtime.evaluate',params:{expression:`(async()=>{for(let i=0;i<150 && !document.querySelector('#pick:enabled');i++)await new Promise(r=>setTimeout(r,100)); const select=document.querySelector('#sessions');select.value=${JSON.stringify(sessionId)};if(!select.value)throw Error(document.querySelector('#status').textContent);document.querySelector('#pick').click();})()`,awaitPromise:true}});
    await cdp.send('Target.sendMessageToTarget',{sessionId:attachment.sessionId,message});
    const picker=page.locator('div[style*="cursor: crosshair"]');
    await Promise.race([popupResult,picker.waitFor()]);await picker.waitFor();
    await page.mouse.click(160,290);
    const review=await until(()=>context.pages().find(p=>p.url().includes('/review.html#')),'review popup');
    const reviewImage=review.locator('#crop');
    await reviewImage.evaluate(async img=>{await img.decode();});
    const pixels=await reviewImage.evaluate(img=>{const canvas=document.createElement('canvas');canvas.width=img.naturalWidth;canvas.height=img.naturalHeight;const ctx=canvas.getContext('2d');ctx.drawImage(img,0,0);return [canvas.width,canvas.height,...ctx.getImageData(10,10,1,1).data];});
    assert.deepEqual(pixels,[240,120,22,152,66,255]);
    await review.locator('#note').fill('Browser pixel proof');
    await review.locator('#save').click();
    const entry=await until(async()=>(await pending()).find(row=>row.draft.body==='Browser pixel proof'),'browser comment in runtime');
    assert.equal(entry.draft.target.selector,'#target');assert.equal(entry.draft.url,url);
    console.log('PASS real toolbar → element pick on scrolled DPR 2 page → exact 240×120 green crop → native host → runtime draft');
  }
  if(process.argv.includes('--electron')) {
    await context?.close();context=undefined;
    const free=Number(execFileSync('powershell.exe',['-NoProfile','-Command','(Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory'],{encoding:'utf8',windowsHide:true}).trim());
    assert.ok(free>=8388608,'Electron probe requires 8 GiB of free RAM');
    const appDir=join(scratch,'app');mkdirSync(appDir);
    const {build}=await import('esbuild'), {build:viteBuild}=await import('vite'), {default:config}=await import('../vite.config.ts');
    for(const name of ['main','preload']) await build({entryPoints:[join(root,'desktop/src/'+name+'.ts')],bundle:true,platform:'node',target:'node22',format:'cjs',external:['electron'],outfile:join(appDir,name+'.cjs')});
    await viteBuild({...config,configFile:false,cacheDir:join(scratch,'vite-cache'),logLevel:'error',build:{...config.build,outDir:join(appDir,'renderer')}});
    writeFileSync(join(appDir,'package.json'),JSON.stringify({name:'chrome-bridge-qa',version:'1',main:'main.cjs'}));
    await peer.request('session.release',{sessionId,leaseEpoch:lease.leaseEpoch}).catch(()=>{});
    const {electron}=await import('./lib/desktop1.mjs');
    app=await electron.launch({args:[appDir],cwd:root,env:{...env,THREADTERM_V3_RUNTIME:runtime},timeout:60000});
    const window=await app.firstWindow();await window.waitForFunction(()=>Boolean(globalThis.threadterm));
    await window.locator('#boot-splash').waitFor({state:'detached',timeout:30000});
    await app.evaluate(({BrowserWindow},id)=>BrowserWindow.getAllWindows()[0].webContents.send('threadterm:desktop-navigate',{sessionId:id}),sessionId);
    const chat=window.getByTestId('session-chat-'+sessionId), composer=chat.locator('.chat-compose-shell textarea');
    await until(async()=>(await composer.inputValue({timeout:2000})).includes('Isolated crop'),'mount hydrates offline draft',45000);
    const liveId=randomUUID();assert.equal(native('addComment',{...note,id:liveId,body:'Live composer proof'}).ok,true);
    await until(async()=>(await composer.inputValue()).includes('Live composer proof'),'open Electron composer updates with no reload');
    await until(async()=>(await peer.request('chat.draft.read',{sessionId})).text.includes('[shot:'+liveId+']'),'live draft persisted');
    assert.ok(await chat.locator('.chat-image-draft img').count()>0,'image attachments visible');
    assert.equal(await window.evaluate(id=>window.threadterm.readPageShot(id),liveId),'data:image/png;base64,'+image,'the existing screenshot chip resolves runtime-owned bytes');
    console.log('PASS real Electron hydrates offline note, then shows live note + image on host event without reload/send');
  }
} catch(error) {
  if(context) {
    console.error('Isolated browser pages:',context.pages().map(page=>page.url()));
    console.error('Extension status:',await context.serviceWorkers()[0]?.evaluate(async()=>(await chrome.storage.session.get('lastIssue')).lastIssue).catch(()=>undefined));
  }
  throw error;
} finally {
  await app?.close();
  await context?.close();
  server?.close();
  if(registered) registration('unregister');
  peer?.close();
  if(runtimeProcess && runtimeProcess.exitCode===null) runtimeProcess.kill();
  console.log('Isolated scratch:',scratch);
}

// Real-Electron renderer QA for ephemeral read-only library tabs. This mounts
// PaneWorkspace itself; server provisioners are covered by the native probes.
import assert from 'node:assert/strict';
import { build } from 'esbuild';
import { electron } from './lib/desktop1.mjs';
import { acquireElectronQaLock } from './lib/electron-lock.mjs';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const root=resolve(import.meta.dirname,'..');
const projectHost=process.env.THREADTERM_LIBRARY_HOST==='project';
const scratch=await mkdtemp(join(tmpdir(),'tt-navigation-library-tabs-'));
const out=join(root,projectHost?'qa/results/editor-navigation-library-tabs-project':'qa/results/editor-navigation-library-tabs');
const entry=`
import React,{useState}from 'react';import{createRoot}from'react-dom/client';import{EditorView}from'@codemirror/view';
import{PaneWorkspace}from'./renderer/src/components/PaneWorkspace';import{ProjectNavigationFiles}from'./renderer/src/components/ProjectNavigationFiles';import{I18nProvider}from'./renderer/src/i18n';import'./renderer/src/styles.css';
const files={'source.ts':'export const target = Source;\\n'};const calls=[],changes=[];
window.qa={calls,changes,changeScope:undefined,selection:()=>{const node=document.querySelector('.pane-tab-surface:not([hidden]) .cm-content');return node?EditorView.findFromDOM(node)?.state.selection.toJSON():null}};
window.threadterm={platform:'win32',windowsPty:{backend:'conpty',buildNumber:22631},onEvent:()=>()=>{},onPageContextMenu:()=>()=>{},openExternal:async()=>{},request:async(method,params={})=>{calls.push({method,params});
 if(method==='filesystem.read'){const content=files[params.path];if(content===undefined)throw Error('missing '+params.path);return{path:params.path,content,fingerprint:'fixture-'+params.path,readonly:false,size:content.length,modifiedAt:'now'}};
 if(method==='filesystem.list')return Object.keys(files).map(path=>({path,name:path,kind:'file'}));if(method==='filesystem.files')return{paths:Object.keys(files),truncated:false};
 if(method==='git.status')return{branch:'fixture',changes:[],ahead:0,behind:0};if(method==='git.diff')return{path:params.path,oldText:files[params.path]??'',newText:files[params.path]??'',binary:false,fingerprint:'fixture'};
 if(method==='draft.list')return[];if(method==='draft.put')return{...params,id:'draft-'+params.path,revision:1};if(method==='draft.delete')return{};
 if(method==='editorNavigation.configuration')return{enabled:true,tools:{},detected:[]};if(method==='editorNavigation.configure')return{enabled:true,tools:{},detected:[]};
 if(method==='editorNavigation.prepare')return{contextId:'library-fixture',state:'ready'};if(method==='editorNavigation.status')return{contextId:'library-fixture',state:'ready'};if(method==='editorNavigation.sync')return{accepted:true};
 if(method==='editorNavigation.definition')return{targets:[{path:'archive://fixture/Target.d.ts',line:1,column:1,name:'Target',targetId:'library-target',readOnly:true}],truncated:false};
 if(method==='editorNavigation.readTarget')return{path:'archive://fixture/Target.d.ts',content:'export declare class Target { readonly value: string; }\\n',readOnly:true};
 if(method==='editorNavigation.checkReadability')return{state:'inconclusive'};if(method==='editorNavigation.documentSymbols')return{symbols:[],truncated:false};
 if(method==='editorNavigation.cancel'||method==='editorNavigation.release')return{accepted:true};throw Error('unexpected '+method)}};
const initial={kind:'pane',id:'main-pane',tabs:[{id:'source-tab',kind:'file',projectId:'fixture',worktreePath:'D:/fixture',path:'source.ts'}],activeTabId:'source-tab'};
function Fixture(){const[layout,setLayout]=useState(initial),[scope,setScope]=useState('D:/fixture');window.qa.changeScope=()=>setScope('D:/other');return <I18nProvider locale='en'>{${projectHost} ? <ProjectNavigationFiles key={scope} projectId='fixture' worktreePath={scope} rootPath={scope} initialPath='source.ts' initialView='file' onBack={()=>{window.qa.backCount=(window.qa.backCount??0)+1}}/> : <PaneWorkspace layout={layout} sessions={[]} theme='light' terminalCompatibility={{}} projectPath={scope} onChange={next=>{changes.push(next);setLayout(next)}}/>}</I18nProvider>};createRoot(document.getElementById('root')).render(<Fixture/>);
`;
const report={passed:false,host:projectHost?'project-files':'pane',checks:[],errors:[]};let app,release,page;
try{
 await mkdir(out,{recursive:true});await build({stdin:{contents:entry,resolveDir:root,sourcefile:'editor-navigation-library-tabs.tsx',loader:'tsx'},bundle:true,platform:'browser',format:'iife',jsx:'automatic',outdir:scratch,entryNames:'qa',loader:{'.css':'css','.woff':'dataurl','.woff2':'dataurl','.ttf':'dataurl'},logLevel:'error'});
 await writeFile(join(scratch,'index.html'),'<!doctype html><html data-theme="light"><meta charset="utf-8"><link rel="stylesheet" href="qa.css"><style>html,body,#root{height:100%;margin:0}#root{display:flex;flex-direction:column}.pane-workspace,.workspace-pane,.pane-card{min-height:0}</style><div id="root"></div><script src="qa.js"></script></html>');
 await writeFile(join(scratch,'main.cjs'),`const{app,BrowserWindow}=require('electron');app.whenReady().then(()=>new BrowserWindow({show:false,width:1280,height:900,webPreferences:{contextIsolation:true}}).loadFile(${JSON.stringify(join(scratch,'index.html'))}));`);
 release=await acquireElectronQaLock();app=await electron.launch({args:[join(scratch,'main.cjs')],timeout:60_000});page=await app.firstWindow({timeout:30_000});page.setDefaultTimeout(12_000);
 const errors=[];page.on('pageerror',error=>errors.push(error.message));page.on('console',message=>{if(message.type()==='error')errors.push(message.text())});
 const sourceTab=page.locator('[data-workspace-tab][data-tab-kind="file"]');const editor=page.locator('.cm-content[contenteditable="true"]');const activeEditor=page.locator('.pane-tab-surface:not([hidden]) .cm-content');await sourceTab.waitFor();await editor.waitFor();
 await editor.click();await editor.press('End');await page.keyboard.type(' // dirty');assert.match(await editor.textContent(),/dirty/,'source becomes dirty before navigating');
 const sourceSelection=await page.evaluate(()=>window.qa.selection());const beforeOpen=await page.evaluate(()=>window.qa.changes.length);await page.keyboard.press('F12');
 const libraryTab=page.locator('[data-workspace-tab][data-tab-kind="library"]');await libraryTab.waitFor();await page.waitForFunction(()=>window.qa.calls.some(call=>call.method==='editorNavigation.readTarget'));
 assert.equal(await libraryTab.locator('[role="tab"]').getAttribute('aria-selected'),'true','definition activates an ephemeral library tab');assert.match(await activeEditor.textContent(),/readonly value/,'library tab renders readTarget content');assert.equal(await page.evaluate(()=>window.qa.changes.length),beforeOpen,'opening a library tab does not persist pane layout');await page.screenshot({path:join(out,'library-tab.png')});
 await sourceTab.locator('[role="tab"]').click();await editor.waitFor();if(projectHost){await page.waitForFunction(()=>document.querySelector('.pane-tab-surface:not([hidden]) .cm-content')?.contains(document.activeElement));assert.deepEqual(await page.evaluate(()=>window.qa.selection()),sourceSelection,'Project Files source selection survives library activation');}assert.match(await editor.textContent(),/dirty/,'source tab restores its dirty editor buffer');await editor.press('Control+z');assert.doesNotMatch(await editor.textContent(),/dirty/,'source tab retains undo history after library activation');assert.equal(await page.evaluate(()=>window.qa.changes.length),beforeOpen,'activating source does not persist a library tab');
 await libraryTab.locator('[role="tab"]').click();await activeEditor.press('End');await page.keyboard.type(' cannot-write');await page.keyboard.press('Control+s');assert.doesNotMatch(await activeEditor.textContent(),/cannot-write/,'read-only library editor rejects typing');assert.equal(await page.evaluate(()=>window.qa.calls.some(call=>call.method==='filesystem.write')),false,'read-only library Save cannot write a project file');assert.equal(await page.evaluate(()=>window.qa.changes.length),beforeOpen,'activating a library tab does not persist pane layout');
 await libraryTab.locator('.workspace-tab-close').click();await libraryTab.waitFor({state:'detached'});assert.equal(await page.evaluate(()=>window.qa.changes.length),beforeOpen,'closing a library tab does not persist pane layout');
 await editor.waitFor();await editor.click();await page.keyboard.press('F12');await libraryTab.waitFor();await page.evaluate(()=>window.qa.changeScope());await libraryTab.waitFor({state:'detached'});assert.equal(await page.evaluate(()=>window.qa.changes.length),beforeOpen,'scope changes clear ephemeral tabs without persisting layout');
 assert.deepEqual(errors,[],'fixture has no page or console errors');report.checks.push('definition opens a focused read-only ephemeral tab; source dirty buffer/undo survives activation; close and scope changes never persist layout');report.passed=true;
}catch(error){report.errors.push(error instanceof Error?error.stack??error.message:String(error));process.exitCode=1;}finally{if(app){await app.evaluate(({app})=>app.exit(0)).catch(()=>{});await app.close().catch(()=>{});}await release?.();await writeFile(join(out,'report.json'),JSON.stringify(report,null,2));await rm(scratch,{recursive:true,force:true});console.log(JSON.stringify(report,null,2));}

// Real-Electron renderer coverage for the zero-config navigation UI.  The
// local bridge is deliberate: provisioners and servers have separate QA; this
// file makes the user-facing state machine deterministic and inspectable.
import assert from 'node:assert/strict';
import { build } from 'esbuild';
import { electron } from './lib/desktop1.mjs';
import { acquireElectronQaLock } from './lib/electron-lock.mjs';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..');
const scratch = await mkdtemp(join(tmpdir(), 'tt-navigation-zero-config-'));
const out = join(root, 'qa/results/editor-navigation-zero-config-ui');
const entry = `
import React,{useState}from'react'; import {createRoot}from'react-dom/client';
import {FileWorkspace}from'./renderer/src/components/FileWorkspace';
import {EditorNavigationSettings}from'./renderer/src/components/EditorNavigationPanel';
import {I18nProvider}from'./renderer/src/i18n'; import './renderer/src/styles.css';
const files={'source.rs':'fn main(){ let value: Thing = Thing; }\\n','unopened.rs':'struct Unopened;\\n','impl.rs':'impl Thing {}\\n'};
const calls=[],copies=[]; let mode='normal',installed=false,gradleAsked=false,removing=false;
const detected=()=>installed?[{id:'rust',available:true,path:'ThreadTerm',source:'ThreadTerm',version:'1.82.0'}]:[];
window.qa={calls,copies,setMode:value=>{mode=value;gradleAsked=false;window.qa.remount?.()},reset:()=>calls.splice(0),showSettings:undefined};
Object.defineProperty(navigator,'clipboard',{configurable:true,value:{writeText:async value=>copies.push(value)}});
window.threadterm={platform:'win32',windowsPty:{backend:'conpty',buildNumber:22631},onEvent:()=>()=>{},onPageContextMenu:()=>()=>{},openExternal:async()=>{},chooseLanguageToolArchives:async tool=>tool==='rust'?['D:/fixture/rust-analyzer.zip']:['D:/fixture/jre.zip','D:/fixture/jdtls.tar.gz','D:/fixture/lombok.jar'],request:async(method,params={})=>{calls.push({method,params});
 if(method==='filesystem.list')return Object.keys(files).map(path=>({path,name:path,kind:'file'}));
 if(method==='filesystem.files')return{paths:Object.keys(files),truncated:false};
 if(method==='filesystem.read'){const content=files[params.path];if(content===undefined)throw Error('missing '+params.path);return{path:params.path,content,fingerprint:'qa-'+params.path,readonly:false,size:content.length,modifiedAt:'now'}};
 if(method==='git.status')return{branch:'fixture',changes:[],ahead:0,behind:0}; if(method==='git.diff')return{path:params.path,oldText:files[params.path]??'',newText:files[params.path]??'',binary:false,fingerprint:'qa'};
 if(method==='draft.list')return[]; if(method==='draft.put')return{...params,id:'draft-'+params.path,revision:1}; if(['draft.delete','filesystem.write'].includes(method))return{};
 if(method==='editorNavigation.configuration')return{enabled:true,tools:{},detected:detected()}; if(method==='editorNavigation.configure')return{enabled:params.enabled,tools:params.tools,detected:detected()};
 if(method==='editorNavigation.install'){installed=true;if(mode==='inline'){mode='inline-installing';return{tool:params.tool,state:'downloading',received:1,total:3,message:'Downloading'}}return{tool:params.tool,state:'ready',message:params.archivePaths?'Installed from selected file.':'Installed by ThreadTerm.'}};
 if(method==='editorNavigation.installStatus'){if(removing){removing=false;return{tool:params.tool,state:'idle'}}if(mode==='inline-installing'){mode='normal';return{tool:params.tool,state:'ready'}}return{tool:params.tool,state:installed?'ready':'idle'}}; if(method==='editorNavigation.cancelInstall')return{tool:params.tool,state:'cancelled'}; if(method==='editorNavigation.removeTool'){installed=false;removing=true;return{tool:params.tool,state:'installing'}};
 if(method==='editorNavigation.projectPolicy')return{gradle:'ask',mavenOnline:false,hasGradle:true,hasMaven:true}; if(method==='editorNavigation.setProjectPolicy'){if(params.gradle==='allow')mode='normal';return{gradle:params.gradle??'ask',mavenOnline:params.mavenOnline??false,hasGradle:true,hasMaven:true}};
 if(method==='editorNavigation.prepare'){if(mode==='inline')throw Error('navigation_server_unavailable: rust-analyzer executable was not found');if(mode==='gradle')throw Error('navigation_gradle_permission_required');return{contextId:'ctx',state:'ready'}}; if(method==='editorNavigation.status')return mode==='gradle'?{contextId:'ctx',state:'failed',message:'navigation_server_failed'}:{contextId:'ctx',state:'ready'};
 if(method==='editorNavigation.sync')return{accepted:true}; if(method==='editorNavigation.checkReadability')return mode==='blocked'?{state:'blocked',executable:'D:/Tools/rust-analyzer.exe',message:'fixture'}:{state:'inconclusive'};
 if(method==='editorNavigation.definition')return{targets:[{path:'impl.rs',line:1,column:1,name:'Thing'}],truncated:false};
 if(method==='editorNavigation.typeDefinition')return{targets:[{path:'archive://crate/thing.rs',line:1,column:1,name:'Thing',targetId:'library-thing',readOnly:true}],truncated:false};
 if(method==='editorNavigation.implementation')return{targets:[{path:'impl.rs',line:1,column:1,name:'Thing'}],truncated:false};
 if(method==='editorNavigation.readTarget')return{path:'archive://crate/thing.rs',content:'pub struct Thing;\\n',readOnly:true};
 if(method==='editorNavigation.documentSymbols')return{symbols:[],truncated:false}; if(method==='editorNavigation.cancel'||method==='editorNavigation.release')return{accepted:true}; throw Error('unexpected '+method)}};
function App(){const[settings,setSettings]=useState(false),[epoch,setEpoch]=useState(0);window.qa.showSettings=()=>setSettings(true);window.qa.remount=()=>setEpoch(value=>value+1);return <I18nProvider locale='en'><main className='fixture'><button className='btn' onClick={()=>setSettings(true)}>Open language services</button><section className='workspace'><FileWorkspace key={epoch} projectId='p' worktreePath='D:/fixture' rootPath='D:/fixture' initialPath='source.rs' initialView='file' editorId='qa-zero-config'/></section>{settings&&<EditorNavigationSettings zh={false} projectId='p' worktreePath='D:/fixture' onClose={()=>setSettings(false)} onChanged={()=>{}}/>}</main></I18nProvider>}createRoot(document.getElementById('root')).render(<App/>);
`;
let app, release, page;
const report = { passed: false, checks: [], screenshots: [], errors: [] };
try {
  await mkdir(out, { recursive: true });
  await build({ stdin: { contents: entry, resolveDir: root, sourcefile: 'editor-navigation-zero-config-ui.tsx', loader: 'tsx' }, bundle: true, platform: 'browser', format: 'iife', jsx: 'automatic', outdir: scratch, entryNames: 'qa', loader: { '.css': 'css', '.woff': 'dataurl', '.woff2': 'dataurl', '.ttf': 'dataurl' }, logLevel: 'error' });
  await writeFile(join(scratch, 'index.html'), '<!doctype html><html data-theme="light"><meta charset="utf-8"><link rel="stylesheet" href="qa.css"><style>html,body,#root,.fixture{height:100%;margin:0;background:var(--bg);color:var(--text)}.fixture>button{margin:16px}.workspace{height:calc(100% - 64px)}</style><div id="root"></div><script src="qa.js"></script></html>');
  await writeFile(join(scratch, 'main.cjs'), `const{app,BrowserWindow}=require('electron');app.whenReady().then(()=>new BrowserWindow({show:false,width:1280,height:900,webPreferences:{contextIsolation:true}}).loadFile(${JSON.stringify(join(scratch, 'index.html'))}));`);
  release = await acquireElectronQaLock();
  app = await electron.launch({ args: [join(scratch, 'main.cjs')], timeout: 60_000 }); page = await app.firstWindow({ timeout: 30_000 }); page.setDefaultTimeout(12_000);
  const errors=[]; page.on('pageerror', error => errors.push(error.message)); page.on('console', message => { if (message.type()==='error') errors.push(message.text()); });
  const editor = page.locator('.cm-content[contenteditable=true]'); await editor.waitFor();
  const calls = () => page.evaluate(() => window.qa.calls);
  const resize = async width => { await app.evaluate(({ BrowserWindow }, size) => BrowserWindow.getAllWindows()[0].setContentSize(size.width, size.height), { width, height: 900 }); await page.setViewportSize({ width, height: 900 }); };
  const shotSettings = async (theme, width) => { await resize(width); await page.evaluate(value => { document.documentElement.dataset.theme=value; }, theme); await page.locator('.editor-navigation-dialog').screenshot({ path: join(out, `settings-${theme}-${width}.png`), animations: 'disabled' }); report.screenshots.push(`settings-${theme}-${width}.png`); };

  // Grouped Settings, offline archive picker, actions and keyboard focus.
  await page.getByRole('button', { name: 'Open language services' }).click(); const settings=page.locator('.editor-navigation-dialog'); await settings.waitFor();
  for (const label of ['TypeScript / JavaScript', 'Python', 'Rust', 'Java', 'Custom tool locations']) await settings.getByText(label, { exact: true }).waitFor();
  // One line per language (Settings › Agents grammar): Install is the only visible button; the rest sits under ⋯.
  const more = name => settings.getByRole('button', { name: `More actions for ${name}`, exact: true }), pick = name => page.getByRole('menuitem', { name, exact: true }).click();
  await more('Rust').focus(); assert.equal(await page.evaluate(() => document.activeElement?.getAttribute('aria-label')), 'More actions for Rust', 'grouped settings actions have a visible keyboard focus target');
  await more('Rust').click(); await pick('Install from file…'); await page.waitForFunction(() => window.qa.calls.some(call => call.method==='editorNavigation.install' && call.params.archivePaths?.[0]==='D:/fixture/rust-analyzer.zip'));
  await more('Java').click(); await pick('Install from file…'); await page.waitForFunction(() => window.qa.calls.some(call => call.method==='editorNavigation.install' && call.params.archivePaths?.[2]==='D:/fixture/lombok.jar'));
  for (const [theme, width] of [['light',1280], ['light',1440], ['light',1920], ['dark',1280], ['dark',1440], ['dark',1920]]) await shotSettings(theme, width);
  await more('Rust').click(); await pick('Remove'); await page.waitForFunction(() => window.qa.calls.some(call => call.method==='editorNavigation.removeTool'));
  await settings.locator('.editor-navigation-tool-row').filter({has:page.getByText('Rust',{exact:true})}).getByRole('button',{name:'Install',exact:true}).waitFor();
  report.checks.push('Mac-style grouped language Settings include selected-archive install, Remove, and focusable controls');
  await page.keyboard.press('Escape'); await settings.waitFor({ state: 'detached' });

  // A server-unavailable preparation failure offers an inline Install CTA, progress/cancel, then retries the original F12 fence.
  await page.evaluate(() => { window.qa.reset(); window.qa.setMode('inline'); }); await editor.click(); await page.keyboard.press('F12'); const inline=page.getByRole('status'); await inline.getByText('Install Rust tools to continue.', { exact: true }).waitFor(); await inline.getByRole('button', { name: 'Install' }).click(); await inline.getByRole('button', { name: 'Cancel' }).waitFor(); await page.waitForFunction(() => window.qa.calls.some(call => call.method==='editorNavigation.install') && window.qa.calls.some(call => call.method==='editorNavigation.installStatus') && window.qa.calls.some(call => call.method==='editorNavigation.definition'));
  report.checks.push('inline missing-server Install shows progress/cancel and automatically retries its original F12 request');

  // Explicit Gradle consent retries the originating definition only after Allow.
  await page.evaluate(() => { window.qa.reset(); window.qa.setMode('gradle'); }); await editor.click(); await page.keyboard.press('F12');
  const gradle=page.getByRole('dialog'); await gradle.getByText('Import Gradle project?', { exact: true }).waitFor(); await gradle.getByRole('button', { name: 'Allow and import' }).click();
  await page.waitForFunction(() => window.qa.calls.some(call => call.method==='editorNavigation.setProjectPolicy' && call.params.gradle==='allow') && window.qa.calls.filter(call => call.method==='editorNavigation.definition').length===1);
  report.checks.push('Gradle consent is explicit and retries the original navigation');

  // Conventional type-definition shortcut opens the readonly library viewer.
  await page.evaluate(() => { window.qa.reset(); window.qa.setMode('normal'); }); await editor.click(); await page.keyboard.press('Control+Shift+F12');
  const library=page.locator('.navigation-library-viewer'); await library.waitFor(); await library.getByText('Read-only library file', { exact: true }).waitFor(); assert.match(await library.locator('.cm-content').textContent(), /pub struct Thing/);
  assert.equal(await page.evaluate(() => window.qa.calls.some(call => call.method==='filesystem.write')), false, 'library viewer has no write path'); await library.getByRole('button', { name: 'Back' }).click();
  // Context-menu Implementation remains available; Ctrl+Alt+B is intentionally not claimed because it is the workbench toggle.
  await editor.click({ button: 'right' }); await page.getByRole('menuitem', { name: /Go to implementation/ }).click(); await page.waitForFunction(() => window.qa.calls.some(call => call.method==='editorNavigation.implementation'));
  report.checks.push('Type definition shortcut and implementation menu use distinct semantic requests; library content is read-only');

  // A confirmed DSE mismatch exposes only the executable path and offers copy.
  await page.evaluate(() => { window.qa.reset(); window.qa.setMode('blocked'); }); await editor.click(); await page.keyboard.press('F12'); const status=page.getByRole('status'); await status.getByText(/file-protection software may need to allow/i).waitFor(); await status.getByRole('button', { name: 'Copy path' }).click();
  assert.deepEqual(await page.evaluate(() => window.qa.copies), ['D:/Tools/rust-analyzer.exe']); assert.ok((await calls()).some(call => call.method==='editorNavigation.checkReadability'), 'readability probe is requested');
  report.checks.push('confirmed readability block shows a copyable executable path without a false-positive fallback');
  assert.deepEqual(errors, [], 'fixture has no page or console errors'); report.passed=true; console.log('editor navigation zero-config UI: PASS');
} catch (error) {
  report.errors.push(error instanceof Error ? error.stack ?? error.message : String(error)); if (page) { await page.screenshot({ path: join(out, 'failure.png') }).catch(() => {}); await writeFile(join(out, 'failure.json'), JSON.stringify(await page.evaluate(() => ({ calls:window.qa?.calls, body:document.body.innerText })).catch(String), null, 2)); } process.exitCode=1;
} finally { if (app) { await app.evaluate(({ app }) => app.exit(0)).catch(() => {}); await app.close().catch(() => {}); } await release?.(); await writeFile(join(out, 'report.json'), JSON.stringify(report, null, 2)); await rm(scratch, { recursive:true, force:true }); }

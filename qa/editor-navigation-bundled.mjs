// Isolated real-service proof for bundled TS/Python. Run after the runtime build.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { existsSync } from 'node:fs';
import { cp, mkdir, mkdtemp, readFile, rename, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { connectPeer } from './pipe-client.mjs';

const root = resolve(import.meta.dirname, '..');
const runtime = resolve(process.env.THREADTERM_V3_RUNTIME_BIN ?? join(root, 'runtime/target-qa/debug/threadterm-v3-runtime.exe'));
const electronSource = resolve(process.env.THREADTERM_QA_ELECTRON ?? join(root, 'node_modules/electron/dist/electron.exe'));
const resourceLayout = process.env.THREADTERM_QA_BUNDLED_RESOURCE_LAYOUT === '1';
const selfProject = process.env.THREADTERM_QA_BUNDLED_SELF_PROJECT === '1';
const scratch = await mkdtemp(join(tmpdir(), 'tt-nav-bundled-'));
const data = join(scratch, 'data'), home = join(scratch, 'home');
let project = join(scratch, 'project');
let electron = electronSource, languageToolsRoot = join(root, 'node_modules');
const pipe = `\\\\.\\pipe\\tt-nav-bundled-${randomUUID()}`;
const resultPath = join(root, 'qa/results/editor-navigation-bundled.json');
const report = { passed: false, runtime, electron: electronSource, resourceLayout: resourceLayout ? 'simulated-resources' : 'development-node_modules', languageToolsRoot, checks: [], errors: [] };
let daemon, peer;
const pause = ms => new Promise(done => setTimeout(done, ms));
const answer = reply => reply?.result ?? reply;
async function until(fn, label, timeout = 45_000) {
  const deadline = Date.now() + timeout; let last;
  while (Date.now() < deadline) { const value = await fn(); if (value) return value; last = value; await pause(100); }
  throw Error(`${label} timed out${last ? `: ${last}` : ''}`);
}
function children() {
  if (!daemon?.pid || process.platform !== 'win32') return [];
  const rows = JSON.parse(execFileSync('powershell.exe', ['-NoProfile', '-Command', 'Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name,ExecutablePath,CommandLine | ConvertTo-Json -Compress'], { encoding: 'utf8', windowsHide: true }));
  const all = Array.isArray(rows) ? rows : [rows], ids = new Set([daemon.pid]), result = [];
  for (let changed = true; changed;) { changed = false; for (const row of all) if (ids.has(row.ParentProcessId) && !ids.has(row.ProcessId)) { ids.add(row.ProcessId); result.push(row); changed = true; } }
  return result;
}
async function start() {
  const systemRoot = process.env.SystemRoot ?? 'C:\\Windows';
  daemon = spawn(runtime, [], { windowsHide: true, stdio: 'ignore', env: {
    ...process.env, THREADTERM_QA_INHERITED_ENVIRONMENT: '1', JAVA_HOME: undefined, CARGO_HOME: undefined, RUSTUP_HOME: undefined, VIRTUAL_ENV: undefined, PYTHONPATH: undefined, PATH: [dirname(electron), join(systemRoot, 'System32')].join(';'), HOME: home, USERPROFILE: home, LOCALAPPDATA: join(home, 'AppData', 'Local'),
    THREADTERM_V3_DATA: data, THREADTERM_V3_USER_DATA: join(scratch, 'profile'), THREADTERM_V3_PIPE: pipe,
    THREADTERM_DESKTOP_EXECUTABLE: electron, THREADTERM_LANGUAGE_TOOLS_ROOT: languageToolsRoot,
  }});
  peer = await until(async () => { try { const value = await connectPeer(`${pipe}-control`); await value.auth((await readFile(join(data, 'runtime.credential'), 'utf8')).trim()); return value; } catch { return undefined; } }, 'isolated runtime pipe');
}
async function navigate(language, source, target, line, column) {
  const prepared = answer(await peer.request('editorNavigation.prepare', { projectId: report.projectId, bufferGroup: `bundled-${language}`, language }));
  await until(async () => { const status = answer(await peer.request('editorNavigation.status', { contextId: prepared.contextId })); if (status.state === 'failed') throw Error(status.message ?? `${language} preparation failed`); return status.state === 'ready'; }, `${language} preparation`);
  await peer.request('editorNavigation.sync', { contextId: prepared.contextId, documents: [{ path: source, content: await readFile(join(project, source), 'utf8'), version: 0 }] });
  const found = answer(await peer.request('editorNavigation.definition', { contextId: prepared.contextId, path: source, version: 0, line, column, requestId: `${language}-${randomUUID()}` }));
  assert.ok(found.targets.some(item => item.path.endsWith(target)), `${language} resolves a cross-file target`);
  return prepared.contextId;
}
try {
  if (!existsSync(runtime)) throw Error(`Missing runtime binary: ${runtime}`);
  if (!existsSync(electronSource)) throw Error(`Missing Electron executable: ${electronSource}`);
  assert.ok(!selfProject || resourceLayout, 'self-project mode requires the isolated resource layout');
  if (resourceLayout) {
    const appRoot = join(scratch, 'ThreadTerm');
    // Mirror electron-builder's `extraResources` destination without invoking
    // packaging: the copied executable is deliberately renamed to its product name.
    await cp(dirname(electronSource), appRoot, { recursive: true });
    await rename(join(appRoot, 'electron.exe'), join(appRoot, 'ThreadTerm.exe'));
    languageToolsRoot = join(appRoot, 'resources', 'language-tools', 'node_modules');
    for (const name of ['typescript-language-server', 'typescript', 'pyright']) await cp(join(root, 'node_modules', name), join(languageToolsRoot, name), { recursive: true });
    if (selfProject) { project = appRoot; report.selfProject = true; report.projectRoot = project; }
    electron = join(appRoot, 'ThreadTerm.exe'); report.electron = electron; report.languageToolsRoot = languageToolsRoot;
  }
  await mkdir(join(project, 'src'), { recursive: true });
  await writeFile(join(project, 'tsconfig.json'), '{"compilerOptions":{"module":"ESNext","target":"ES2022"},"include":["src/**/*.ts"]}');
  await writeFile(join(project, 'src/target.ts'), 'export const target = 7;\n');
  await writeFile(join(project, 'src/source.ts'), "import { target } from './target';\nexport const source = target;\nexport const items: Array<number> = [];\n");
  await writeFile(join(project, 'target.py'), 'value = 7\n'); await writeFile(join(project, 'source.py'), 'from target import value\nanswer = value\n');
  await start();
  const added = answer(await peer.request('project.add', { path: project, name: 'Bundled navigation QA', operationId: randomUUID() })); report.projectId = added.id;
  assert.equal(children().filter(child => resolve(child.ExecutablePath ?? '') === electron).length, 0, 'no bundled server before semantic action');
  report.checks.push('zero bundled language-server processes before semantic action');
  const typescriptContext = await navigate('typescript', 'src/source.ts', 'target.ts', 1, 10);
  const tsChildren = children().filter(child => resolve(child.ExecutablePath ?? '') === electron);
  assert.ok(tsChildren.length > 0, 'TypeScript navigation service is the Electron/ThreadTerm executable');
  if (resourceLayout) assert.ok(tsChildren.every(child => child.Name?.toLowerCase() === 'threadterm.exe'), 'resource-layout TypeScript children use the exact ThreadTerm.exe identity');
  report.typescriptChildren = tsChildren.map(({ ProcessId, Name, ExecutablePath, CommandLine }) => ({ ProcessId, Name, ExecutablePath, CommandLine }));
  const standardLibrary = answer(await peer.request('editorNavigation.definition', { contextId: typescriptContext, path: 'src/source.ts', version: 0, line: 3, column: 21, requestId: `ts-library-${randomUUID()}` }));
  const libraryTarget = standardLibrary.targets.find(target => target.targetId && target.readOnly);
  assert.ok(libraryTarget, `bundled TypeScript library has a read-only grant: ${JSON.stringify(standardLibrary)}`);
  const libraryContent = answer(await peer.request('editorNavigation.readTarget', { contextId: typescriptContext, targetId: libraryTarget.targetId }));
  assert.match(libraryContent.content, /interface Array/);
  report.checks.push('bundled TypeScript standard library opens through a read-only result grant');
  const pythonContext = await navigate('python', 'source.py', 'target.py', 1, 6);
  const pyChildren = children().filter(child => resolve(child.ExecutablePath ?? '') === electron);
  assert.ok(pyChildren.length > 0, 'Python navigation service is the Electron/ThreadTerm executable');
  if (resourceLayout) assert.ok(pyChildren.every(child => child.Name?.toLowerCase() === 'threadterm.exe'), 'resource-layout Python children use the exact ThreadTerm.exe identity');
  report.pythonChildren = pyChildren.map(({ ProcessId, Name, ExecutablePath, CommandLine }) => ({ ProcessId, Name, ExecutablePath, CommandLine }));
  await peer.request('editorNavigation.release', { contextId: typescriptContext });
  await peer.request('editorNavigation.release', { contextId: pythonContext });
  await until(() => children().filter(child => resolve(child.ExecutablePath ?? '') === electron).length === 0, 'released bundled server cleanup', 15_000);
  report.checks.push('isolated-path TS and Python cross-file definitions pass'); report.checks.push('successful LSP responses prove Electron child operates in Node mode'); if (resourceLayout) report.checks.push('simulated resources/language-tools launches exact ThreadTerm.exe children'); report.checks.push('release cleans the Electron language-server child process'); report.passed = true;
} catch (error) { report.errors.push(error instanceof Error ? error.stack ?? error.message : String(error)); throw error; }
finally {
  if (peer) { await peer.request('runtime.shutdown', { operationId: randomUUID() }).catch(() => {}); peer.close(); }
  if (daemon?.exitCode === null) daemon.kill(); await mkdir(dirname(resultPath), { recursive: true }); await writeFile(resultPath, JSON.stringify(report, null, 2)); await rm(scratch, { recursive: true, force: true }).catch(() => {}); console.log(JSON.stringify(report, null, 2));
}

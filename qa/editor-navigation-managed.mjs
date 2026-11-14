// Real managed-navigation provisioning probe. Run only after the runtime has
// been rebuilt with managed/provisioning integration:
//   node qa/editor-navigation-managed.mjs
// It never invokes a global rustup or writes the real LocalAppData store.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { createServer } from 'node:http';
import { existsSync } from 'node:fs';
import { cp, mkdtemp, mkdir, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { connectPeer } from './pipe-client.mjs';

const delay = ms => new Promise(done => setTimeout(done, ms));
const runtime = resolve(process.env.THREADTERM_QA_RUNTIME_EXE ?? 'runtime/target-qa/debug/threadterm-v3-runtime.exe');
const archiveDir = resolve(process.env.THREADTERM_MANAGED_ARCHIVES_DIR ?? 'qa/results/language-tools');
const names = {
  rust: 'rust-analyzer-x86_64-pc-windows-msvc.zip',
  jre: 'OpenJDK21U-jdk_x64_windows_hotspot_21.0.13_9.zip',
  jdtls: 'jdt-language-server-1.58.0-202604151538.tar.gz',
  lombok: 'lombok-1.18.48.jar',
};
const scratch = await mkdtemp(join(tmpdir(), 'threadterm-managed-navigation-'));
const data = join(scratch, 'data'), userData = join(scratch, 'user-data'), localAppData = join(scratch, 'local-app-data');
const project = join(scratch, 'project');
const realUserProfile = process.env.USERPROFILE;
const cargoHome = process.env.CARGO_HOME ?? (realUserProfile && join(realUserProfile, '.cargo'));
const rustupHome = process.env.RUSTUP_HOME ?? (realUserProfile && join(realUserProfile, '.rustup'));
assert.ok(cargoHome && rustupHome, 'Rust workspace QA needs the existing read-only Cargo and Rustup toolchain caches');
const pipe = `\\\\.\\pipe\\threadterm-managed-${randomUUID()}`;
const reportPath = resolve('qa/results/managed-navigation.json');
const retainedTools = resolve('qa/results/managed-tools');
const navigationToolsPath = resolve('qa/results/navigation-tools.json');
const report = { passed: false, runtime, archiveDir, checks: [], failures: [], cleanup: [], rustToolchainPrerequisite: { cargoHome, rustupHome, note: 'The standalone managed rust-analyzer does not bundle cargo or rustc; this probe reads the existing toolchain cache and does not install or update it.' } };
let daemon, peer, server, serverBase;
let corruptRustOnce = true, slowRust = false;
const servedArchives = new Set();

function value(reply) { return reply?.result ?? reply; }
function check(name, detail = {}) { report.checks.push({ name, ...detail }); console.log(`PASS ${name}`); }
async function until(action, label, timeout = 120_000) {
  const deadline = Date.now() + timeout; let last;
  while (Date.now() < deadline) {
    try { const result = await action(); if (result) return result; last = result; } catch (error) { last = error; }
    await delay(100);
  }
  throw Error(`${label} timed out${last ? `: ${String(last)}` : ''}`);
}
async function archive(name) {
  const path = join(archiveDir, name);
  assert.ok(existsSync(path), `missing pinned managed archive ${path}; download it to qa/results/language-tools before running this probe`);
  return readFile(path);
}
async function startServer() {
  const archives = Object.fromEntries(await Promise.all(Object.values(names).map(async name => [name, await archive(name)])));
  server = createServer(async (request, response) => {
    const name = decodeURIComponent(new URL(request.url, 'http://127.0.0.1').pathname.slice(1));
    const source = archives[name];
    if (!source) { response.writeHead(404).end(); return; }
    servedArchives.add(name);
    const body = name === names.rust && corruptRustOnce ? Buffer.concat([source, Buffer.from('corrupt')]) : source;
    if (name === names.rust && corruptRustOnce) corruptRustOnce = false;
    response.writeHead(200, { 'content-length': body.length, 'content-type': 'application/octet-stream' });
    if (!slowRust || name !== names.rust) { response.end(body); return; }
    for (let offset = 0; offset < body.length; offset += 1024) {
      response.write(body.subarray(offset, offset + 1024));
      await delay(25);
      if (response.destroyed) return;
    }
    response.end();
  });
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  serverBase = `http://127.0.0.1:${server.address().port}/`;
}
async function startRuntime() {
  assert.ok(existsSync(runtime), `runtime binary missing: ${runtime}`);
  await Promise.all([mkdir(data, { recursive: true }), mkdir(userData, { recursive: true }), mkdir(localAppData, { recursive: true })]);
  daemon = spawn(runtime, [], {
    windowsHide: true,
    stdio: ['ignore', 'ignore', 'pipe'],
    env: {
      ...process.env, THREADTERM_QA_INHERITED_ENVIRONMENT: '1',
      THREADTERM_V3_DATA: data,
      THREADTERM_V3_USER_DATA: userData,
      THREADTERM_V3_PIPE: pipe,
      THREADTERM_QA_LANGUAGE_TOOLS_URL: serverBase,
      LOCALAPPDATA: localAppData,
      USERPROFILE: join(scratch, 'isolated-home'),
      HOME: join(scratch, 'isolated-home'),
      // USERPROFILE stays isolated, preventing trusted_rustup_command from
      // finding the user's installer. Rust analysis still needs a read-only
      // cargo/rustc toolchain to inspect the workspace fixture.
      CARGO_HOME: cargoHome,
      RUSTUP_HOME: rustupHome,
    },
  });
  let stderr = '';
  daemon.stderr.on('data', chunk => { stderr = `${stderr}${chunk}`.slice(-16_384); report.runtimeStderr=stderr; });
  peer = await until(async () => {
    try {
      const candidate = await connectPeer(`${pipe}-control`);
      await candidate.auth((await readFile(join(data, 'runtime.credential'), 'utf8')).trim());
      return candidate;
    } catch (error) {
      if (daemon.exitCode !== null) throw Error(`runtime exited ${daemon.exitCode}: ${stderr}`);
      return undefined;
    }
  }, 'managed runtime');
}
async function status(tool) { const current=value(await peer.request('editorNavigation.installStatus', { tool })); report.lastStatuses??={};report.lastStatuses[tool]=current;return current; }
async function waitStatus(tool, states) {
  const deadline = Date.now() + Number(process.env.THREADTERM_MANAGED_STATUS_TIMEOUT ?? 90_000);
  while (Date.now() < deadline) {
    const current = await status(tool);
    if (states.includes(current.state)) return current;
    if (current.state === 'failed' || current.error) throw Error(`${tool} installation failed: ${JSON.stringify(current)}`);
    await delay(100);
  }
  throw Error(`${tool} status ${states.join('/')} timed out: ${JSON.stringify(report.lastStatuses?.[tool])}`);
}
async function storeStaging() {
  const root = join(localAppData, 'ThreadTermV3', 'language-tools');
  if (!existsSync(root)) return [];
  return (await readdir(root)).filter(name => name.startsWith('.install-'));
}

async function retainVerifiedTools() {
  const installedTools = join(localAppData, 'ThreadTermV3', 'language-tools');
  assert.ok(existsSync(installedTools), 'managed language-tools store exists before retention');
  const tools = {
    rust: { server: { path: join(retainedTools, 'rust-analyzer', '2026-11-02', 'rust-analyzer.exe') } },
    java: {
      javaExecutable: { path: join(retainedTools, 'temurin-java', '21.0.13+9', 'bin', 'java.exe') },
      jdtlsDirectory: { path: join(retainedTools, 'jdtls', '1.58.0') },
    },
  };
  await mkdir(dirname(retainedTools), { recursive: true });
  await rm(retainedTools, { recursive: true, force: true });
  await cp(installedTools, retainedTools, { recursive: true, force: true });
  for (const path of [tools.rust.server.path, tools.java.javaExecutable.path, tools.java.jdtlsDirectory.path]) {
    assert.ok(existsSync(path), `retained verified tool exists: ${path}`);
  }
  await mkdir(dirname(navigationToolsPath), { recursive: true });
  await writeFile(navigationToolsPath, JSON.stringify({ tools }, null, 2));
  report.retainedTools = { directory: retainedTools, manifest: navigationToolsPath, tools };
  check('verified managed tools retained for semantic probe', report.retainedTools);
}
async function install(tool) { return value(await peer.request('editorNavigation.install', { tool })); }
async function remove(tool) {
  value(await peer.request('editorNavigation.removeTool', { tool }));
  return waitStatus(tool, ['idle', 'failed']);
}
async function writeFixture(path, content) { await mkdir(dirname(path), { recursive: true }); await writeFile(path, content); }
async function navigationFixture() {
  const rust = join(project, 'rust-workspace');
  const java = join(project, 'java-plain');
  await Promise.all([
    writeFixture(join(rust, 'Cargo.toml'), '[workspace]\nmembers=["app","library"]\nresolver="2"\n'),
    writeFixture(join(rust, 'library', 'Cargo.toml'), '[package]\nname="library"\nversion="0.1.0"\nedition="2021"\n'),
    writeFixture(join(rust, 'library', 'src', 'lib.rs'), 'pub fn cross_crate() -> i32 { 7 }\n'),
    writeFixture(join(rust, 'app', 'Cargo.toml'), '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nlibrary={path="../library"}\n'),
    writeFixture(join(rust, 'app', 'src', 'main.rs'), 'fn main() { let _ = library::cross_crate(); }\n'),
    writeFixture(join(java, 'src', 'demo', 'Target.java'), 'package demo; public class Target { static int crossClass(){ return 7; } }\n'),
    writeFixture(join(java, 'src', 'demo', 'App.java'), 'package demo; public class App { int value = Target.crossClass(); }\n'),
  ]);
  return { rust, java };
}
async function definition(root, language, source, needle) {
  const added = value(await peer.request('project.add', { path: root, name: `Managed ${language}`, operationId: randomUUID() }));
  const prepared = value(await peer.request('editorNavigation.prepare', { projectId: added.id, bufferGroup: `managed-${language}`, language }));
  const contextId = prepared.contextId;
  const ready = await until(async () => { const current = value(await peer.request('editorNavigation.status', { contextId })); return current.state === 'ready' ? current : current.state === 'failed' ? current : undefined; }, `${language} server ready`, language === 'java' ? 130_000 : 70_000);
  assert.equal(ready.state, 'ready', ready.message ?? `${language} failed`);
  const content = await readFile(join(root, source), 'utf8');
  await peer.request('editorNavigation.sync', { contextId, documents: [{ path: source, content, version: 1 }] });
  const offset = content.indexOf(needle); assert.ok(offset >= 0, `${language} fixture needle`);
  const line = content.slice(0, offset).split('\n').length, column = offset - content.lastIndexOf('\n', offset - 1);
  const result = value(await peer.request('editorNavigation.definition', { contextId, path: source, version: 1, line, column, requestId: `managed-${language}-definition` }));
  assert.ok(result.targets?.length, `${language} cross-file definition returned no target: ${JSON.stringify(result)}`);
  await peer.request('editorNavigation.release', { contextId });
  return result;
}

try {
  await startServer();
  await startRuntime();
  const rejected = await waitStatus('rust', ['idle']);
  assert.equal(rejected.state, 'idle');
  await install('rust');
  const failed = await waitStatus('rust', ['failed']);
  assert.match(failed.message ?? '', /SHA-256|hash|match/i);
  assert.deepEqual(await storeStaging(), [], 'failed download removes private staging');
  check('hash mismatch rejected and staging cleaned');

  await install('rust');
  const repaired = await waitStatus('rust', ['ready']);
  const rustAnalyzer = join(localAppData, 'ThreadTermV3', 'language-tools', 'rust-analyzer', '2026-11-02', 'rust-analyzer.exe');
  assert.ok(existsSync(rustAnalyzer), 'repaired rust-analyzer installed from pinned archive');
  check('repair installs pinned rust-analyzer', { path: rustAnalyzer, sha256: createHash('sha256').update(await readFile(join(archiveDir, names.rust))).digest('hex'), status: repaired });

  await install('java');
  const javaReady = await waitStatus('java', ['ready']);
  const javaExecutable = join(localAppData, 'ThreadTermV3', 'language-tools', 'temurin-java', '21.0.13+9', 'bin', 'java.exe');
  const jdtlsRoot = join(localAppData, 'ThreadTermV3', 'language-tools', 'jdtls', '1.58.0');
  const lombok = join(localAppData, 'ThreadTermV3', 'language-tools', 'lombok', '1.18.48', 'lombok.jar');
  assert.ok(existsSync(javaExecutable), 'private Java runtime installed');
  assert.ok(existsSync(join(javaExecutable, '..', 'javac.exe')), 'private compiler available for Gradle import');
  assert.ok(existsSync(jdtlsRoot), 'private JDT LS installed');
  assert.ok(existsSync(lombok), 'private Lombok installed');
  assert.deepEqual(
    new Set([names.jre, names.jdtls, names.lombok]),
    new Set([names.jre, names.jdtls, names.lombok].filter(name => servedArchives.has(name))),
    'Java download requests all three pinned artifacts by filename without relying on request order',
  );
  check('pinned Java tools installed', { javaExecutable, jdtlsRoot, lombok, status: javaReady });

  await remove('rust');
  slowRust = true;
  await install('rust');
  await waitStatus('rust', ['downloading']);
  const cancelled = value(await peer.request('editorNavigation.cancelInstall', { tool: 'rust' }));
  assert.equal(cancelled.state, 'cancelled');
  await waitStatus('rust', ['cancelled']);
  assert.deepEqual(await storeStaging(), [], 'cancelled download removes private staging');
  slowRust = false;
  check('slow download cancellation cleans staging');

  await install('rust');
  await waitStatus('rust', ['ready']);
  assert.ok(existsSync(rustAnalyzer), 'rust repair after cancellation restores the pinned tool');
  check('repair after cancellation restores rust-analyzer');

  const fixtures = await navigationFixture();
  const rustDefinition = await definition(fixtures.rust, 'rust', 'app/src/main.rs', 'cross_crate');
  const javaDefinition = await definition(fixtures.java, 'java', 'src/demo/App.java', 'crossClass');
  check('managed Rust workspace and plain Java cross-file definitions', { rustDefinition, javaDefinition });
  await retainVerifiedTools();
  report.passed = true;
} catch (error) {
  report.failures.push({ error: error.stack ?? String(error) });
  console.error(error);
  process.exitCode = 1;
} finally {
  report.servedArchives=[...servedArchives];
  report.stagingLeft=await storeStaging().catch(error=>[String(error)]);
  if (peer && !peer.closed) {
    try { await peer.request('runtime.shutdown', { operationId: randomUUID() }, 10_000); report.cleanup.push('runtime shutdown acknowledged'); }
    catch (error) { report.cleanup.push(`runtime shutdown failed: ${String(error)}`); }
  }
  for (let i = 0; daemon?.exitCode === null && i < 100; i += 1) await delay(100);
  if (daemon?.exitCode === null) { daemon.kill(); report.cleanup.push(`runtime PID ${daemon.pid} terminated after shutdown deadline`); }
  peer?.close();
  server?.closeAllConnections();
  await new Promise(resolve => server?.close(resolve));
  report.finishedAt = new Date().toISOString();
  await mkdir(dirname(reportPath), { recursive: true });
  await writeFile(reportPath, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report, null, 2));
  await rm(scratch, { recursive: true, force: true });
}

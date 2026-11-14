// Opt-in real-server semantic navigation matrix. It never installs tools or
// executes project launchers. Run only after reserving the Rust/Electron slot:
// THREADTERM_V3_RUNTIME_BIN=... THREADTERM_NAVIGATION_TOOLS=... node qa/editor-navigation-semantic.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { connectPeer } from './pipe-client.mjs';

const root = resolve(import.meta.dirname, '..');
const runtime = resolve(process.env.THREADTERM_V3_RUNTIME_BIN ?? join(root, 'runtime/target-qa/debug/threadterm-v3-runtime.exe'));
const electron = resolve(process.env.THREADTERM_QA_ELECTRON ?? join(root, 'node_modules/electron/dist/electron.exe'));
const manifestPath = resolve(process.env.THREADTERM_NAVIGATION_TOOLS ?? join(root, 'qa/results/navigation-tools.json'));
const scratch = await mkdtemp(join(tmpdir(), 'tt-nav-semantic-'));
const data = join(scratch, 'data'), project = join(scratch, 'project'), home = join(scratch, 'home');
const pipe = `\\\\.\\pipe\\tt-nav-semantic-${randomUUID()}`;
const reportPath = join(root, 'qa/results/editor-navigation-semantic.json');
const report = { passed: false, runtime, manifestPath, checks: [], skipped: [], errors: [], limitations: ['This isolated fixture proves native-server disk readability, not DSE behavior on a protected endpoint.'] };
let daemon, peer;
const sleep = ms => new Promise(resolvePromise => setTimeout(resolvePromise, ms));
const value = reply => reply?.result ?? reply;
const coordinate = (text, needle) => { const at = text.indexOf(needle); assert.ok(at >= 0, `fixture text has ${needle}`); return { line: text.slice(0, at).split('\n').length, column: at - text.lastIndexOf('\n', at - 1) }; };
async function until(fn, label, timeout = 90_000) { const end = Date.now() + timeout; let last; while (Date.now() < end) { try { const result = await fn(); if (result) return result; last = result; } catch (error) { last = error; } await sleep(100); } throw Error(`${label} timed out${last ? `: ${last}` : ''}`); }
async function fixture(relative, content) { const path = join(project, relative); await mkdir(dirname(path), { recursive: true }); await writeFile(path, content); }
async function tools() {
  if (!manifestPath || !existsSync(manifestPath)) return {};
  const raw = JSON.parse(await readFile(manifestPath, 'utf8')), source = raw.tools ?? raw;
  const path = item => typeof item === 'string' ? item : item?.path;
  return { rust: path(source.rust?.server ?? source.rust), java: path(source.java?.javaExecutable ?? source.java), jdtls: path(source.java?.jdtlsDirectory ?? source.jdtls) };
}
async function start() {
  const systemRoot = process.env.SystemRoot ?? 'C:\\Windows';
  const cargoHome = process.env.THREADTERM_QA_CARGO_HOME ?? process.env.CARGO_HOME ?? join(process.env.USERPROFILE, '.cargo');
  daemon = spawn(runtime, [], { windowsHide: true, stdio: 'ignore', env: {
    ...process.env, THREADTERM_QA_INHERITED_ENVIRONMENT: '1', PATH: [dirname(electron), join(cargoHome, 'bin'), join(systemRoot, 'System32')].join(';'), HOME: home, USERPROFILE: home, LOCALAPPDATA: join(home, 'AppData', 'Local'),
    // The fixture profile is isolated, but rust-analyzer needs the already
    // provisioned, read-only Rust toolchain/cache to resolve workspace/std.
    CARGO_HOME: cargoHome,
    RUSTUP_HOME: process.env.THREADTERM_QA_RUSTUP_HOME ?? process.env.RUSTUP_HOME ?? join(process.env.USERPROFILE, '.rustup'),
    THREADTERM_V3_DATA: data, THREADTERM_V3_USER_DATA: join(scratch, 'profile'), THREADTERM_V3_PIPE: pipe,
    THREADTERM_DESKTOP_EXECUTABLE: electron, THREADTERM_LANGUAGE_TOOLS_ROOT: join(root, 'node_modules'),
  }});
  peer = await until(async () => { try { const candidate = await connectPeer(`${pipe}-control`); await candidate.auth((await readFile(join(data, 'runtime.credential'), 'utf8')).trim()); return candidate; } catch { return undefined; } }, 'runtime pipe');
}
async function addProject(path, name) { return value(await peer.request('project.add', { path, name, operationId: randomUUID() })); }
async function semantic({ projectId, id, language, source, token, checks, readability, timeout = 90_000 }) {
  const prepared = value(await peer.request('editorNavigation.prepare', { projectId, bufferGroup: `semantic-${id}`, language }));
  await until(async () => { const status = value(await peer.request('editorNavigation.status', { contextId: prepared.contextId })); if (status.state === 'failed') throw Error(status.message ?? `${id} preparation failed`); return status.state === 'ready'; }, `${id} ready`, timeout);
  if (readability) {
    const unopened = await readFile(join(project, readability.path), 'utf8');
    const normal = value(await peer.request('editorNavigation.checkReadability', { contextId: prepared.contextId, path: readability.path, content: unopened }));
    if (normal.state === 'inconclusive' && !readability.required) {
      report.skipped.push({ id, reason: 'rust-analyzer unreadable-file probe is inconclusive on this host' });
    } else {
      assert.equal(normal.state, 'readable', `${id} normal unopened file must be readable: ${JSON.stringify(normal)}`);
      assert.equal(normal.executable, readability.executable, `${id} readable result identifies the selected native executable`);
      const altered = value(await peer.request('editorNavigation.checkReadability', { contextId: prepared.contextId, path: readability.path, content: `${unopened}\n${readability.comment}` }));
      assert.equal(altered.state, 'blocked', `${id} changed supplied text must expose a native-reader mismatch`);
      assert.equal(altered.executable, readability.executable, `${id} block identifies the exact selected executable`);
      report.checks.push({ id, readability: { normal, altered } });
    }
  }
  const content = await readFile(join(project, source), 'utf8');
  await peer.request('editorNavigation.sync', { contextId: prepared.contextId, documents: [{ path: source, content, version: 1 }] });
  for (const check of checks) {
    const at = coordinate(content, check.token ?? token);
    const reply = value(await peer.request(`editorNavigation.${check.method}`, { contextId: prepared.contextId, path: source, version: 1, ...at, requestId: `${id}-${check.method}-${randomUUID()}` }));
    assert.ok(reply.targets.some(check.expect), `${id} ${check.method}: ${JSON.stringify(reply)}`);
    const library = reply.targets.find(target => target.targetId);
    if (check.library && library) {
      const read = value(await peer.request('editorNavigation.readTarget', { contextId: prepared.contextId, targetId: library.targetId }));
      assert.equal(read.readOnly, true, `${id} library target is read-only`); assert.ok(typeof read.content === 'string' && read.content.length > 0, `${id} library content is readable`);
      report.checks.push({ id, method: check.method, library: { path: read.path, bytes: read.content.length, readOnly: read.readOnly } });
    } else if (check.library) report.skipped.push({ id, reason: 'server did not return an accessible library target on this host' });
    else report.checks.push({ id, method: check.method, targets: reply.targets.length });
  }
  await peer.request('editorNavigation.release', { contextId: prepared.contextId });
}
async function writeFixtures() {
  await fixture('tsconfig.json', '{"compilerOptions":{"baseUrl":".","paths":{"@app/*":["src/*"]},"target":"ES2022","moduleResolution":"node"}}');
  await fixture('src/models.ts', 'export interface Animal { speak(): string }\nexport class Dog implements Animal { speak(){ return "woof" } }\n');
  await fixture('node_modules/fixture-types/index.d.ts', 'export interface ExternalThing { external: string }\n');
  await fixture('src/app.ts', 'import { Animal, Dog } from "@app/models";\nimport { ExternalThing } from "fixture-types";\nconst pet: Animal = new Dog();\nconst external: ExternalThing = { external: "value" };\npet.speak();\n');
  await fixture('src/js-target.js', 'export function jsTarget(){ return 7; }\n'); await fixture('src/js-app.js', 'import { jsTarget } from "./js-target.js";\nexport const jsValue = jsTarget();\n');
  await fixture('.venv/Lib/site-packages/fixturepkg/__init__.py', 'class PackageThing:\n    def value(self) -> int:\n        return 7\n');
  await fixture('python_app.py', 'from fixturepkg import PackageThing\nthing = PackageThing()\nanswer = thing.value()\n');
  await fixture('Cargo.toml', '[workspace]\nmembers=["app","shared"]\nresolver="2"\n');
  await fixture('shared/Cargo.toml', '[package]\nname="shared"\nversion="0.1.0"\nedition="2021"\n'); await fixture('shared/src/lib.rs', 'pub fn shared_value() -> u32 { 7 }\n');
  await fixture('app/Cargo.toml', '[package]\nname="app"\nversion="0.1.0"\nedition="2021"\n[dependencies]\nshared={path="../shared"}\n'); await fixture('app/src/main.rs', 'fn main(){ let _ = shared::shared_value(); let _: Option<u32> = Some(7); }\n');
  await fixture('.project', '<?xml version="1.0"?><projectDescription><name>semantic</name><buildSpec><buildCommand><name>org.eclipse.jdt.core.javabuilder</name><arguments/></buildCommand></buildSpec><natures><nature>org.eclipse.jdt.core.javanature</nature></natures></projectDescription>');
  await fixture('.classpath', '<?xml version="1.0"?><classpath><classpathentry kind="src" path="java-src"/><classpathentry kind="con" path="org.eclipse.jdt.launching.JRE_CONTAINER/org.eclipse.jdt.internal.debug.ui.launcher.StandardVMType/JavaSE-21"/><classpathentry kind="output" path="bin"/></classpath>');
  await fixture('java-src/demo/Animal.java', 'package demo; public interface Animal { String speak(); }\n'); await fixture('java-src/demo/Dog.java', 'package demo; public class Dog implements Animal { public String speak(){ return "woof"; } }\n'); await fixture('java-src/demo/App.java', 'package demo; import java.util.ArrayList; public class App { Animal pet = new Dog(); ArrayList<String> names = new ArrayList<>(); }\n');
}
async function policyFixtures() {
  const maven = join(scratch, 'maven'), gradle = join(scratch, 'gradle'); await mkdir(maven, { recursive: true }); await mkdir(gradle, { recursive: true }); await writeFile(join(maven, 'pom.xml'), '<project/>'); await writeFile(join(gradle, 'build.gradle'), 'plugins {}');
  const mavenProject = await addProject(maven, 'Maven policy'), gradleProject = await addProject(gradle, 'Gradle policy');
  const mavenPolicy = value(await peer.request('editorNavigation.projectPolicy', { projectId: mavenProject.id })); assert.equal(mavenPolicy.hasMaven, true); assert.equal(mavenPolicy.mavenOnline, false, 'Maven defaults offline');
  const before = value(await peer.request('editorNavigation.projectPolicy', { projectId: gradleProject.id })); assert.equal(before.gradle, 'ask', 'Gradle requires explicit consent');
  const after = value(await peer.request('editorNavigation.setProjectPolicy', { projectId: gradleProject.id, gradle: 'allow' })); assert.equal(after.gradle, 'allow', 'Gradle consent persists before any project script can run'); report.checks.push({ policy: { mavenPolicy, gradleBefore: before, gradleAfter: after } });
}
try {
  if (!existsSync(runtime) || !existsSync(electron)) throw Error('Build runtime and Electron before this opt-in probe');
  await writeFixtures(); await start(); const manual = await tools(); await peer.request('editorNavigation.configure', { enabled: true, tools: manual }); const fixtureProject = await addProject(project, 'Semantic navigation');
  await semantic({ projectId: fixtureProject.id, id: 'typescript', language: 'typescript', source: 'src/app.ts', token: 'Dog', checks: [{ method: 'definition', expect: target => target.path === 'src/models.ts' }, { method: 'typeDefinition', token: 'Animal', expect: target => target.path === 'src/models.ts' }, { method: 'implementation', token: 'Animal', expect: target => target.path === 'src/models.ts' }, { method: 'definition', token: 'ExternalThing', expect: target => target.targetId && target.readOnly, library: true }] });
  await semantic({ projectId: fixtureProject.id, id: 'javascript', language: 'javascript', source: 'src/js-app.js', token: 'jsTarget', checks: [{ method: 'definition', expect: target => target.path === 'src/js-target.js' }] });
  await semantic({ projectId: fixtureProject.id, id: 'python-venv', language: 'python', source: 'python_app.py', token: 'PackageThing', checks: [{ method: 'definition', expect: target => target.targetId && target.readOnly, library: true }] });
  if (manual.rust) await semantic({ projectId: fixtureProject.id, id: 'rust-workspace', language: 'rust', source: 'app/src/main.rs', token: 'shared_value', checks: [{ method: 'definition', expect: target => target.path === 'shared/src/lib.rs' }, { method: 'definition', token: 'Option', expect: target => target.targetId && target.readOnly, library: true }], readability: { path: 'shared/src/lib.rs', executable: manual.rust, comment: '// supplied content differs from disk', required: false }, timeout: 120_000 }); else report.skipped.push({ id: 'rust-workspace', reason: 'no managed Rust tool in manifest' });
  if (manual.java && manual.jdtls) await semantic({ projectId: fixtureProject.id, id: 'java', language: 'java', source: 'java-src/demo/App.java', token: 'Dog', checks: [{ method: 'definition', expect: target => target.path === 'java-src/demo/Dog.java' }, { method: 'typeDefinition', token: 'Animal', expect: target => target.path === 'java-src/demo/Animal.java' }, { method: 'implementation', token: 'Animal', expect: target => target.path === 'java-src/demo/Dog.java' }, { method: 'definition', token: 'ArrayList', expect: target => target.targetId && target.readOnly, library: true }], readability: { path: 'java-src/demo/Dog.java', executable: manual.java, comment: '// supplied content differs from disk', required: true }, timeout: 180_000 }); else report.skipped.push({ id: 'java', reason: 'no managed Java/JDT LS paths in manifest' });
  await policyFixtures(); report.passed = true;
} catch (error) { report.errors.push(error instanceof Error ? error.stack ?? error.message : String(error)); throw error; }
finally { if (peer) { await peer.request('runtime.shutdown', { operationId: randomUUID() }).catch(() => {}); peer.close(); } if (daemon?.exitCode === null) daemon.kill(); await mkdir(dirname(reportPath), { recursive: true }); await writeFile(reportPath, JSON.stringify(report, null, 2)); await rm(scratch, { recursive: true, force: true }).catch(() => {}); console.log(JSON.stringify(report, null, 2)); }

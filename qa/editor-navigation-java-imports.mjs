// Opt-in real offline Java build-import QA. It uses only the hash-verified
// Gradle distribution in qa/results and runs a project Gradle script only after
// `editorNavigation.setProjectPolicy(... gradle: 'allow')` records consent.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { existsSync } from 'node:fs';
import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { connectPeer } from './pipe-client.mjs';

const root = resolve(import.meta.dirname, '..');
const runtime = resolve(process.env.THREADTERM_V3_RUNTIME_BIN ?? join(root, 'runtime/target-qa/debug/threadterm-v3-runtime.exe'));
const toolsFile = resolve(process.env.THREADTERM_NAVIGATION_TOOLS ?? join(root, 'qa/results/navigation-tools.json'));
const gradleHome = resolve(process.env.THREADTERM_QA_GRADLE_HOME ?? join(root, 'qa/results/gradle-8.14/gradle-8.14'));
const gradle = join(gradleHome, 'bin', 'gradle.bat');
const mavenCache = resolve(process.env.THREADTERM_QA_MAVEN_CACHE ?? join(root, 'qa/results/navigation-maven-cache'));
const scratch = await mkdtemp(join(tmpdir(), 'tt-nav-java-imports-'));
const data = join(scratch, 'data'), home = join(scratch, 'home'), m2 = join(home, '.m2', 'repository');
const pipe = `\\\\.\\pipe\\tt-nav-java-imports-${randomUUID()}`;
const reportPath = join(root, 'qa/results/editor-navigation-java-imports.json');
const report = { passed: false, runtime, toolsFile, gradleHome, checks: [], errors: [], limitations: ['This isolated local-cache check is not evidence for a protected DSE endpoint.'] };
let daemon, peer;
let buildJavaHome;
const sleep = ms => new Promise(done => setTimeout(done, ms));
const result = reply => reply?.result ?? reply;
async function until(fn, label, timeout = 180_000) { const end = Date.now() + timeout; while (Date.now() < end) { const answer = await fn(); if (answer) return answer; await sleep(150); } throw Error(`${label} timed out`); }
async function put(path, content) { await mkdir(dirname(path), { recursive: true }); await writeFile(path, content); }
const location = (text, needle) => { const at = text.indexOf(needle); assert.ok(at >= 0, `${needle} is in fixture`); return { line: text.slice(0, at).split('\n').length, column: at - text.lastIndexOf('\n', at - 1) }; };
async function loadTools() { const raw = JSON.parse(await readFile(toolsFile, 'utf8')), source = raw.tools ?? raw, path = item => typeof item === 'string' ? item : item?.path; return { java: path(source.java?.javaExecutable ?? source.java), jdtls: path(source.java?.jdtlsDirectory ?? source.jdtls) }; }
function environment() { const javaBin = buildJavaHome && join(buildJavaHome, 'bin'); return { ...process.env, THREADTERM_QA_INHERITED_ENVIRONMENT: '1', HOME: home, USERPROFILE: home, LOCALAPPDATA: join(home, 'AppData', 'Local'), M2_REPO: m2, GRADLE_HOME: gradleHome, GRADLE_USER_HOME: join(scratch, 'gradle-user-home'), GRADLE_OPTS: '-Xmx512m', JAVA_HOME: buildJavaHome, JAVA_TOOL_OPTIONS: `-Duser.home=${home}`, PATH: [join(gradleHome, 'bin'), javaBin, process.env.SystemRoot ? join(process.env.SystemRoot, 'System32') : 'C:\\Windows\\System32'].filter(Boolean).join(';'), THREADTERM_V3_DATA: data, THREADTERM_V3_USER_DATA: join(scratch, 'profile'), THREADTERM_V3_PIPE: pipe }; }
async function start() { daemon = spawn(runtime, [], { windowsHide: true, stdio: ['ignore', 'ignore', 'pipe'], env: { ...environment(), JAVA_HOME: undefined, PATH: [join(gradleHome, 'bin'), join(process.env.SystemRoot ?? 'C:/Windows', 'System32')].join(';') } }); daemon.stderr.on('data', chunk => { report.runtimeStderr = `${report.runtimeStderr ?? ''}${chunk}`.slice(-16_384); }); peer = await until(async () => { try { const client = await connectPeer(`${pipe}-control`); await client.auth((await readFile(join(data, 'runtime.credential'), 'utf8')).trim()); return client; } catch { return undefined; } }, 'isolated runtime'); }
function fixtureJdkTools() {
  const home = process.env.THREADTERM_QA_JAVA_HOME;
  if (!home) throw Error('Set THREADTERM_QA_JAVA_HOME to an actual trusted host JDK home for this QA-only fixture');
  const javac = join(home, 'bin', 'javac.exe'), jar = join(home, 'bin', 'jar.exe'), java = join(home, 'bin', 'java.exe');
  if (![javac, jar, java].every(existsSync)) throw Error('THREADTERM_QA_JAVA_HOME must contain bin/java.exe, bin/javac.exe, and bin/jar.exe');
  return { javac, jar, home };
}
function runGradleFixture(projectPath) {
  const command = process.env.ComSpec ?? join(process.env.SystemRoot ?? 'C:\\Windows', 'System32', 'cmd.exe');
  if (!existsSync(command)) throw Error('cmd.exe is required to run the trusted Gradle batch launcher');
  execFileSync(command, ['/d', '/s', '/c', `""${gradle}" --offline --no-daemon --max-workers=1 classes"`], { cwd: projectPath, windowsHide: true, windowsVerbatimArguments: true, env: environment(), timeout: 120_000 });
}
async function seedMavenCache() {
  const plugins = [
    ['maven-resources-plugin', '3.3.1'], ['maven-compiler-plugin', '3.13.0'],
    ['maven-surefire-plugin', '3.2.5'], ['maven-jar-plugin', '3.4.1'],
  ];
  for (const [artifact, version] of plugins) {
    const required = join(mavenCache, 'org', 'apache', 'maven', 'plugins', artifact, version);
    for (const extension of ['jar', 'pom']) {
      if (!existsSync(join(required, `${artifact}-${version}.${extension}`))) throw Error(`Prepare the QA Maven cache first: missing ${artifact}:${version} ${extension} at ${required}`);
    }
  }
  await mkdir(dirname(m2), { recursive: true });
  await cp(mavenCache, m2, { recursive: true, force: true });
  for (const [artifact, version] of plugins) {
    assert.ok(existsSync(join(m2, 'org', 'apache', 'maven', 'plugins', artifact, version, `${artifact}-${version}.jar`)), `copied Maven cache contains ${artifact}:${version}`);
  }
  report.mavenCache = { source: mavenCache, copiedTo: m2, plugins: plugins.map(([artifact, version]) => `org.apache.maven.plugins:${artifact}:${version}`) };
}
async function seedMavenDependency(jdk) {
  const source = join(scratch, 'dependency-src', 'dependency', 'Tiny.java'), classes = join(scratch, 'dependency-classes');
  await put(source, 'package dependency; /* Existing attachment marker */ public class Tiny { public static String text(){ return "tiny"; } }\n'); await mkdir(classes, { recursive: true });
  execFileSync(jdk.javac, ['--release', '8', '-d', classes, source], { windowsHide: true, env: environment() });
  const artifact = join(m2, 'com', 'example', 'tiny', '1.0'); await mkdir(artifact, { recursive: true }); execFileSync(jdk.jar, ['cf', join(artifact, 'tiny-1.0.jar'), '-C', classes, '.'], { windowsHide: true, env: environment() });
  await put(join(artifact, 'tiny-1.0.pom'), '<project><modelVersion>4.0.0</modelVersion><groupId>com.example</groupId><artifactId>tiny</artifactId><version>1.0</version></project>');
}
async function waitReady(projectId, rootPath, label) { const prepared = result(await peer.request('editorNavigation.prepare', { projectId, worktreePath: rootPath, bufferGroup: `java-${label}`, language: 'java' })); await until(async () => { const status = result(await peer.request('editorNavigation.status', { contextId: prepared.contextId })); if (status.state === 'failed') throw Error(status.message ?? `${label} Java import failed`); return status.state === 'ready'; }, `${label} JDT LS ready`); return prepared.contextId; }
async function traceSlowLookup(contextId, lookup) {
  if (process.env.THREADTERM_QA_JAVA_STACKS !== '1') return lookup();
  const jcmd = join(buildJavaHome, 'bin', 'jcmd.exe');
  const listing = execFileSync(jcmd, ['-l'], { windowsHide: true, encoding: 'utf8', env: environment() });
  const line = listing.split(/\r?\n/).find(value => value.includes(contextId));
  const pid = line?.match(/^\s*(\d+)\s/)?.[1];
  assert.ok(pid, 'trace locates only the context-owned Java process');
  const timer = setTimeout(() => {
    try { report.lookupThreadDump = execFileSync(jcmd, [pid, 'Thread.print', '-l'], { windowsHide: true, encoding: 'utf8', env: environment(), timeout: 5000 }).slice(-180_000); }
    catch (error) { report.lookupThreadDump = String(error); }
  }, 2000);
  try { return await lookup(); } finally { clearTimeout(timer); }
}
async function definition(contextId, rootPath, sourcePath, needle, expectedLibrary) { const content = await readFile(join(rootPath, sourcePath), 'utf8'), at = location(content, needle); await peer.request('editorNavigation.sync', { contextId, documents: [{ path: sourcePath, content, version: 1 }] }); const found = result(await traceSlowLookup(contextId, () => peer.request('editorNavigation.definition', { contextId, path: sourcePath, version: 1, ...at, requestId: randomUUID() }, 20_000))); const target = found.targets.find(candidate => candidate.targetId); assert.ok(target, `definition ${needle} has a read-only library target: ${JSON.stringify(found)}`); const read = result(await peer.request('editorNavigation.readTarget', { contextId, targetId: target.targetId })); assert.equal(read.readOnly, true); assert.ok(read.content.includes(expectedLibrary), `${needle} library content includes ${expectedLibrary}`); report.checks.push({ definition: needle, target: read.path, bytes: read.content.length, readOnly: read.readOnly }); }
async function createProjects() {
  const maven = join(scratch, 'maven'), gradleProject = join(scratch, 'gradle-project');
  await put(join(maven, 'pom.xml'), '<project xmlns="http://maven.apache.org/POM/4.0.0"><modelVersion>4.0.0</modelVersion><groupId>qa</groupId><artifactId>maven-nav</artifactId><version>1</version><properties><maven.compiler.release>8</maven.compiler.release></properties><dependencies><dependency><groupId>com.example</groupId><artifactId>tiny</artifactId><version>1.0</version></dependency></dependencies><build><plugins><plugin><groupId>org.apache.maven.plugins</groupId><artifactId>maven-resources-plugin</artifactId><version>3.3.1</version></plugin><plugin><groupId>org.apache.maven.plugins</groupId><artifactId>maven-compiler-plugin</artifactId><version>3.13.0</version></plugin><plugin><groupId>org.apache.maven.plugins</groupId><artifactId>maven-surefire-plugin</artifactId><version>3.2.5</version></plugin><plugin><groupId>org.apache.maven.plugins</groupId><artifactId>maven-jar-plugin</artifactId><version>3.4.1</version></plugin></plugins></build></project>');
  await put(join(maven, 'src/main/java/demo/MavenApp.java'), 'package demo; import dependency.Tiny; public class MavenApp { String value = Tiny.text(); }\n');
  await put(join(gradleProject, 'settings.gradle'), "rootProject.name = 'gradle-nav'\n"); await put(join(gradleProject, 'build.gradle'), "plugins { id 'java' }\nrepositories { mavenLocal() }\ndependencies { implementation 'com.example:tiny:1.0' }\n"); await put(join(gradleProject, 'src/main/java/demo/GradleApp.java'), 'package demo; import dependency.Tiny; public class GradleApp { String value = Tiny.text(); }\n');
  return { maven, gradleProject };
}
try {
  if (!existsSync(runtime) || !existsSync(toolsFile) || !existsSync(gradle)) throw Error('Build runtime and prepare navigation-tools.json plus hash-verified Gradle before this opt-in probe');
  const tools = await loadTools(); if (!tools.java || !tools.jdtls) throw Error('navigation-tools.json lacks managed Java/JDT LS paths');
  const jdk = fixtureJdkTools(); buildJavaHome = jdk.home;
  await seedMavenCache(); await seedMavenDependency(jdk); const { maven, gradleProject } = await createProjects(); await start(); await peer.request('editorNavigation.configure', { enabled: true, tools });
  const mavenProject = result(await peer.request('project.add', { path: maven, name: 'Offline Maven QA', operationId: randomUUID() })); const mavenPolicy = result(await peer.request('editorNavigation.projectPolicy', { projectId: mavenProject.id })); assert.equal(mavenPolicy.mavenOnline, false, 'Maven starts offline'); assert.equal(mavenPolicy.hasMaven, true); const mavenContext = await waitReady(mavenProject.id, maven, 'maven'); await definition(mavenContext, maven, 'src/main/java/demo/MavenApp.java', 'Tiny', 'class Tiny'); await peer.request('editorNavigation.release', { contextId: mavenContext }); report.checks.push({ mavenPolicy });
  // Add a real local attachment only after proving the no-sources fallback.
  execFileSync(jdk.jar, ['cf', join(m2, 'com/example/tiny/1.0/tiny-1.0-sources.jar'), '-C', join(scratch, 'dependency-src'), '.'], { windowsHide: true, env: environment() });
  const attached = join(scratch, 'maven-attached');
  await put(join(attached, 'pom.xml'), await readFile(join(maven, 'pom.xml'), 'utf8'));
  await put(join(attached, 'src/main/java/demo/MavenApp.java'), await readFile(join(maven, 'src/main/java/demo/MavenApp.java'), 'utf8'));
  const attachedProject = result(await peer.request('project.add', { path: attached, name: 'Existing source attachment QA', operationId: randomUUID() }));
  const attachedContext = await waitReady(attachedProject.id, attached, 'attached');
  await definition(attachedContext, attached, 'src/main/java/demo/MavenApp.java', 'Tiny', 'Existing attachment marker');
  await peer.request('editorNavigation.release', { contextId: attachedContext });
  const gradleProjectId = result(await peer.request('project.add', { path: gradleProject, name: 'Offline Gradle QA', operationId: randomUUID() })); const before = result(await peer.request('editorNavigation.projectPolicy', { projectId: gradleProjectId.id })); assert.equal(before.gradle, 'ask', 'Gradle import requires explicit consent'); const allowed = result(await peer.request('editorNavigation.setProjectPolicy', { projectId: gradleProjectId.id, gradle: 'allow' })); assert.equal(allowed.gradle, 'allow');
  // This trusted Gradle binary evaluates the fixture only after the persisted
  // permission above, offline, without a wrapper or daemon, to warm its isolated cache.
  runGradleFixture(gradleProject);
  const gradleContext = await waitReady(gradleProjectId.id, gradleProject, 'gradle'); await definition(gradleContext, gradleProject, 'src/main/java/demo/GradleApp.java', 'Tiny', 'class Tiny'); await peer.request('editorNavigation.release', { contextId: gradleContext }); report.checks.push({ gradlePolicyBefore: before, gradlePolicyAllowed: allowed }); report.passed = true;
} catch (error) { report.errors.push(error instanceof Error ? error.stack ?? error.message : String(error)); throw error; }
finally { if (!report.passed && process.env.THREADTERM_QA_KEEP_FAILURE === '1') report.retainedFailure = scratch; if (peer) { await peer.request('runtime.shutdown', { operationId: randomUUID() }).catch(() => {}); peer.close(); } if (daemon?.exitCode === null) daemon.kill(); await mkdir(dirname(reportPath), { recursive: true }); await writeFile(reportPath, JSON.stringify(report, null, 2)); if (!report.retainedFailure) await rm(scratch, { recursive: true, force: true }).catch(() => {}); console.log(JSON.stringify(report, null, 2)); }

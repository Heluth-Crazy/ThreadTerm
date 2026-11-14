// Opt-in online warmup for the QA-owned Maven cache used by the offline JDT LS
// import probe. It invokes only an explicit trusted host Maven/JDK against a
// generated fixture; it never runs a workspace pom, wrapper, or host cache.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { dirname, join, relative, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..');
const results = resolve(root, 'qa/results');
const cache = resolve(results, 'navigation-maven-cache');
const reportPath = resolve(results, 'prepare-navigation-maven-cache.json');
const mavenHome = process.env.THREADTERM_QA_MAVEN_HOME && resolve(process.env.THREADTERM_QA_MAVEN_HOME);
const javaHome = process.env.THREADTERM_QA_JAVA_HOME && resolve(process.env.THREADTERM_QA_JAVA_HOME);
const report = { passed: false, cache, plugins: ['org.apache.maven.plugins:maven-resources-plugin:3.3.1', 'org.apache.maven.plugins:maven-compiler-plugin:3.13.0', 'org.apache.maven.plugins:maven-surefire-plugin:3.2.5', 'org.apache.maven.plugins:maven-jar-plugin:3.4.1'], errors: [] };
const insideResults = path => { const value = relative(results, path); return value && !value.startsWith('..') && !value.includes(':'); };
const xml = value => value.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&apos;');
const pom = '<project xmlns="http://maven.apache.org/POM/4.0.0"><modelVersion>4.0.0</modelVersion><groupId>qa</groupId><artifactId>navigation-maven-warmup</artifactId><version>1</version><properties><maven.compiler.release>8</maven.compiler.release></properties><build><plugins><plugin><groupId>org.apache.maven.plugins</groupId><artifactId>maven-resources-plugin</artifactId><version>3.3.1</version></plugin><plugin><groupId>org.apache.maven.plugins</groupId><artifactId>maven-compiler-plugin</artifactId><version>3.13.0</version></plugin><plugin><groupId>org.apache.maven.plugins</groupId><artifactId>maven-surefire-plugin</artifactId><version>3.2.5</version></plugin><plugin><groupId>org.apache.maven.plugins</groupId><artifactId>maven-jar-plugin</artifactId><version>3.4.1</version></plugin></plugins></build></project>';

function prerequisites() {
  if (!insideResults(cache)) throw Error('QA Maven cache must remain under tt-nav/qa/results');
  if (!mavenHome || !javaHome) throw Error('Set explicit THREADTERM_QA_MAVEN_HOME and THREADTERM_QA_JAVA_HOME before warming the QA cache');
  const maven = join(mavenHome, 'bin', 'mvn.cmd'), java = join(javaHome, 'bin', 'java.exe'), javac = join(javaHome, 'bin', 'javac.exe');
  if (![maven, java, javac].every(existsSync)) throw Error('THREADTERM_QA_MAVEN_HOME/bin/mvn.cmd and THREADTERM_QA_JAVA_HOME/bin/{java,javac}.exe must exist');
  const command = process.env.ComSpec ?? join(process.env.SystemRoot ?? 'C:\\Windows', 'System32', 'cmd.exe');
  if (!existsSync(command)) throw Error('cmd.exe is required to launch the trusted Maven batch command');
  return { maven, command };
}

try {
  const { maven, command } = prerequisites();
  await mkdir(results, { recursive: true });
  const fixture = await mkdtemp(join(results, '.navigation-maven-warmup-'));
  const home = join(fixture, 'home'), settings = join(fixture, 'settings.xml'), global = join(fixture, 'global-settings.xml');
  try {
    await rm(cache, { recursive: true, force: true });
    await mkdir(cache, { recursive: true });
    await writeFile(join(fixture, 'pom.xml'), pom);
    await mkdir(join(fixture, 'src/main/java/qa'), { recursive: true });
    await writeFile(join(fixture, 'src/main/java/qa/Warmup.java'), 'package qa; public class Warmup { public static void main(String[] args) {} }\n');
    await writeFile(settings, `<settings><localRepository>${xml(cache)}</localRepository><interactiveMode>false</interactiveMode></settings>`);
    await writeFile(global, '<settings><interactiveMode>false</interactiveMode></settings>');
    const environment = { ...process.env, HOME: home, USERPROFILE: home, LOCALAPPDATA: join(home, 'AppData', 'Local'), JAVA_HOME: javaHome, MAVEN_OPTS: `-Xmx512m -Duser.home=${home}`, PATH: [dirname(maven), join(javaHome, 'bin'), process.env.SystemRoot ? join(process.env.SystemRoot, 'System32') : 'C:\\Windows\\System32'].join(';') };
    execFileSync(command, ['/d', '/s', '/c', `""${maven}" -B -s "${settings}" -gs "${global}" "-Dmaven.repo.local=${cache}" package"`], { cwd: fixture, windowsHide: true, windowsVerbatimArguments: true, env: environment, timeout: 300_000, stdio: 'inherit' });
    for (const entry of report.plugins) {
      const [, artifact, version] = entry.split(':');
      const jar = join(cache, 'org', 'apache', 'maven', 'plugins', artifact, version, `${artifact}-${version}.jar`);
      const pluginPom = join(cache, 'org', 'apache', 'maven', 'plugins', artifact, version, `${artifact}-${version}.pom`);
      assert.ok(existsSync(jar) && existsSync(pluginPom), `warm cache contains ${entry}`);
    }
    report.passed = true;
  } finally {
    await rm(fixture, { recursive: true, force: true });
  }
} catch (error) {
  report.errors.push(error instanceof Error ? error.stack ?? error.message : String(error));
  process.exitCode = 1;
} finally {
  await mkdir(dirname(reportPath), { recursive: true });
  await writeFile(reportPath, JSON.stringify(report, null, 2));
  console.log(JSON.stringify(report, null, 2));
}

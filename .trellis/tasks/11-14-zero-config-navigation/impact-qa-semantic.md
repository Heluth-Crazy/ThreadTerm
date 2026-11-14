2026-11-14 — CodeGraph impact before semantic QA probe edit

Commands:
- `cmd //c "codegraph.cmd impact semantic -d 2 -p D:\\project\\ThreadTerm\\ThreadTerm-v3"`
- `cmd //c "codegraph.cmd impact fixtureJdkTools -d 2 -p D:\\project\\ThreadTerm\\ThreadTerm-v3"`

The main-worktree index resolves `semantic` only to the unrelated runtime idle-selection term (`SEMANTIC_IDLE`, `take_idle_at`, `start_idle_reaper`, and its test); those production paths are not modified. `fixtureJdkTools` is tt-nav QA-only and is absent from the main index.

Affected files and risk:
- `qa/editor-navigation-semantic.mjs`: its standalone probe inserted the same fixture project once per language. The production database has `projects.path TEXT ... UNIQUE`, so the second call deterministically fails. Register once and pass the resulting id into each preparation.
- `qa/editor-navigation-java-imports.mjs`: standalone QA only. Windows cannot reliably execute a `.bat` via `execFileSync`; run the fixed, trusted Gradle arguments through `cmd.exe /d /s /c`. Require an explicit actual JDK home and derive all fixture compiler tools from it, avoiding a `javac` shim whose parent is not a JDK home.

No runtime, protocol, installer, or production code is affected. These changes neither install tools nor execute a probe during this edit.

2026-11-14 — CodeGraph impact before Maven cache fixture edit

Command: `cmd //c "codegraph.cmd impact seedMavenDependency -d 2 -p D:\\project\\ThreadTerm\\ThreadTerm-v3"`

Result: `seedMavenDependency` is a tt-nav QA-only function and is absent from the main-worktree index. The retained JDT LS workspace log at `D:\\project\\ThreadTerm\\tt-qa-temp\\tt-nav-java-imports-aLp5nZ\\data\\editor-navigation\\*\\workspace\\.metadata\\.log` identifies a specific offline prerequisite: `org.apache.maven.plugins:maven-resources-plugin:3.3.1` had not been downloaded. Its stack reaches JDT LS `MavenProjectImporter.importToWorkspace`, so empty Tiny-definition targets are a fixture-cache result, not a production navigation response failure.

Host cache inspection (read-only): `D:\\JAVA\\repository` has maven-resources-plugin through 3.3.0, not 3.3.1; `D:\\JAVA\\maven` has Maven distributions but no 3.3.1 plugin jar. The offline probe therefore uses the QA-owned `qa/results/navigation-maven-cache` by default (or an explicit `THREADTERM_QA_MAVEN_CACHE`), copies it only into the isolated scratch `.m2/repository`, and fails before runtime start unless the pinned plugin jars and POMs are present. This prevents network access during the product probe and does not alter a host cache.

2026-11-14 — CodeGraph impact before QA Maven warmup edit

Command: `cmd //c "codegraph.cmd impact seedMavenCache -d 2 -p D:\\project\\ThreadTerm\\ThreadTerm-v3"`

Result: `seedMavenCache` is tt-nav QA-only and absent from the main-worktree CodeGraph index. The edit affects only ignored `qa/results` artifacts and two standalone QA scripts. The warmup script validates that its persistent cache is under `tt-nav/qa/results`, requires explicit host Maven/JDK paths, runs Maven only against its generated POM with the four fixture plugins pinned, and supplies an isolated HOME plus explicit local repository. The product import probe remains offline and copies that QA-owned cache into a fresh scratch profile.

Follow-up CodeGraph command: `cmd //c "codegraph.cmd impact runGradleFixture -d 2 -p D:\\project\\ThreadTerm\\ThreadTerm-v3"` found no tt-nav QA symbol in the main index. Both fixed trusted `cmd.exe /d /s /c` invocations use `windowsVerbatimArguments: true`, avoiding Node's Windows re-quoting of the already-complete cmd command string.

- First semantic run passed TS alias definition/type/implementation, then returned the unresolved import alias itself. Focused TypeScript resolver reproduction showed the fixture defaulted to Classic resolution, which does not search node_modules; explicit node resolution resolves the declaration. Corrected the fixture tsconfig, retaining library assertions. Impact query for writeFixtures recorded in impact-qa-environment.txt.

- `until` is a generic overloaded QA name: its 359 indexed matches are unrelated fixtures. The edited helper is local to the Java import probe; connection startup already catches transient pipe errors. Terminal import failures now fail immediately, with bounded runtime stderr. Raw matches retained locally in impact-qa-until-raw.txt.

- Maven offline import and dependency class contents passed after the complete cache. The trusted Gradle fixture then failed evaluating its single-line chained plugin/repository/dependency blocks. Changed the generated build script to separate top-level statements on newlines (createProjects impact recorded in import-level3.txt); rerun retains the explicit allow policy and offline assertions.

- Maven lookup later timed out despite successful import/zero diagnostics. Intermittency is not pinpointed. Widened to level 3 across protocol, manager, transport and real JVM: opt-in QA-only jcmd stack captures a slow lookup under its exact context UUID; no source text is traced and no owner JVM is targeted. Separate read-only concurrency review is active.

- Extend Java acceptance to first resolve Tiny without Maven metadata/sources (the exact offline HTTP reproduction), then add a local sources jar and import a fresh project to require its unique attachment marker. This distinguishes local source preservation from decompiled fallback. Same explicitly trusted QA jar tool, offline policy, and isolated cache; no production RPC added.

- Product runtime in Java import probe now receives no JAVA_HOME and no host JDK bin on PATH. Explicit host JDK is used only by fixture compiler/cache warmup. This separates seeded fixture preparation from proof that imports use the managed private Java runtime/compiler.

- Library-tab Electron probe gains an opt-in Project Files wrapper host using the same dirty-buffer/undo, read-only/no-write, close and scope cleanup assertions. Pane host remains unchanged. Graph impact on ProjectOverview/PaneWorkspace retained in impact-project-library-probe.txt.

# Desktop S1 impacts

## Before editing

- `codegraph impact launchRuntimeIfNeeded -p D:/project/ThreadTerm/ThreadTerm-v3 -d 2`: called by `RuntimeClient.connectAndAuthenticate` and `ensureConnected`. Risk: trusted daemon environment must not be user-controlled and must retain startup behavior.
- `codegraph impact resolveRuntimeExecutable -p D:/project/ThreadTerm/ThreadTerm-v3 -d 2`: called only by `launchRuntimeIfNeeded`. Risk: packaged and development resource roots differ.
- `codegraph impact registerIpc -p D:/project/ThreadTerm/ThreadTerm-v3 -d 2`: single IPC registration boundary. Risk: picker must require a trusted local renderer.
- `codegraph impact ThreadTermBridge -p D:/project/ThreadTerm/ThreadTerm-v3 -d 2`: affects preload bridge and browser mock. Risk: every bridge implementation must provide the typed picker.

## Change

- `launchRuntimeIfNeeded` provides Electron's executable and a fixed bundled-tools root to the runtime. Both values originate in Electron main, never the renderer or project configuration.
- The native archive picker accepts only local trusted renderers and returns user-selected archive paths for the Rust installer to hash-verify. It does not read files or pass arbitrary paths through the renderer.

## Dependency incident (2026-11-14)

`npm ci --ignore-scripts` was mistakenly run after checking only the top-level `node_modules` directory. Nested scoped-directory junctions pointed into the owner's main worktree; npm followed them and altered that installation. The owner repaired the main worktree. The correct preflight is a recursive reparse-point inventory of `node_modules` and every workspace dependency root, resolving every target and refusing any npm mutation if a target escapes `D:/project/ThreadTerm/tt-nav`. No further npm mutation will be performed in this task.

## Python environment helper (S4, before editing)

- `codegraph impact python -p D:/project/ThreadTerm/ThreadTerm-v3 -d 2`: the existing adapter is called by `resolve` and covered by its adapter test. This new helper deliberately has no callers until the integration owner merges its settings into that adapter.
- Risk: virtual-environment discovery must be bounded, filesystem-only, and never execute `python`, `poetry`, a project launcher, or project configuration. The helper returns Pyright `python.analysis.extraPaths` only.
- Follow-up review: Poetry cache names include the normalized real project path hash, not only the package name. The helper now reads a bounded `pyproject.toml` to obtain `[project].name` or `[tool.poetry].name`, then matches Poetry's `EnvManager.generate_env_name` SHA-256/URL-safe-base64 prefix. Two same-named project roots cannot share a discovered cache environment.

## Semantic QA (S4, before editing)

- New opt-in QA script uses the typed `editorNavigation.*` methods already covered by protocol validation. Risk: it must never use a project launcher; Java Gradle behavior is asserted through persisted consent policy only, without initiating an import.
- S5 follow-up: the opt-in fixture calls the bounded unopened-file readability endpoint before document sync. It compares normal disk content and intentionally altered supplied content, records the selected native executable, and does not create a plaintext shadow copy. DSE remains target-machine-only evidence.

## Java offline import QA (before editing)

- `codegraph impact project_policy` and `ProjectPolicy` had no indexed exact symbol match; text tracing confirms the typed policy RPC defaults Maven offline and Gradle to `ask`. The new probe does not alter runtime code.
- Gradle 8.14 is QA-local at `qa/results/gradle-8.14/gradle-8.14`, downloaded from [the official distribution endpoint](https://services.gradle.org/distributions/gradle-8.14-bin.zip) and verified before extraction against its official SHA-256 (`61ad310d3c7d3e5da131b76bbf22b5a4c0786e9d892dae8c1658d4b484de3caa`, from the adjacent official `.sha256` resource). Its fixture script is executed only after the persisted Gradle `allow` policy in the test runtime.
- Follow-up impact query for the Java preparation path was broad (`prepare`, 280 symbols); the relevant graph path is `runtime/src/editor_navigation/manager.rs::prepare` through `dispatch`. The QA-only script sends the established typed RPC and changes no production symbol. Its fixture compiler and jar tool require explicit trusted-host JDK QA paths (`THREADTERM_QA_JAVAC` and `THREADTERM_QA_JAR`); JDT itself still receives the manifest's private JRE. The isolated Gradle build uses that fixture JDK by absolute `JAVA_HOME`, never a project launcher or global home; Gradle's heap is capped at 512 MiB.

## Library-tab QA (before editing)

- `codegraph impact PaneWorkspace -p D:/project/ThreadTerm/ThreadTerm-v3 -d 2` identifies the renderer `PaneWorkspace`, `SessionWorkspace`, and `MachineApp` flow. `codegraph impact WorkspaceTabBar ...` identifies PaneWorkspace's tab-bar integration. Risk: library navigation must remain ephemeral: it may change in-memory active state but must not call the persisted-layout `onChange` path.
- The new isolated Electron fixture uses the real PaneWorkspace, FileWorkspace, CodeEditor, and WorkspaceTabBar with a local typed fake bridge. It verifies only renderer state and never starts a runtime, server, or writes project files.

## Bundled resource-layout QA (before editing)

- `codegraph impact launchRuntimeIfNeeded -p D:/project/ThreadTerm/ThreadTerm-v3 -d 2` identifies only the desktop runtime client's connection paths. This QA-only change does not edit that symbol; it exercises its trusted executable/resource-root environment contract through the existing bundled probe.
- Risk: simulated resources must not be mistaken for installer evidence. The opt-in mode copies the local Electron distribution and the three already-pinned package directories into a deleted scratch tree, then asserts Node-mode child identities are exactly `ThreadTerm.exe`. It does not invoke electron-builder or alter application/package state.

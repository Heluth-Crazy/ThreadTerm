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

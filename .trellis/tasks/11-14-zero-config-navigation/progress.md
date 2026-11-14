# Progress

## Done
- Read the full zero-config PRD, parent navigation PRD/design/DSE evidence, and linked LSP design, tool inventory and wire contract.
- Confirmed clean feat/zero-config-navigation worktree; read owner rules and relevant Trellis indices from the main worktree without editing it.
- Recorded implementation design, sequence and disjoint ownership.
- Renderer/protocol work: added explicit managed-install status/actions and offline native archive selection, grouped navigation Settings, type-definition and implementation actions, a scoped read-only library CodeEditor dialog, and Java project policy/Gradle consent UI.
- Added the DSE readability wire/UI path. Native Rust/Java actions choose an unopened language file only through scoped runtime file APIs, compare it in the runtime, and show the executable copy-path action only for a confirmed blocked result.
- Protocol schemas were regenerated. Renderer TypeScript typecheck passed and `protocol/contracts.test.mjs` passed 78/78 after the additions.
- S1 code is implemented: manual → managed → bundled → system resolution, trusted Electron executable/resource metadata, outside-asar pinned servers, project compiler preference with bundled fallback, and project-launcher rejection. Final editor_navigation Rust tests passed 43/43; focused desktop startup/replay tests passed 32/32 after guarding the Electron-only metadata path.
- S1 npm package/lock pins are consistent with the local install (`npm ls --depth=0` clean); downloaded bundled tarballs matched their lockfile integrity hashes.

## Remaining
- Runtime dispatch and real-server validation for S1 through S5.
- Electron visual/probe validation for the grouped Settings, inline install feedback, library viewer and Gradle consent.

## Open issues
- Worktree has no CodeGraph index or full local Trellis configuration. Query the owner's main index with explicit project path; keep all artifacts and edits here.
- Actual endpoint DSE validation requires the owner's protected machine.

## Dependency incident and mandatory rule
- The delegated `npm ci --ignore-scripts` ran while tt-nav/node_modules contained directory junctions into the owner's main node_modules, including scoped folders. npm moved 144 real scoped packages aside and deleted the main checkout's providers/claude-sdk/node_modules/esbuild, breaking shared consumers. The owner reports Claude repaired the main checkout and its npm ls is clean.
- The initial check was insufficient: checking only the node_modules root did not detect nested scope/package junctions. tt-nav/node_modules is now a real local installation.
- Before **every** npm install/ci/uninstall/prune, recursively inspect node_modules and nested workspace dependency roots for reparse points; resolve every target and refuse the mutation if any points outside tt-nav. Never run these mutations in another directory or worktree. Pin dependencies and maintain the lockfile here; the owner will run npm ci in the main checkout after merge.
- Do not attempt any additional repair of the owner's checkout from this task.
- `Ctrl+Alt+B` is already the documented global workbench-panel shortcut (`WorkbenchSideBar` and its Electron probes). It remains unavailable for Go to Implementation; the context menu exposes that action, while Ctrl+Shift+F12 is documented for Go to Type Definition.
- Library navigation currently uses a read-only CodeEditor dialog. The existing typed workspace tab host only opens scoped workspace files, so promoting opaque library targets into durable tabs needs a separate host-tab contract; no filesystem-scope bypass was introduced here.

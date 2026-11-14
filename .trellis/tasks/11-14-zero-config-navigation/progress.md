# Progress

## Done
- Read the full zero-config PRD, parent navigation PRD/design/DSE evidence, and linked LSP design, tool inventory and wire contract.
- Confirmed clean feat/zero-config-navigation worktree; read owner rules and relevant Trellis indices from the main worktree without editing it.
- Recorded implementation design, sequence and disjoint ownership.
- Renderer/protocol work: added explicit managed-install status/actions and offline native archive selection, grouped navigation Settings, inline missing-tool Install/progress/cancel with fenced retry, type-definition and implementation actions, renderer-only read-only library tabs, and Java project policy/Gradle consent UI.
- Added the DSE readability wire/UI path. Native Rust/Java actions choose an unopened language file only through scoped runtime file APIs, compare it in the runtime, and show the executable copy-path action only for a confirmed blocked result.
- Protocol schemas were regenerated. Renderer TypeScript typecheck passed and `protocol/contracts.test.mjs` passed 78/78 after the additions.
- S1 code is implemented: manual → managed → bundled → system resolution, trusted Electron executable/resource metadata, outside-asar pinned servers, project compiler preference with bundled fallback, and project-launcher rejection. Final editor_navigation Rust tests passed 43/43; focused desktop startup/replay tests passed 32/32 after guarding the Electron-only metadata path.
- S1 npm package/lock pins are consistent with the local install (`npm ls --depth=0` clean); downloaded bundled tarballs matched their lockfile integrity hashes.
- S1 committed as `3fb42f5` (`feat(navigation): bundle zero-setup TypeScript and Python servers`). The isolated real bundled probe passed cross-file TypeScript and Python definitions, zero pre-action Electron server processes, exact supplied-executable identity for wrapper/tsserver/Pyright, and release cleanup. Development uses electron.exe; installed ThreadTerm.exe and actual DSE endpoints remain separate acceptance evidence.

## Remaining
- Final S4/S5 snapshot gates and top-of-stack semantic rerun after their commits.
- Remaining S3–S5 commits and final acceptance ledger.

## Open issues
- Worktree has no CodeGraph index or full local Trellis configuration. Query the owner's main index with explicit project path; keep all artifacts and edits here.
- Actual endpoint DSE validation requires the owner's protected machine.

## S2 result
- Managed installer/controller integration is complete: verified pinned Rust/JRE/JDT LS/Lombok, proxy-aware cancellable downloads, hash-matched offline selection, atomic per-component activation/repair, scoped removal, trusted owned rustup component installation, status/source rows, and inline Install/progress/cancel/retry.
- Shared navigation Rust batch passed 67/67; transport/peer/service filters passed 37/25/337. Final fast gate passed 13/13 after updating the old external-VS-Code setup assertion to the new built-in Install guidance.
- Actual Electron UI probe passed grouped Settings (light/dark at 1280/1440/1920), offline selection, inline Install/retry, Gradle consent, type/implementation controls, and copy-path feedback. The pane probe passed read-only library tab activation, dirty-buffer/undo preservation, no write, and no layout persistence.
- Real HTTP provisioning and all native semantic fixtures still await the combined runtime build; downloaded artifacts were independently hash-verified already.

## Dependency incident and mandatory rule
- The delegated `npm ci --ignore-scripts` ran while tt-nav/node_modules contained directory junctions into the owner's main node_modules, including scoped folders. npm moved 144 real scoped packages aside and deleted the main checkout's providers/claude-sdk/node_modules/esbuild, breaking shared consumers. The owner reports Claude repaired the main checkout and its npm ls is clean.
- The initial check was insufficient: checking only the node_modules root did not detect nested scope/package junctions. tt-nav/node_modules is now a real local installation.
- Before **every** npm install/ci/uninstall/prune, recursively inspect node_modules and nested workspace dependency roots for reparse points; resolve every target and refuse the mutation if any points outside tt-nav. Never run these mutations in another directory or worktree. Pin dependencies and maintain the lockfile here; the owner will run npm ci in the main checkout after merge.
- Do not attempt any additional repair of the owner's checkout from this task.
- `Ctrl+Alt+B` is already the documented global workbench-panel shortcut (`WorkbenchSideBar` and its Electron probes). It remains unavailable for Go to Implementation; the context menu exposes that action, while Ctrl+Shift+F12 is documented for Go to Type Definition.
- Library tabs are renderer-only `PaneWorkspace` state and are cleared on owner scope change/unmount. They are not included in `PaneLayout`, workspace saves, external-file registration, drafts, or agent/file APIs; a reload intentionally drops them because the opaque target grant is not durable.

## Native probe follow-up
- Real fixture HTTP rejected a corrupt Rust archive and cleaned staging, then installed the correct pinned Rust release.
- Java correctly rejected the malformed JDT pin (63 hex characters). Compared the downloaded artifact to Eclipse’s official checksum, corrected the missing character, and added validation for every pin.
- Downloader, library wire contract, source-text readability validation, and Java banner parsing corrections pass 73 navigation tests. Environment tests pass 29/29; the fresh runtime was rebuilt and copied for real probes.
- Read-only final installer and bundled-dependency audits found no additional blocker. No npm dependency mutations were run after the owner repair. Recursive dependency reparse audit found only internal tt-nav workspace links.

## Acceptance progress
- Isolated real managed HTTP flow passed hash rejection, staging cleanup, pinned Java/Lombok install, Rust cancellation/repair, and real Rust workspace/plain-Java definitions.
- Real semantic matrix passed with zero skips: TS alias definition/type/implementation and declarations, JS cross-file definition, Python venv package, Rust workspace/std, Java class/interface/JDK content, and both native normal/altered unopened-file checks.
- Final new UI, library-tab, legacy editor, and legacy host probes passed. The host probe’s obsolete Ctrl+B sidebar expectation was updated to the unchanged Mac-style Ctrl+Alt+B shortcut, retaining its no-navigation-outside-source assertion.
- Fast gate passed 13/13 after the runtime/UI lifecycle fixes. Offline Maven cache preparation is in progress; JDT’s retained log pinpointed a missing fixture plugin, not a navigation failure.

- Pinpointed the Maven lookup timeout with a live JVM stack: JDT lazy source discovery attempted Central despite offline settings. Embedded a local-only provider preserving local attachments/decompilation and a fail-closed health handshake. Java provider unit cases pass; latest navigation Rust tests pass 73/73. Actual missing-singleton negative probe confirmed the handshake rejects an inactive extension before semantic access. Final corrected import acceptance is running.

## S3 validation reached
- Exact S3 source snapshot: navigation 69/69, environment29/29, transport37/37, peer25/25, service337/337; fresh runtime built/copied once after those tests.
- Real managed HTTP install passed with the compiler-capable Java archive, hash mismatch/cancel cleanup/repair and Rust/Java cross-file definitions.
- Real offline Maven no-sources class decompilation, real local Maven source attachment marker, and Gradle dependency class navigation all passed. Product runtime had neither JAVA_HOME nor a host Java bin on PATH. Trusted host JDK17 was used only to compile the fixed test dependency before runtime startup; Maven/Gradle caches were isolated.
- Simulated installer resource layout passed real TS/Python as ThreadTerm.exe in Node mode, outside-asar language-tools root, zero pre-action processes and release cleanup. Full NSIS artifact/DSE endpoint remain external validation.
- Project Files and Pane library tabs both pass real Electron checks: read-only content, no writes/persistence, close/scope cleanup, dirty source/undo; Project Files additionally verifies focus and exact caret selection retention. Root inspected the Project Files library screenshot. Final S3 fast gate passed13/13.

## S3 complete
- Java Maven/Gradle import, consent/policy, all-language read-only grants, local Java source/decompiler provider, and Project Files tabs are complete. Private Java includes compiler modules because the JRE-only archive cannot import modern Gradle projects.
- Done: exact S3 backend and frontend gates plus real managed/Java import/resource-layout probes. Remaining: separate S4 semantic/Python and S5 readability commits/gates, then final top-of-stack acceptance ledger. Open issue: actual protected DSE endpoint and full NSIS installer validation require the owner environment.

## S4 complete
- Type Definition and Implementation use distinct fixed LSP methods/capability flags with existing bounded/cancel/stale/chooser behavior. Python discovers local and exact-project Poetry environments without executing an interpreter. TS aliases retain normal server behavior and project compiler preference.
- Exact S4 navigation71, peer25, transport37 tests passed; runtime rebuilt/copied. Actual TS/JS/Python/Rust/Java semantic matrix passed with no skips, including TS alias/declarations, venv, Rust workspace/std, Java class/interface/JDK. Fast gate13/13.
- Remaining: S5 native readability commit and final bundled self-checkout origin regression fix. Open external checks: protected DSE endpoint, NSIS artifact, full pre-merge check.

## S5 complete
- Native readability endpoints use scoped unopened samples, never didOpen them, and compare native Rust VFS text or fixed Java-helper digest against editor-visible text. Confirmed mismatch shows selected executable and Copy path; inconclusive does not assert success. No project plaintext shadow copies.
- Exact S5 navigation74/peer25/transport37 and fast13/13 passed. Full real-server matrix passed with zero skips, including both native normal-readable/altered-blocked cases against the current private Java payload.
- Remaining: final narrow bundled self-checkout origin regression and acceptance ledger. External gaps remain actual protected endpoint, NSIS artifact, and full check before main merge.

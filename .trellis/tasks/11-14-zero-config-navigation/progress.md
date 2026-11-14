# Progress

## Done
- Read the full PRD and linked 11-05 navigation PRD/design/DSE and LSP design/tool inventory/wire contract; followed owner CLAUDE/AGENTS and Trellis layer rules.
- S1: provisioning order, pinned outside-asar TS/Python resources, trusted desktop executable in Node mode, project compiler preference, project-launcher rejection. Commit `3fb42f5` — `feat(navigation): bundle zero-setup TypeScript and Python servers`.
- S2: verified managed online/offline installs, proxy/cancel/progress, atomic repair/removal, trusted rustup components, inline Install/retry, Mac-style grouped Settings. Commit `c038c60` — `feat(navigation): add verified managed installs and inline setup`.
- S3: Maven offline/default and online policy, remembered Gradle consent, bounded import, local Java source/decompiler extension, all-language read-only grants, Project Files/Pane library tabs. Commit `911d774` — `feat(navigation): import Java projects and open read-only libraries`.
- S4: distinct Type Definition/Implementation methods/capabilities, Python local/Poetry environment discovery, TS aliases. Commit `7450358` — `feat(navigation): add semantic actions and Python environment discovery`.
- S5: native unopened-file readability checks, confirmed mismatch feedback with selected executable/Copy path, no plaintext shadow copies. Commit `2a07cec` — `feat(navigation): check native access to unopened source files`.
- Final integration: exact canonical application executable/server exceptions support opening the app as a project; arbitrary project launchers stay rejected. Bundled TS declarations get read-only grants even inside the project. Real-server reproductions identified both causes before correction.

## Verification completed
- Every step passed fast13/13 and changed Rust module tests. Exact snapshots: S1 navigation43; S2 navigation67/transport37/peer25/service337; S3 navigation69/environment29/transport37/peer25/service337; S4 navigation71/peer25/transport37; S5 navigation74/peer25/transport37.
- Final source: navigation **76/76**, fresh runtime built/copied, `npm run check:fast -- --working-tree` **13/13**. Logs: bundled-final-rust-tests.log, bundled-final-runtime-build.log, bundled-final-check-fast.log.
- Real HTTP fixture: corrupt hash rejected, staging cleaned, cancellation/repair, pinned Rust/private Java installed, then Rust/plain-Java cross-file definitions succeeded. Official downloads and hashes verified; current manifests are pins.md and pins-bundled.md.
- Real semantic matrix passed **all five languages, zero skips**: TS aliases/declarations/type/implementation, JS imports, Python venv package, Rust workspace/std, Java class/interface/JDK. Both native normal-readable and altered-text-blocked checks passed.
- Real offline Maven no-source decompilation, local attached-source marker, and Gradle dependency navigation passed with isolated seeded caches and no host JAVA_HOME/Java PATH for the product. Host JDK compiled only the fixed QA dependency before runtime startup.
- Final legacy runtime matrix passed all five languages without skips (final-editor-navigation-runtime.log). Integrated Electron passed real TS dirty-buffer/back/undo, symbols and setup UI (final-editor-navigation-integrated.log). Legacy editor/host probes passed. Ctrl+Alt+B remains sidebar; Ctrl+Shift+F12 is Type Definition; Implementation is in the context menu.
- Simulated installed resources: real TS wrapper/tsserver/Pyright ran as exact ThreadTerm.exe in Node mode with isolated PATH, no pre-action servers, cross-file results, read-only Array declaration and release cleanup. Both external-project and application-project modes passed (bundled-outside-final.log, bundled-self-final.log). This copied resources-layout simulation is not an installer certification.
- Actual UI passed grouped Settings in both themes at1280/1440/1920, offline picker, inline progress/retry, Gradle consent and copy-path feedback. Root inspected Settings/Project Files screenshots. Project Files/Pane library probes passed no write/persistence, scope cleanup and dirty source/undo; Project Files also checks focus and exact caret retention.

## Deliberate Java payload adjustment
- The literal JRE-only payload failed real Gradle8 import with JAVA_COMPILER missing. The same-version private Temurin **JDK archive** supplies runtime/compiler modules without a system Java installation. The new temurin-java store requires java.exe and javac.exe. Current version/hash is in pins.md; the JRE-only pin is superseded.
- JDT attempted lazy Maven Central source lookup despite offline import. A live JVM stack pinpointed it. The embedded local-only provider preserves local attachments and decompiles locally; a required startup handshake rejects an inactive extension before semantic access.

## Dependency incident and mandatory rule
- Delegated npm ci --ignore-scripts ran while tt-nav/node_modules contained junctions into owner main node_modules, including scoped folders. npm moved144 real scoped packages aside and deleted main providers/claude-sdk/node_modules/esbuild. Owner reports Claude repaired main and npm ls is clean.
- Checking only the dependency root was insufficient. tt-nav now has a real local install. No dependency mutation ran after owner repair; recursive audit found only internal tt-nav workspace links. Exact package/lock pins match local install; npm ls is clean.
- Before **every npm install/ci/uninstall/prune**, recursively inspect node_modules and nested workspace dependency roots for reparse points, resolve every target, and refuse mutation if any target is outside tt-nav. Never run these mutations in another directory/worktree. Maintain package.json/lock here; owner will npm ci after merge. Do not attempt further owner-checkout repair.

## Remaining and open issues
- S1–S5 implementation/local acceptance are done. Final integration and this evidence ledger accompany the final follow-up commit; no merge/deployment requested.
- Actual protected DSE endpoint requires owner-machine validation. The local controlled mismatch is not encryption-driver certification.
- Full installed NSIS/asar artifact remains untested; resource-layout simulation passed. Full npm run check is required before main merge under the stacked-branch exception.
- Standalone rust-analyzer does not install Rust compiler/Cargo. Workspace/std acceptance used an existing trusted toolchain/rust-src. Offline Gradle needs a trusted distribution and seeded caches; fixture used8.14. Real release cleanup was checked; five-minute idle deadline is unit-tested.
- No worktree CodeGraph index/full Trellis configuration: explicit main-index queries are read-only; broad overload/.maintenance matches are explained in validation.md. Source/task edits stayed in tt-nav; shared Rust cache used only the explicitly authorized main runtime/target.

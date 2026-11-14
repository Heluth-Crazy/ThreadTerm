# Validation ledger

## S1
- Desktop typecheck and desktop build passed (worker).
- Bundled tarballs were downloaded to tt-nav/qa/results and verified against package-lock SHA-512 integrity; SHA-256 recorded in pins-bundled.md.
- Rust round 1 compile failure was pinpointed: a new adapter test referenced a private helper outside its test module. Fixed the test to create its own launcher fixture.
- An accidentally declared S3 module exposed two `Option::or_else` closure errors during S1 testing. The worker fixed both; the module is deferred to S3 so S1 stays independently reviewable.
- Navigation Rust round 4 passed 43/43. The final run includes the additional Java/JS entry-point origin validation and the finalized dependency feature graph.
- Final S1 Rust run passed 43/43. Fast gate initially pinpointed plain-Node startup tests lacking Electron's app object; the Electron-only metadata guard fixed both, and the focused replay suite passed 32/32. Full fast gate rerun is pending below.
- Full S1 fast gate rerun passed 13/13; renderer unit tests 1,259 passed. S1 real bundled probe awaits the fresh runtime build.
- CodeGraph affected output includes 355 files, including unrelated overloads and `.maintenance/reconcile-*` duplicates from the main index. Those copies are not part of this worktree. The fast gate covers the present JS suites; focused navigation Rust tests cover the changed module. Full Rust/product gate remains required before merge.

## Environment
- Rust: one build at a time, CARGO_BUILD_JOBS=1, CARGO_PROFILE_DEV_DEBUG=line-tables-only, shared explicitly authorized CARGO_TARGET_DIR; tests single-threaded.
- Electron probes use dedicated tt-qa-temp TEMP/TMP. No image-name process kills.
- Actual protected-endpoint DSE behavior cannot be established by local fixtures.

## S2–S5 shared Rust batch
- All runtime changes were written before the shared test batch. Initial compiler errors were pinpointed to API ownership/lifetime/type mismatches and fixed; no unexplained or intermittent failure was retried at the same scope.
- Two focused new tests exposed missing library file identity and malformed JDT progress acceptance. Both causes are recorded in impact-runtime-integration.md and fixed.
- `cargo test --lib editor_navigation -- --test-threads=1`: **67 passed**.
- Cross-layer `transport`, `peer`, and `service` filters: **37, 25, and 337 passed**, respectively, run sequentially with the same single-job environment.
- Real managed provisioning/semantic/import and final UI probes remain pending the one fresh top-of-stack runtime build.
- Full fast gate passed **13/13** after updating one setup-guidance assertion (Install replaces the old requirement to install a VS Code extension).
- Actual Electron zero-config UI probe passed all five scenarios and captured both themes at 1280/1440/1920. Root inspected the 1440 light/dark screenshots. Actual pane-host library probe passed read-only active tabs, dirty source/undo, no writes, scope cleanup, and no persisted layout changes.
- UI investigation reached level 2: FileWorkspace temporarily disables navigation while switching files. Resetting DSE feedback on that transient flag hid confirmed warnings; feedback now follows the native context. The pane visited-editor cleanup also needed to retain ephemeral library IDs. Focus and fixture prerequisites were corrected without weakening the UI assertions.

## S3 exact snapshot
- Navigation69, environment29, transport37, peer25, service337 tests passed single-threaded; final bounded Gradle profile retested navigation69 and runtime rebuilt.
- Fast gate13/13. Actual Project Files/Pane readonly-tab probes passed, including source focus/caret/undo; six Settings screenshots and source-library UI inspected.
- Official Java archive205421281 bytes hash verified, real managed install/corruption/cancel/repair passed. Offline Maven decompiled + attached source and Gradle class targets passed with no host JAVA_HOME/Java PATH.
- Simulated installed-resource layout ran TS/Python/tsserver as ThreadTerm.exe under resources/language-tools; zero pre-action processes and release cleanup passed.
- Investigations followed pinpoints and widened traces: missing TokioIO driver, malformed JDT hash, extra library wire field, multiline readability validation, JVM banner parsing, Maven cache prerequisite, lazy source HTTP via JVM thread dump, Gradle compiler requirement, JVM-argument list type, and Project Files focus. No timeout increase or unexplained retry was used as a fix.

## S4 exact snapshot
- Rust navigation71/peer25/transport37 and fast13/13 passed. Real semantic probe passed all five languages with no skips; the S4 snapshot excludes S5 readability calls deliberately.

## S5 exact snapshot
- Navigation74/peer25/transport37; fast13/13. Full semantic + native readability matrix passed with zero skips on the rebuilt/copied binary. Native checks compare unopened files before sync; altered supplied text triggers the exact executable warning for Rust and Java. This is a controlled mismatch fixture, not a protected endpoint certification.

## Final integration source
- Reproduced bundled tools rejected when application files sit inside the project, then reproduced bundled TS Array declarations classified as editable source. Exact trusted-file exceptions and exact application library roots fix those causes; arbitrary project-launcher rejection stays tested.
- Navigation76/76, fresh runtime build/copy and fast13/13 passed. Real bundled resource probes passed self-project and external-project modes, ThreadTerm.exe wrapper/tsserver/Pyright identity, and read-only standard-library content.
- Legacy full-five-language matrix has no skips/failures; integrated Electron passed dirty-buffer navigation/undo, symbols and setup UI. Logs: bundled-final-*.log, bundled-self-final.log, bundled-outside-final.log, final-editor-navigation-runtime.log, final-editor-navigation-integrated.log.
- Final affected list includes150 tests from main-index broad overloads/maintenance copies. Present JS suites passed fast; changed Rust navigation passed76. Full-product checks remain the explicit pre-merge gate. Earlier pending entries above are historical, superseded by progress.md and this section.

# Runtime integration impact record

Before editing, root ran `codegraph impact <symbol> -d 2 -p D:/project/ThreadTerm/ThreadTerm-v3` for the following symbols; raw output is retained locally in impact-s2.txt through impact-s5.txt and the compile/library-fix ledgers. The main index has maintenance duplicates and overloaded names; only the tt-nav source paths below were edited.

| Step | Symbols and callers | Affected boundary / risk |
| --- | --- | --- |
| S2 | Manager/new/dispatch/disconnect/shutdown/configuration_value/refresh_detection; adapters managed_tool_path/tool_metadata; request_lane; DESKTOP_EDITOR_NAVIGATION_METHODS | EditorNavigation forwards to Manager. Provisioning is dispatched before ordinary methods, bounded to one background operation, principal-owned cancellation and fixed host-local store. No language service starts on install/configuration. Runtime transport/peer lists explicitly admit supported desktop methods. |
| S3 | NavigationContext/new/definition/read_target/project_policy/prepare/initialize_context; ProjectPolicy/java_launch; libraries normalize_result/grant_file/grant_jdt/read_file/GrantedTarget/file_identity; Rust profile and its existing adapter test; RuntimeService dispatch | Project/worktree authority is resolved before policy or target access. Consent is canonical-project scoped; Maven defaults offline and Gradle wrappers stay disabled. Per-result grants retain exact canonical file identity, size bounds, and context/principal authority. No write API is added. |
| S3 transport | Transport/read_loop/observe_java_startup/wait_for_java_ready/startup_message/stop plus fake-framed tests | Java status accepts only bounded Starting or exact ServiceReady notifications; bounded wait wakes on disconnect/stop. Manager keeps preparation status until the server is ready. Worker-specific ledger records primary JDT source. |
| S4 | ContextState/definition/install/initialize_context/resolve/python; python_settings/site_package_roots/poetry_prefix; request_lane and desktop allowlist | Definition/type/implementation use fixed distinct LSP methods and capability flags, retaining UTF-16 validation/cancel/stale fences. Venv and exact-project Poetry roots are data-only discovery; no interpreter or project launcher is executed. |
| S5 | NavigationContext/new/status/dispatch/check_readability/initialize_context; java_digest/write_helper; request_lane and desktop allowlist | Only an authenticated context can check a scoped unopened file. Rust returns its own VFS text; the selected Java executable reads a fixed helper's one authorized argument. Sample plaintext is never sent with didOpen or copied to disk. Mismatch exposes only the already-selected executable path. |

New symbols had no indexed callers. Scoped text searches confirmed their integration points rather than treating empty graph results as unused. No rename/deletion relied on an empty caller set.

## Pinpointed validation fixes
- Archive API returned an owned PathBuf; removed an obsolete mapping. Bound TAR archive lifetime to its entries iterator. Made cancellation completion's match exhaustive. Corrected a Python JSON/string assertion. These were compiler-diagnosed causes, fixed at level 1.
- A replaced library file initially retained path-only authority. The focused swapped-target test reproduced it; grants now store an OS file identity and the bounded read validates the opened handle against it.
- Malformed ServiceReady text initially appeared as progress. Its framed-notification test reproduced it; malformed readiness is now ignored.
- The complete navigation module passed 67/67 after both fixes. Broader transport/peer/service tests passed 37/25/337 respectively.

## Managed HTTP and removal follow-up (level 2)
- Before edits, impact/callees queries covered download_checked, install_components, Provisioning/run_install/complete, Manager dispatch and EditorNavigationSettings; raw output is retained in managed-level2*.txt. Callers are explicit provisioning RPCs, Settings, and inline Install.
- Captured real runtime stderr pinpointed Tokio IO disabled, reproduced by a local HTTP test. enable_all fixes the downloader. An RAII staging guard and catch_unwind make worker failures clean and terminal rather than leaving admission locked.
- Detection invalidation now consumes completed operations on every navigation dispatch, including when Settings was closed mid-operation. Settings polls asynchronous Remove to completion, preserves Advanced edits, and polls pending compatibility detection.
- Navigation module passed 70/70 after all lifecycle changes.

- Java HTTP probe failed deterministically because the JDT hash constant contained only 63 hexadecimal characters (missing `5` after `2a`). Widened through installer/controller/fixture and compared the archive with the official Eclipse adjacent checksum endpoint. Both match `2a5bbe55ec91b4325392050dc422cead3220a2459b3766be35e1fff45b4a50d9`. Correcting the pin and adding format validation for every source pin; impact output retained in managed-java-level3.txt.

## QA environment isolation
- Impact on environment initialize reaches runtime main/environment/provider callers (broad overload output retained in impact-qa-environment.txt). Existing Windows refresh deliberately prefers registry PATH/TEMP, which defeats fixture isolation. Add an explicit debug-only inherited-environment flag at initialization; release builds ignore it. No production environment policy changes. Probe startup functions set the flag; tests cover environment and editor_navigation sequentially.

- Real TS .d.ts navigation exposed a cross-layer defect: granted targets emitted an extra `external` property rejected by the strict protocol schema. Impact traced normalize_result/wire_value and the manager/protocol boundary (impact-library-wire-final.txt). Removed the unsupported property; readOnly+opaque targetId retain the existing authority contract, with an exact wire-field bound in the grant test. Investigation reached level 3 and real semantic probe will revalidate the boundary.

- Semantic probe passed TS path aliases, type/implementation, TS .d.ts and Python venv library reads, then exposed checkReadability using the identifier validator on source text (rejecting all newlines/tabs). Reused sync’s string extraction plus lsp::document’s size/path validation; added multiline/empty/oversize regression test. Native probe remains unopened and never receives didOpen. Impact recorded in impact-readability-validation.txt.

- Offline Java import probe was stopped by its exact QA PIDs after a configuration trace pinpointed private Java21 misdetected as Java8. java -version prefixes `Picked up JAVA_TOOL_OPTIONS`; the old parser grabbed the digit in the isolated home path. Added banner-aware parsing while retaining plain release/Equinox version parsing, and a focused warning-prefix regression. Main-index impact/callers retained in impact-java-version.txt. No owner processes were stopped.

## Pinpointed Java offline source discovery
- Investigation level 3 captured a live JVM stack: definition → searchDecompiledSources → SourceContentProvider → MavenSourceDownloader → MavenCentralIdentifier → DNS/HTTP. The timeout is lazy source discovery that bypasses JDT’s eager-download preference; no transport race and no timeout increase. Primary JDT sources and independent review confirm this.
- Added an embedded local-only OSGi content provider: existing buffer first, direct FernFlower decompiler second; null/errors/cancellation return non-null empty content to prevent fallback. Explicit provider priorities1/2/3 avoid JDT comparator overflow. A fixed zero-argument health command verifies linkage and preference ordering and rejects unknown higher-priority providers before the context becomes ready. Bundles path is fixed private application code, never project input.
- Impact on initialize_context/ProjectPolicy and plugin SPI recorded in impact-java-local-content.txt / impact-java-sources.md. Build uses pinned JRE+ECJ and fresh output; no system JDK install, no destructive cleanup, no plaintext project copies.

## Gradle compiler requirement (pinpointed level 3)
- The final Gradle JDT log reports Toolchain installation private Temurin JRE does not provide JAVA_COMPILER. Gradle8 queries compiler capabilities even for its Eclipse import model. The explicit trusted JDK used by the QA warm build cannot fix product import under the private JRE.
- Widen Java provisioning from the JRE-only archive to the same version’s official JDK ZIP (runtime plus private compiler modules); users still install no system JDK. This is a deliberate payload-size deviation from literal R1 JRE-only wording, required to satisfy R2 Gradle functionality. GitHub official release API pin: 205421281 bytes, SHA256 a4dbaa05fca4bd89d84584e58c459bd732efebb1722af80ab13c6516832004f9. The three-archive offline shape is unchanged.
- Impact ManagedTool/installer component/payload validation retained in impact-private-java-compiler.txt. New store ID temurin-java prevents reusing an insufficient old JRE-only payload. Archive validation and activation require both java.exe and javac.exe in one payload.

- Final profile review against JDT Preferences confirmed Gradle JVM arguments are a list, not a single command string. Corrected the wire shape to two arguments and capped Gradle workers at1. Regression assertions require both arrays. This preserves the promised heap/worker limits rather than relying on Gradle defaults. No lookup timeout was widened.

## Bundled tools inside application projects
- Final audit pinpointed validate_server_origin rejecting trusted desktop/bundled files when the opened project is the app checkout (including worktree node_modules junctions into it). Main-index impact before edit retained in impact-self-bundled.txt; actual callers are resolve(program) and absolute JS/JAR arguments.
- New resource-layout self-project mode puts the executable and bundled entries below the registered root, reproducing the exact rejection. Fixed exceptions will compare only the exact canonical desktop-supplied executable and two fixed bundle entries, never the bundle directory. Arbitrary project launchers remain rejected. No global environment mutation is needed in the helper regression test.

- The expanded real self-project probe then exposed bundled TypeScript standard-library targets returning editable relative paths: the library root list included bundled typeshed but omitted bundled TypeScript/lib. Added that exact application library root (not all resources), so both external and nested app-library targets receive read-only grants. Helper regression covers classification without mutating process environment; native probe requires Array declaration content through readTarget.

## Final evidence-only documentation update
- Before editing progress.md, validation.md and pins.md, main-index impact returned no relevant documentation symbols (progress.md matched unrelated splash PROGRESS_MS); impact-runtime-integration.md and pins.md had no matching symbols. These are task prose only, with no runtime callers. Risk: stale or overstated acceptance claims; replace pending claims with the actual final evidence and retain explicit external gaps.
- Final affected-bundled-final.txt lists 150 tests because the main index includes generic overloads and .maintenance duplicates. Present JS test suites pass via check:fast; changed navigation modules pass 76/76. Full Rust/product gate remains the explicit pre-merge requirement.

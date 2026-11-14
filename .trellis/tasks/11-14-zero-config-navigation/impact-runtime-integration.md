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

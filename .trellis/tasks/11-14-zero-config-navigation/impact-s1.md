# S1 pre-edit impact review

All queries used `codegraph impact <symbol> -d 2 -p D:/project/ThreadTerm/ThreadTerm-v3` before edits. Raw output remains in local `impact-s1.txt` and `trace-s1-desktop.txt`.

| Changed symbols | Callers / affected files | Risk and validation |
| --- | --- | --- |
| Launch, resolve, typescript, python, executable, find_java, jdtls_root, detect_quick | manager initialize_context; adapter detect/detect_quick; adapter tests | Tool precedence and executable identity. Preserve explicit paths, fixed arguments, bounded startup and lazy process creation. Test existing profiles and project-launcher rejection. |
| Transport::spawn / new spawn_with_environment | initialize_context and transport cleanup/stdio tests | Child environment and owned process trees. Preserve original spawn wrapper for test/native callers. Existing stop/cancel/framing tests pass. |
| initialize_context | startup_worker → Manager::start | Forward only adapter-owned environment; no renderer arguments/environment. |
| launchRuntimeIfNeeded | RuntimeClient::connectAndAuthenticate → request; startup/replay tests | Trusted Electron metadata and plain-Node test compatibility. Focused replay tests reproduce and confirm the app-object guard fix. |
| New bundle_root, bundled_entry, server_command, managed_tool_path, validate_server_origin and bundle test | No indexed callers (new symbols); text search confirms adapter-only usage | Fixed resource entries, no project launcher or runtime jar/script inside project; compiler library data is permitted. |

The main index includes maintenance duplicates and name-overloaded unrelated symbols. They are not edits in this worktree. `affected-s1.txt` records the complete affected output; applicable JS checks run through check:fast and navigation Rust tests run single-threaded.

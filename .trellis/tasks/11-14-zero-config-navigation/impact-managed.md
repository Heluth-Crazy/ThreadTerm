# Managed installer impact

2026-11-14 — before adding the isolated `managed` module, ran:

```text
codegraph impact EditorNavigation -p D:/project/ThreadTerm/ThreadTerm-v3 -d 2
codegraph explore "EditorNavigation manager dispatch navigation configuration" -p D:/project/ThreadTerm/ThreadTerm-v3
```

The main index identified `EditorNavigation::dispatch` → `Manager::dispatch` and the renderer/protocol configuration callers. The new module has no call sites until the owning manager integration adds the explicit install methods. Risk is limited to that integration: installs must run in a bounded background operation and must not hold the manager/configuration locks or start an LSP service.

The index is for the owner worktree; the task worktree has no local `.codegraph` index. No indexed existing symbol was edited by this subtask.

2026-11-14 — before adding the isolated Java readability helper, ran impact on
`java_launch` and `CommandSpec`. `java_launch` reaches the Java adapter and
navigation resolve path; `CommandSpec` has broad provider callers. The helper
does not alter either symbol: manager integration calls its narrow
`java_digest(executable, project_file, private_data)` function only after a
semantic action and root/scope validation. It uses the existing owned Windows
command-output job with a three-second bound, writes only fixed class bytes to
private runtime data, and never copies project source content.

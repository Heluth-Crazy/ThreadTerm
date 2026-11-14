# UI and protocol impact record

The worktree has no local CodeGraph index. Commands ran against the owner's indexed worktree before editing:

- `codegraph impact -p D:/project/ThreadTerm/ThreadTerm-v3 EditorNavigationPanel -d 2`: isolated panel component.
- `... useEditorNavigation -d 2`: `FileWorkspaceInstance` and `FileWorkspace` consume it; preserve focused editor scoping and typed open fence.
- `... navigationKey -d 2`: used by the hook, FileWorkspace, SessionWorkspace and `editorNavigation.test.ts`; extend only unused conventional modifiers.
- `... EditorNavigationDetectedTool -d 2`: contained to protocol configuration/result types.
- `... validateRequest -d 2`: shared protocol and local-file consumers; retain strict schema plus request/result validation for every new method.

Risk: new installer endpoints must remain narrow and cannot accept executable paths, commands, environments, or arbitrary arguments. Archive paths are solely native-picker results and validation bounds count, size and control characters. Existing semantic actions retain their owner/root/text generation fence.

S3 extension: `EditorNavigationTarget` impacts only protocol request/result mapping. `CodeEditor` is also used by `FileWorkspace`; the new library viewer uses its read-only mode with no save/change callbacks and never enters workspace file state or filesystem APIs. Result-bound opaque `targetId` is mandatory before the renderer can request library content.

S5 extension: `useEditorNavigation` retains FileWorkspace's scope fence. The renderer gets a candidate only through scoped `filesystem.files` and `filesystem.read`, then passes that exact ThreadTerm-visible text to the runtime. It does not call a native filesystem API or create a plaintext copy. Only a runtime-confirmed `blocked` state is surfaced as DSE guidance; `inconclusive` stays neutral.

S2 installer update: `codegraph impact validateRequest -d 2 -p D:/project/ThreadTerm/ThreadTerm-v3` listed the shared request validator and protocol contracts plus local-file transport consumers. The change remains inside the `editorNavigation.install` branch: Rust still accepts exactly one selected archive, while Java accepts exactly three (JRE, JDT LS, Lombok). The maximum is bounded at three, and every path remains a validated scoped native-picker result.

S2 inline prompt: `codegraph impact useEditorNavigation -d 2 -p D:/project/ThreadTerm/ThreadTerm-v3` identified `FileWorkspaceInstance` and `FileWorkspace` as the consumers. The prompt is fenced by the originating action's existing `current()` closure, clears on file/text/scope/focus changes, and only retries after a ready install while that closure remains current. It accepts no executable path or arbitrary command: installer requests contain only the managed Rust or Java identifier.

S3 library tabs: CodeGraph impacts for `FileWorkspace`, `PaneWorkspace`, `WorkspaceTabBar`, `SessionWorkspace`, and `App` show the route is renderer-local but has all workbench hosts as callers. The planned `EphemeralLibraryTab` map is owned by `PaneWorkspace`, is excluded from its `PaneLayout` `onChange` persistence path, and contains no native grant/token. Its reader is `CodeEditor` read-only; no filesystem/draft/save/agent surface is passed through. Standalone FileWorkspace callers keep the existing readonly dialog fallback.

Library-tab hardening: reran `codegraph impact PaneWorkspace -d 2 -p D:/project/ThreadTerm/ThreadTerm-v3`. Ephemeral state now clears across machine, project-path, and owner-session scope changes, has a 20-tab/8 MiB cap with oldest eviction and same-pane path/content dedupe, and library tabs are not draggable because persistent-layout reorder intentionally does not see them.
ℹ Symbol "editor-navigation-zero-config-ui" not found

Impact of changing "useEditorNavigation" — 8 affected symbols:

renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19

renderer/src/components/FileWorkspace.tsx
  function    FileWorkspaceInstance:135
  file        FileWorkspace.tsx:1
  function    FileWorkspace:131

.maintenance/reconcile-4c72938/renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19

.maintenance/reconcile-4c72938/renderer/src/components/FileWorkspace.tsx
  function    FileWorkspaceInstance:127
  function    FileWorkspace:123
  file        FileWorkspace.tsx:1


Impact of changing "useEditorNavigation" — 8 affected symbols:

renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19

renderer/src/components/FileWorkspace.tsx
  function    FileWorkspaceInstance:135
  file        FileWorkspace.tsx:1
  function    FileWorkspace:131

.maintenance/reconcile-4c72938/renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19

.maintenance/reconcile-4c72938/renderer/src/components/FileWorkspace.tsx
  function    FileWorkspaceInstance:127
  function    FileWorkspace:123
  file        FileWorkspace.tsx:1

ℹ Symbol "editor-navigation-library-tabs" not found

Impact of changing "Pane" — 5 affected symbols:

.maintenance/reconcile-4c72938/qa/pane-corners-visual.mjs
  function    pane:28
  function    radiusSnapshot:41
  file        pane-corners-visual.mjs:1
  function    paneShot:59
  function    resizePane:61


Impact of changing "activateTab" — 5 affected symbols:

qa/external-files-visual.mjs
  function    activateTab:206
  file        external-files-visual.mjs:1

.maintenance/reconcile-4c72938/qa/external-files-visual.mjs
  function    activateTab:206
  file        external-files-visual.mjs:1

qa/office-sheet-app.mjs
  function    activateTab:236


Impact of changing "navigationError" — 12 affected symbols:

renderer/src/editorNavigation.ts
  function    navigationError:97

renderer/src/components/EditorNavigationPanel.tsx
  function    EditorNavigationSettings:30
  file        EditorNavigationPanel.tsx:1

renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19
  file        useEditorNavigation.tsx:1

renderer/src/editorNavigation.test.ts
  file        editorNavigation.test.ts:1

.maintenance/reconcile-4c72938/renderer/src/editorNavigation.ts
  function    navigationError:97

.maintenance/reconcile-4c72938/renderer/src/components/EditorNavigationPanel.tsx
  function    EditorNavigationSettings:30
  file        EditorNavigationPanel.tsx:1

.maintenance/reconcile-4c72938/renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19
  file        useEditorNavigation.tsx:1

.maintenance/reconcile-4c72938/renderer/src/editorNavigation.test.ts
  file        editorNavigation.test.ts:1

ℹ Symbol "editor-navigation-library-tabs" not found

Impact of changing "setup failures read as plain guidance instead of runtime codes" — 4 affected symbols:

runtime/src/git_read.rs
  method      read:2205

runtime/src/editor_navigation/transport.rs
  function    drain_stderr:812
  method      spawn:58
  function    eof_and_stderr_are_bounded:1213

Impact of changing "EditorNavigationSettings" — 10 affected symbols:

renderer/src/components/EditorNavigationPanel.tsx
  function    EditorNavigationSettings:30

renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19
  file        useEditorNavigation.tsx:1

renderer/src/components/FileWorkspace.tsx
  function    FileWorkspaceInstance:135
  file        FileWorkspace.tsx:1

.maintenance/reconcile-4c72938/renderer/src/components/EditorNavigationPanel.tsx
  function    EditorNavigationSettings:30

.maintenance/reconcile-4c72938/renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19
  file        useEditorNavigation.tsx:1

.maintenance/reconcile-4c72938/renderer/src/components/FileWorkspace.tsx
  function    FileWorkspaceInstance:127
  file        FileWorkspace.tsx:1


Impact of changing "EditorNavigationSettings" — 10 affected symbols:

renderer/src/components/EditorNavigationPanel.tsx
  function    EditorNavigationSettings:30

renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19
  file        useEditorNavigation.tsx:1

renderer/src/components/FileWorkspace.tsx
  function    FileWorkspaceInstance:135
  file        FileWorkspace.tsx:1

.maintenance/reconcile-4c72938/renderer/src/components/EditorNavigationPanel.tsx
  function    EditorNavigationSettings:30

.maintenance/reconcile-4c72938/renderer/src/components/useEditorNavigation.tsx
  function    useEditorNavigation:19
  file        useEditorNavigation.tsx:1

.maintenance/reconcile-4c72938/renderer/src/components/FileWorkspace.tsx
  function    FileWorkspaceInstance:127
  file        FileWorkspace.tsx:1

## Legacy host probe follow-up
- Level 3 graph/host trace retained in hosts-level3.txt. The parent probe expected Ctrl+B outside the editor to toggle the side bar, but the unchanged feat/mac-style WorkbenchSideBar uses Ctrl+Alt+B (also visible in the failing capture’s button title). Updated QA to retain the no-semantic Ctrl+B assertion and toggle the side bar with its current shortcut. No production shortcut change.
- Async Remove probe initially used a nested-scoped Playwright `has` locator; capture proved Install was visible. Corrected that selector; final zero-config UI passed all five scenarios.

## 2026-11-14 (Claude review) — Code navigation dialog in the Settings › Agents grammar
- Owner reference: Settings › Agents is the best-looking page; controls inside outlined boxes are ghosts.
- `EditorNavigationSettings` (impact: useEditorNavigation → FileWorkspaceInstance; render only, props unchanged).
  One card per concern; one line per language with the state at the end (Ready / Not installed / Downloading n% /
  Unavailable), at most one primary button (Install, or Cancel while it runs); Repair, Install from file…, Use a
  custom location… and Remove moved under ⋯ (`showContextMenu`). Switches replace the two checkboxes; Gradle is a
  three-state popup (Ask first / Allow / Don't import). The file-compatibility note is rewritten without jargon.
- `qa/editor-navigation-zero-config-ui.mjs` opens ⋯ for Install from file… and Remove; PASS.

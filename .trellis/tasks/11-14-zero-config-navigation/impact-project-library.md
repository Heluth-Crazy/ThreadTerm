# Project Files library tabs — impact record

## Scope

Renderer-only change to `ProjectOverview`. The normal Project Files surface will
retain its mounted `FileWorkspace` as the editable source and render opened
library documents as in-memory, read-only tabs. No protocol, runtime,
workspace-layout persistence, draft, agent, or external-file path changes are
in scope.

## Graph impact (before edit)

`codegraph.cmd impact ProjectOverview -d 2 -p D:\\project\\ThreadTerm\\ThreadTerm-v3`
reported `ProjectOverview` itself plus `renderer/src/App.tsx` (`App`,
`MachineApp`) as the only current-worktree callers/affected renderer symbols.
The adjacent `FileWorkspace` is a broad shared surface (ProjectOverview,
PaneWorkspace, SettingsTools, QA fixtures, and App); it is deliberately not
changed. `PaneWorkspace` already contains the intended ephemeral-library tab
pattern, including a 20-tab / 8 MiB cap and read-only `CodeEditor` rendering.

## Risk and containment

Risk is local UI state accidentally becoming persistent or replacing the
source `FileWorkspace`, which would lose dirty/undo state. The implementation
will keep source mounted, scope library tabs only to this component, clear them
on scope change/unmount, and only open documents supplied by the existing
`FileWorkspace.onOpenLibrary` callback. Reusing `WorkspaceTabBar` presentation
and `CodeEditor` behavior avoids a new visual or storage path.

## Review follow-up impact (before edit)

The owner-worktree index does not yet contain the new
`ProjectNavigationFiles` symbol, so its impact query returned "not found".
The repeated `ProjectOverview` impact is unchanged: only `App` / `MachineApp`
are callers at depth two. The follow-up stays within the new wrapper and the
existing overview wire-up. It uses the existing `pane-card`, `pane-body`, and
`pane-tab-surface` layout contract; risk is limited to retained editor sizing
and stale reveal coordinates, with no new persistence boundary.

## Focus follow-up impact (before edit)

The new wrapper remains absent from the owner index; `FileWorkspace` impact is
the previously recorded shared surface, but it will not be modified. The
focused probe establishes that tab selection must transfer focus from the tab
button to the active editor. The wrapper will drive the existing
`FileWorkspace.reveal` and `CodeEditor.reveal` focus effects using only
in-memory activation tokens. Risk is focus timing only; source/libraries remain
mounted and no document or layout state is written.

## Selection-preserving focus follow-up (before edit)

The owner index still has no wrapper symbol; the shared `FileWorkspace` impact
remains recorded but is owned by the root and will not be changed here. The
wrapper will replace synthetic reveal coordinates with the new optional
`focusKey` props supplied by the root. This fences focus after a visible frame
without altering CodeMirror selection, source document identity, or library
navigation reveal positions.

Root focus follow-up: the tightened actual Project Files probe reproduced focus staying on the tab. Source reveal-to-line1 would reset selection and is not acceptable. CodeGraph impact CodeEditor/FileWorkspace (impact-library-focus.txt) reaches all source editor hosts; add optional focusKey forwarded to CodeEditor, using its EditorView.focus only after the panel becomes visible. No selection/history/value changes; defaults preserve all callers. Probe will require focus and caret retention plus undo.

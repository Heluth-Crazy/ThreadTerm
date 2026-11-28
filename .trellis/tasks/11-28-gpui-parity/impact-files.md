# P3 files impact

## Scope

`Workbench::open_file`, file-tree state, and the file-detail rendering path in
`native/threadterm-workbench`.

## Callers and affected paths

- `Workbench::open_file` is reached from the Files tree, workspace-search hits,
  source-control rows, and agent-change review rows. It must retain unsaved
  buffers while moving between files and keep the Files tree visible.
- `Workbench::refresh` reloads the current target or expanded tree folders. A
  tree collapse therefore must preserve the root listing and clear only nested
  expansion state.
- `Workbench::leave_detail` owns draft retention. Closing a file must route
  through it before replacing the detail target.

## Risk

The changes keep the existing request ticket key and draft map so a late file
read cannot overwrite a newer selection. File creation uses the established
`filesystem.create` mutation path and refreshes after the runtime completes.

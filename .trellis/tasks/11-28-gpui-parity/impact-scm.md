# P3 Source Control and Agent Changes impact

## Traced symbols

- `Workbench::scm_ui` renders the Source Control panel and invokes `commit`,
  `stage`, `begin_discard`, `open_diff`, branch loading, and branch checkout.
- `Workbench::review_ui` renders Agent Changes and invokes `review_checkpoint`
  and `open_diff`.
- `Workbench::mutation` is the shared ordered mutation path. It refreshes the
  visible view after a completed operation.
- `Workbench::load_review` selects a ready checkpoint and requests its files.
- `Workbench::refresh` calls `load_status` for Source Control and `load_review`
  for Agent Changes.

## Affected callers and risk

`Workbench::render` dispatches both UI methods. `Workbench::commit` is also
called by the Ctrl+Enter subscription. The panel is the only caller of the
other interaction methods. Replacing the rendering methods must preserve those
calls and must use the existing `request` ticket keys so late RPC responses
cannot update a newly selected scope or checkpoint. The new checkpoint action
requires a session-scoped RPC and therefore cannot use the project-scoped
`mutation` helper unchanged.

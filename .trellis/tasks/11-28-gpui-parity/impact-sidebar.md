CodeGraph was unavailable in this worktree, so this impact record uses source tracing.

- `sidebar::Tree::rows` feeds `Shell::tree` in `shell/catalogue.rs`. Risk is changing the displayed project, branch, session, and delegate hierarchy without changing protocol data.
- `Shell::session_row`, `Shell::tree`, and `Shell::sidebar` share `Shell` selection, folds, menus, and navigation handlers. Risk is visual or click-state regressions in the local catalogue.
- `Shell::render_settled` consumes archived visibility records and restores sessions through `unsettle`. Risk is archive restoration or shelf density changes.
- `Shell::render_more_menu` is composed by `Shell::render` and opens existing configuration and session-switch flows. Risk is overlay placement and actions.
- `machines::tree::RemoteRows::sessions` renders the equivalent hierarchy for remote computers. Risk is visual inconsistency with local session/delegate projection.

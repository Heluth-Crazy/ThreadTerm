# Menu and command palette impact

The paired captures exposed additional catalogue differences in `render_menu`. Its four sidebar callers open session, project or worktree menus. Opening the menu now requests the runtime's scoped idle-process summary or the open chat's repair availability. A superseded response must never change another menu. Visibility confirmation reads live sessions in the exact project/worktree, including sessions whose implicit worktree is the project root. A failed snapshot must leave the catalogue unchanged. The only mutations use existing runtime revision checks. The Run picker uses the same scroll handle for keyboard navigation and the visible scrollbar.

CodeGraph is not indexed in this worktree, so its required graph queries could not run. Text inspection found the following direct paths.

- `Shell::render_menu` renders every sidebar catalogue context menu and is called from `Shell::render` in `native/gpui-proto/src/shell.rs`. It owns the menu's viewport placement and its session, project, and branch menu surfaces. Risk is constrained to overlay geometry and input capture.
- `Shell::move_active` is reached from the command palette key-down handler in `shell/command.rs`. It mutates the palette selection. `Shell::render_command` owns its overflowing results region. Risk is constrained to keyboard navigation and palette scrolling.

The requested fixes map to audit findings 09.01–09.06, 10.01–10.09, 11.01–11.06, and 40.01–40.06 where their existing shell implementations support the desktop behavior. The cursor target will preserve all current menu actions and only remove actions that the desktop does not expose.

Implemented `frame` with a 280 px desktop-width menu, viewport clamping, upward flipping, a constrained scrollable menu body, and desktop row density. `render_menu` now accepts the window to obtain its viewport. The desktop omits the redundant session Open and Start group-chat rows, so those rows were removed.

Implemented tracked result scrolling for keyboard palette navigation, desktop palette sizing and treatment, and the bell popover's desktop placement, header close control, amber unread indicator, and local-time timestamp formatting. Validation is reserved for the coordinating agent because this worktree shares the configured Cargo target and build lock.
The palette renders all search hits in `Shell::render_command` and delegates activation to `run_action`. The unavailable Design Mode entry was visually dim and inert but exposed an enabled UI Automation node. Use the existing unstyled kit button to publish its disabled state while leaving typing and arrow navigation with the palette input. Check its selected, disabled, and scrolled bounds through the keyboard probe.

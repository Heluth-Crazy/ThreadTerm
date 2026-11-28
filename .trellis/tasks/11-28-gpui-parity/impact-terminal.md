# Terminal parity impact

- `TerminalView::render` is embedded by `Shell::render` as the active terminal surface. Its callers are the shell's terminal binding and the terminal demo, so the changed padded canvas and footer affect every native terminal surface.
- `TerminalView::key_down`, pointer input, and `paint` share the terminal session state. Closed-session state must block all input paths and suppress the caret while retaining saved output and selection.
- `TerminalEvent` is subscribed by `Shell::bind_terminal`; `Reran(Session)` carries the successful replacement session, so the shell only updates its session cache and opens it.

Risk: the footer reduces the live canvas height only after the session has ended, matching the desktop fixed-geometry footer. The desktop host has 16px horizontal and 10px vertical padding, which the native canvas now receives directly. Footer geometry is asymmetric (16px left / 10px right) and its neutral fills and divider vary by palette; this changes only saved-session presentation and action placement.

`TerminalView::layout` initializes the alacritty parser and tells the runtime its PTY dimensions. Archived/read-only sessions must instead initialize from the persisted `Session.cols`/`Session.rows` and must not send `terminal.resize`; otherwise replayed bytes reflow into a different grid and lose the recorded Windows banner/command lines. A live view that subsequently ends retains its already-built grid, matching the desktop latch. Risk: only valid recorded geometry is used, with legacy sessions continuing to viewport-fit.
The saved transcript probe loses leading rows when replay initializes at the resized viewport grid. The product database records 152 × 44 for this ended session. Expose its existing optional wire fields in the native Session DTO through one marked hook. Session literals are deserialized throughout native callers. Verify a recorded-grid replay and the same light/dark captures.

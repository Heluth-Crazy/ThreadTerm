# GPUI client prototype

ThreadTerm's main window rebuilt in GPUI with `gpui-kit 0.11.0`, as another client of the running runtime. It is
**read-only**: it reads the runtime's state and live events but never takes a session's lease or writes anything, so
the Electron app keeps working beside it.

```sh
cargo run -- [--light|--dark] [--session <id>]      # connect to the runtime the desktop app uses
cargo run -- --fixture [--light]                    # static reference data (reference/fixture.json), no runtime
cargo run -- --session <id> --scroll-test           # scroll a long chat up and back, report frame gaps
cargo run -- --session <id> --stream-test           # grow a synthetic reply, report frame gaps and typing latency
```

The runtime is found the way the desktop app finds it: `THREADTERM_V3_PIPE` and `THREADTERM_V3_DATA` when set,
else the per-user pipe `\\.\pipe\threadterm-v3-<sid hash>` and `%LOCALAPPDATA%\ThreadTermV3`.

## Crates

- `../threadterm-protocol`: the runtime wire types this client reads (subset of `protocol/index.ts`).
- `../threadterm-client`: the authenticated control-pipe client (HMAC handshake, contract check, requests, events),
  on its own thread; futures are executor-neutral.
- `src/sidebar.rs`: project → branch → session rows with the renderer's ordering, folding and status rules.
- `src/turns.rs`: chat items → turns (fold summary, answer, footer), the subset of `turnSegments.ts`.
- `src/chat.rs`: one chat in a virtual list (`gpui::list`), paged snapshots, live `chat.item` merging.
- `src/stress.rs`: the `--scroll-test` / `--stream-test` measurements.

## Reference and comparison

- `reference/capture.mjs`, `reference/capture-chat.mjs`: screenshots of the React UI in the Vite dev server's
  browser-demo mode, fed the same fixture through an injected bridge.
- `reference/shoot.py`: launches the prototype, captures its client area with `PrintWindow`, prints startup time,
  memory and the prototype's timing lines. `--wait <s>` delays the capture; `--type <text>` posts keystrokes with
  QueryPerformanceCounter timestamps.
- `shots/compare-*.png`: React vs GPUI. `shots/compare-sidebar-live.png`: the packaged Electron app (left) and this
  client (right) on the same runtime.

## Known differences

- Sidebar: no groups (群聊) section, no delegate fold ("N 个已结束") or delegate count chip, no Recent view, the 已收尾
  shelf only shows its count, folds are not saved.
- Chat: the activity fold does not open; approvals, plans, delegation cards, attachments and images are not drawn.
- Markdown tables fill the column width; headings get about 9 px more space above; list bullets are smaller; text is
  drawn with grayscale antialiasing.

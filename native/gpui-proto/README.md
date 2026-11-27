# GPUI visual prototype

A rebuild of ThreadTerm's main window (sidebar, session header, tab bar, one chat turn, composer) in GPUI with
`gpui-kit 0.11.0`, to judge whether a native Rust UI can match the React UI. Static data only: it reads
`reference/fixture.json` and has no runtime connection.

```sh
cargo run -- [--light] [--top]     # dark theme by default; --top starts at the top of the chat
```

What is real here: GPUI layout and drawing, DirectWrite text with CJK fallback, gpui-component's Markdown view
(headings, lists, inline code, tree-sitter highlighted code block, table), a multi-line input with IME support, the
custom title bar with Windows caption buttons, hover states, scrolling. Everything else (data, actions) is a stub.

## Reference and comparison

- `reference/capture.mjs`, `reference/capture-chat.mjs`: screenshots of the React UI in the Vite dev server's
  browser-demo mode, fed the same fixture through an injected bridge. Run the dev server from the main checkout
  (`npx vite --config vite.config.ts --port 5199`), then `node reference/capture-chat.mjs http://127.0.0.1:5199/ reference dark`.
- `reference/tokens-{dark,light}.json`: computed CSS variables and element styles; `src/palette.rs` copies them.
- `reference/shoot.py`: launches the prototype, captures its client area with `PrintWindow`, prints startup time and
  memory.
- `shots/compare-*.png`: React (top) vs GPUI (bottom), same window size, same data.

## Known differences

- Markdown tables fill the column width; the CSS table shrinks to its content. Needs a custom table renderer
  (`markdown_block_renderer`) or an upstream option.
- Headings get about 9 px more space above them (the renderer's section gap); list bullets are smaller.
- Text is drawn with grayscale antialiasing, so it looks slightly lighter than Chromium's.
- The React reference shows two mock-only notices (project info retry, chat control) that the prototype leaves out.

# P3 Browser impact

## Traced symbols

- `Browser::render` owns the browser panel, address input, page canvas, and the
  WebView2 visibility hand-off.
- `Browser::show` is called by `Shell::render` with the panel visibility and
  shell overlay state. It hides the child HWND while a shell overlay is drawn.
- `BrowserEvent::Close` is subscribed in `Shell::ensure_browser`, which is the
  only caller that closes the browser panel.

## Affected callers and risk

The browser is instantiated only by `Shell::ensure_browser`; its `render`
output is placed by `Shell::render`. Reworking the browser chrome must retain
the `InputState` subscription, `BrowserEvent::Close`, and the page canvas
rectangle. The panel width is owned by `Shell::panel_width.1`, so the browser
frame measurement requires a marked shell hook. Native tooltips render above
GPUI but below the WebView2 child HWND, so `Browser::render` reserves a short
GPUI row beneath the toolbar while a delayed control tip is visible. The
WebView canvas then receives only the remaining body bounds.

## Focus and blank-state follow-up

- `Browser::show` sets `focus_blank_address` only when a blank panel opens;
  `Browser::render` transfers that focus to the address `InputState` before it
  derives the visual focus state. The address frame must use that real state,
  not a permanent blue treatment, so navigation and blur still remove the ring.
- `Browser::start_view` is rendered only when `url` is absent. Its padding is
  contained inside the page body and cannot change the WebView2 child bounds.

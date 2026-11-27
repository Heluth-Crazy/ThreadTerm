//! Exercise the GPUI input-handler boundary deterministically, including preedit without PTY writes.
//! Windows' actual candidate popup is owned by the installed IME.
use gpui_kit::*;
use std::time::Duration;
use threadterm_terminal::TerminalView;

pub fn arm(view: &Entity<TerminalView>, w: &mut Window, cx: &mut App) {
    let mut started = false;
    w.observe(view, cx, move |view, w, cx| {
        if started || !view.read(cx).visible_lines().any(|s| s == "TTQA-IME-BEGIN") {
            return;
        }
        started = true;
        let mut handler = ElementInputHandler::new(Bounds::default(), view);
        handler.replace_text_in_range(None, "echo TTQA-COMPOSE-", w, cx);
        handler.replace_and_mark_text_in_range(None, "nihao", Some(5..5), w, cx);
        handler.replace_and_mark_text_in_range(None, "你好", Some(2..2), w, cx);
        assert_eq!(handler.marked_text_range(w, cx), Some(0..2));
        assert_eq!(
            handler.text_for_range(0..2, &mut None, w, cx).as_deref(),
            Some("你好")
        );
        let left = handler.bounds_for_range(0..0, w, cx).unwrap();
        let right = handler.bounds_for_range(2..2, w, cx).unwrap();
        assert!(right.origin.x > left.origin.x && left.origin.y == right.origin.y);
        eprintln!("ime marked");
        w.spawn(cx, async move |cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = cx.update(|w, cx| {
                handler.replace_text_in_range(None, "你好", w, cx);
                assert!(handler.marked_text_range(w, cx).is_none());
                handler.replace_text_in_range(None, "\r", w, cx);
            });
        })
        .detach();
    })
    .detach();
}

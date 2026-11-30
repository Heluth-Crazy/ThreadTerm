//! `--stream-test`: measurements for the pilot's acceptance.
//!
//! - Typing: every composer change logs the QueryPerformanceCounter time of the change and of the frame drawn after
//!   it (`typed <len> changed_qpc=… frame_qpc=…`). `reference/shoot.py` posts the keystrokes with QPC timestamps, so
//!   key-to-frame latency = frame_qpc − post time.
//! - Streaming: a synthetic reply grows in the open chat every 25 ms (the cadence of a fast agent), through the same
//!   `ChatView::on_item` path live `chat.item` events take, and the handling cost of each update is reported.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::*;
use serde_json::json;
use threadterm_client::protocol::ChatItem;

use crate::Shell;
use crate::chat::ChatView;

fn qpc_seconds() -> f64 {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
        let (mut count, mut frequency) = (0i64, 0i64);
        QueryPerformanceCounter(&mut count);
        QueryPerformanceFrequency(&mut frequency);
        count as f64 / frequency as f64
    }
    #[cfg(not(windows))]
    0.0
}

pub fn watch_typing(composer: &Entity<TextareaState>, window: &mut Window, cx: &mut Context<Shell>) {
    cx.subscribe_in(composer, window, |_, state, event: &InputEvent, window, cx| {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let changed = qpc_seconds();
        let len = state.read(cx).value().chars().count();
        window.on_next_frame(move |_, _| {
            let drawn = qpc_seconds();
            eprintln!(
                "typed {len} changed_qpc={changed:.6} frame_qpc={drawn:.6} change_to_frame_ms={:.2}",
                (drawn - changed) * 1000.
            );
        });
    })
    .detach();
}

const SAMPLE: &str = "## 流式输出测试\n\n这一段模拟代理快速输出：每 25 毫秒追加一小段文字，长度和真实回复相当，包含**加粗**、`行内代码`、列表和代码块。\n\n- 第一项：读取 `runtime/src/transport.rs`，核对帧格式。\n- 第二项：检查 `chat.snapshot` 的分页游标。\n- 第三项：确认事件按 `seq` 合并。\n\n```rust\nfn upsert(items: &mut Vec<ChatItem>, item: ChatItem) {\n    match items.iter().position(|existing| existing.id == item.id) {\n        Some(index) => items[index] = item,\n        None => items.push(item),\n    }\n}\n```\n\n| 项目 | 结果 |\n|---|---|\n| 首屏 | 通过 |\n| 流式 | 进行中 |\n\nStreaming text keeps arriving while the composer must stay responsive to every keystroke, including Chinese IME input.\n\n";

fn item(value: serde_json::Value) -> ChatItem {
    serde_json::from_value(value).expect("synthetic chat item")
}

/// Requests a frame every vsync for `duration` and reports the gaps between frames: a gap well above 16.7 ms is a
/// frame the main thread could not deliver in time.
pub fn frame_probe(window: &mut Window, label: &'static str, duration: Duration) {
    struct Probe {
        started: Instant,
        last: Instant,
        gaps: Vec<f64>,
    }
    fn tick(window: &mut Window, probe: Rc<RefCell<Probe>>, label: &'static str, duration: Duration) {
        window.on_next_frame(move |window, _| {
            let now = Instant::now();
            let done = {
                let mut probe = probe.borrow_mut();
                let gap = (now - probe.last).as_secs_f64() * 1000.;
                probe.gaps.push(gap);
                probe.last = now;
                probe.started.elapsed() >= duration
            };
            if done {
                let mut gaps = std::mem::take(&mut probe.borrow_mut().gaps);
                gaps.remove(0);
                gaps.sort_by(f64::total_cmp);
                let at = |q: f64| gaps[((gaps.len() - 1) as f64 * q) as usize];
                eprintln!(
                    "frames during {label}: {} frames in {:.1} s; gap p50 {:.1} ms, p95 {:.1} ms, p99 {:.1} ms, max {:.1} ms; {} gaps over 33 ms",
                    gaps.len(),
                    duration.as_secs_f64(),
                    at(0.5),
                    at(0.95),
                    at(0.99),
                    gaps.last().unwrap(),
                    gaps.iter().filter(|gap| **gap > 33.4).count()
                );
            } else {
                tick(window, probe, label, duration);
            }
        });
    }
    let now = Instant::now();
    tick(window, Rc::new(RefCell::new(Probe { started: now, last: now, gaps: Vec::new() })), label, duration);
}

async fn until_ready(chat: &Entity<ChatView>, cx: &mut AsyncApp) {
    for _ in 0..600 {
        cx.background_executor().timer(Duration::from_millis(100)).await;
        if chat.read_with(cx, |chat, _| chat.is_ready()) {
            break;
        }
    }
}

/// `--scroll-test`: scrolls up 160 px per step for 6 s (older pages load on the way), then back down.
pub fn scroll_through(chat: Entity<ChatView>, window: AnyWindowHandle, cx: &mut Context<Shell>) {
    cx.spawn(async move |_, cx| {
        until_ready(&chat, cx).await;
        cx.background_executor().timer(Duration::from_millis(1000)).await;
        let _ = window.update(cx, |_, window, _| frame_probe(window, "idle", Duration::from_secs(4)));
        cx.background_executor().timer(Duration::from_millis(4500)).await;
        let _ = window.update(cx, |_, window, _| frame_probe(window, "scrolling", Duration::from_secs(12)));
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(12) {
            let up = started.elapsed() < Duration::from_secs(6);
            if !up && started.elapsed() < Duration::from_millis(6040) {
                eprintln!("scroll test at the top: {}", chat.read_with(cx, |chat, _| chat.loaded_items()));
            }
            chat.update(cx, |chat, cx| chat.scroll_by(px(if up { -160. } else { 160. }), cx));
            if started.elapsed() < Duration::from_millis(100) {
                eprintln!("scroll step: {}", chat.read_with(cx, |chat, _| chat.loaded_items()));
            }
            cx.background_executor().timer(Duration::from_millis(16)).await;
        }
        eprintln!("scroll test: {}", chat.read_with(cx, |chat, _| chat.loaded_items()));
    })
    .detach();
}

pub fn stream_into(chat: Entity<ChatView>, window: AnyWindowHandle, cx: &mut Context<Shell>) {
    cx.spawn(async move |_, cx| {
        until_ready(&chat, cx).await;
        cx.background_executor().timer(Duration::from_millis(1500)).await;
        let _ = window.update(cx, |_, window, _| frame_probe(window, "streaming", Duration::from_secs(8)));
        // A debug QA replay can pause at specific byte boundaries, such as
        // immediately after the opening delimiter of a streamed Markdown block.
        let supplied = if cfg!(debug_assertions) {
            std::env::var("THREADTERM_QA_STREAM_SAMPLE")
                .ok()
                .filter(|text| !text.is_empty() && text.len() <= 64 * 1024)
        } else {
            None
        };
        let mut pauses = Vec::new();
        let text = if let Some(supplied) = supplied {
            let mut text = String::new();
            for segment in supplied.split('\x1e').filter(|segment| !segment.is_empty()) {
                text.push_str(segment);
                pauses.push(text.len());
            }
            pauses.pop();
            if text.is_empty() { SAMPLE.repeat(6) } else { text }
        } else {
            SAMPLE.repeat(6)
        };
        let mut pauses = pauses.into_iter().peekable();
        let user = item(json!({"id":"stress-user","role":"user","parts":[{"type":"text","text":"流式测试：请连续输出"}]}));
        let _ = chat.update(cx, |chat, cx| chat.on_item(i64::MAX, user, cx));
        let started = Instant::now();
        let mut costs = Vec::new();
        let mut shown = 0;
        while shown < text.len() {
            cx.background_executor().timer(Duration::from_millis(25)).await;
            let boundary = pauses.peek().copied().unwrap_or(text.len());
            shown = (shown + 24).min(boundary);
            while !text.is_char_boundary(shown) {
                shown += 1;
            }
            let status = if shown == text.len() { "completed" } else { "inProgress" };
            let answer = item(json!({"id":"stress-answer","role":"assistant","turnId":"stress","turnStatus":status,
                "elapsedMs": started.elapsed().as_millis() as f64,
                "parts":[{"type":"tool","toolName":"Read","status":"completed","data":{"input":{"file_path":"a.rs"}}},
                         {"type":"text","text":&text[..shown]}]}));
            let handling = Instant::now();
            chat.update(cx, |chat, cx| chat.on_item(i64::MAX, answer, cx));
            costs.push(handling.elapsed().as_micros());
            if pauses.next_if_eq(&shown).is_some() {
                eprintln!("stream sample paused at {shown}");
                cx.background_executor().timer(Duration::from_millis(1600)).await;
            }
        }
        costs.sort_unstable();
        let at = |q: f64| costs[((costs.len() - 1) as f64 * q) as usize];
        eprintln!(
            "stream test: {} updates over {:.1} s, {} chars; on_item p50 {} µs, p95 {} µs, max {} µs",
            costs.len(),
            started.elapsed().as_secs_f64(),
            text.chars().count(),
            at(0.5),
            at(0.95),
            costs.last().unwrap()
        );
    })
    .detach();
}

/// `--selection-probe`: logs the window's selected text (what Ctrl+C would copy) whenever it changes, so a scripted
/// drag across messages can be checked without the clipboard.
pub fn report_selection(window: &mut Window, cx: &mut Context<Shell>) {
    cx.spawn_in(window, async move |_, cx| {
        let mut last = String::new();
        loop {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let Ok(text) = cx.update(|window, cx| gpui_kit::base::TextSelection::selected_text(window, cx)) else { return };
            if text != last {
                let head: String = text.chars().take(60).collect();
                let tail: String = text.chars().rev().take(60).collect::<Vec<_>>().into_iter().rev().collect();
                eprintln!("selection: {} chars, {} lines; starts {head:?}; ends {tail:?}", text.chars().count(), text.lines().count());
                last = text;
            }
        }
    })
    .detach();
}

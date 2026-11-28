//! A native view of a ThreadTerm terminal session. The embedding app owns the lease.
mod hints;
mod ime;
mod keys;
mod paint;
mod screen;
mod worker;

use alacritty_terminal::{
    grid::Scroll,
    index::{Column, Line, Point as GridPoint, Side},
    term::TermMode,
};
use futures::channel::oneshot;
use gpui_kit::*;
pub use screen::TerminalTheme;
use std::sync::Arc;
use threadterm_client::{Client, Endpoint};
use worker::{Command, GridSize, Session, Worker};

/// These callbacks must enqueue their work promptly. Parser-generated replies also use
/// input and may arrive on the parser thread. The host applies its current lease.
pub trait TerminalHost: Send + Sync + 'static {
    fn input(&self, data: String);
    fn resize(&self, cols: u16, rows: u16);
}

const FONT_SIZE: f32 = 13.;
const HEIGHT: f32 = FONT_SIZE * 1.35;
const FAMILY: &str = "Cascadia Mono";
const CJK_FAMILY: &str = "Microsoft YaHei UI";

pub enum TerminalEvent {
    OpenLink(String),
    PreviewServer(String),
}
impl EventEmitter<TerminalEvent> for TerminalView {}

pub struct TerminalView {
    hint_settings: (bool, bool),
    dismissed_offer: Option<String>,
    zh: bool,
    focus: FocusHandle,
    host: Arc<dyn TerminalHost>,
    pending: Option<Session>,
    worker: Option<Worker>,
    sender: async_channel::Sender<screen::Screen>,
    screen: Option<screen::Screen>,
    theme: TerminalTheme,
    bounds: Bounds<Pixels>,
    width: Pixels,
    grid: Option<GridSize>,
    composition: ime::Composition,
    selecting: bool,
    pressed: Option<MouseButton>,
    last_mouse: Option<(usize, usize)>,
    wheel_remainder: f32,
    error: Option<String>,
    _frames: Task<()>,
}

impl TerminalView {
    pub fn new(
        session_id: impl Into<String>,
        client: Client,
        endpoint: Endpoint,
        host: Arc<dyn TerminalHost>,
        theme: TerminalTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let (sender, frames) = async_channel::bounded(1);
        let task = cx.spawn(async move |this, cx| {
            while let Ok(frame) = frames.recv().await {
                if this
                    .update(cx, |view, cx| {
                        view.screen = Some(frame);
                        cx.notify()
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        cx.observe_window_activation(window, |_, _, cx| cx.notify())
            .detach();
        cx.on_focus(&focus, window, |view, _, cx| {
            if view.mode().contains(TermMode::FOCUS_IN_OUT) {
                view.host.input("\x1b[I".into())
            }
            cx.notify()
        })
        .detach();
        cx.on_blur(&focus, window, |view, _, cx| {
            if view.mode().contains(TermMode::FOCUS_IN_OUT) {
                view.host.input("\x1b[O".into())
            }
            view.composition = Default::default();
            view.selecting = false;
            cx.notify()
        })
        .detach();
        Self {
            focus,
            host,
            pending: Some(Session {
                id: session_id.into(),
                client,
                endpoint,
            }),
            worker: None,
            hint_settings: (false, false),
            dismissed_offer: None,
            zh: false,
            sender,
            screen: None,
            theme,
            bounds: Bounds::default(),
            width: px(8.),
            grid: None,
            composition: Default::default(),
            selecting: false,
            pressed: None,
            last_mouse: None,
            wheel_remainder: 0.,
            error: None,
            _frames: task,
        }
    }

    pub fn set_theme(&mut self, theme: TerminalTheme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.command(Command::Theme(theme));
        cx.notify();
    }

    pub fn set_hints(&mut self, completion: bool, offers: bool, zh: bool, cx: &mut Context<Self>) {
        if self.hint_settings != (completion, offers) {
            self.hint_settings = (completion, offers);
            self.command(Command::Hints(completion, offers));
            cx.notify();
        }
        if self.zh != zh {
            self.zh = zh;
            cx.notify();
        }
    }

    /// Durable byte offset of the snapshot currently presented.
    pub fn output_cursor(&self) -> u64 {
        self.screen.as_ref().map_or(0, |s| s.cursor)
    }
    pub fn visible_lines(&self) -> impl Iterator<Item = &str> {
        self.screen
            .iter()
            .flat_map(|s| s.rows.iter().map(|r| r.text.trim_end()))
    }

    /// The connection or retention message currently shown over the grid.
    pub fn status_message(&self) -> Option<&str> {
        let notice = match self.screen.as_ref() {
            None => Some("Restoring terminal output…"),
            Some(s) => s
                .notice
                .as_deref()
                .or((!s.ready).then_some("Connecting live output…")),
        };
        self.error.as_deref().or(notice)
    }

    fn command(&self, c: Command) {
        if let Some(w) = &self.worker {
            let _ = w.tx.send(c);
        }
    }
    fn mode(&self) -> TermMode {
        self.screen.as_ref().map_or(TermMode::NONE, |s| s.mode)
    }
    fn input(&self, data: String) {
        // Input uses the independent control pipe. Bytes typed while the output pipe is
        // authenticating fall after the replay boundary and arrive through the live stream.
        if !data.is_empty() {
            self.host.input(data);
            self.command(Command::ClearSelection)
        }
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &Window) {
        self.bounds = bounds;
        if self.grid.is_none() {
            let system = window.text_system();
            self.width = system
                .shape_line(
                    "M".into(),
                    px(FONT_SIZE),
                    &[paint::text_run(1, self.theme.foreground())],
                    None,
                )
                .width()
                .max(px(1.));
        }
        if bounds.size.width < self.width * 2. || bounds.size.height < px(HEIGHT) {
            return;
        }
        let grid = GridSize {
            cell_width: f32::from(self.width).round() as u16,
            cell_height: HEIGHT.round() as u16,
            cols: (bounds.size.width / self.width).floor().clamp(2., 1000.) as u16,
            rows: (bounds.size.height / px(HEIGHT)).floor().clamp(1., 500.) as u16,
        };
        if self.grid == Some(grid) {
            return;
        }
        self.grid = Some(grid);
        if let Some(session) = self.pending.take() {
            match Worker::start(
                session,
                grid,
                self.theme,
                self.hint_settings,
                self.host.clone(),
                self.sender.clone(),
            ) {
                Ok(w) => self.worker = Some(w),
                Err(e) => self.error = Some(e.to_string()),
            }
        } else {
            self.command(Command::Resize(grid))
        }
        self.host.resize(grid.cols, grid.rows);
    }

    fn hit(&self, p: Point<Pixels>) -> (usize, usize, Side) {
        let pos = p - self.bounds.origin;
        let (cols, rows) = self.grid.map_or((2, 1), |g| (g.cols, g.rows));
        let x = (pos.x / self.width).max(0.);
        (
            (x as usize).min(cols as usize - 1),
            ((pos.y / px(HEIGHT)).max(0.) as usize).min(rows as usize - 1),
            if x.fract() < 0.5 {
                Side::Left
            } else {
                Side::Right
            },
        )
    }
    fn mouse(&self, code: u8, col: usize, row: usize, release: bool, m: Modifiers) {
        if let Some(data) = keys::mouse(code, col, row, release, m, self.mode()) {
            self.host.input(data)
        }
    }
    fn select(&self, col: usize, row: usize, side: Side, start: bool) {
        let offset = self.screen.as_ref().map_or(0, |s| s.offset);
        self.command(Command::Select(
            GridPoint::new(Line(row as i32 - offset), Column(col)),
            side,
            start,
        ))
    }
    fn down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let (x, y, side) = self.hit(e.position);
        if e.button == MouseButton::Left
            && (e.modifiers.control || e.modifiers.platform)
            && let Some(row) = self.screen.as_ref().and_then(|s| s.rows.get(y))
            && let Some((byte, _)) = row.cells.iter().rev().find(|(_, col)| *col <= x)
            && let Some(url) = hints::link_at(&row.text, *byte)
        {
            cx.emit(TerminalEvent::OpenLink(url));
            cx.stop_propagation();
            return;
        }
        if self.mode().intersects(TermMode::MOUSE_MODE) && !e.modifiers.shift {
            if let Some(code) = button(e.button) {
                self.pressed = Some(e.button);
                self.mouse(code, x, y, false, e.modifiers)
            }
        } else if e.button == MouseButton::Left {
            self.selecting = true;
            self.select(x, y, side, true)
        }
        self.last_mouse = Some((x, y));
        cx.stop_propagation()
    }
    fn moved(&mut self, e: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>) {
        let (x, y, side) = self.hit(e.position);
        if self.selecting && e.pressed_button == Some(MouseButton::Left) {
            self.select(x, y, side, false)
        } else if !e.modifiers.shift
            && self.last_mouse != Some((x, y))
            && (self.mode().contains(TermMode::MOUSE_MOTION)
                || (e.pressed_button.is_some() && self.mode().contains(TermMode::MOUSE_DRAG)))
        {
            self.mouse(
                32 + e.pressed_button.and_then(button).unwrap_or(3),
                x,
                y,
                false,
                e.modifiers,
            );
        }
        self.last_mouse = Some((x, y))
    }
    fn up(&mut self, e: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        let (x, y, side) = self.hit(e.position);
        if self.selecting && e.button == MouseButton::Left {
            self.select(x, y, side, false);
            self.selecting = false
        } else if self.pressed == Some(e.button)
            && self.mode().intersects(TermMode::MOUSE_MODE)
            && let Some(code) = button(e.button)
        {
            self.pressed = None;
            self.mouse(code, x, y, true, e.modifiers)
        }
    }
    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.wheel_remainder += e.delta.pixel_delta(px(HEIGHT)).y / px(HEIGHT);
        let lines = self.wheel_remainder.trunc() as i32;
        self.wheel_remainder -= lines as f32;
        let (x, y, _) = self.hit(e.position);
        if self.mode().intersects(TermMode::MOUSE_MODE) && !e.modifiers.shift {
            for _ in 0..lines.unsigned_abs().min(100) {
                self.mouse(if lines > 0 { 64 } else { 65 }, x, y, false, e.modifiers)
            }
        } else if self
            .mode()
            .contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
            && !e.modifiers.shift
        {
            let prefix = if self.mode().contains(TermMode::APP_CURSOR) {
                "\x1bO"
            } else {
                "\x1b["
            };
            let seq = format!("{prefix}{}", if lines > 0 { "A" } else { "B" });
            self.input(seq.repeat(lines.unsigned_abs().min(100) as usize));
        } else if lines != 0 {
            self.command(Command::Scroll(Scroll::Delta(lines)))
        }
        cx.stop_propagation()
    }

    fn copy(&self, interrupt: bool, cx: &mut Context<Self>) {
        let (reply, rx) = oneshot::channel();
        self.command(Command::Copy(reply));
        cx.spawn(async move |this, cx| {
            if let Ok(text) = rx.await {
                let _ = this.update(cx, |v, cx| match text {
                    Some(s) => cx.write_to_clipboard(ClipboardItem::new_string(s)),
                    None if interrupt => v.input("\x03".into()),
                    _ => {}
                });
            }
        })
        .detach()
    }
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.composition.text.is_empty() {
            return;
        }
        let s = &e.keystroke;
        // Windows distinguishes an AltGr character/dead key from a Ctrl+Alt binding.
        if e.prefer_character_input && s.modifiers.control && s.modifiers.alt {
            return;
        }
        if s.modifiers.control && !s.modifiers.alt && s.key.eq_ignore_ascii_case("c") {
            self.copy(!s.modifiers.shift, cx)
        } else if s.modifiers.control && s.modifiers.shift && s.key.eq_ignore_ascii_case("v") {
            if let Some(t) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.input(keys::paste(&t, self.mode()))
            }
        } else if let Some(data) = keys::key(s, self.mode()) {
            self.input(data)
        } else {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

fn button(b: MouseButton) -> Option<u8> {
    match b {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let pre = view.clone();
        let mut root = div()
            .id("terminal")
            .track_focus(&self.focus)
            .key_context("Terminal")
            .size_full()
            .overflow_hidden()
            .relative()
            .bg(rgb(self.theme.background()))
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(Self::down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::up))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::up))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::up))
            .on_mouse_move(cx.listener(Self::moved))
            .on_scroll(cx.listener(Self::wheel))
            .child(
                canvas(
                    move |bounds, w, cx| pre.update(cx, |v, _| v.layout(bounds, w)),
                    move |bounds, (), w, cx| {
                        view.update(cx, |v, cx| {
                            w.handle_input(
                                &v.focus,
                                ElementInputHandler::new(bounds, view.clone()),
                                cx,
                            );
                            v.paint(w, cx);
                        });
                    },
                )
                .size_full(),
            );
        if self.hint_settings.1
            && let Some(url) = self
                .screen
                .as_ref()
                .and_then(|s| s.dev_offer.clone())
                .filter(|u| Some(u) != self.dismissed_offer.as_ref())
        {
            let dismiss = url.clone();
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .occlude()
                    .p(px(6.))
                    .flex()
                    .gap(px(8.))
                    .bg(rgb(self.theme.background()))
                    .text_color(rgb(self.theme.foreground()))
                    .text_size(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(url.clone())
                    .child(
                        div()
                            .id("preview-dev-server")
                            .accessibility_id("preview-dev-server")
                            .role(Role::Button)
                            .cursor_pointer()
                            .text_color(rgb(self.theme.cursor()))
                            .child(if self.zh {
                                "在预览中打开"
                            } else {
                                "Open in preview"
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.dismissed_offer = Some(url.clone());
                                cx.emit(TerminalEvent::PreviewServer(url.clone()));
                                cx.notify()
                            })),
                    )
                    .child(
                        div()
                            .id("dismiss-dev-server")
                            .accessibility_id("dismiss-dev-server")
                            .role(Role::Button)
                            .cursor_pointer()
                            .child(if self.zh { "忽略" } else { "Dismiss" })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.dismissed_offer = Some(dismiss.clone());
                                cx.notify()
                            })),
                    ),
            );
        }
        let completion = (self.hint_settings.0
            && self.screen.as_ref().is_some_and(|s| s.completion_hint))
        .then_some(if self.zh {
            "可能已准备好输入"
        } else {
            "Possibly ready for input"
        });
        if let Some(message) = self.status_message().or(completion) {
            root = root.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .bg(rgb(self.theme.background()))
                    .text_color(rgb(self.theme.foreground()))
                    .child(message.to_owned()),
            );
        }
        root
    }
}

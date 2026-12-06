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
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
pub use screen::{TerminalChrome, TerminalTheme};
use serde_json::json;
use std::sync::Arc;
use threadterm_client::{Client, Endpoint, protocol::Session as RuntimeSession};
use threadterm_mac as mac;
use uuid::Uuid;
use worker::{Command, GridSize, Session, Worker};

/// These callbacks must enqueue their work promptly. Parser-generated replies also use
/// input and may arrive on the parser thread. The host applies its current lease.
pub trait TerminalHost: Send + Sync + 'static {
    fn input(&self, data: String);
    fn resize(&self, cols: u16, rows: u16);
}

const DEFAULT_CELL_WIDTH: f32 = 8.;
const DEFAULT_FONT_SIZE: f32 = 13.;
const DEFAULT_CELL_HEIGHT: f32 = 20.;
const LINE_HEIGHT_PER_FONT_PIXEL: f32 = DEFAULT_CELL_HEIGHT / DEFAULT_FONT_SIZE;

/// The single typography measurement used by every terminal geometry consumer.
///
/// Settings previews can use this type too, so their grid uses the same cell and
/// baseline calculation as a real terminal instead of maintaining a look-alike.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalFontMetrics {
    pub font: Font,
    pub font_size: Pixels,
    pub cell_width: Pixels,
    pub cell_height: Pixels,
    pub baseline: Pixels,
}

impl TerminalFontMetrics {
    /// Measure a terminal cell from the selected font. Terminal rows retain the
    /// existing 20/13 line-height rhythm, but grow if a font's metrics require it.
    pub fn measure(window: &Window, font: Font, font_size: Pixels) -> Self {
        let line = window.text_system().shape_line(
            "M".into(),
            font_size,
            &[paint::text_run(1, 0, &font)],
            None,
        );
        Self::from_line_metrics(font, font_size, line.width(), line.ascent, line.descent)
    }

    fn from_line_metrics(
        font: Font,
        font_size: Pixels,
        advance: Pixels,
        ascent: Pixels,
        descent: Pixels,
    ) -> Self {
        let cell_height = (font_size * LINE_HEIGHT_PER_FONT_PIXEL)
            .max(ascent + descent)
            .max(px(1.));
        Self {
            font,
            font_size,
            cell_width: advance.max(px(1.)),
            cell_height,
            baseline: (cell_height - ascent - descent) / 2. + ascent,
        }
    }

    fn unmeasured(font: Font, font_size: Pixels) -> Self {
        let cell_height = (font_size * LINE_HEIGHT_PER_FONT_PIXEL).max(px(1.));
        Self {
            font,
            font_size,
            cell_width: (px(DEFAULT_CELL_WIDTH) * (font_size / px(DEFAULT_FONT_SIZE)))
                .max(px(1.)),
            cell_height,
            baseline: cell_height * 0.75,
        }
    }
}

fn pty_cell_extent(value: Pixels) -> u16 {
    f32::from(value).round().clamp(1., u16::MAX as f32) as u16
}

fn pty_geometry_changed(previous: Option<GridSize>, next: GridSize) -> bool {
    previous.is_none_or(|previous| previous.cols != next.cols || previous.rows != next.rows)
}

fn terminal_grid(
    bounds: Size<Pixels>,
    metrics: &TerminalFontMetrics,
    fixed_geometry: Option<(u16, u16)>,
) -> Option<GridSize> {
    if fixed_geometry.is_none()
        && (bounds.width < metrics.cell_width * 2. || bounds.height < metrics.cell_height)
    {
        return None;
    }
    let (cols, rows) = fixed_geometry.unwrap_or_else(|| {
        (
            (bounds.width / metrics.cell_width).floor().clamp(2., 1000.) as u16,
            (bounds.height / metrics.cell_height)
                .floor()
                .clamp(1., 500.) as u16,
        )
    });
    Some(GridSize {
        cell_width: pty_cell_extent(metrics.cell_width),
        cell_height: pty_cell_extent(metrics.cell_height),
        cols,
        rows,
    })
}

fn mac_tokens(theme: TerminalTheme) -> mac::Tokens {
    let chrome = theme.chrome();
    let color = |value| rgb(value).into();
    mac::Tokens {
        dark: chrome.dark,
        surface: color(chrome.footer),
        raised: color(chrome.footer),
        control: color(chrome.control),
        text: color(chrome.text),
        muted: color(chrome.muted),
        faint: color(chrome.muted),
        border: color(chrome.control_edge),
        hover: color(chrome.control_hover),
        selected: color(chrome.control_hover),
        accent: color(theme.cursor()),
        on_accent: white(),
        danger: color(theme.cursor()),
    }
}

pub enum TerminalEvent {
    OpenLink(String),
    PreviewServer(String),
    Reran(RuntimeSession),
    Resumed(RuntimeSession),
}
impl EventEmitter<TerminalEvent> for TerminalView {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FooterAction {
    None,
    Rerun,
    Resume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TerminalSurfaceState {
    live: bool,
    agent_provider: bool,
    action: FooterAction,
}

fn terminal_surface_state(
    status: &str,
    read_only: bool,
    provider: &str,
    terminal_agent: Option<&str>,
    has_native_history: bool,
) -> TerminalSurfaceState {
    let live = !read_only && matches!(status, "starting" | "running" | "idle" | "waiting");
    let provider = terminal_agent.unwrap_or(provider);
    let agent_provider = !matches!(provider, "shell" | "custom");
    let action = if live || read_only {
        FooterAction::None
    } else if agent_provider && has_native_history {
        FooterAction::Resume
    } else {
        FooterAction::Rerun
    };
    TerminalSurfaceState {
        live,
        agent_provider,
        action,
    }
}

fn can_continue_session(ended: bool, action: FooterAction, rerunning: bool) -> bool {
    ended && action != FooterAction::None && !rerunning
}

fn opens_context_menu(ended: bool, mode: TermMode, shift: bool, button: MouseButton) -> bool {
    button == MouseButton::Right && (ended || !mode.intersects(TermMode::MOUSE_MODE) || shift)
}

fn retry_operation_id(next: &mut Option<String>, generate: impl FnOnce() -> String) -> String {
    next.get_or_insert_with(generate).clone()
}

fn recorded_geometry(cols: Option<u16>, rows: Option<u16>) -> Option<(u16, u16)> {
    match (cols, rows) {
        (Some(cols @ 2..=1000), Some(rows @ 1..=500)) => Some((cols, rows)),
        _ => None,
    }
}

pub struct TerminalView {
    hint_settings: (bool, bool),
    dismissed_offer: Option<String>,
    zh: bool,
    focus: FocusHandle,
    host: Arc<dyn TerminalHost>,
    client: Client,
    session_id: String,
    pending: Option<Session>,
    worker: Option<Worker>,
    sender: async_channel::Sender<screen::Screen>,
    screen: Option<screen::Screen>,
    theme: TerminalTheme,
    bounds: Bounds<Pixels>,
    metrics: TerminalFontMetrics,
    metrics_measured: bool,
    grid: Option<GridSize>,
    /// A saved terminal must retain the grid used for its last live frame.
    frozen_grid: Option<GridSize>,
    /// A session opened after it ended replays bytes at the grid recorded by its PTY.
    recorded_geometry: Option<(u16, u16)>,
    composition: ime::Composition,
    selecting: bool,
    pressed: Option<MouseButton>,
    last_mouse: Option<(usize, usize)>,
    wheel_remainder: f32,
    error: Option<String>,
    ended: bool,
    read_only: bool,
    released: bool,
    agent_provider: bool,
    action: FooterAction,
    rerunning: bool,
    rerun_error: Option<String>,
    footer_details_open: bool,
    retry_operation_id: Option<String>,
    context_menu: Option<Point<Pixels>>,
    _typography_subscription: Subscription,
    _frames: Task<()>,
}

impl TerminalView {
    // ux-w2 · share the existing terminal parser with scoped preview discovery.
    /// Candidate parsed from this terminal's own output. The app verifies its
    /// loopback listener before it can become a preview action.
    pub fn dev_server_candidate(&self) -> Option<String> {
        self.screen
            .as_ref()
            .and_then(|screen| screen.dev_offer.clone())
    }

    pub fn new(
        session_id: impl Into<String>,
        client: Client,
        endpoint: Endpoint,
        host: Arc<dyn TerminalHost>,
        theme: TerminalTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let session_id = session_id.into();
        let focus = cx.focus_handle();
        let typography = mac::Typography::current(cx);
        let metrics =
            TerminalFontMetrics::unmeasured(typography.terminal_font(), typography.terminal_size());
        let typography_subscription = cx.observe_global::<mac::Typography>(|_, cx| cx.notify());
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
            if !view.ended && view.mode().contains(TermMode::FOCUS_IN_OUT) {
                view.host.input("\x1b[I".into())
            }
            cx.notify()
        })
        .detach();
        cx.on_blur(&focus, window, |view, _, cx| {
            if !view.ended && view.mode().contains(TermMode::FOCUS_IN_OUT) {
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
                id: session_id.clone(),
                client: client.clone(),
                endpoint,
            }),
            client,
            session_id,
            worker: None,
            hint_settings: (false, false),
            dismissed_offer: None,
            zh: false,
            sender,
            screen: None,
            theme,
            bounds: Bounds::default(),
            metrics,
            metrics_measured: false,
            grid: None,
            frozen_grid: None,
            recorded_geometry: None,
            composition: Default::default(),
            selecting: false,
            pressed: None,
            last_mouse: None,
            wheel_remainder: 0.,
            error: None,
            ended: false,
            read_only: false,
            released: false,
            agent_provider: false,
            action: FooterAction::None,
            rerunning: false,
            rerun_error: None,
            footer_details_open: false,
            retry_operation_id: None,
            context_menu: None,
            _typography_subscription: typography_subscription,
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

    /// Synchronize the desktop terminal surface's closed-session state and footer action.
    pub fn update_session(&mut self, session: &RuntimeSession, zh: bool, cx: &mut Context<Self>) {
        let state = terminal_surface_state(
            &session.status,
            session.read_only,
            &session.provider,
            session.terminal_agent.as_deref(),
            session.native_id.is_some(),
        );
        let live = state.live;
        let agent_provider = state.agent_provider;
        let action = state.action;
        let was_live = !self.ended;
        let saved_geometry = recorded_geometry(session.cols, session.rows);
        let changed = self.ended != !live
            || self.read_only != session.read_only
            || self.released != session.released
            || self.agent_provider != agent_provider
            || self.action != action
            || (!live && self.grid.is_none() && self.recorded_geometry != saved_geometry)
            || self.zh != zh;
        if self.session_id != session.id {
            self.session_id = session.id.clone();
            self.retry_operation_id = None;
        }
        self.ended = !live;
        self.read_only = session.read_only;
        self.released = session.released;
        self.agent_provider = agent_provider;
        self.action = action;
        self.zh = zh;
        if live {
            self.recorded_geometry = None;
            self.frozen_grid = None;
        } else if was_live && self.grid.is_some() {
            self.frozen_grid = self.grid;
            self.recorded_geometry = None;
        } else if self.grid.is_none() {
            self.recorded_geometry = saved_geometry;
        }
        if changed {
            self.composition = Default::default();
            self.selecting = false;
            self.pressed = None;
            cx.notify();
        }
    }

    fn continue_session(&mut self, cx: &mut Context<Self>) {
        if !can_continue_session(self.ended, self.action, self.rerunning) {
            return;
        }
        self.rerunning = true;
        self.rerun_error = None;
        self.footer_details_open = false;
        let client = self.client.clone();
        let session_id = self.session_id.clone();
        let action = self.action;
        let released = self.released;
        let operation_id =
            retry_operation_id(&mut self.retry_operation_id, || Uuid::new_v4().to_string());
        cx.spawn(async move |this, cx| {
            let (method, params) = match action {
                FooterAction::Rerun => ("session.rerun", json!({"sessionId": session_id, "operationId": operation_id})),
                FooterAction::Resume => ("session.resume", json!({"sessionId": session_id, "operationId": operation_id, "resume": released})),
                FooterAction::None => return,
            };
            let result = client
                .request(method, params)
                .await
                .and_then(|value| {
                    serde_json::from_value::<RuntimeSession>(value).map_err(|error| {
                        threadterm_client::RequestError {
                            code: Some("invalid_session".into()),
                            message: error.to_string(),
                        }
                    })
                });
            let _ = this.update(cx, |view, cx| {
                view.rerunning = false;
                match result {
                    Ok(session) => {
                        view.retry_operation_id = None;
                        match action {
                            FooterAction::Rerun => cx.emit(TerminalEvent::Reran(session)),
                            FooterAction::Resume => cx.emit(TerminalEvent::Resumed(session)),
                            FooterAction::None => {}
                        }
                    }
                    Err(error) => view.rerun_error = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
        self.output_diagnostic().or(match self.screen.as_ref() {
            None => Some("Restoring terminal output…"),
            Some(screen) => (!screen.ready).then_some("Connecting live output…"),
        })
    }

    fn output_diagnostic(&self) -> Option<&str> {
        self.error.as_deref().or_else(|| self.screen.as_ref()?.notice.as_deref())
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
        if !self.ended && !data.is_empty() {
            self.host.input(data);
            self.command(Command::ClearSelection)
        }
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &App) {
        self.bounds = bounds;
        let typography = mac::Typography::current(cx);
        let font = typography.terminal_font();
        let font_size = typography.terminal_size();
        if !self.metrics_measured
            || self.metrics.font != font
            || self.metrics.font_size != font_size
        {
            self.metrics = TerminalFontMetrics::measure(window, font, font_size);
            self.metrics_measured = true;
        }
        let fixed_geometry = self
            .frozen_grid
            .map(|grid| (grid.cols, grid.rows))
            .or(self.recorded_geometry);
        let Some(grid) = terminal_grid(bounds.size, &self.metrics, fixed_geometry) else {
            return;
        };
        let previous = self.grid;
        if previous == Some(grid) {
            return;
        }
        self.grid = Some(grid);
        if self.frozen_grid.is_some() || (self.ended && self.recorded_geometry.is_some()) {
            self.frozen_grid = Some(grid);
        }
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
        // Archived/read-only output belongs to a recorded PTY; changing that PTY's
        // grid would both reflow the saved byte stream and mutate a session that has
        // no controlling surface.
        if !self.ended && pty_geometry_changed(previous, grid) {
            self.host.resize(grid.cols, grid.rows);
        }
    }

    fn hit(&self, p: Point<Pixels>) -> (usize, usize, Side) {
        let pos = p - self.bounds.origin;
        let (cols, rows) = self.grid.map_or((2, 1), |g| (g.cols, g.rows));
        let x = (pos.x / self.metrics.cell_width).max(0.);
        (
            (x as usize).min(cols as usize - 1),
            ((pos.y / self.metrics.cell_height).max(0.) as usize).min(rows as usize - 1),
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
        if opens_context_menu(self.ended, self.mode(), e.modifiers.shift, e.button) {
            self.context_menu = Some(e.position);
            cx.notify();
            cx.stop_propagation();
            return;
        }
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
        if !self.ended && self.mode().intersects(TermMode::MOUSE_MODE) && !e.modifiers.shift {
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
        } else if !self.ended
            && !e.modifiers.shift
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
            && !self.ended
            && self.mode().intersects(TermMode::MOUSE_MODE)
            && let Some(code) = button(e.button)
        {
            self.pressed = None;
            self.mouse(code, x, y, true, e.modifiers)
        }
    }
    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.wheel_remainder +=
            e.delta.pixel_delta(self.metrics.cell_height).y / self.metrics.cell_height;
        let lines = self.wheel_remainder.trunc() as i32;
        self.wheel_remainder -= lines as f32;
        let (x, y, _) = self.hit(e.position);
        if self.ended {
            if lines != 0 {
                self.command(Command::Scroll(Scroll::Delta(lines)))
            }
        } else if self.mode().intersects(TermMode::MOUSE_MODE) && !e.modifiers.shift {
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
    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.input(keys::paste(&text, self.mode()))
        }
    }
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.is_some() && e.keystroke.key == "escape" {
            self.context_menu = None;
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !self.composition.text.is_empty() {
            return;
        }
        let s = &e.keystroke;
        // Windows distinguishes an AltGr character/dead key from a Ctrl+Alt binding.
        if e.prefer_character_input && s.modifiers.control && s.modifiers.alt {
            return;
        }
        if s.modifiers.control && !s.modifiers.alt && s.key.eq_ignore_ascii_case("c") {
            self.copy(!self.ended && !s.modifiers.shift, cx)
        } else if self.ended {
            return;
        } else if s.modifiers.control && s.modifiers.shift && s.key.eq_ignore_ascii_case("v") {
            self.paste_clipboard(cx)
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
        let chrome = self.theme.chrome();
        let tokens = mac_tokens(self.theme);
        let mut root = div()
            .id("terminal")
            .track_focus(&self.focus)
            .key_context("Terminal")
            .size_full()
            .flex()
            .flex_col()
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
                div().flex_1().min_h_0().p(px(10.)).px(px(16.)).child(
                    canvas(
                        move |bounds, w, cx| pre.update(cx, |v, cx| v.layout(bounds, w, cx)),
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
                ),
            );
        if self.ended {
            let diagnostic = self.rerun_error.as_deref().or_else(|| self.output_diagnostic()).map(str::to_owned);
            if diagnostic.is_none() {
                self.footer_details_open = false;
            }
            let show_status = diagnostic.is_some() || !(self.released && self.action == FooterAction::Resume);
            let title = if self.read_only {
                if self.zh {
                    "只读记录"
                } else {
                    "Read-only record"
                }
            } else if self.zh {
                "会话已结束"
            } else {
                "Session ended"
            };
            let detail = if self.rerun_error.is_some() {
                if self.zh { "无法继续此会话。" } else { "Could not continue this session." }
            } else if diagnostic.is_some() {
                if self.zh { "终端输出有提示。" } else { "There is a notice about terminal output." }
            } else if self.screen.as_ref().is_none_or(|screen| !screen.ready) {
                if self.zh { "正在恢复终端输出…" } else { "Restoring terminal output…" }
            } else if self.read_only {
                if self.zh {
                    "这是保存的终端输出，无法继续输入。"
                } else {
                    "Showing saved terminal output; it can't take input."
                }
            } else if self.zh {
                "正在显示保存的输出。"
            } else {
                "Showing saved output."
            };
            let action = if self.rerunning {
                if self.zh {
                    if self.action == FooterAction::Resume {
                        "恢复中…"
                    } else {
                        "重新执行中…"
                    }
                } else {
                    if self.action == FooterAction::Resume {
                        "Resuming…"
                    } else {
                        "Running again…"
                    }
                }
            } else if self.action == FooterAction::Resume {
                if self.zh {
                    "继续会话"
                } else {
                    "Continue session"
                }
            } else if self.agent_provider {
                if self.zh {
                    "新建同配置会话"
                } else {
                    "New with same config"
                }
            } else if self.zh {
                "重新运行命令"
            } else {
                "Run again"
            };
            // #84: a compact notice, not a bar across the view. It sits on the terminal's text column (16 px, the
            // canvas's own inset) and is as wide as its words and action, so its edges follow the output above it
            // whatever narrows the view (the overview dock, a split). Technical details open inside it.
            let mut card = mac::edge_fill(div(), mac::radius::GROUP, 0., mac::Edge::All)
                .id("terminal-ended-banner")
                .accessibility_id("terminal-ended-banner")
                .role(Role::Status)
                .aria_label(SharedString::from(format!("{title} {detail}")))
                .flex_none()
                .max_w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .border_1()
                .border_color(rgb(chrome.footer_edge))
                .bg(rgb(chrome.footer))
                .text_size(px(12.))
                .child(
                    div()
                        .min_h(px(36.))
                        .pl(px(12.))
                        .pr(px(4.))
                        .py(px(4.))
                        .flex()
                        // Narrow (a split, the drawer beside its list): the action wraps under the words (standard §7).
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(12.))
                        .gap_y(px(4.))
                        .when(show_status, |this| {
                            this.child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_x(px(8.))
                                    .line_height(px(16.))
                                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(chrome.text)).child(title))
                                    .child(div().id("terminal-ended-detail").truncate().min_w_0()
                                        .accessibility_id("terminal-ended-detail")
                                        .role(Role::Label)
                                        .aria_label(detail)
                                        .text_color(rgb(chrome.muted))
                                        .tooltip(move |_, cx| mac::tip(detail, tokens, cx))
                                        .child(detail)),
                            )
                        })
                        .when(self.action != FooterAction::None, |this| {
                            this.child(
                                mac::button("terminal-rerun", action, tokens, mac::ButtonKind::Default)
                                    .flex_none()
                                    .disabled(self.rerunning)
                                    .on_click(cx.listener(|view, _, _, cx| view.continue_session(cx))),
                            )
                        }),
                );
            if let Some(error) = diagnostic {
                card = card.child(div().px(px(12.)).pb(px(8.)).child(
                    mac::technical_details("terminal-footer-technical", error, self.footer_details_open,
                        self.zh, tokens, None, cx, cx.listener(|view, _, _, cx| {
                            view.footer_details_open = !view.footer_details_open;
                            cx.notify();
                        })),
                ));
            }
            root = root.child(div().flex_none().flex().px(px(16.)).pt(px(4.)).pb(px(12.)).child(card));
        }
        if let Some(position) = self.context_menu {
            let copy = if self.zh { "复制" } else { "Copy" };
            let paste = if self.zh { "粘贴" } else { "Paste" };
            root = root.child(deferred(
                mac::context_menu(position)
                    .child(
                        mac::menu(tokens)
                            .id("terminal-context-menu")
                            .role(Role::Menu)
                            .w(px(168.))
                            .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                                view.context_menu = None;
                                cx.notify();
                            }))
                            .child(
                                mac::menu_item("terminal-context-copy", copy, tokens, false, false)
                                    .child(copy)
                                    .child(mac::shortcut("Ctrl+C", tokens, false))
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.copy(false, cx);
                                        view.context_menu = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                mac::menu_item(
                                    "terminal-context-paste",
                                    paste,
                                    tokens,
                                    false,
                                    self.ended,
                                )
                                .child(paste)
                                .child(mac::shortcut("Ctrl+Shift+V", tokens, false))
                                .on_click(cx.listener(
                                    |view, _, _, cx| {
                                        view.paste_clipboard(cx);
                                        view.context_menu = None;
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            ));
        }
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
        if !self.ended && let Some(message) = self.status_message().or(completion) {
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

#[cfg(test)]
mod terminal_surface_tests {
    use super::{
        FooterAction, TerminalFontMetrics, can_continue_session, opens_context_menu,
        pty_geometry_changed, recorded_geometry, retry_operation_id, terminal_grid,
        terminal_surface_state,
    };
    use crate::worker::GridSize;
    use alacritty_terminal::term::TermMode;
    use gpui_kit::{MouseButton, font, px, size};
    use threadterm_mac::Typography;

    #[test]
    fn matches_the_desktop_terminal_grid_metrics() {
        let defaults = Typography::default();
        assert_eq!(defaults.terminal_font().family.as_ref(), "Cascadia Code");
        assert_eq!(defaults.terminal_size(), px(13.));

        let metrics = TerminalFontMetrics::from_line_metrics(
            font("Test Mono"),
            px(13.),
            px(7.5),
            px(10.),
            px(3.),
        );
        assert_eq!(metrics.font.family.as_ref(), "Test Mono");
        assert_eq!(metrics.font_size, px(13.));
        assert_eq!(metrics.cell_width, px(7.5));
        assert_eq!(metrics.cell_height, px(20.));
        assert_eq!(metrics.baseline, px(13.5));

        let tall = TerminalFontMetrics::from_line_metrics(
            font("Tall Mono"),
            px(13.),
            px(8.),
            px(18.),
            px(7.),
        );
        assert_eq!(tall.cell_height, px(25.));
        assert_eq!(tall.baseline, px(18.));
    }

    #[test]
    fn recorded_replay_geometry_survives_typography_changes() {
        let small = TerminalFontMetrics::from_line_metrics(
            font("Small Mono"),
            px(10.),
            px(6.),
            px(8.),
            px(2.),
        );
        let large = TerminalFontMetrics::from_line_metrics(
            font("Large Mono"),
            px(20.),
            px(12.),
            px(16.),
            px(4.),
        );
        let bounds = size(px(800.), px(400.));
        let recorded = Some((152, 44));
        let before = terminal_grid(bounds, &small, recorded).unwrap();
        let after = terminal_grid(bounds, &large, recorded).unwrap();
        assert_eq!((before.cols, before.rows), (152, 44));
        assert_eq!((after.cols, after.rows), (152, 44));
        assert_ne!(before.cell_width, after.cell_width);
        assert_ne!(before.cell_height, after.cell_height);
    }

    #[test]
    fn interface_zoom_does_not_change_terminal_grid_geometry() {
        let base = TerminalFontMetrics::from_line_metrics(
            font("Test Mono"),
            px(13.),
            px(8.),
            px(10.),
            px(3.),
        );
        let zoomed = TerminalFontMetrics::from_line_metrics(
            font("Test Mono"),
            px(10.4),
            px(6.4),
            px(8.),
            px(2.4),
        );
        let before = terminal_grid(size(px(800.), px(400.)), &base, None).unwrap();
        let after = terminal_grid(size(px(640.), px(320.)), &zoomed, None).unwrap();
        assert_eq!((before.cols, before.rows), (100, 20));
        assert_eq!((after.cols, after.rows), (before.cols, before.rows));
    }

    #[test]
    fn pty_resize_dedupes_cell_only_changes() {
        let initial = GridSize {
            cols: 100,
            rows: 30,
            cell_width: 8,
            cell_height: 20,
        };
        let typography_only = GridSize {
            cell_width: 10,
            cell_height: 24,
            ..initial
        };
        let new_columns = GridSize {
            cols: 80,
            ..typography_only
        };
        assert!(pty_geometry_changed(None, initial));
        assert!(!pty_geometry_changed(Some(initial), initial));
        assert!(!pty_geometry_changed(Some(initial), typography_only));
        assert!(pty_geometry_changed(Some(typography_only), new_columns));
    }

    #[test]
    fn derives_desktop_ended_actions_from_session_capability() {
        struct Case {
            name: &'static str,
            status: &'static str,
            read_only: bool,
            provider: &'static str,
            terminal_agent: Option<&'static str>,
            native_history: bool,
            live: bool,
            action: FooterAction,
        }
        let cases = [
            Case {
                name: "live shell",
                status: "running",
                read_only: false,
                provider: "shell",
                terminal_agent: None,
                native_history: false,
                live: true,
                action: FooterAction::None,
            },
            Case {
                name: "read only record",
                status: "exited",
                read_only: true,
                provider: "agent",
                terminal_agent: None,
                native_history: true,
                live: false,
                action: FooterAction::None,
            },
            Case {
                name: "ended shell reruns",
                status: "exited",
                read_only: false,
                provider: "shell",
                terminal_agent: None,
                native_history: false,
                live: false,
                action: FooterAction::Rerun,
            },
            Case {
                name: "agent history resumes",
                status: "exited",
                read_only: false,
                provider: "agent",
                terminal_agent: None,
                native_history: true,
                live: false,
                action: FooterAction::Resume,
            },
            Case {
                name: "agent without history reruns",
                status: "exited",
                read_only: false,
                provider: "agent",
                terminal_agent: None,
                native_history: false,
                live: false,
                action: FooterAction::Rerun,
            },
            Case {
                name: "terminal agent overrides provider",
                status: "exited",
                read_only: false,
                provider: "agent",
                terminal_agent: Some("custom"),
                native_history: true,
                live: false,
                action: FooterAction::Rerun,
            },
        ];
        for case in cases {
            let state = terminal_surface_state(
                case.status,
                case.read_only,
                case.provider,
                case.terminal_agent,
                case.native_history,
            );
            assert_eq!(state.live, case.live, "{}", case.name);
            assert_eq!(state.action, case.action, "{}", case.name);
        }
    }

    #[test]
    fn continuation_guard_blocks_live_read_only_and_duplicate_requests() {
        assert!(can_continue_session(true, FooterAction::Rerun, false));
        assert!(can_continue_session(true, FooterAction::Resume, false));
        assert!(!can_continue_session(false, FooterAction::Rerun, false));
        assert!(!can_continue_session(true, FooterAction::None, false));
        assert!(!can_continue_session(true, FooterAction::Rerun, true));
    }

    #[test]
    fn context_menu_preserves_terminal_mouse_reporting() {
        assert!(opens_context_menu(
            false,
            TermMode::empty(),
            false,
            MouseButton::Right,
        ));
        assert!(!opens_context_menu(
            false,
            TermMode::MOUSE_MODE,
            false,
            MouseButton::Right,
        ));
        assert!(opens_context_menu(
            false,
            TermMode::MOUSE_MODE,
            true,
            MouseButton::Right,
        ));
        assert!(opens_context_menu(
            true,
            TermMode::MOUSE_MODE,
            false,
            MouseButton::Right,
        ));
        assert!(!opens_context_menu(
            true,
            TermMode::empty(),
            false,
            MouseButton::Left,
        ));
    }

    #[test]
    fn retry_operation_id_is_stable_until_a_response_clears_it() {
        let mut operation = None;
        let first = retry_operation_id(&mut operation, || "first-id".to_owned());
        let second = retry_operation_id(&mut operation, || "second-id".to_owned());
        assert_eq!(first, "first-id");
        assert_eq!(second, "first-id");
        operation = None; // successful response clears the retained id.
        assert_eq!(
            retry_operation_id(&mut operation, || "third-id".to_owned()),
            "third-id"
        );
    }

    #[test]
    fn archived_replay_uses_only_valid_recorded_geometry() {
        assert_eq!(recorded_geometry(Some(152), Some(44)), Some((152, 44)));
        assert_eq!(recorded_geometry(Some(1), Some(44)), None);
        assert_eq!(recorded_geometry(Some(152), Some(0)), None);
        assert_eq!(recorded_geometry(None, Some(44)), None);
        assert_eq!(recorded_geometry(Some(152), None), None);
    }
}

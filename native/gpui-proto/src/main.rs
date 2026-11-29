//! ThreadTerm's desktop app in GPUI: a client of the ThreadTerm runtime (`runtime/`), which it starts when none
//! runs. `--fixture` shows the static reference data instead.
//!
//!   cargo run -- [--fixture] [--light|--dark] [--session <id>] [--scroll-test|--stream-test|--selection-probe]
//!   cargo run -- --island | --island-demo
//!
//! The runtime is found like the desktop app finds it: `THREADTERM_V3_PIPE` / `THREADTERM_V3_DATA`, else the per-user
//! defaults; it is started from `THREADTERM_V3_RUNTIME` or `runtime/threadterm-v3-runtime.exe` beside this program.

mod assets;
mod browser;
mod chat;
mod desktop;
mod desktop_preferences; // ux-w4
mod island;
mod machines;
mod new_session;
mod pages;
mod settings;
mod palette;
mod group;
mod shell;
mod sidebar;
mod store;
mod stress;
mod tiles;
mod turns;
mod widgets_status; // ux-w4: shared status words in pages

use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use serde_json::Value;
use threadterm_client::protocol::{ChatItem, Session};

use palette::Palette;
use shell::{Options, Shell};
use sidebar::ProjectRow;
use store::Store;

const FIXTURE: &str = include_str!("../reference/fixture.json");
pub const UI_FONT: &str = "Segoe UI";
pub const MONO_FONT: &str = "Cascadia Mono";
/// Chinese text. DirectWrite picks the fallback for Han characters by the per-user locale, which is often en-US on
/// a Chinese Windows (English regional format); it then lands on a font that is not Microsoft YaHei, and the
/// Chinese looks wrong. The desktop app's `--font` ends with "Microsoft YaHei UI", so name it as the fallback.
pub const CJK_FONT: &str = "Microsoft YaHei UI";

/// The UI font with the Chinese fallback. Set at each window root (`Shell`, the island) and on tooltips, which GPUI
/// draws outside the element tree; everything else inherits it.
pub fn ui_font() -> Font {
    Font { fallbacks: Some(FontFallbacks::from_fonts(vec![CJK_FONT.into()])), ..font(UI_FONT) }
}

/// Standard menu material, including the UI font's CJK fallback.
struct HoverTip {
    text: SharedString,
    anchor: Option<Bounds<Pixels>>,
}

impl Render for HoverTip {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::global(cx);
        let dark = theme.mode.is_dark();
        let p = if dark { Palette::dark() } else { Palette::light() };
        let fill = if dark { rgba(0x28282aeb) } else { rgba(0xf4f4f6eb) };
        let card = div().font(ui_font()).h(px(26.)).px(px(8.)).flex().items_center().whitespace_nowrap()
            .text_size(px(12.)).line_height(px(16.)).text_color(theme.colors.foreground)
            .bg(fill).border_1().border_color(if dark {rgba(0xffffff24)} else {rgba(0x00000024)})
            .rounded(px(6.)).shadow(vec![BoxShadow {color:hsla(0.,0.,0.,0.28), offset:point(px(0.),px(12.)),
                blur_radius:px(34.),spread_radius:px(-6.),inset:false}]).child(self.text.clone());
        if let Some(anchor) = self.anchor {
            let line = w.text_system().layout_line(self.text.clone(),px(12.),&[TextRun{len:self.text.len(),font:ui_font(),color:p.text,..Default::default()}],None);
            let left = anchor.center().x - (line.width + px(18.)) / 2.;
            anchored().position(point(left,anchor.bottom()+px(6.))).snap_to_window_with_margin(px(6.)).child(card).into_any_element()
        } else {card.into_any_element()}
    }
}

pub fn tooltip(text: impl Into<SharedString>, _window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|_| HoverTip{text:text.into(),anchor:None}).into()
}

fn toolbar_tip(button: Stateful<Div>, text: &'static str, _p: Palette) -> Stateful<Div> {
    let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
    let layout = bounds.clone();
    button.relative().child(canvas(move |at,_,_|layout.set(Some(at)),|_,_,_,_|{}).absolute().inset_0())
        .tooltip(move |_,cx|cx.new(|_|HoverTip{text:text.into(),anchor:bounds.get()}).into())
}

// ── Small building blocks ────────────────────────────────────────────────────────────────────────

// ux-w4: opening overlays remain interactive throughout the fade.
pub(crate) fn fade_overlay<E: IntoElement + Styled + 'static>(
    id: &'static str,
    overlay: E,
) -> impl IntoElement {
    overlay.with_animation(id, Animation::new(std::time::Duration::from_millis(120)), |element, progress| {
        element.opacity(progress)
    })
}

pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

use tiles::tile;

/// A hover tip on an icon-only button (the desktop app's `HoverTip`: no icon-only button without one).
fn tip(button: Stateful<Div>, text: &'static str) -> Stateful<Div> {
    button.tooltip(move |window, cx| tooltip(text, window, cx))
}

fn icon_button(id: impl Into<ElementId>, name: &str, p: &Palette) -> Stateful<Div> {
    let hover = p.fill_hover;
    div()
        .id(id.into())
        .flex_none()
        .size(px(28.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(icon(name, 15., p.muted))
}

fn load_fixture() -> (Vec<ProjectRow>, Vec<Session>, Vec<ChatItem>) {
    let fx: Value = serde_json::from_str(FIXTURE).expect("fixture.json");
    let projects = fx["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| ProjectRow { id: p["id"].as_str().unwrap().into(), name: p["name"].as_str().unwrap().into(), path: p["path"].as_str().unwrap_or_default().into(), git: false, pinned: false })
        .collect();
    let sessions = serde_json::from_value(fx["sessions"].clone()).expect("fixture sessions");
    let items = serde_json::from_value(fx["items"].clone()).expect("fixture items");
    (projects, sessions, items)
}

pub fn apply_theme(p: &Palette, cx: &mut App) {
    Theme::change(if p.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let theme = Theme::global_mut(cx);
    theme.font_family = UI_FONT.into();
    theme.font_size = px(13.);
    theme.mono_font_family = MONO_FONT.into();
    theme.mono_font_size = px(12.);
    theme.radius = px(6.);
    theme.colors.background = p.bg;
    theme.colors.foreground = p.text;
    theme.colors.border = p.border;
    theme.colors.muted = p.soft;
    theme.colors.muted_foreground = p.muted;
    theme.colors.accent = p.soft;
    theme.colors.accent_foreground = p.text;
    theme.colors.table = hsla(0., 0., 0., 0.);
    theme.colors.table_head = hsla(0., 0., 0., 0.);
    theme.colors.table_head_foreground = p.text;
    theme.colors.table_row_border = p.border;
    theme.colors.link = p.primary;
    theme.colors.caret = p.primary;
    theme.colors.selection = p.primary.opacity(0.28);
    theme.colors.input = p.border;
    // A focused field draws a soft edge, not a solid blue frame with a halo.
    theme.colors.ring = p.primary.opacity(0.5);
    theme.colors.table_hover = hsla(0., 0., 0., 0.);
    match serde_json::from_value::<HighlightTheme>(p.highlight_json()) {
        Ok(highlight) => theme.highlight_theme = Arc::new(highlight),
        Err(error) => eprintln!("syntax theme: {error}"),
    }
    Theme::sync_base(cx);
}

/// Component inputs, selections and overlays need a Base Root. Its default themed
/// background would fill the clear pixels around our restored window.
fn open_shell_window(
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<Shell>,
) -> anyhow::Result<AnyWindowHandle> {
    let transparent = options.window_background == WindowBackgroundAppearance::Transparent;
    let handle = cx.open_window(options, |window,cx| {
        let shell = build(window,cx);
        cx.new(|cx| {
            let root = gpui_kit::base::Root::new(shell,window,cx);
            if transparent {root.bg(hsla(0.,0.,0.,0.))} else {root}
        })
    })?;
    Ok(handle.into())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let theme = if flag("--light") { Some(false) } else if flag("--dark") { Some(true) } else { None };
    // ux-w4: a manual launch always opens the main window.
    let start_in_tray = cfg!(windows) && !flag("--fixture") && flag("--login-start")
        && desktop_preferences::Preferences::load(browser::native_root().as_deref()).start_in_tray;
    let options = Options {
        start_in_tray,
        fixture: flag("--fixture"),
        detached: false,
        theme,
        session: value("--session"),
        stream_test: flag("--stream-test"),
        scroll_test: flag("--scroll-test"),
        selection_probe: flag("--selection-probe"),
        page: value("--page"),
    };
    let palette = if theme == Some(false) { Palette::light() } else { Palette::dark() };
    let opaque_probe = options.scroll_test && flag("--qa-opaque-frame");
    let (island, island_demo) = (flag("--island") || flag("--island-demo"), flag("--island-demo"));
    let started = Instant::now();
    // One ThreadTerm per runtime: a second launch only brings the first one forward.
    #[cfg(windows)]
    if !options.fixture && !island {
        let key: String = threadterm_client::Endpoint::from_env()
            .map(|endpoint| endpoint.pipe_base)
            .unwrap_or_default()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        if !desktop::first_instance(&key, !flag("--login-start")) {
            eprintln!("ThreadTerm is already running");
            return;
        }
    }

    gpui_kit::application().with_assets(assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        // Leave text editing and terminal control sequences with their focused control.
        cx.bind_keys([KeyBinding::new("ctrl-k", shell::OpenCommand, Some("!Input && !Terminal"))]); // ux-w4
        apply_theme(&palette, cx);
        if island {
            island::open(island_demo, cx);
            eprintln!("island opened after {} ms", started.elapsed().as_millis());
            return;
        }
        // `--tiles`: every provider tile at 14 / 16 / 20 / 22 px in both themes, to compare with the desktop app's
        // (`reference/export_tiles.py`).
        if std::env::args().any(|arg| arg == "--tiles") {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(760.), px(190.)), cx))),
                titlebar: Some(TitlebarOptions { title: Some("Tiles".into()), appears_transparent: false, traffic_light_position: None }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| tiles::Sheet)).expect("open window");
            return;
        }
        let window_options = WindowOptions {
            show: !start_in_tray, focus: !start_in_tray, // ux-w4
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1420.), px(880.)), cx))),
            titlebar: Some(TitlebarOptions { title: Some("ThreadTerm".into()), appears_transparent: true, traffic_light_position: None }),
            // The shell supplies the opaque, rounded application surface. Keeping the
            // host transparent exposes its 10 px desktop-style gutter around it.
            window_background: if opaque_probe { WindowBackgroundAppearance::Opaque } else { WindowBackgroundAppearance::Transparent },
            ..Default::default()
        };
        let (store, items) = if options.fixture {
            let (projects, sessions, items) = load_fixture();
            (cx.new(|_| Store::fixture(projects, sessions)), items)
        } else {
            (cx.new(Store::new), Vec::new())
        };
        let selection_probe = options.selection_probe;
        open_shell_window(window_options, cx, |window, cx| {
            cx.new(|cx| {
                if selection_probe {
                    stress::report_selection(window, cx);
                }
                Shell::new(palette, store, items, options, window, cx)
            })
        })
        .expect("open window");
        eprintln!("window opened after {} ms", started.elapsed().as_millis());
    });
}

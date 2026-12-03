//! ThreadTerm's desktop app in GPUI: a client of the ThreadTerm runtime (`runtime/`), which it starts when none
//! runs. `--fixture` shows the static reference data instead.
//!
//!   cargo run -- [--fixture] [--light|--dark] [--session <id>] [--scroll-test|--stream-test|--selection-probe]
//!   cargo run -- --island | --island-demo
//!
//! The runtime is found like the desktop app finds it: `THREADTERM_V3_PIPE` / `THREADTERM_V3_DATA`, else the per-user
//! defaults; it is started from `THREADTERM_V3_RUNTIME` or `runtime/threadterm-v3-runtime.exe` beside this program.
//!
//! On Windows it is a windowed program: as a console program every launch also opened an empty console window, with
//! its own taskbar button and console icon. Whoever starts it can still hand it stdout/stderr (the QA rig does); a
//! panic is also kept in `panic.log` beside the native data ([`keep_panics`]).

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod assets;
mod browser;
mod chat;
mod desktop;
mod desktop_preferences; // ux-w4
mod island;
mod icons;
mod machines;
mod new_session;
mod pages;
mod settings;
mod session_link;
mod palette;
mod group;
mod shell;
mod sidebar;
mod store;
mod stress;
mod tiles;
mod turns;
mod widgets_status;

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

thread_local! {
    static UI_FAMILY: std::cell::RefCell<SharedString> = std::cell::RefCell::new(UI_FONT.into());
}

/// The UI font with the Chinese fallback. Set at each window root (`Shell`, the island) and on tooltips, which GPUI
/// draws outside the element tree; everything else inherits it.
pub fn ui_font() -> Font {
    UI_FAMILY.with(|family| threadterm_mac::Typography::font(family.borrow().clone()))
}

actions!(typography, [IncreaseUiSize, DecreaseUiSize, ResetUiSize]);

#[cfg(windows)]
struct WindowsUiScale(std::rc::Rc<gpui_windows::WindowsPlatform>, Option<f32>);

#[cfg(windows)]
impl Global for WindowsUiScale {}

pub(crate) fn apply_typography(typography: threadterm_mac::Typography, cx: &mut App) {
    #[cfg(windows)]
    let typography = {
        let mut typography = typography;
        if let Some(WindowsUiScale(platform, qa_override)) = cx.try_global::<WindowsUiScale>() {
            typography.ui_zoom = qa_override.unwrap_or(typography.ui_zoom);
            platform.set_user_scale(typography.ui_zoom);
        }
        typography
    };
    #[cfg(not(windows))]
    let typography = threadterm_mac::Typography { ui_zoom: 1.0, ..typography };
    if cx.try_global::<threadterm_mac::Typography>() == Some(&typography) {
        return;
    }
    UI_FAMILY.with(|family| family.replace(typography.ui_family.clone()));
    let theme = Theme::global_mut(cx);
    theme.font_family = typography.ui_family.clone();
    theme.mono_font_family = typography.code_family.clone();
    theme.mono_font_size = typography.code_size();
    cx.set_global(typography);
    Theme::sync_base(cx);
    cx.refresh_windows();
}

/// Standard menu material, including the UI font's CJK fallback.
struct HoverTip {
    text: SharedString,
}

impl Global for Palette {}

impl Render for HoverTip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.global::<Palette>().to_owned().into();
        threadterm_mac::tooltip_label(tokens, self.text.clone(), window.viewport_size().width)
            .font(ui_font())
    }
}

pub fn tooltip(text: impl Into<SharedString>, _window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|_| HoverTip { text: text.into() }).into()
}

// ── Small building blocks ────────────────────────────────────────────────────────────────────────

// ux-w4: opening overlays remain interactive throughout the fade.
pub(crate) fn fade_overlay<E: IntoElement + Styled + 'static>(
    id: &'static str,
    overlay: E,
) -> impl IntoElement {
    fade_overlay_with_duration(id, overlay, 120)
}

/// Appearance settings use the same policy for sheet and scrim entry. A
/// zero-duration policy still produces the complete, interactive overlay.
pub(crate) fn fade_overlay_with_duration<E: IntoElement + Styled + 'static>(
    id: &'static str,
    overlay: E,
    duration_ms: u64,
) -> AnyElement {
    if duration_ms == 0 {
        return overlay.into_any_element();
    }
    overlay.with_animation(
        id,
        Animation::new(std::time::Duration::from_millis(duration_ms)),
        |element, progress| element.opacity(progress),
    ).into_any_element()
}

/// Passive exit transition for an already-dismissed overlay.
pub(crate) fn fade_overlay_out<E: IntoElement + Styled + 'static>(
    id: &'static str,
    overlay: E,
    duration_ms: u64,
) -> impl IntoElement {
    overlay.with_animation(
        id,
        Animation::new(std::time::Duration::from_millis(duration_ms)),
        |element, progress| element.opacity(1. - progress),
    )
}

pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// A loader that turns while work goes on (#80): one turn per 900 ms, every spinner in step, at most 12 frames a
/// second. It follows the status rings' motion policy and holds still under reduced motion. `glyph` is the icon
/// already styled for its place; it stops when its row goes away.
pub fn spinner(id: impl Into<ElementId>, glyph: Svg) -> AnyElement {
    if !threadterm_mac::status_ring_turns() {
        return glyph.into_any_element();
    }
    glyph
        .with_animation(
            id,
            Animation::new(std::time::Duration::from_millis(900)).repeat_synced().with_max_fps(12.),
            |glyph, progress| glyph.with_transformation(Transformation::rotate(radians(progress * std::f32::consts::TAU))),
        )
        .into_any_element()
}

use tiles::tile;

/// A hover tip on an icon-only button (the desktop app's `HoverTip`: no icon-only button without one).
fn tip(button: Stateful<Div>, text: &'static str) -> Stateful<Div> {
    button.aria_label(text).tooltip(move |window, cx| tooltip(text, window, cx))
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
    cx.set_global(*p);
    Theme::change(if p.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let typography = threadterm_mac::Typography::current(cx);
    let theme = Theme::global_mut(cx);
    theme.font_family = typography.ui_family.clone();
    theme.font_size = px(13.);
    theme.mono_font_family = typography.code_family.clone();
    theme.mono_font_size = typography.code_size();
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

/// Component inputs, selections and overlays share the native window's root.
fn open_shell_window(
    mut options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<Shell>,
) -> anyhow::Result<AnyWindowHandle> {
    options.windows_corner_radius = Some(px(threadterm_mac::radius::WINDOW));
    let handle = cx.open_window(options, |window, cx| {
        let shell = build(window, cx);
        cx.new(|cx| gpui_kit::base::Root::new(shell, window, cx))
    })?;
    Ok(handle.into())
}

/// Appends each panic (message, place, backtrace) to `panic.log` in the native data folder, then runs the default hook.
/// The log rolls over to `panic.old.log` past 1 MiB.
fn keep_panics(root: Option<std::path::PathBuf>) {
    let Some(root) = root else { return };
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write as _;
        let path = root.join("panic.log");
        if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > 1 << 20) {
            let _ = std::fs::rename(&path, root.join("panic.old.log"));
        }
        let _ = std::fs::create_dir_all(&root);
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let seconds = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            let _ = writeln!(file, "[unix {seconds}] {info}\n{}\n", std::backtrace::Backtrace::force_capture());
        }
        default(info);
    }));
}

fn main() {
    keep_panics(browser::native_root());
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
    let qa_no_activate = flag("--qa-no-activate");
    let palette = if theme == Some(false) { Palette::light() } else { Palette::dark() };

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

    #[cfg(windows)]
    let windows_platform = {
        let platform = std::rc::Rc::new(
            gpui_windows::WindowsPlatform::new(false).expect("initialize Windows platform"),
        );
        if let Some(scale) = qa_ui_scale("THREADTERM_QA_UI_SCALE") {
            platform.set_user_scale(scale);
        }
        platform
    };
    #[cfg(windows)]
    let application = Application::with_platform(windows_platform.clone());
    #[cfg(not(windows))]
    let application = gpui_kit::application();

    application.with_assets(assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        #[cfg(windows)]
        cx.set_global(WindowsUiScale(
            windows_platform.clone(),
            qa_ui_scale("THREADTERM_QA_UI_SCALE"),
        ));
        cx.bind_keys([
            KeyBinding::new("ctrl-=", IncreaseUiSize, None),
            KeyBinding::new("ctrl--", DecreaseUiSize, None),
            KeyBinding::new("ctrl-0", ResetUiSize, None),
        ]);
        cx.on_action(|_: &IncreaseUiSize, cx| settings::typography::zoom(Some(1), cx));
        cx.on_action(|_: &DecreaseUiSize, cx| settings::typography::zoom(Some(-1), cx));
        cx.on_action(|_: &ResetUiSize, cx| settings::typography::zoom(None, cx));
        chat::bind_menu_keys(cx); // ux2-c: the composer popovers own their navigation keys.
        // The active sheet handles Tab itself, including inputs that have
        // their own bindings. Let these keys reach its capture handler.
        cx.bind_keys(
            ["CatalogueSheet", "CatalogueSheet > Input"].into_iter().flat_map(|context| {
                ["tab", "shift-tab"].map(|key| KeyBinding::new(key, NoAction, Some(context)))
            }),
        );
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
            show: !start_in_tray,
            focus: !start_in_tray && !qa_no_activate,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1420.), px(880.)), cx))),
            titlebar: Some(TitlebarOptions { title: Some("ThreadTerm".into()), appears_transparent: true, traffic_light_position: None }),
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        };
        let (store, items) = if options.fixture {
            let (projects, sessions, items) = load_fixture();
            (cx.new(|_| Store::fixture(projects, sessions)), items)
        } else {
            (cx.new(Store::new), Vec::new())
        };
        settings::typography::init(store.clone(), cx);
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
        #[cfg(windows)]
        if let Some(scale) = qa_ui_scale("THREADTERM_QA_UI_SCALE_AFTER_OPEN") {
            cx.global_mut::<WindowsUiScale>().1 = Some(scale);
            apply_typography(threadterm_mac::Typography::current(cx), cx);
        }
        eprintln!("window opened after {} ms", started.elapsed().as_millis());
    });
}

#[cfg(windows)]
fn qa_ui_scale(name: &str) -> Option<f32> {
    let scale: f32 = std::env::var(name).ok()?.parse().ok()?;
    (0.8..=1.6).contains(&scale).then_some(scale)
}

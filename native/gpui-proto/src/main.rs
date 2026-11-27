//! ThreadTerm's desktop app in GPUI: a client of the ThreadTerm runtime (`runtime/`), which it starts when none
//! runs. `--fixture` shows the static reference data instead.
//!
//!   cargo run -- [--fixture] [--light|--dark] [--session <id>] [--scroll-test|--stream-test|--selection-probe]
//!   cargo run -- --island | --island-demo
//!
//! The runtime is found like the desktop app finds it: `THREADTERM_V3_PIPE` / `THREADTERM_V3_DATA`, else the per-user
//! defaults; it is started from `THREADTERM_V3_RUNTIME` or `runtime/threadterm-v3-runtime.exe` beside this program.

mod assets;
mod chat;
mod desktop;
mod island;
mod machines;
mod new_session;
mod pages;
mod palette;
mod group;
mod shell;
mod sidebar;
mod store;
mod stress;
mod turns;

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

// ── Small building blocks ────────────────────────────────────────────────────────────────────────

pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// The session list's AgentTile: brand gradient, inset edge, top highlight, 72% mark.
fn tile(provider: &str, size: f32, p: &Palette) -> Div {
    let (top, bottom) = match provider {
        "claude" => (rgb(0xE8947A), rgb(0xD3694A)),
        "codex" => (rgb(0xA99CFF), rgb(0x3D46F2)),
        "kimi" | "pi" => (rgb(0x34343A), rgb(0x111114)),
        "shell" | "custom" | "" => (p.shell_a.to_rgb(), p.shell_b.to_rgb()),
        _ => (rgb(0x34343A), rgb(0x111114)),
    };
    let brand = matches!(provider, "claude" | "codex" | "kimi" | "pi");
    let lettered = !brand && provider != "shell";
    let mark_scale = if provider == "codex" { 0.84 } else { 0.72 };
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.27))
        .bg(linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(bottom, 1.)))
        .shadow(vec![
            BoxShadow { color: hsla(0., 0., 0., 0.45), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: true },
            BoxShadow { color: hsla(0., 0., 1., 0.30), offset: point(px(0.), px(1.)), blur_radius: px(0.), spread_radius: px(0.), inset: true },
        ])
        .flex()
        .items_center()
        .justify_center()
        .child(if brand {
            img(SharedString::from(format!("tiles/{provider}.svg"))).size(px(size * mark_scale)).into_any_element()
        } else if lettered {
            div()
                .text_size(px(size * 0.62))
                .font_weight(FontWeight::BOLD)
                .text_color(hsla(0., 0., 1., 0.92))
                .child(SharedString::from(provider.chars().next().unwrap_or('?').to_ascii_uppercase().to_string()))
                .into_any_element()
        } else {
            svg().path("tiles/shell.svg").size(px(size * 0.72)).text_color(p.shell_ink).into_any_element()
        })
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
        .map(|p| ProjectRow { id: p["id"].as_str().unwrap().into(), name: p["name"].as_str().unwrap().into(), path: p["path"].as_str().unwrap_or_default().into(), git: false })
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
    theme.colors.ring = p.primary;
    theme.colors.table_hover = hsla(0., 0., 0., 0.);
    match serde_json::from_value::<HighlightTheme>(p.highlight_json()) {
        Ok(highlight) => theme.highlight_theme = Arc::new(highlight),
        Err(error) => eprintln!("syntax theme: {error}"),
    }
    Theme::sync_base(cx);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let theme = if flag("--light") { Some(false) } else if flag("--dark") { Some(true) } else { None };
    let options = Options {
        fixture: flag("--fixture"),
        theme,
        session: value("--session"),
        stream_test: flag("--stream-test"),
        scroll_test: flag("--scroll-test"),
        selection_probe: flag("--selection-probe"),
        page: value("--page"),
    };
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
        if !desktop::first_instance(&key) {
            eprintln!("ThreadTerm is already running; brought it forward");
            return;
        }
    }

    gpui_kit::application().with_assets(assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        // Ctrl K opens the command palette from anywhere in the window (`App.tsx`).
        cx.bind_keys([KeyBinding::new("ctrl-k", shell::OpenCommand, None)]);
        apply_theme(&palette, cx);
        if island {
            island::open(island_demo, cx);
            eprintln!("island opened after {} ms", started.elapsed().as_millis());
            return;
        }
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1420.), px(880.)), cx))),
            titlebar: Some(TitlebarOptions { title: Some("ThreadTerm".into()), appears_transparent: true, traffic_light_position: None }),
            ..Default::default()
        };
        let (store, items) = if options.fixture {
            let (projects, sessions, items) = load_fixture();
            (cx.new(|_| Store::fixture(projects, sessions)), items)
        } else {
            (cx.new(Store::new), Vec::new())
        };
        let selection_probe = options.selection_probe;
        gpui_kit::open_window(window_options, cx, |window, cx| {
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

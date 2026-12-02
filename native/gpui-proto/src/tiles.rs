//! The session list's AgentTile (`renderer/src/components/PrototypeIcon.tsx`, `.agent-tile` in `styles.css`): the one
//! provider icon of the app, an owner rule. Brand gradient, theme edge, top highlight, drop shadow and sheen, with the
//! brand's mark; providers without a brand tile get the shell tile (never a letter).
//!
//! Marks are one-colour layers (`reference/export_tiles.py`) drawn as masks at the tile's exact size. An SVG image
//! would be rasterized at 2x and shrunk on the GPU, which blurs a 12 px mark (Codex's `>_` turned into two dots).

use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::palette::Palette;

pub(crate) fn usage_provider_name(id: &str) -> &str {
    match id {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "grok" => "Grok Build",
        "kimi" => "Kimi Code",
        "opencode" => "OpenCode",
        "pi" => "Pi",
        "gemini" => "Gemini CLI",
        "copilot" => "GitHub Copilot CLI",
        "agy" => "Antigravity",
        "omp" => "Oh My Pi",
        "zcode" => "ZCode",
        "dsh" => "DeepSeek Harness",
        "codebuddy" => "CodeBuddy",
        "workbuddy" => "WorkBuddy",
        "mcode" => "MiniMax Code",
        _ => id,
    }
}

struct Brand {
    /// The fill, top to bottom; Codex has a middle stop.
    fill: (u32, Option<(u32, f32)>, u32),
    /// The mark's layers (`assets/tiles/<layer>.svg`) and their colours; none for Gemini's gradient mark.
    layers: &'static [(&'static str, u32)],
    /// The mark's share of the tile (`.agent-tile svg` 72%, `-codex-mark` 84%, `-opencode-mark` 56%).
    scale: f32,
}

fn brand(name: &str) -> Option<Brand> {
    let plain = |top, bottom, layers, scale| Brand { fill: (top, None, bottom), layers, scale };
    Some(match name {
        "claude" => plain(0xE8947A, 0xD3694A, &[("claude-0", 0xFFFFFF)], 0.72),
        "codex" => Brand { fill: (0xA99CFF, Some((0x6476FF, 0.55)), 0x3D46F2), layers: &[("codex-0", 0xFFFFFF)], scale: 0.84 },
        "gemini" => plain(0xFFFFFF, 0xEEEEF2, &[], 0.72),
        "kimi" => plain(0x34343A, 0x111114, &[("kimi-0", 0x3B9BFF), ("kimi-1", 0xFFFFFF)], 0.72),
        "grok" => plain(0x3A3A3F, 0x0E0E10, &[("grok-0", 0xFFFFFF)], 0.72),
        "opencode" => plain(0x4A4441, 0x211E1D, &[("opencode-0", 0xFFFFFF)], 0.56),
        "pi" => plain(0x34343A, 0x111114, &[("pi-0", 0xF09082), ("pi-1", 0x4D9ABF), ("pi-2", 0xF1BE58)], 0.72),
        "agy" => plain(tile_rgb([66, 133, 244]), tile_rgb([0, 185, 92]), &[("agy-0", TILE_WHITE)], 0.68),
        "copilot" => plain(tile_rgb([36, 41, 47]), tile_rgb([13, 17, 23]), &[("copilot-0", TILE_WHITE)], 0.72),
        "dsh" => plain(tile_rgb([113, 132, 255]), tile_rgb([77, 107, 254]), &[("dsh-0", TILE_WHITE)], 0.68),
        "zcode" => plain(tile_rgb([36, 38, 40]), tile_rgb([5, 5, 5]), &[("zcode-0", TILE_WHITE)], 0.72),
        "codebuddy" => plain(tile_rgb([108, 77, 255]), tile_rgb([46, 169, 157]), &[("codebuddy-0", TILE_WHITE)], 0.66),
        "workbuddy" => plain(tile_rgb([1, 200, 134]), tile_rgb([148, 211, 120]), &[("workbuddy-0", TILE_WHITE)], 0.62),
        "mcode" => plain(tile_rgb([226, 22, 126]), tile_rgb([254, 96, 60]), &[("mcode-0", TILE_WHITE)], 0.66),
        _ => return None,
    })
}

const TILE_WHITE: u32 = tile_rgb([255; 3]);

const fn tile_rgb([r, g, b]: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, r, g, b])
}

pub fn tile(provider: &str, size: f32, p: &Palette) -> Div {
    let normalized = provider.to_ascii_lowercase();
    let name = match normalized.as_str() {
        "antigravity" => "agy",
        "claude code" => "claude",
        "github copilot cli" => "copilot",
        "gemini cli" => "gemini",
        "grok build" => "grok",
        "kimi code" => "kimi",
        "deepseek harness" => "dsh",
        "minimax code" => "mcode",
        "oh my pi" => "omp",
        _ => normalized.as_str(),
    }
    .to_owned();
    let brand = brand(&name);
    let radius = px(size * 0.27);
    let black = |a: f32| hsla(0., 0., 0., a);
    let white = |a: f32| hsla(0., 0., 1., a);
    // `--tile-edge` / `--tile-drop`: mixed from the text colour, black in dark themes (light text would glow).
    let (edge, drop) = if p.dark { (black(0.45), black(0.5)) } else { (p.text.opacity(0.2), p.text.opacity(0.18)) };
    let sheen = if brand.is_some() { 1. } else { 0.6 };
    let (top, middle, bottom): (Hsla, Option<(Hsla, f32)>, Hsla) = match &brand {
        Some(b) => (rgb(b.fill.0).into(), b.fill.1.map(|(colour, at)| (rgb(colour).into(), at)), rgb(b.fill.2).into()),
        None => (p.shell_a, None, p.shell_b),
    };
    // GPUI gradients have two stops: a middle stop ends the tile's gradient there, a second layer goes on from it.
    let fill = match middle {
        Some((colour, at)) => linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(colour, at)),
        None => linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(bottom, 1.)),
    };
    let mark_size = size * brand.as_ref().map_or(0.72, |b| b.scale);
    let mark: AnyElement = match &brand {
        Some(b) if b.layers.is_empty() => gemini(mark_size).into_any_element(),
        Some(b) => div()
            .relative()
            .size(px(mark_size))
            .children(b.layers.iter().flat_map(|(layer, colour)| {
                let path = SharedString::from(format!("tiles/{layer}.svg"));
                // `drop-shadow(0 .5px .6px black 22%)` under the mark, then the mark.
                [
                    svg().path(path.clone()).absolute().top(px(0.5)).left_0().size(px(mark_size)).text_color(black(0.22)),
                    svg().path(path).absolute().top_0().left_0().size(px(mark_size)).text_color(rgb(*colour)),
                ]
            }))
            .into_any_element(),
        None => {
            let glyph = match name.as_str() {
                "copilot" => Some("messages-square"),
                "agy" => Some("sparkles"),
                "omp" => Some("git-branch"),
                "zcode" => Some("square-pen"),
                "dsh" => Some("layers"),
                "codebuddy" => Some("message-square"),
                "workbuddy" | "group" => Some("users"),
                "mcode" => Some("target"),
                _ => None,
            };
            if let Some(glyph) = glyph {
                crate::icon(glyph, mark_size, p.shell_ink).into_any_element()
            } else {
                svg().path("tiles/shell-0.svg").size(px(mark_size)).text_color(p.shell_ink).into_any_element()
            }
        }
    };
    let layer = || div().absolute().left_0().right_0();
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .rounded(radius)
        .bg(fill)
        .shadow(vec![BoxShadow { color: drop, offset: point(px(0.), px(1.)), blur_radius: px(2.), spread_radius: px(0.), inset: false }])
        .when_some(middle, |this, (colour, at)| {
            this.child(layer().top(relative(at)).bottom_0().rounded_b(radius).bg(linear_gradient(
                180.,
                linear_color_stop(colour, 0.),
                linear_color_stop(bottom, 1.),
            )))
        })
        // `inset 0 0 0 1px var(--tile-edge), inset 0 1px 0 white 30%`
        .child(layer().top_0().bottom_0().rounded(radius).shadow(vec![
            BoxShadow { color: edge, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: true },
            BoxShadow { color: white(0.3), offset: point(px(0.), px(1.)), blur_radius: px(0.), spread_radius: px(0.), inset: true },
        ]))
        .child(layer().top_0().bottom_0().flex().items_center().justify_center().child(mark))
        // `::after`, over the mark: white 26% → white 4% at 48% → black 6% (60% of that on the shell tile).
        .child(layer().top_0().h(relative(0.48)).rounded_t(radius).bg(linear_gradient(
            180.,
            linear_color_stop(white(0.26 * sheen), 0.),
            linear_color_stop(white(0.04 * sheen), 1.),
        )))
        .child(layer().top(relative(0.48)).bottom_0().rounded_b(radius).bg(linear_gradient(
            180.,
            linear_color_stop(white(0.04 * sheen), 0.),
            linear_color_stop(black(0.06 * sheen), 1.),
        )))
}

/// Gemini's mark keeps its gradients, so it is an image. An image is rasterized at 2x its own size: the SVG gets the
/// mark's size, so it is drawn at 2x and halved rather than shrunk fourfold.
fn gemini(size: f32) -> Img {
    const MARK: &str = include_str!("../assets/tiles/gemini.svg");
    let sized = MARK.replacen("<svg ", &format!("<svg width=\"{size:.2}\" height=\"{size:.2}\" "), 1);
    img(Arc::new(Image::from_bytes(ImageFormat::Svg, sized.into_bytes()))).size(px(size))
}

/// `--tiles`: the reference sheet (the same grid as the desktop app's, rendered by `tiles_reference.py`).
pub struct Sheet;

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let providers = ["claude", "codex", "gemini", "kimi", "grok", "opencode", "pi", "shell"];
        let theme = |p: Palette| {
            div()
                .px(px(18.))
                .py(px(14.))
                .bg(p.sidebar)
                .flex()
                .flex_col()
                .gap(px(10.))
                .children([14., 16., 20., 22.].map(|size| {
                    div().flex().gap(px(6.)).children(
                        providers.map(|name| div().w(px(34.)).h(px(22.)).flex().items_center().justify_center().child(tile(name, size, &p))),
                    )
                }))
        };
        div().size_full().flex().items_start().bg(rgb(0xffffff)).child(theme(Palette::light())).child(theme(Palette::dark()))
    }
}

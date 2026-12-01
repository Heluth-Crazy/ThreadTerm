use gpui_kit::{BoxShadow, Hsla, black, hsla, point, px, rgb, white};

/// Logical pixels. Supply these radii to edge_fill when a child touches the edge.
pub mod radius {
    pub const WINDOW: f32 = 10.;
    pub const SHEET: f32 = 12.;
    pub const POPOVER: f32 = 14.;
    pub const PALETTE: f32 = 14.;
    pub const OVERVIEW: f32 = 16.;
    pub const MENU: f32 = 9.;
    pub const MENU_ITEM: f32 = 5.;
    pub const GROUP: f32 = 10.;
    pub const BUTTON: f32 = 6.;
    pub const FIELD: f32 = 7.;
    pub const ROW: f32 = 6.;
    pub const BUBBLE: f32 = 18.;
    pub const CODE: f32 = 9.;
    pub const TRACK: f32 = 8.;
    pub const SEGMENT: f32 = 6.;
    pub const TAB: f32 = 8.;
    pub const TOOLTIP: f32 = 6.;
    pub const CHART_BAR: f32 = 3.;
    pub const CHART_SWATCH: f32 = 2.;
}

pub const MENU_PADDING: f32 = 5.;
pub const MENU_ITEM_HEIGHT: f32 = 24.;
pub const FIELD_HEIGHT: f32 = 28.;
pub const BUTTON_HEIGHT: f32 = 26.;
pub const SHEET_TOP: f32 = 46. + 8.;

pub fn inspector(dark: bool) -> Hsla {
    rgb(if dark { 0x232325 } else { 0xf6f6f8 }).into()
}

/// Copyable view of the active preset. With no backdrop blur, material fills must
/// be opaque even when a custom theme supplies an alpha channel.
#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    pub dark: bool,
    pub surface: Hsla,
    pub raised: Hsla,
    pub control: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub border: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub danger: Hsla,
}

impl Tokens {
    /// Stock roles from renderer/src/styles.css. Product callers convert their
    /// existing palette to Tokens so saved overrides reach every component.
    pub fn neutral(dark: bool) -> Self {
        let color = |light, night| rgb(if dark { night } else { light }).into();
        let ink = if dark { white() } else { black() };
        Self {
            dark,
            surface: color(0xffffff, 0x1e1e1e),
            raised: color(0xf5f5f7, 0x2a2a2c),
            control: color(0xffffff, 0x3a3a3c),
            text: color(0x1d1d1f, 0xececec),
            muted: color(0x6e6e73, 0x98989d),
            faint: color(0xa1a1a6, 0x636366),
            border: ink.opacity(if dark { 0.085 } else { 0.095 }),
            hover: ink.opacity(if dark { 0.055 } else { 0.045 }),
            selected: ink.opacity(if dark { 0.1 } else { 0.08 }),
            accent: color(0x007aff, 0x0a84ff),
            on_accent: white(),
            danger: color(0xd70015, 0xff453a),
        }
    }

    pub fn menu_fill(self) -> Hsla {
        let neutral = Self::neutral(self.dark);
        if self.raised == neutral.raised {
            rgb(if self.dark { 0x28282a } else { 0xf4f4f6 }).into()
        } else {
            self.surface.alpha(1.).blend(self.raised)
        }
    }

    pub fn hairline(self) -> Hsla {
        self.border.opacity(0.5)
    }

    pub fn focus_color(self) -> Hsla {
        self.accent.alpha(0.45)
    }

    /// Destructive labels in an opaque button use white ink. Preserve the
    /// preset hue while reducing its luminance until white reaches 4.5:1.
    pub fn danger_fill(self) -> Hsla {
        let mut fill = self.danger.alpha(1.);
        while luminance(fill) > (1.05 / 4.5 - 0.05) {
            fill = fill.blend(black().opacity(0.04));
        }
        fill
    }

    /// A fill under `on_accent` text, such as a selected navigation row: the accent, darkened (lightened under dark
    /// ink) in small steps until the text reads at 4.5:1. The stock blues carry white at only 4.0:1 (light) and
    /// 3.7:1 (dark).
    pub fn accent_fill(self) -> Hsla {
        let ink = luminance(self.on_accent);
        let toward = if ink > 0.179 { black() } else { white() };
        let mut fill = self.accent.alpha(1.);
        for _ in 0..60 {
            let value = luminance(fill);
            if (ink.max(value) + 0.05) / (ink.min(value) + 0.05) >= 4.5 {
                break;
            }
            fill = fill.blend(toward.opacity(0.04));
        }
        fill
    }

    pub fn group_fill(self) -> Hsla {
        if self.dark && self.raised == Self::neutral(true).raised {
            rgb(0x262628).into()
        } else {
            self.surface.alpha(1.).blend(self.raised)
        }
    }
}

pub(crate) fn luminance(color: Hsla) -> f32 {
    let linear = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let rgb = color.to_rgb();
    0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
}

pub fn contrast_ratio(ink: Hsla, background: Hsla) -> f32 {
    let background = luminance(background);
    let ink = luminance(ink);
    (ink.max(background) + 0.05) / (ink.min(background) + 0.05)
}

/// Quick-accent swatches in the order shown in Appearance settings.
pub const APPEARANCE_ACCENTS: [u32; 9] = [
    0x3478f6, 0x8856dc, 0xd44585, 0xcc414d, 0xc65e1b, 0xb18710, 0x33844b, 0x168385, 0x737780,
];

/// Keep a semantic label's hue where possible on its actual, opaque backing.
pub fn label_ink(ink: Hsla, background: Hsla) -> Hsla {
    let bg = luminance(background);
    let end = if bg > 0.179 { black() } else { white() };
    let mut candidate = ink.alpha(1.);
    for step in 1..=20 {
        let fg = luminance(candidate);
        if (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05) >= 4.5 {
            return candidate;
        }
        candidate = ink.alpha(1.).blend(end.opacity(step as f32 / 20.));
    }
    end
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevation {
    Window,
    Sheet,
    Popover,
    Palette,
    Card,
    Tooltip,
}

impl Elevation {
    pub fn edge(self, t: Tokens) -> Hsla {
        match self {
            Self::Window | Self::Sheet => black().opacity(if t.dark { 0.375 } else { 0.11 }),
            Self::Card => t.hairline(),
            _ if t.dark => white().opacity(0.06),
            _ => black().opacity(0.07),
        }
    }

    pub fn shadow(self, t: Tokens) -> BoxShadow {
        let (offset, blur, spread, alpha) = match self {
            Self::Window => (30., 90., -10., if t.dark { 0.75 } else { 0.45 }),
            Self::Sheet => (24., 70., -10., if t.dark { 0.7 } else { 0.45 }),
            Self::Popover | Self::Tooltip => (12., 34., -6., 0.28),
            Self::Palette => (24., 70., -10., 0.4),
            Self::Card => (8., 24., 0., if t.dark { 0.32 } else { 0.08 }),
        };
        shadow(offset, blur, spread, hsla(0., 0., 0., alpha))
    }
}

pub(crate) fn shadow(y: f32, blur: f32, spread: f32, color: Hsla) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

#[cfg(test)]
mod accent_tests {
    use super::{Tokens, luminance};

    #[test]
    fn accent_fill_carries_its_ink_at_four_and_a_half_to_one() {
        for dark in [false, true] {
            let t = Tokens::neutral(dark);
            let (ink, fill) = (luminance(t.on_accent), luminance(t.accent_fill()));
            let ratio = (ink.max(fill) + 0.05) / (ink.min(fill) + 0.05);
            assert!(ratio >= 4.5, "dark={dark}: {ratio}");
            // The plain accent falls short, so the fill must have moved.
            let plain = luminance(t.accent);
            assert!((ink.max(plain) + 0.05) / (ink.min(plain) + 0.05) < 4.5);
        }
    }
}

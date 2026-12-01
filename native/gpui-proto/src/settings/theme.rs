//! Preset data mirrors renderer/src/themePresets.ts (licenses in THIRD_PARTY_NOTICES).
use super::*;
use std::sync::LazyLock;
use threadterm_client::protocol::Settings;

#[derive(serde::Deserialize)]
pub(super) struct Preset {
    pub id: String,
    pub family: String,
    pub name: String,
    pub mode: String,
    pub colors: Value,
    pub syntax: crate::palette::Syntax,
    pub ansi: [String; 16],
}
pub(super) static PRESETS: LazyLock<Vec<Preset>> =
    LazyLock::new(|| serde_json::from_str(include_str!("presets.json")).expect("bundled presets"));
pub(super) fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}
pub(super) fn selection(s: &Settings) -> &str {
    s.extra
        .get("themeSelection")
        .and_then(Value::as_str)
        .or(s.theme.as_deref())
        .unwrap_or("system")
}
pub(super) fn mode(sel: &str) -> &str {
    if let Some(id) = sel.strip_prefix("preset:") {
        preset(id).map_or("system", |p| p.mode.as_str())
    } else if sel.starts_with("system:") {
        "system"
    } else {
        sel
    }
}
pub(super) fn family_mode(family: &str, mode: &str) -> String {
    if family == "threadterm" {
        return mode.into();
    }
    let light = PRESETS
        .iter()
        .find(|p| p.family == family && p.mode == "light");
    let dark = PRESETS
        .iter()
        .find(|p| p.family == family && p.mode == "dark");
    if mode == "system" && light.is_some() && dark.is_some() {
        return format!("system:{family}");
    }
    let id = if mode == "light" {
        light.map_or("threadterm-light", |p| p.id.as_str())
    } else {
        dark.or(light).map_or("threadterm-dark", |p| p.id.as_str())
    };
    format!("preset:{id}")
}
pub(super) fn concrete(s: &Settings, dark: bool) -> &'static Preset {
    let sel = selection(s);
    let default = if dark {
        "threadterm-dark"
    } else {
        "threadterm-light"
    };
    let id = match sel {
        "light" => "threadterm-light",
        "dark" => "threadterm-dark",
        _ => sel.strip_prefix("preset:").unwrap_or(default),
    };
    if let Some(f) = sel.strip_prefix("system:") {
        if let Some(p) = PRESETS
            .iter()
            .find(|p| p.family == f && (p.mode == "dark") == dark)
            .or_else(|| PRESETS.iter().find(|p| p.family == f))
        {
            return p;
        }
    }
    if let Some(name) = sel.strip_prefix("custom:") {
        if let Some(c) = s.extra.get("customThemes").and_then(|t| t.get(name)) {
            if let Some(base) = c["base"].as_str().and_then(preset) {
                return base;
            }
            if let Some(v) = c["surface"].as_str().and_then(hex) {
                return preset(if luminance(v) < 0.5 {
                    "threadterm-dark"
                } else {
                    "threadterm-light"
                })
                .unwrap();
            }
        }
    }
    preset(id).unwrap_or_else(|| preset(default).unwrap())
}
pub(super) fn hex(s: &str) -> Option<u32> {
    let s = s.strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}
/// Bundled surface tokens may include an alpha byte. The runtime's editable
/// custom colour roles and the terminal's packed RGB values remain six-digit.
pub(super) fn surface_color(s: &str) -> Option<Hsla> {
    match s.strip_prefix('#')?.len() {
        6 => hex(s).map(|n| rgb(n).into()),
        8 => u32::from_str_radix(&s[1..], 16)
            .ok()
            .map(|n| rgba(n).into()),
        _ => None,
    }
}
fn luminance(v: u32) -> f32 {
    let ch = |n: u32| {
        let c = ((v >> n) & 255) as f32 / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
}
pub(crate) fn resolve(s: &Settings, dark: bool) -> Palette {
    let mut p = resolve_theme(s, dark);
    if let Some(accent) = s.appearance_accent.as_deref().and_then(hex) {
        p.primary = rgb(accent).into();
        let score = |ink| mac::contrast_ratio(ink, p.primary);
        p.on_accent = if score(p.on_accent) >= 4.5 {
            p.on_accent
        } else if score(black()) >= score(white()) {
            black()
        } else {
            white()
        };
    }
    p
}

pub(super) fn resolve_theme(s: &Settings, dark: bool) -> Palette {
    use crate::palette::packed;
    let base = concrete(s, dark);
    let mut p = if base.mode == "dark" {
        Palette::dark()
    } else {
        Palette::light()
    };
    let custom = selection(s)
        .strip_prefix("custom:")
        .and_then(|name| s.extra.get("customThemes")?.get(name))
        .filter(|c| {
            ["background", "surface", "text", "muted", "border", "accent"]
                .iter()
                .all(|k| {
                    c[k].as_str().and_then(hex).is_some()
                        || (*k == "border"
                            && c[k].is_null()
                            && c["base"].as_str().and_then(preset).is_some())
                })
        });
    let stock = (custom.is_none()
        && matches!(base.id.as_str(), "threadterm-light" | "threadterm-dark"))
    .then_some(p);
    let color = |role: &str, key: &str, alt: &str, default: Hsla| {
        custom
            .and_then(|c| c[key].as_str().or(c[alt].as_str()))
            .or(base.colors[role].as_str())
            .and_then(surface_color)
            .unwrap_or(default)
    };
    // Roles without a custom editor field inherit their base preset. Old
    // presets without these roles continue deriving them from the active UI.
    let inherited = |role: &str, default: Hsla| {
        base.colors[role]
            .as_str()
            .and_then(surface_color)
            .unwrap_or(default)
    };
    p.bg = color("panel", "surface", "surface", p.bg);
    if stock.is_none() {
        p.inspector = p.bg;
    }
    p.search_marks = (|| {
        let color = |role: &str| base.colors[role].as_str().and_then(surface_color);
        Some([
            threadterm_mac::MarkColors {
                background: color("searchMatchBackground")?,
                foreground: color("searchMatchForeground")?,
            },
            threadterm_mac::MarkColors {
                background: color("searchMatchActiveBackground")?,
                foreground: color("searchMatchActiveForeground")?,
            },
        ])
    })();
    p.tabbar = color("frame", "background", "background", p.tabbar);
    p.sidebar = color("sidebar", "sidebar", "background", p.sidebar);
    p.text = color("text", "text", "text", p.text);
    // The folder tabs sit on the strip and the active one is drawn in the page colour. A theme whose frame equals its
    // panel (代码蓝 浅色: both FCFCFC) would lose the tabs' shape, so the strip takes ThreadTerm Light's step from its
    // page (about 1.18:1) toward the text colour whenever the two are closer than 1.08:1.
    {
        let (strip, page) = (luminance(packed(p.tabbar)), luminance(packed(p.bg)));
        if (strip.max(page) + 0.05) / (strip.min(page) + 0.05) < 1.08 {
            p.tabbar = p.bg.blend(p.text.opacity(if base.mode == "dark" { 0.06 } else { 0.07 }));
        }
    }
    p.muted = color("muted", "muted", "muted", p.muted);
    p.faint = inherited("faint", p.muted);
    p.border = color("border", "border", "border", p.border);
    p.primary = color("accent", "accent", "accent", p.primary);
    p.running = base.colors["ok"]
        .as_str()
        .and_then(hex)
        .map_or(p.running, |v| rgb(v).into());
    p.editor = color("editor", "editor", "surface", p.bg);
    p.warning = color("warn", "warn", "warn", p.warning);
    p.danger = color("danger", "danger", "danger", p.danger);
    p.on_accent = if custom.is_some() {
        let lum = luminance(packed(p.primary));
        let ratio = |v: Hsla| {
            let v = luminance(packed(v));
            (lum.max(v) + 0.05) / (lum.min(v) + 0.05)
        };
        let candidate = if ratio(p.text) >= ratio(p.tabbar) {
            p.text
        } else {
            p.tabbar
        };
        if ratio(candidate) >= 4.5 {
            candidate
        } else if ratio(black()) >= ratio(white()) {
            black()
        } else {
            white()
        }
    } else {
        color("accentFg", "accentFg", "accentFg", white())
    };
    p.syntax = Some(&base.syntax);
    p.control = inherited("control", p.bg);
    p.raised = inherited("raised", p.bg);
    p.composer = inherited("composer", p.bg);
    p.fill_hover = inherited("fillHover", p.text.opacity(0.055));
    p.fill_selected = inherited("fillSelected", p.text.opacity(0.10));
    p.soft = inherited("soft", p.fill_hover);
    // Desktop derives custom light bubbles from the surface with a neutral
    // black overlay. Using the text color here gives custom palettes a visibly
    // darker, chromatic bubble than their saved theme specifies.
    p.bubble = inherited(
        "bubble",
        if p.dark {
            p.bg.blend(white().opacity(0.10))
        } else {
            p.bg.blend(black().opacity(0.07))
        },
    );
    let terminal_cursor = inherited("terminalCursor", p.primary);
    let terminal_selection = inherited("terminalSelection", terminal_cursor);
    let chrome = stock.unwrap_or(p);
    p.terminal = threadterm_terminal::TerminalTheme::Custom {
        background: packed(inherited("terminalBackground", p.editor)),
        foreground: packed(inherited("terminalForeground", p.text)),
        cursor: packed(terminal_cursor),
        ansi: std::array::from_fn(|i| hex(&base.ansi[i]).expect("bundled ANSI color")),
        selection: packed(terminal_selection),
        selection_opacity: base.colors["terminalSelectionOpacity"]
            .as_u64()
            .map(|opacity| opacity.clamp(0, 100) as u8)
            .unwrap_or(if p.dark { 35 } else { 20 }),
        chrome: threadterm_terminal::TerminalChrome::from(threadterm_mac::Tokens::from(chrome)),
    };
    Palette {
        terminal: p.terminal,
        syntax: p.syntax,
        ..chrome
    }
}
#[cfg(test)]
mod tests {
    use super::{Hsla, Settings, family_mode, json, resolve, rgb};
    use crate::palette::packed;
    #[test]
    fn quick_accent_overrides_custom_color_and_keeps_the_theme_and_terminal() {
        let mut settings: Settings = serde_json::from_value(json!({
            "themeSelection":"custom:Ocean",
            "customThemes":{"Ocean":{
                "base":"threadterm-dark", "background":concat!("#","101010"),
                "surface":concat!("#","202020"), "text":concat!("#","eeeeee"),
                "muted":concat!("#","aaaaaa"), "accent":concat!("#","228877")
            }}
        }))
        .unwrap();
        let saved = resolve(&settings, true);
        assert_eq!(packed(saved.primary), 2_263_159);
        for accent in threadterm_mac::APPEARANCE_ACCENTS {
            settings.appearance_accent = Some(format!("#{accent:06x}"));
            let preview = resolve(&settings, true);
            assert_eq!(packed(preview.primary), accent);
            assert!(preview.terminal == saved.terminal);
            let tokens = threadterm_mac::Tokens::from(preview);
            assert!(threadterm_mac::contrast_ratio(tokens.on_accent, tokens.accent_fill()) >= 4.5);
        }
        settings.appearance_accent = Some("theme".into());
        assert!(resolve(&settings, true) == saved);
    }

    #[test]
    fn every_preset_keeps_a_tab_strip_apart_from_the_page() {
        let ratio = |a: Hsla, b: Hsla| {
            let (a, b) = (super::luminance(packed(a)), super::luminance(packed(b)));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for preset in super::PRESETS.iter() {
            let settings: Settings = serde_json::from_value(json!({
                "themeSelection": format!("preset:{}", preset.id),
                "theme": preset.mode,
            }))
            .unwrap();
            let p = resolve(&settings, preset.mode == "dark");
            assert!(ratio(p.tabbar, p.bg) >= 1.05, "{}: strip and page are the same colour", preset.id);
        }
    }

    #[test]
    fn code_blue_selects_each_variant_and_preserves_alpha_and_terminal_roles() {
        let settings: Settings =
            serde_json::from_value(json!({"themeSelection":"system:code-blue"})).unwrap();
        assert_eq!(family_mode("code-blue", "system"), "system:code-blue");
        for (dark, id, colors, terminal) in [
            (
                false,
                "code-blue-light",
                [
                    "#FCFCFC",
                    "#FAFAFA",
                    "#FCFCFC",
                    "#FFFFFF",
                    "#18181B",
                    "#71717B",
                    "#71717B",
                    "#E4E4E7",
                    "#18181B17",
                    "#18181B0F",
                    "#FAFAFA",
                    "#EBEBED",
                    "#FFFFFF",
                    "#FFFFFF",
                    "#FFFFFF",
                    "#1B4ED8",
                    "#FFFFFF",
                    "#007A55",
                    "#BB4D00",
                    "#C10007",
                    "#E4E4E4",
                    "#C0C0C0",
                    "#6E6E73",
                ],
                (0xfcfcfc, 0x18181b, 0x26384e),
            ),
            (
                true,
                "code-blue-dark",
                [
                    "#000000",
                    "#000000",
                    "#000000",
                    "#101010",
                    "#F5F5F5",
                    "#A1A1A1",
                    "#8F8F8F",
                    "#FFFFFF14",
                    "#F5F5F517",
                    "#F5F5F50F",
                    "#FFFFFF08",
                    "#1E1E1E",
                    "#111111",
                    "#111111",
                    "#111111",
                    "#346BF1",
                    "#FFFFFF",
                    "#00D492",
                    "#FFB900",
                    "#FF6467",
                    "#373737",
                    "#585858",
                    "#98989D",
                ],
                (0x000000, 0xf5f5f5, 0xb4cbff),
            ),
        ] {
            let fixed: Settings =
                serde_json::from_value(json!({"themeSelection":format!("preset:{id}")})).unwrap();
            for p in [resolve(&settings, dark), resolve(&fixed, !dark)] {
                assert_eq!(p.dark, dark);
                for (actual, expected) in [
                    p.bg,
                    p.sidebar,
                    p.tabbar,
                    p.editor,
                    p.text,
                    p.muted,
                    p.faint,
                    p.border,
                    p.fill_hover,
                    p.fill_selected,
                    p.soft,
                    p.bubble,
                    p.raised,
                    p.control,
                    p.composer,
                    p.primary,
                    p.on_accent,
                    p.running,
                    p.warning,
                    p.danger,
                    p.shell_a,
                    p.shell_b,
                    p.shell_ink,
                ]
                .into_iter()
                .zip(colors)
                {
                    assert_eq!(
                        Some(actual),
                        super::surface_color(expected),
                        "{id} {expected}"
                    );
                }
                let threadterm_terminal::TerminalTheme::Custom {
                    background,
                    foreground,
                    cursor,
                    ansi,
                    selection,
                    selection_opacity,
                    ..
                } = p.terminal
                else {
                    panic!("missing {id} terminal")
                };
                assert_eq!((background, foreground, cursor), terminal);
                assert_eq!(
                    (selection, selection_opacity),
                    if dark {
                        (u32::from_be_bytes([0, 180, 203, 255]), 25)
                    } else {
                        (u32::from_be_bytes([0, 37, 63, 99]), 20)
                    },
                );
                let preset = super::preset(id).unwrap();
                assert_eq!(
                    ansi,
                    std::array::from_fn(|i| super::hex(&preset.ansi[i]).unwrap())
                );
                assert!(std::ptr::eq(p.syntax.unwrap(), &preset.syntax));
            }
        }
    }
    #[test]
    fn system_family_and_custom_colors() {
        let s: Settings =
            serde_json::from_value(json!({"themeSelection":"system:github"})).unwrap();
        assert_eq!(resolve(&s, true).primary, Hsla::from(rgb(0x4493f8)));
        assert_eq!(resolve(&s, false).sidebar, Hsla::from(rgb(0xeef1f4)));
        let s:Settings=serde_json::from_value(json!({"themeSelection":"custom:X","customThemes":{"X":{"surface":"#010203","background":"#020304","text":"#fafafa","muted":"#aaaaaa","accent":"#8899aa","border":"#333333"}}})).unwrap();
        let p = resolve(&s, false);
        assert!(p.dark);
        assert_eq!(p.editor, p.bg);
        assert_eq!(p.bg, Hsla::from(rgb(0x010203)));
        assert_eq!(p.sidebar, Hsla::from(rgb(0x020304)));
    }
    #[test]
    fn editor_syntax_and_ansi_follow_the_preset() {
        let s: Settings =
            serde_json::from_value(json!({"themeSelection":"preset:github-dark"})).unwrap();
        let p = resolve(&s, false);
        let preset = super::preset("github-dark").unwrap();
        assert_eq!(
            p.highlight_json()["style"]["syntax"]["keyword"]["color"],
            preset.syntax.keyword
        );
        let threadterm_terminal::TerminalTheme::Custom {
            background, ansi, ..
        } = p.terminal
        else {
            panic!("missing terminal theme")
        };
        assert_eq!(
            Some(background),
            super::hex(preset.colors["editor"].as_str().unwrap())
        );
        for (actual, expected) in ansi.into_iter().zip(&preset.ansi) {
            assert_eq!(Some(actual), super::hex(expected));
        }
    }
    #[test]
    fn gallery_preserves_system_for_paired_families() {
        assert_eq!(family_mode("github", "system"), "system:github");
        assert_eq!(family_mode("dracula", "system"), "preset:dracula");
    }
    #[test]
    fn copied_light_theme_uses_every_saved_window_role() {
        let settings: Settings = serde_json::from_value(json!({
            "themeSelection": "custom:ThreadTerm Light (custom 2)",
            "customThemes": {
                "ThreadTerm Light (custom 2)": {
                    "base": "threadterm-light",
                    "background": "#f5f4ef",
                    "surface": "#fefdfb",
                    "sidebar": "#eeede6",
                    "text": "#23221f",
                    "muted": "#6c6961",
                    "border": "#e4e2da",
                    "accent": "#4f59c8",
                    "editor": "#fefdfb"
                }
            }
        }))
        .unwrap();
        let palette = resolve(&settings, false);
        assert!(!palette.dark);
        assert_eq!(packed(palette.tabbar), 0xf5f4ef);
        assert_eq!(packed(palette.bg), 0xfefdfb);
        assert_eq!(packed(palette.composer), 0xfefdfb);
        assert_eq!(packed(palette.editor), 0xfefdfb);
        assert_eq!(packed(palette.sidebar), 0xeeede6);
        assert_eq!(packed(palette.text), 0x23221f);
        assert_eq!(packed(palette.muted), 0x6c6961);
        assert_eq!(packed(palette.border), 0xe4e2da);
        assert_eq!(packed(palette.primary), 0x4f59c8);
        assert_eq!(packed(palette.bubble), 0xecebe9);
    }
}

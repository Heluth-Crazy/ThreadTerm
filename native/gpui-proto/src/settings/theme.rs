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
}
pub(super) static PRESETS: LazyLock<Vec<Preset>> =
    LazyLock::new(|| serde_json::from_str(include_str!("presets.json")).expect("bundled presets"));
fn preset(id: &str) -> Option<&'static Preset> {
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
                .all(|k| c[k].as_str().and_then(hex).is_some())
        });
    if custom.is_none() && matches!(base.id.as_str(), "threadterm-light" | "threadterm-dark") {
        return p;
    }
    let color = |role: &str, key: &str, alt: &str, default: Hsla| {
        custom
            .and_then(|c| c[key].as_str().or(c[alt].as_str()))
            .or(base.colors[role].as_str())
            .and_then(hex)
            .map_or(default, |v| rgb(v).into())
    };
    p.bg = color("panel", "surface", "surface", p.bg);
    p.tabbar = color("frame", "background", "background", p.tabbar);
    p.sidebar = color("sidebar", "sidebar", "background", p.sidebar);
    p.text = color("text", "text", "text", p.text);
    p.muted = color("muted", "muted", "muted", p.muted);
    p.faint = p.muted;
    p.border = color("border", "border", "border", p.border);
    p.primary = color("accent", "accent", "accent", p.primary);
    p.running = base.colors["ok"]
        .as_str()
        .and_then(hex)
        .map_or(p.running, |v| rgb(v).into());
    p.control = p.bg;
    p.raised = p.bg;
    p.composer = p.bg;
    p.fill_hover = p.text.opacity(0.055);
    p.fill_selected = p.text.opacity(0.10);
    p.soft = p.fill_hover;
    p.bubble = p.bg.blend(p.text.opacity(0.10));
    p
}
#[cfg(test)]
mod tests {
    use super::{Hsla, Settings, family_mode, json, resolve, rgb};
    #[test]
    fn system_family_and_custom_colors() {
        let s: Settings =
            serde_json::from_value(json!({"themeSelection":"system:github"})).unwrap();
        assert_eq!(resolve(&s, true).primary, Hsla::from(rgb(0x4493f8)));
        assert_eq!(resolve(&s, false).sidebar, Hsla::from(rgb(0xeef1f4)));
        let s:Settings=serde_json::from_value(json!({"themeSelection":"custom:X","customThemes":{"X":{"surface":"#010203","background":"#020304","text":"#fafafa","muted":"#aaaaaa","accent":"#8899aa","border":"#333333"}}})).unwrap();
        let p = resolve(&s, false);
        assert!(p.dark);
        assert_eq!(p.bg, Hsla::from(rgb(0x010203)));
        assert_eq!(p.sidebar, Hsla::from(rgb(0x020304)));
    }
    #[test]
    fn gallery_preserves_system_for_paired_families() {
        assert_eq!(family_mode("github", "system"), "system:github");
        assert_eq!(family_mode("dracula", "system"), "preset:dracula");
    }
}

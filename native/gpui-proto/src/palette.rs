//! ThreadTerm's Mac palette, copied from the computed CSS variables of the React UI
//! (`reference/tokens-{dark,light}.json`). Names follow the CSS custom properties.

use gpui_kit::{Hsla, rgb, rgba};

#[derive(PartialEq, serde::Deserialize)]
pub struct Syntax {
    pub keyword: String,
    pub string: String,
    pub number: String,
    pub comment: String,
    #[serde(rename = "fn")]
    pub function: String,
    #[serde(rename = "type")]
    pub type_name: String,
    pub prop: String,
    pub punct: String,
}

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub terminal: threadterm_terminal::TerminalTheme,
    pub syntax: Option<&'static Syntax>,
    pub editor: Hsla,
    pub inspector: Hsla,
    pub search_marks: Option<[threadterm_mac::MarkColors; 2]>,
    pub on_accent: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub bg: Hsla,
    pub sidebar: Hsla,
    pub tabbar: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub border: Hsla,
    pub fill_hover: Hsla,
    pub fill_selected: Hsla,
    pub soft: Hsla,
    pub bubble: Hsla,
    pub raised: Hsla,
    pub control: Hsla,
    pub composer: Hsla,
    pub primary: Hsla,
    pub running: Hsla,
    pub shell_a: Hsla,
    pub shell_b: Hsla,
    pub shell_ink: Hsla,
}

pub fn packed(color: Hsla) -> u32 {
    let c = color.to_rgb();
    let byte = |v: f32| (v * 255.).round() as u32;
    byte(c.r) << 16 | byte(c.g) << 8 | byte(c.b)
}

impl From<Palette> for threadterm_mac::Tokens {
    fn from(p: Palette) -> Self {
        Self {
            dark: p.dark, surface: p.bg, raised: p.raised, control: p.control,
            text: p.text, muted: p.muted, faint: p.faint, border: p.border,
            hover: p.fill_hover, selected: p.fill_selected, accent: p.primary,
            on_accent: p.on_accent, danger: p.danger,
        }
    }
}

impl Palette {
    /// Ordered chart colours per appearance, followed by the secondary-ink "Other" slot.
    pub fn usage_trend(self) -> [Hsla; 8] {
        let channels = if self.dark {
            [[57, 135, 229], [217, 89, 38], [25, 158, 112], [201, 133, 0],
             [213, 81, 129], [0, 131, 0], [144, 133, 233]]
        } else {
            [[42, 120, 214], [235, 104, 52], [27, 175, 122], [237, 161, 0],
             [232, 123, 164], [0, 131, 0], [98, 80, 214]]
        };
        let [blue, orange, aqua, yellow, magenta, green, violet] = channels
            .map(|[r, g, b]| rgb(u32::from_be_bytes([0, r, g, b])).into());
        [blue, orange, aqua, yellow, magenta, green, violet, self.muted]
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            terminal: threadterm_terminal::TerminalTheme::Dark,
            syntax: None,
            editor: rgb(0x1e1e1e).into(),
            inspector: threadterm_mac::inspector(true),
            search_marks: None,
            on_accent: rgb(0xffffff).into(),
            warning: rgb(0xff9f0a).into(),
            danger: rgb(0xff453a).into(),
            bg: rgb(0x1e1e1e).into(),
            sidebar: rgb(0x2a2a2c).into(),
            tabbar: rgb(0x252527).into(),
            text: rgb(0xececec).into(),
            muted: rgb(0x98989d).into(),
            faint: rgb(0x636366).into(),
            border: rgba(0xffffff16).into(),
            fill_hover: rgba(0xffffff0e).into(),
            fill_selected: rgba(0xffffff1a).into(),
            soft: rgba(0xffffff0e).into(),
            bubble: rgb(0x2f2f33).into(),
            raised: rgb(0x2a2a2c).into(),
            control: rgb(0x3a3a3c).into(),
            composer: rgb(0x2a2a2c).into(),
            primary: rgb(0x0a84ff).into(),
            running: rgb(0x30d158).into(),
            shell_a: rgb(0x373737).into(),
            shell_b: rgb(0x585858).into(),
            shell_ink: rgb(0x98989d).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            terminal: threadterm_terminal::TerminalTheme::Light,
            syntax: None,
            editor: rgb(0xffffff).into(),
            inspector: threadterm_mac::inspector(false),
            search_marks: None,
            on_accent: rgb(0xffffff).into(),
            warning: rgb(0xb35900).into(),
            danger: rgb(0xd70015).into(),
            bg: rgb(0xffffff).into(),
            sidebar: rgb(0xebebed).into(),
            tabbar: rgb(0xececee).into(),
            text: rgb(0x1d1d1f).into(),
            muted: rgb(0x6e6e73).into(),
            faint: rgb(0xa1a1a6).into(),
            border: rgba(0x00000018).into(),
            fill_hover: rgba(0x0000000b).into(),
            fill_selected: rgba(0x00000014).into(),
            soft: rgba(0x0000000b).into(),
            bubble: rgb(0xececf0).into(),
            raised: rgb(0xf5f5f7).into(),
            control: rgb(0xffffff).into(),
            composer: rgb(0xffffff).into(),
            primary: rgb(0x007aff).into(),
            running: rgb(0x34c759).into(),
            shell_a: rgb(0xe4e4e4).into(),
            shell_b: rgb(0xc0c0c0).into(),
            shell_ink: rgb(0x6e6e73).into(),
        }
    }

    /// The Zed-format syntax theme for code blocks: Xcode's palette, as `--syn-*` in the React UI.
    pub fn highlight_json(&self) -> serde_json::Value {
        let (_, _, keyword, ident, string, number, comment) = if self.dark {
            ("#ececec", "#2a2a2c", "#fc5fa3", "#5dd8ff", "#fc6a5d", "#d0bf69", "#7f8c98")
        } else {
            ("#1d1d1f", "#f5f5f7", "#9b2393", "#0b4f79", "#c41a16", "#1c00cf", "#5d6c79")
        };
        let (keyword, function, type_name, prop, string, number, comment, punct) = self.syntax.map_or(
            (keyword, ident, ident, ident, string, number, comment, None),
            |s| (s.keyword.as_str(), s.function.as_str(), s.type_name.as_str(), s.prop.as_str(), s.string.as_str(), s.number.as_str(), s.comment.as_str(), Some(s.punct.as_str())),
        );
        let hex = |v: Hsla| format!("#{:06x}", packed(v));
        let fg = hex(self.text);
        let bg = hex(self.editor);
        let punct = punct.unwrap_or(&fg);
        let c = |color: &str| serde_json::json!({ "color": color });
        serde_json::json!({
            "name": if self.dark { "ThreadTerm Dark" } else { "ThreadTerm Light" },
            "appearance": if self.dark { "dark" } else { "light" },
            "style": {
                "editor.foreground": fg,
                "editor.background": bg,
                "syntax": {
                    "keyword": c(keyword), "keyword.control": c(keyword), "keyword.operator": c(keyword),
                    "function": c(function), "function.method": c(function), "type": c(type_name), "constructor": c(type_name),
                    "property": c(prop), "attribute": c(prop),
                    "string": c(string), "number": c(number), "boolean": c(keyword), "constant": c(number),
                    "comment": c(comment), "comment.doc": c(comment),
                    "punctuation": c(punct), "punctuation.bracket": c(punct), "punctuation.delimiter": c(punct),
                    "operator": c(&fg), "variable": c(&fg), "variable.special": c(keyword), "label": c(&fg)
                }
            }
        })
    }
}

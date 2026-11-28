//! ThreadTerm's Mac palette, copied from the computed CSS variables of the React UI
//! (`reference/tokens-{dark,light}.json`). Names follow the CSS custom properties.

use gpui_kit::{Hsla, rgb, rgba};

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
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

impl Palette {
    pub fn dark() -> Self {
        Self {
            dark: true,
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
        let (fg, bg, keyword, ident, string, number, comment) = if self.dark {
            ("#ececec", "#2a2a2c", "#fc5fa3", "#5dd8ff", "#fc6a5d", "#d0bf69", "#7f8c98")
        } else {
            ("#1d1d1f", "#f5f5f7", "#9b2393", "#0b4f79", "#c41a16", "#1c00cf", "#5d6c79")
        };
        let c = |color: &str| serde_json::json!({ "color": color });
        serde_json::json!({
            "name": if self.dark { "ThreadTerm Dark" } else { "ThreadTerm Light" },
            "appearance": if self.dark { "dark" } else { "light" },
            "style": {
                "editor.foreground": fg,
                "editor.background": bg,
                "syntax": {
                    "keyword": c(keyword), "keyword.control": c(keyword), "keyword.operator": c(keyword),
                    "function": c(ident), "function.method": c(ident), "type": c(ident), "constructor": c(ident),
                    "property": c(ident), "attribute": c(ident),
                    "string": c(string), "number": c(number), "boolean": c(keyword), "constant": c(number),
                    "comment": c(comment), "comment.doc": c(comment),
                    "punctuation": c(fg), "punctuation.bracket": c(fg), "punctuation.delimiter": c(fg),
                    "operator": c(fg), "variable": c(fg), "variable.special": c(keyword), "label": c(fg)
                }
            }
        })
    }
}

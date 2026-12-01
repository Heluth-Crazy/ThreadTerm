use crate::{Tokens, label_ink};
use gpui_kit::{Hsla, rgb};

/// Semantic categories for workbench tools. The caller supplies its backing so
/// a custom theme or picture-backed surface keeps the mark readable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolCategory {
    Files,
    Search,
    Git,
    Review,
    Browser,
    Terminal,
    Details,
    Run,
}

impl ToolCategory {
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Files => "folder-open",
            Self::Search => "search",
            Self::Git => "git-branch",
            Self::Review => "file-diff",
            Self::Browser => "globe",
            Self::Terminal => "square-terminal",
            Self::Details => "square-menu",
            Self::Run => "play",
        }
    }

    pub fn from_glyph(glyph: &str) -> Option<Self> {
        match glyph {
            "files" => Some(Self::Files),
            "panel-bottom" => Some(Self::Terminal),
            _ => Self::ALL
                .into_iter()
                .find(|category| category.glyph() == glyph),
        }
    }

    const ALL: [Self; 8] = [
        Self::Files,
        Self::Search,
        Self::Git,
        Self::Review,
        Self::Browser,
        Self::Terminal,
        Self::Details,
        Self::Run,
    ];

    fn base_ink(self, dark: bool) -> Hsla {
        let color = |light, night| rgb(if dark { night } else { light }).into();
        match self {
            Self::Files => color(0x9a6200, 0xe7ba57),
            Self::Search => color(0x13717f, 0x70d5db),
            Self::Git => color(0x994619, 0xf0a276),
            Self::Review => color(0x355fc2, 0x8eafff),
            Self::Browser => color(0x6849a8, 0xb7a2f3),
            Self::Terminal => color(0x217345, 0x76cf96),
            Self::Details => color(0x556682, 0xafbed6),
            Self::Run => color(0x397123, 0xa2ce79),
        }
    }
}

/// Returns tool ink adjusted to the actual opaque backing. The adjustment keeps
/// the category hue where possible and exceeds the 3:1 icon contrast target.
pub fn tool_ink(category: ToolCategory, tokens: Tokens, backing: Hsla) -> Hsla {
    label_ink(category.base_ink(tokens.dark), backing)
}

#[cfg(test)]
mod tests {
    use super::{ToolCategory, tool_ink};
    use crate::{Tokens, luminance};
    use gpui_kit::{Hsla, rgb};

    fn contrast_ratio(first: Hsla, second: Hsla) -> f32 {
        let (first, second) = (luminance(first), luminance(second));
        (first.max(second) + 0.05) / (first.min(second) + 0.05)
    }

    #[test]
    fn every_tool_ink_is_legible_on_stock_and_extreme_backings() {
        for dark in [false, true] {
            let tokens = Tokens::neutral(dark);
            for backing in [
                tokens.surface,
                tokens.raised,
                tokens.control,
                tokens.menu_fill(),
                tokens.group_fill(),
                rgb(0x000000).into(),
                rgb(0x777777).into(),
                rgb(0xffffff).into(),
            ] {
                for category in ToolCategory::ALL {
                    let ink = tool_ink(category, tokens, backing);
                    for under in [
                        backing,
                        backing.blend(tokens.hover),
                        backing.blend(tokens.selected),
                    ] {
                        assert!(
                            contrast_ratio(ink, under) >= 3.,
                            "{category:?}, dark={dark}, {under:?}"
                        );
                        if matches!(
                            category,
                            ToolCategory::Review
                                | ToolCategory::Browser
                                | ToolCategory::Terminal
                                | ToolCategory::Details
                        ) {
                            assert!(
                                contrast_ratio(ink, under.blend(ink.opacity(0.12))) >= 3.,
                                "{category:?} against its underlayer, dark={dark}, {under:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn categories_keep_their_intended_glyphs() {
        for category in ToolCategory::ALL {
            assert_eq!(ToolCategory::from_glyph(category.glyph()), Some(category));
        }
        assert_eq!(ToolCategory::Review.glyph(), "file-diff");
        assert_eq!(ToolCategory::Terminal.glyph(), "square-terminal");
        assert_eq!(ToolCategory::Browser.glyph(), "globe");
    }
}

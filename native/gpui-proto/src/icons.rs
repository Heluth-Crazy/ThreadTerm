//! The compact 16-grid icon family used by the workbench surfaces.
//!
//! File tokens and colours mirror Pierre's `complete` icon set.  The bundled
//! SVG keeps Pierre's separate low-opacity shape and solid mark layers while
//! this module applies the theme-specific colour token.

use gpui_kit::{AnyElement, Hsla, IntoElement};

use crate::palette::Palette;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Duotone {
    Review,
    Details,
    Terminal,
    Globe,
}

pub fn duotone(name: Duotone, size: f32, color: Hsla) -> AnyElement {
    let source = match name {
        Duotone::Review => include_bytes!("../assets/duotone/review.svg").as_slice(),
        Duotone::Details => include_bytes!("../assets/duotone/details.svg").as_slice(),
        Duotone::Terminal => include_bytes!("../assets/duotone/terminal.svg").as_slice(),
        Duotone::Globe => include_bytes!("../assets/duotone/globe.svg").as_slice(),
    };
    threadterm_workbench::icons::colored_svg(source, color, size)
}

/// Returns a 16-grid Pierre file icon for a path.  Pierre resolves a filename
/// before extension candidates, then tries compound extensions from left to
/// right. The workbench shares this mapping with search and review.
pub fn file_type_icon(path: &str, size: f32, palette: &Palette) -> AnyElement {
    threadterm_workbench::icons::file_type_icon(path, size, palette.dark)
}

pub(crate) fn tool_icon(glyph: &str, size: f32, color: Hsla) -> AnyElement {
    match glyph {
        "globe" => duotone(Duotone::Globe, size, color),
        "file-diff" => duotone(Duotone::Review, size, color),
        "square-menu" => duotone(Duotone::Details, size, color),
        "square-terminal" => duotone(Duotone::Terminal, size, color),
        _ => crate::icon(glyph, size, color).into_any_element(),
    }
}

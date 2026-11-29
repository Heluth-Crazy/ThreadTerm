//! Optical alignment for a file icon beside a real, shaped filename.
//!
//! A constant offset cannot align both cap-only labels and labels with deep
//! descenders. This helper asks GPUI to shape the actual label, preserving its
//! fallback-font runs, then combines each glyph's typographic ink bounds.

use super::file_type_icon;
use crate::WorkbenchTheme;
use gpui_kit::{
    AnyElement, Font, IntoElement, ParentElement, Pixels, SharedString, Styled, TextRun, Window,
    div, font, px, transparent_black,
};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

const MAX_OPTICAL_OFFSET: f32 = 3.0;
const MAX_CACHE_ENTRIES: usize = 4096;

fn optical_offset(ascent: f32, descent: f32, ink_bottom: f32, ink_top: f32) -> f32 {
    let baseline_from_line_center = (ascent - descent) / 2.;
    let ink_center_above_baseline = (ink_bottom + ink_top) / 2.;
    (baseline_from_line_center - ink_center_above_baseline)
        .clamp(-MAX_OPTICAL_OFFSET, MAX_OPTICAL_OFFSET)
}

#[derive(Hash, PartialEq, Eq)]
struct CacheKey {
    label: SharedString,
    font: Font,
    font_size: u32,
}

static OFFSETS: LazyLock<Mutex<HashMap<CacheKey, f32>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The shared 13 px filename / 15 px icon treatment for workbench file rows.
/// `path` selects the Pierre artwork; `label` is the exact visible text whose
/// shaped ink determines the optical y offset.
pub(crate) fn file_row_icon(
    path: &str,
    label: &str,
    theme: &WorkbenchTheme,
    row_adjustment: Pixels,
    window: &Window,
) -> AnyElement {
    let offset = file_label_icon_offset(label, font(theme.ui_font.clone()), px(13.), window);
    div()
        .relative()
        .top(offset + row_adjustment)
        .flex_none()
        .child(file_type_icon(path, 15., theme.dark))
        .into_any_element()
}

/// Returns the vertical offset from a centred icon box to the optical centre of
/// `label` at `font_size`. Positive values move the icon down.
///
/// GPUI caches the shaped line. Each run's resolved font id is then used for
/// the character bounds, so fallback scripts are measured in the font that
/// will paint them rather than in the requested family.
pub fn file_label_icon_offset(
    label: &str,
    label_font: Font,
    font_size: Pixels,
    window: &Window,
) -> Pixels {
    if label.is_empty() {
        return px(0.);
    }
    let key = CacheKey {
        label: SharedString::from(label.to_owned()),
        font: label_font,
        font_size: f32::from(font_size).to_bits(),
    };
    if let Ok(offsets) = OFFSETS.lock()
        && let Some(offset) = offsets.get(&key)
    {
        return px(*offset);
    }
    // `shape_line` accepts one visual line. Git permits control characters in
    // paths, so keep the measurement safe while retaining a representative
    // replacement glyph for an otherwise multi-line label.
    let text = if label.contains(['\r', '\n']) {
        SharedString::from(label.replace(['\r', '\n'], "\u{fffd}"))
    } else {
        key.label.clone()
    };
    let shaped = window.text_system().shape_line(
        text.clone(),
        font_size,
        &[TextRun {
            len: text.len(),
            font: key.font.clone(),
            color: transparent_black(),
            ..Default::default()
        }],
        None,
    );

    let mut ink_bottom = f32::INFINITY;
    let mut ink_top = f32::NEG_INFINITY;
    for run in &shaped.runs {
        for glyph in &run.glyphs {
            let Some(character) = text
                .get(glyph.index..)
                .and_then(|remainder| remainder.chars().next())
            else {
                continue;
            };
            if character.is_whitespace() {
                continue;
            }
            let Ok(bounds) =
                window
                    .text_system()
                    .typographic_bounds(run.font_id, font_size, character)
            else {
                continue;
            };
            // Shaped glyph y positions are top-down offsets from the baseline;
            // DirectWrite's bounds are bottom-up, hence the subtraction.
            let bottom = f32::from(bounds.origin.y) - f32::from(glyph.position.y);
            let top = bottom + f32::from(bounds.size.height);
            if bottom.is_finite() && top.is_finite() && top > bottom {
                ink_bottom = ink_bottom.min(bottom);
                ink_top = ink_top.max(top);
            }
        }
    }
    if !ink_bottom.is_finite() || !ink_top.is_finite() {
        return px(0.);
    }

    // DirectWrite reports typographic y bounds bottom-up from the baseline.
    // GPUI centres the line box, whose baseline is (ascent - descent) / 2
    // below its centre. Bounds are continuous half-open extents; averaging the
    // two edges already corresponds to the centre of the inclusive raster-pixel
    // centres, so there is no additional half-pixel correction here.
    let offset = optical_offset(
        f32::from(shaped.ascent),
        f32::from(shaped.descent),
        ink_bottom,
        ink_top,
    );
    if let Ok(mut offsets) = OFFSETS.lock() {
        if offsets.len() >= MAX_CACHE_ENTRIES {
            offsets.clear();
        }
        offsets.insert(key, offset);
    }
    px(offset)
}

#[cfg(test)]
mod tests {
    use super::optical_offset;

    #[test]
    fn baseline_and_ink_extents_define_the_offset_direction() {
        assert_eq!(optical_offset(10., 2., 0., 8.), 0.);
        assert_eq!(optical_offset(10., 2., -2., 8.), 1.);
        assert_eq!(optical_offset(10., 2., 0., 10.), -1.);
    }
}

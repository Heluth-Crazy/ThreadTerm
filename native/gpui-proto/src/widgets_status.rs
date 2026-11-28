//! Compact session states for the sidebar, tabs and task pages. // ux-stub (W1)

use gpui_kit::*;
use std::time::Duration;

use crate::{icon, palette::Palette};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusWord {
    Approve,
    Answer,
    Error,
    Accept,
}

impl StatusWord {
    pub fn label(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Approve, true) => "待批准",
            (Self::Answer, true) => "待回答",
            (Self::Error, true) => "出错",
            (Self::Accept, true) => "待验收",
            (Self::Approve, false) => "Approval",
            (Self::Answer, false) => "Reply",
            (Self::Error, false) => "Error",
            (Self::Accept, false) => "Accept",
        }
    }

    fn colors(self, dark: bool) -> (Hsla, Hsla) {
        let (background, alpha, foreground) = match self {
            Self::Approve => (0xff9f0a, 0.16, if dark { 0xffd59a } else { 0x8a5300 }),
            Self::Answer => (0x007aff, 0.12, if dark { 0x82bcff } else { 0x0b5cc7 }),
            Self::Error => (0xff3b30, 0.12, if dark { 0xffaaa5 } else { 0xb3261e }),
            Self::Accept => (0x34c759, 0.15, if dark { 0x94e8aa } else { 0x1f7a3a }),
        };
        (Hsla::from(rgb(background)).opacity(alpha), rgb(foreground).into())
    }
}

/// The shared 18 px status pill.  A small textual state is more useful than a
/// colour-only marker and remains readable in both themes.
pub fn status_word(kind: StatusWord, zh: bool, p: Palette) -> Div {
    let (background, foreground) = kind.colors(p.dark);
    div()
        .h(px(18.))
        .px(px(6.))
        .rounded(px(9.))
        .flex_none()
        .flex()
        .items_center()
        .bg(background)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(foreground)
        .child(kind.label(zh))
}

/// A deliberately low-emphasis progress indicator. Animation pauses whenever
/// GPUI's reduced-motion preference is enabled.
pub fn quiet_spinner(id: impl Into<ElementId>, p: Palette) -> Div {
    div().size(px(12.)).flex_none().child(
        icon("loader-circle", 12., p.muted).with_animation(
            id,
            Animation::new(Duration::from_millis(800)).repeat(),
            |icon, delta| icon.with_transformation(Transformation::rotate(percentage(delta))),
        ),
    )
}

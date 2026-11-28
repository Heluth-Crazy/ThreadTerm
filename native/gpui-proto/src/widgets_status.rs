// ux-stub: W1 owns the shared status-word widget.
use crate::palette::Palette;
use gpui_kit::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusWord {
    Approve,
    Answer,
    Error,
    Accept,
}

pub fn status_word(kind: StatusWord, zh: bool, p: Palette) -> Div {
    let (cn, en, bg, light, dark) = match kind {
        StatusWord::Approve => ("待批准", "Approval", 0xff9f0a29, 0x8a5300, 0xffc66b),
        StatusWord::Answer => ("待回答", "Question", 0x007aff1f, 0x0b5cc7, 0x91bfff),
        StatusWord::Error => ("出错", "Error", 0xff3b301f, 0xb3261e, 0xffaca7),
        StatusWord::Accept => ("待验收", "Review", 0x34c75926, 0x1f7a3a, 0x89e2a0),
    };
    div()
        .flex_none()
        .h(px(18.))
        .px(px(7.))
        .rounded(px(9.))
        .flex()
        .items_center()
        .whitespace_nowrap()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .bg(rgba(bg))
        .text_color(rgb(if p.dark { dark } else { light }))
        .child(if zh { cn } else { en })
}

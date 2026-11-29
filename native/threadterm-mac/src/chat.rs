use super::{Elevation, Tokens, icon_button, radius, tokens::shadow};
use gpui_kit::{base::Button, prelude::FluentBuilder as _, *};

pub const THUMBNAIL_RADIUS: f32 = 8.;

/// Main's .chat-compose-shell and --composer-shadow. Focus is owned by the
/// editor inside the frame, and only keyboard focus paints the outside ring.
pub fn composer(t: Tokens, fill: Hsla, focus_visible: bool) -> Div {
    composer_frame(
        t,
        fill,
        focus_visible,
        14.,
        shadow(2., 12., -2., black().opacity(0.08)),
    )
}

/// The embedded workbench draft uses the same focus treatment at card elevation.
pub fn draft_composer(t: Tokens, fill: Hsla, focus_visible: bool) -> Div {
    composer_frame(
        t,
        fill,
        focus_visible,
        radius::SHEET,
        Elevation::Card.shadow(t),
    )
}

fn composer_frame(
    t: Tokens,
    fill: Hsla,
    focus_visible: bool,
    radius: f32,
    elevation: BoxShadow,
) -> Div {
    let mut shadows = vec![elevation];
    if focus_visible {
        shadows.push(shadow(0., 0., 3., t.focus_color()));
    }
    div()
        .rounded(px(radius))
        .bg(t.surface.alpha(1.).blend(fill))
        .border_1()
        .border_color(t.hairline())
        .shadow(shadows)
}

/// Inline approval and question cards share the alert material.
pub fn alert(t: Tokens) -> Div {
    div()
        .rounded(px(super::radius::SHEET))
        .bg(t.control.alpha(1.))
        .border_1()
        .border_color(t.hairline())
        .shadow(vec![shadow(6., 18., -6., black().opacity(0.14))])
        .p(px(14.))
}

pub fn alert_icon(tint: Hsla, glyph: impl IntoElement) -> Div {
    div()
        .flex_none()
        .size(px(32.))
        .rounded(px(8.))
        .bg(tint.opacity(0.16))
        .flex()
        .items_center()
        .justify_center()
        .child(glyph)
}

#[derive(Clone, Copy)]
pub enum RoundButtonKind {
    Accent,
    Ink,
    Ghost,
}

pub fn round_icon_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Tokens,
    glyph: impl IntoElement,
    kind: RoundButtonKind,
    size: f32,
) -> Button {
    let button = icon_button(id, label, t, glyph)
        .size(px(size))
        .rounded_full();
    let fill = match kind {
        RoundButtonKind::Accent => t.accent.alpha(1.),
        RoundButtonKind::Ink => t.text.alpha(1.),
        RoundButtonKind::Ghost => return button,
    };
    button
        .bg(fill)
        .hover(move |s| s.bg(fill.blend(black().opacity(0.08))))
        .active(move |s| s.bg(fill.blend(black().opacity(0.16))))
}

/// Decorative switch inside a row that owns its label, state and activation.
pub fn switch(t: Tokens, checked: bool) -> Div {
    div()
        .flex_none()
        .w(px(32.))
        .h(px(19.))
        .p(px(2.))
        .flex()
        .items_center()
        .when(checked, |s| s.justify_end())
        .rounded_full()
        .bg(if checked { t.accent } else { t.faint })
        .child(div().size(px(15.)).rounded_full().bg(white()))
}

#[cfg(test)]
mod tests {
    use super::{Tokens, composer};
    use gpui_kit::{Styled, px};

    #[test]
    fn keyboard_halo_preserves_the_composer_shadow_in_both_appearances() {
        for dark in [false, true] {
            let t = Tokens::neutral(dark);
            let fill = if dark { t.raised } else { t.surface };
            let mut resting = composer(t, fill, false);
            let mut focused = composer(t, fill, true);
            let base = resting.style().box_shadow.as_ref().unwrap();
            let rings = focused.style().box_shadow.as_ref().unwrap();
            assert_eq!(base.len(), 1);
            assert_eq!(rings.len(), 2);
            assert_eq!(rings[0], base[0]);
            assert_eq!(rings[1].spread_radius, px(3.));
            assert_eq!(rings[1].color, t.focus_color());
            assert_eq!(focused.style().background, resting.style().background);
        }
    }
}

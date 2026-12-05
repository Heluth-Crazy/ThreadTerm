use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    ButtonKind, Edge, Elevation, Tokens, edge_fill, elevated, focus_ring, radius, tooltip,
};

pub const CAPTION_SIZE: f32 = 46.;
pub const TAB_FOOT: f32 = radius::TAB;

/// Caption hit areas keep their native window-control classifications.
/// Applications attach keyboard/accessibility actions at the call site.
pub fn caption_button(
    id: &'static str,
    label: &'static str,
    t: Tokens,
    area: WindowControlArea,
    parent_radius: f32,
    glyph: impl IntoElement,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .accessibility_id(id)
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_stop(true)
        .window_control_area(area)
        .size(px(CAPTION_SIZE))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .focus_visible(move |style| focus_ring(style, t))
        .group("mac-caption")
        .tooltip(move |_, cx| cx.new(|_| CaptionTip { label, tokens: t }).into())
        .child(glyph);
    if matches!(area, WindowControlArea::Close) {
        edge_fill(base, parent_radius, 0., Edge::TopRight)
            .hover(|s| s.bg(rgb(0xc42b1c)))
            .active(|s| s.bg(rgb(0xa42318)))
    } else {
        base.hover(move |s| s.bg(t.selected))
    }
}

struct CaptionTip {
    label: &'static str,
    tokens: Tokens,
}

impl Render for CaptionTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tooltip(self.tokens).child(self.label)
    }
}

pub fn caption_close_glyph(t: Tokens) -> Svg {
    svg()
        .size(px(10.))
        .text_color(t.text)
        .data(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="m.5.5 9 9m0-9-9 9" fill="none" stroke="black"/></svg>"#)
        .window_control_area(WindowControlArea::Close)
        .group_hover("mac-caption", |s| s.text_color(white()))
}

/// Selected Chrome-style tabs flow into the surface with a concave shoulder.
pub fn tab_foot(left: bool, surface: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |x, y| {
                point(
                    bounds.left() + px(if left { x } else { TAB_FOOT - x }),
                    bounds.top() + px(y),
                )
            };
            let r = TAB_FOOT;
            let tangent = r * 0.55228475;
            let mut path = PathBuilder::fill();
            path.move_to(at(r, 0.));
            path.cubic_bezier_to(at(0., r), at(r, tangent), at(tangent, r));
            path.line_to(at(0., r + 1.));
            path.line_to(at(r, r + 1.));
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, surface);
            }
        },
    )
    .absolute()
    .bottom_0()
    .w(px(TAB_FOOT))
    .h(px(TAB_FOOT + 1.))
    .when(left, |foot| foot.left(px(-TAB_FOOT)))
    .when(!left, |foot| foot.right(px(-TAB_FOOT)))
}

/// Inline and floating overviews share one card material.
pub fn overview_card(t: Tokens) -> Div {
    elevated(div(), Elevation::Card, t)
        .rounded(px(radius::OVERVIEW))
        .bg(t.group_fill())
        .text_color(t.text)
}

/// The scroll locator is raised above the rows whose viewport it describes.
pub fn locator(id: &'static str, label: &'static str, t: Tokens) -> gpui_kit::base::Button {
    elevated(
        crate::button(id, label, t, ButtonKind::Ghost),
        Elevation::Card,
        t,
    )
    .h(px(24.))
    .rounded_full()
    .text_color(t.text)
    .bg(t.menu_fill())
    .occlude()
    .hover(move |s| s.bg(t.menu_fill().blend(t.hover)))
    .active(move |s| s.bg(t.menu_fill().blend(t.selected)))
}

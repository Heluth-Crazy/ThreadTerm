//! Mac-style native controls for ThreadTerm. Convert the active preset to
//! [Tokens] at the render boundary. The builders return ordinary GPUI elements,
//! so the caller owns sizing, positioning, focus handles and event handlers.
//!
//! ```
//! use gpui_kit::*;
//! use threadterm_mac as mac;
//! let t = mac::Tokens::neutral(false);
//! let menu = mac::menu(t).child(mac::menu_header("View", t))
//!     .child(mac::menu_item("compact", "Compact", t, false, false)
//!         .child("Compact").child(mac::check(true)));
//! let sheet = mac::dialog("rename", "Rename session", t)
//!     .child(mac::dialog_header().child("Rename session"))
//!     .child(mac::dialog_body().child(mac::field(t)))
//!     .child(mac::dialog_footer()
//!         .child(mac::button("cancel", "Cancel", t, mac::ButtonKind::Default))
//!         .child(mac::button("save", "Save", t, mac::ButtonKind::Primary)));
//! let settings = mac::group(t).child(mac::group_row().child("Appearance"))
//!     .child(mac::inset_separator(t)).child(mac::group_row().child("Theme"));
//! ```
mod chrome;
mod tokens;
pub use chrome::*;
pub use tokens::*;
mod tool_ink;
pub use tool_ink::*;
mod chat;
pub use chat::*;
mod typography;
pub use typography::Typography;
mod placement;
pub use placement::*;
mod status;
pub use status::*;
mod details;
pub use details::*;

use gpui_kit::{base::Button, prelude::FluentBuilder as _, *};

#[derive(Clone, Copy)]
pub enum Edge {
    All,
    Top,
    Right,
    Bottom,
    Left,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Paint the matching corners of a child fill; GPUI overflow clipping alone
/// clips a rectangle. Unmatched corners stay square. Insets are logical pixels.
pub fn edge_fill<E: Styled>(element: E, radius: f32, inset: f32, edge: Edge) -> E {
    use Edge::*;
    let r = px((radius - inset).max(0.));
    let corner = |touches| if touches { r } else { px(0.) };
    element
        .rounded_tl(corner(matches!(edge, All | Left | Top | TopLeft)))
        .rounded_tr(corner(matches!(edge, All | Right | Top | TopRight)))
        .rounded_bl(corner(matches!(edge, All | Left | Bottom | BottomLeft)))
        .rounded_br(corner(matches!(edge, All | Right | Bottom | BottomRight)))
}

pub fn elevated<E: Styled>(element: E, level: Elevation, t: Tokens) -> E {
    let mut shadows = vec![level.shadow(t)];
    if t.dark && level == Elevation::Window {
        shadows.push(BoxShadow {
            inset: true,
            ..tokens::shadow(0., 0., 1., white().opacity(0.05))
        });
    }
    element
        .border_1()
        .border_color(level.edge(t))
        .shadow(shadows)
}

/// Supply to GPUI's focus_visible, or to the frame of a tracked text input
/// once its focus handle is focused and window.last_input_was_keyboard().
pub fn focus_ring<E: Styled>(style: E, t: Tokens) -> E {
    style.shadow(vec![tokens::shadow(0., 0., 3., t.focus_color())])
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Default,
    Primary,
    Destructive,
    Ghost,
}

pub fn style_button<E: IntoElement + StatefulInteractiveElement + Styled>(
    element: E,
    t: Tokens,
    kind: ButtonKind,
) -> E {
    let base = element
        .flex_none()
        .h(px(BUTTON_HEIGHT))
        .px(px(12.))
        .rounded(px(radius::BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(px(12.5))
        .line_height(px(17.))
        .text_color(t.text)
        .focus_visible(move |s| focus_ring(s, t));
    if kind == ButtonKind::Ghost {
        return base
            .hover(move |s| s.bg(t.hover))
            .active(move |s| s.bg(t.selected));
    }
    let fill = match kind {
        ButtonKind::Primary => t.accent_fill(),
        ButtonKind::Destructive => t.danger_fill(),
        _ => t.control.alpha(1.),
    };
    let neutral = kind == ButtonKind::Default;
    let edge = if neutral && t.dark {
        white().opacity(0.035)
    } else if neutral {
        black().opacity(0.075)
    } else {
        fill.blend(black().opacity(0.3)).opacity(0.5)
    };
    let mut shadows = vec![tokens::shadow(
        0.5,
        1.5,
        0.,
        black().opacity(if t.dark { 0.35 } else { 0.1 }),
    )];
    if t.dark && neutral {
        shadows.push(BoxShadow {
            inset: true,
            ..tokens::shadow(0.5, 0., 0., white().opacity(0.1))
        });
    }
    let contrast_fill = |accent| Tokens { accent, ..t }.accent_fill();
    let hover = if neutral && t.dark {
        fill.blend(white().opacity(0.08))
    } else {
        fill.blend(black().opacity(0.055))
    };
    let active = fill.blend(black().opacity(0.12));
    let (hover, active) = if kind == ButtonKind::Primary {
        (contrast_fill(hover), contrast_fill(active))
    } else {
        (hover, active)
    };
    base.bg(fill)
        .border_1()
        .border_color(edge)
        .shadow(shadows)
        .when(kind == ButtonKind::Primary, |e| {
            e.bg(linear_gradient(
                180.,
                linear_color_stop(contrast_fill(fill.blend(white().opacity(0.18))), 0.),
                linear_color_stop(fill, 1.),
            ))
        })
        .text_color(match kind {
            ButtonKind::Destructive => white(),
            ButtonKind::Primary => t.on_accent,
            _ => t.text,
        })
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(active))
}

// GPUI's layout ID and its accessibility author ID are independent. Publish a
// named control's stable ID along with its human-readable accessible name.
fn author_id<E: StatefulInteractiveElement>(element: E, id: &ElementId) -> E {
    if let ElementId::Name(name) = id {
        element.accessibility_id(name.clone())
    } else {
        element
    }
}

fn named_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    let id = id.into();
    author_id(Button::new(id.clone()), &id).accessibility_label(label)
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Tokens,
    kind: ButtonKind,
) -> Button {
    let label = label.into();
    style_button(named_button(id, label.clone()), t, kind)
        .styles(|s| s.disabled(|s| s.opacity(0.45)))
        .child(label)
}

struct Tip {
    label: SharedString,
    tokens: Tokens,
}
impl Render for Tip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tooltip_label(
            self.tokens,
            self.label.clone(),
            window.viewport_size().width,
        )
    }
}

pub fn tip(label: impl Into<SharedString>, tokens: Tokens, cx: &mut App) -> AnyView {
    cx.new(|_| Tip {
        label: label.into(),
        tokens,
    })
    .into()
}

pub fn icon_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Tokens,
    glyph: impl IntoElement,
) -> Button {
    let label = label.into();
    menu_trigger(
        style_button(named_button(id, label.clone()), t, ButtonKind::Ghost)
            .w(px(BUTTON_HEIGHT))
            .px_0()
            .child(glyph)
            .styles(|s| s.disabled(|s| s.opacity(0.45)))
            .tooltip(move |_, cx| tip(label.clone(), t, cx)),
        false,
    )
}

pub fn close_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Tokens,
    parent_radius: f32,
) -> Button {
    let glyph = svg().size(px(10.)).text_color(t.text)
        .data(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="m.5.5 9 9m0-9-9 9" fill="none" stroke="black"/></svg>"#)
        .group_hover("mac-window-close", |s| s.text_color(white()));
    edge_fill(
        icon_button(id, label, t, glyph).group("mac-window-close"),
        parent_radius,
        0.,
        Edge::TopRight,
    )
    .w(px(46.))
    .h(px(46.))
    .hover(|s| s.bg(rgb(0xc42b1c)).text_color(white()))
    .active(|s| s.bg(rgb(0xa42318)).text_color(white()))
}

pub fn segment_track(t: Tokens) -> Div {
    div()
        .flex()
        .items_center()
        .p(px(2.))
        .rounded(px(radius::TRACK))
        .bg(t.hover)
}

pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Tokens,
    selected: bool,
) -> Button {
    button(id, label, t, ButtonKind::Ghost)
        .selected(selected)
        .aria_selected(selected)
        .h(px(24.))
        .rounded(px(radius::SEGMENT))
        .when(selected, |e| {
            e.bg(t.control.alpha(1.)).shadow(vec![tokens::shadow(
                1.,
                2.,
                0.,
                black().opacity(0.14),
            )])
        })
}

/// Frame an appearance(false) input; track its existing focus handle on this frame.
pub fn field(t: Tokens) -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .h(px(FIELD_HEIGHT))
        .px(px(8.))
        .bg(t.control.alpha(1.))
        .rounded(px(radius::FIELD))
        .border_1()
        .border_color(t.hairline())
        .focus_visible(move |s| focus_ring(s, t))
}

pub fn inline_control<E: Styled>(element: E) -> E {
    element.h(px(FIELD_HEIGHT))
}

/// The browser address field: a pill as tall as the 28 px buttons beside it (standard §1).
pub fn omnibox(t: Tokens) -> Div {
    field(t).h(px(FIELD_HEIGHT)).rounded_full()
}

#[derive(Clone, Copy, PartialEq)]
pub struct MarkColors {
    pub background: Hsla,
    pub foreground: Hsla,
}

pub fn match_mark(colors: MarkColors) -> Div {
    div()
        .flex_none()
        .rounded(px(2.))
        .bg(colors.background)
        .text_color(colors.foreground)
}

pub fn menu(t: Tokens) -> Div {
    elevated(div(), Elevation::Popover, t)
        .flex()
        .flex_col()
        .p(px(MENU_PADDING))
        .rounded(px(radius::MENU))
        .bg(t.menu_fill())
        .text_color(t.text)
        .occlude()
}

/// Append the visible icon and/or label as children; icons should inherit
/// current text colour. Disabled rows remain named but cannot activate.
///
/// One highlight for every menu (standard §4): the pointer's row and the keyboard's row
/// (`active`) share the neutral selected fill, so a menu opened by the pointer shows no
/// coloured bar before any key is pressed. A chosen value is a check on the left
/// ([menu_choice]), never a fill.
pub fn menu_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Tokens,
    active: bool,
    disabled: bool,
) -> Button {
    menu_row(id, label, t)
        .disabled(disabled)
        .when(!disabled, |e| e.cursor_pointer())
        .when(active && !disabled, |e| e.bg(t.selected).aria_active_descendant())
        .when(!disabled, |e| e.hover(move |s| s.bg(t.selected)))
        .active(move |s| s.bg(t.selected))
        .styles(|s| s.disabled(|s| s.opacity(0.45)))
}

pub fn menu_choice(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Tokens,
    selected: bool,
    keyboard_active: bool,
) -> Button {
    let label = label.into();
    menu_choice_row(id, label.clone(), t, selected, keyboard_active, false)
        .child(div().min_w_0().truncate().child(label))
}

/// A choice with custom content after the standard check column.
pub fn menu_choice_with_content(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Tokens,
    selected: bool,
    keyboard_active: bool,
    content: impl IntoElement,
) -> Button {
    menu_choice_row(id, label, t, selected, keyboard_active, false).child(content)
}

/// A choice row with room for a caller's tile, label and secondary text.
pub fn menu_choice_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Tokens,
    selected: bool,
    keyboard_active: bool,
    disabled: bool,
) -> Button {
    menu_item(id, label, t, keyboard_active, disabled)
        .aria_selected(selected)
        .child(check(selected))
}

fn menu_row(id: impl Into<ElementId>, label: impl Into<SharedString>, t: Tokens) -> Button {
    named_button(id, label)
        .role(Role::MenuItem)
        .group("mac-menu-row")
        .flex_none()
        .h(px(MENU_ITEM_HEIGHT))
        .pl(px(8.))
        .pr(px(10.))
        .rounded(px(radius::MENU_ITEM))
        .flex()
        .items_center()
        .justify_start()
        .gap(px(8.))
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(t.text)
        .focus_visible(move |s| s.bg(t.selected))
}

pub fn menu_header(text: impl Into<SharedString>, t: Tokens) -> Div {
    div()
        .flex_none()
        .px(px(9.))
        .pt(px(5.))
        .pb(px(2.))
        .text_size(px(11.))
        .line_height(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.faint)
        .child(text.into())
}
pub fn separator(t: Tokens) -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .mx(px(9.))
        .my(px(5.))
        .bg(t.hairline())
}
pub fn shortcut(text: impl Into<SharedString>, t: Tokens, active: bool) -> Div {
    menu_ink(div(), t.faint, active)
        .ml_auto()
        .pl(px(18.))
        .text_size(px(12.))
        .child(text.into())
}

/// GPUI SVG elements need an explicit color. Use this for an icon or auxiliary
/// label with a different resting color from its row. The highlight is a neutral fill, so
/// the ink keeps its colour on the pointer's and the keyboard's row alike.
pub fn menu_ink<E: Styled + InteractiveElement>(element: E, rest: Hsla, _active: bool) -> E {
    element.text_color(rest)
}
pub fn check(checked: bool) -> Div {
    div()
        .flex_none()
        .w(px(14.))
        .text_center()
        .when(checked, |d| d.child("✓"))
}
/// A 14 px check box for list rows: a hairline square when clear, the accent with a white tick when set. The caller
/// owns the hit target, role and toggled state (Git's selection boxes draw the same square).
pub fn check_box(t: Tokens, checked: bool) -> Div {
    use gpui_kit::{
        assets::IconName,
        component::{Icon, Sizable as _},
    };
    div()
        .size(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(if checked { t.accent } else { t.faint })
        .rounded(px(3.))
        .when(checked, |b| {
            b.bg(t.accent)
                .text_color(white())
                .child(Icon::new(IconName::Check).with_size(px(12.)))
        })
}
pub fn popover(t: Tokens) -> Div {
    elevated(div(), Elevation::Popover, t)
        .flex()
        .flex_col()
        .rounded(px(radius::POPOVER))
        .bg(t.menu_fill())
        .text_color(t.text)
        .occlude()
}
pub fn palette(t: Tokens) -> Div {
    elevated(div(), Elevation::Palette, t)
        .flex()
        .flex_col()
        .rounded(px(radius::PALETTE))
        .bg(t.menu_fill())
        .text_color(t.text)
        .occlude()
}
pub fn window(t: Tokens) -> Div {
    elevated(div(), Elevation::Window, t)
        .rounded(px(radius::WINDOW))
        .bg(t.surface.alpha(1.))
        .text_color(t.text)
        .occlude()
}
pub fn dialog(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    t: Tokens,
) -> Stateful<Div> {
    let id = id.into();
    author_id(elevated(div(), Elevation::Sheet, t).id(id.clone()), &id)
        .role(Role::Dialog)
        .aria_label(title)
        .flex()
        .flex_col()
        .rounded(px(radius::SHEET))
        .bg(t.surface.alpha(1.))
        .text_color(t.text)
        .occlude()
}
pub fn dialog_header() -> Div {
    div()
        .flex_none()
        .flex()
        .justify_between()
        .items_center()
        .px(px(20.))
        .pt(px(18.))
        .pb(px(4.))
        .text_size(px(15.))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
}
pub fn dialog_body() -> Div {
    div().flex().flex_col().min_h_0().px(px(20.)).py(px(8.))
}
pub fn sheet_scrollbar(handle: &ScrollHandle, t: Tokens) -> Div {
    use gpui_kit::base::{Scrollbar, ScrollbarMode};
    div().absolute().inset_0().child(
        Scrollbar::vertical(handle)
            .viewport_from_layout()
            .mode(ScrollbarMode::Always)
            .styles(|style| {
                style
                    .track(|track| track.width(px(8.)))
                    .thumb(|thumb| thumb.bg(t.muted.opacity(0.65)).width(px(5.)).radius(px(3.)))
                    .thumb_hover(|thumb| thumb.bg(t.muted))
                    .thumb_active(|thumb| thumb.bg(t.text))
            }),
    )
}
pub fn dialog_footer() -> Div {
    div()
        .flex_none()
        .flex()
        .justify_end()
        .items_center()
        .gap(px(8.))
        .px(px(20.))
        .pt(px(16.))
        .pb(px(18.))
}
pub fn scrim() -> Div {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(black().opacity(0.12))
}
/// Place the sheet in a scrim padded to SHEET_TOP. Animate the sheet itself,
/// leaving the hit target and the tint of the backdrop stable.
pub fn sheet_slide<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    sheet: E,
) -> impl IntoElement {
    sheet_slide_with_duration(id, sheet, 200, true)
}

/// Sheet transition used by the global appearance-motion policy. A zero
/// duration resolves synchronously, which preserves focus and hit targets.
pub fn sheet_slide_with_duration<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    sheet: E,
    duration_ms: u64,
    travel: bool,
) -> AnyElement {
    if duration_ms == 0 {
        return sheet.into_any_element();
    }
    sheet.with_animation(
        id,
        Animation::new(std::time::Duration::from_millis(duration_ms)),
        move |e, progress| {
            if !travel {
                return e.opacity(progress);
            }
            let remaining = (1. - progress).powi(3);
            e.relative().top(px(-14. * remaining))
        },
    ).into_any_element()
}
pub fn group(t: Tokens) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(px(radius::GROUP))
        .bg(t.group_fill())
        .border_1()
        .border_color(t.hairline())
        .text_color(t.text)
}
/// A row of a `group`: 16 px sides like a settings card, so both line up, and 10 px above and below, so a title with a
/// wrapped description never touches the group's edge (a one-line row keeps its 42 px).
pub fn group_row() -> Div {
    div()
        .flex_none()
        .flex()
        .min_w_0()
        .min_h(px(42.))
        .px(px(16.))
        .py(px(10.))
        .gap(px(12.))
        .items_center()
        .justify_between()
}
/// The hairline between `group_row`s, starting at their text.
pub fn inset_separator(t: Tokens) -> Div {
    div().flex_none().h(px(1.)).mx(px(16.)).bg(t.hairline())
}
pub fn tooltip(t: Tokens) -> Div {
    elevated(div(), Elevation::Tooltip, t)
        .max_w(px(360.))
        .px(px(8.))
        .py(px(4.))
        .rounded(px(radius::TOOLTIP))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(t.text)
        .bg(t.menu_fill())
}

pub fn chart_swatch(color: Hsla) -> Div {
    div()
        .flex_none()
        .size(px(8.))
        .rounded(px(radius::CHART_SWATCH))
        .bg(color)
}

/// Wrap the full label within the available viewport.
pub fn tooltip_label(t: Tokens, label: SharedString, viewport: Pixels) -> Stateful<Div> {
    tooltip(t)
        .id("mac-tooltip")
        .accessibility_id("mac-tooltip")
        .role(Role::Tooltip)
        .aria_label(label.clone())
        .max_w(px(360.).min((viewport - px(12.)).max(px(1.))))
        .child(div().min_w_0().whitespace_normal().child(label))
}

pub fn list_row(id: impl Into<ElementId>, t: Tokens, selected: bool) -> Stateful<Div> {
    let id = id.into();
    author_id(div().id(id.clone()), &id)
        .role(Role::Button)
        .aria_selected(selected)
        .focusable()
        .tab_stop(true)
        .flex_none()
        .flex()
        .items_center()
        .h(px(28.))
        .px(px(8.))
        .gap(px(6.))
        .rounded(px(radius::ROW))
        .text_color(t.text)
        .cursor_pointer()
        .when(selected, |d| d.bg(t.selected))
        .hover(move |s| s.bg(if selected { t.selected } else { t.hover }))
        .active(move |s| s.bg(t.selected))
        .focus_visible(move |s| focus_ring(s, t))
}

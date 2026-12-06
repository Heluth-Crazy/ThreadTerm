//! The 「技术细节」 fold (standard §5). The localized summary sits above it; the raw text (ids, launch
//! diagnostics, parser errors) stays folded until asked for, and can be copied whole.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::{BUTTON_HEIGHT, ButtonKind, Tokens, Typography, author_id, focus_ring, named_button, radius, style_button};

/// The fold row's words: it says what a click does, so no chevron is needed (standard §3).
pub fn technical_details_label(open: bool, zh: bool) -> &'static str {
    match (open, zh) {
        (false, true) => "技术细节",
        (true, true) => "收起技术细节",
        (false, false) => "Technical details",
        (true, false) => "Hide technical details",
    }
}

/// A muted fold row; when open, the raw text in a code well with 复制 at its top right.
///
/// `id` names the element tree: `{id}-toggle`, `{id}-text` and `{id}-copy`. Pass `focus` when Esc
/// in the surrounding layer should return focus to the fold row.
pub fn technical_details(
    id: &str,
    text: impl Into<SharedString>,
    open: bool,
    zh: bool,
    t: Tokens,
    focus: Option<&FocusHandle>,
    cx: &App,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let text: SharedString = text.into();
    let label = technical_details_label(open, zh);
    let toggle_id = ElementId::Name(format!("{id}-toggle").into());
    let toggle = author_id(div().id(toggle_id.clone()), &toggle_id)
        .role(Role::Button)
        .aria_label(label)
        .aria_expanded(open)
        .focusable()
        .tab_stop(true)
        .flex_none()
        .flex()
        .items_center()
        .h(px(BUTTON_HEIGHT))
        .px(px(6.))
        .ml(px(-6.))
        .rounded(px(radius::ROW))
        .text_size(px(12.))
        .text_color(t.muted)
        .cursor_pointer()
        .hover(move |s| s.bg(t.hover).text_color(t.text))
        .active(move |s| s.bg(t.selected))
        .focus_visible(move |s| focus_ring(s, t))
        .when_some(focus, |toggle, handle| toggle.track_focus(handle))
        .on_click(on_toggle)
        .child(label);
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(4.))
        .w_full()
        .min_w_0()
        .child(toggle)
        .when(open, |fold| fold.child(well(id, text, zh, t, cx)))
}

/// [technical_details] that keeps its own open state, keyed by `id` in the rendering view: for a raw error
/// beside a one-line summary where the caller has no state of its own to spare (standard §5).
pub fn technical_details_keyed(
    id: &str,
    text: impl Into<SharedString>,
    zh: bool,
    t: Tokens,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let state = window.use_keyed_state(
        ElementId::Name(format!("{id}-open").into()),
        cx,
        |_, _| false,
    );
    let open = *state.read(cx);
    technical_details(id, text, open, zh, t, None, cx, move |_, _, cx| {
        state.update(cx, |open, cx| {
            *open = !*open;
            cx.notify();
        });
    })
}

fn well(id: &str, text: SharedString, zh: bool, t: Tokens, cx: &App) -> Div {
    let typography = Typography::current(cx);
    let text_id = ElementId::Name(format!("{id}-text").into());
    let copy_id = ElementId::Name(format!("{id}-copy").into());
    let copy_label = if zh { "复制" } else { "Copy" };
    let copied = text.clone();
    let copy = style_button(
        named_button(
            copy_id,
            if zh { "复制技术细节" } else { "Copy technical details" },
        ),
        t,
        ButtonKind::Ghost,
    )
    .h(px(BUTTON_HEIGHT))
    .px(px(8.))
    .text_size(px(12.))
    .text_color(t.muted)
    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.to_string())))
    .child(copy_label);
    div()
        .relative()
        .w_full()
        .min_w_0()
        .child(
            author_id(div().id(text_id.clone()), &text_id)
                .role(Role::Group)
                .aria_label(text.clone())
                .w_full()
                .max_h(px(160.))
                .overflow_y_scroll()
                .py(px(8.))
                .pl(px(10.))
                .pr(px(56.))
                .rounded(px(radius::ROW))
                .bg(t.hover)
                .font(typography.code_font())
                .text_size(px(11.5))
                .line_height(px(16.))
                .text_color(t.text)
                .whitespace_normal()
                .child(text),
        )
        .child(div().absolute().top(px(4.)).right(px(4.)).child(copy))
}

#[cfg(test)]
mod tests {
    use super::technical_details_label;

    #[test]
    fn the_fold_row_says_what_a_click_does() {
        assert_eq!(technical_details_label(false, true), "技术细节");
        assert_eq!(technical_details_label(true, true), "收起技术细节");
        assert_eq!(technical_details_label(false, false), "Technical details");
        assert_eq!(technical_details_label(true, false), "Hide technical details");
    }
}

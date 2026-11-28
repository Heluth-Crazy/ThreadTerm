use super::{Workbench, WorkbenchTheme};
use gpui_kit::{prelude::FluentBuilder, *};

impl Workbench {
    pub fn changed_files_badge(&self) -> Option<String> {
        match self.status.as_ref()?.changes.len() {
            0 => None,
            count @ 1..=99 => Some(count.to_string()),
            _ => Some("99+".into()),
        }
    }
}

/// The host supplies its tool icons and attaches the window-specific actions and tooltips.
pub fn button(
    id: &'static str,
    name: &'static str,
    details: bool,
    active: bool,
    badge: Option<String>,
    theme: &WorkbenchTheme,
    icon: AnyElement,
) -> Stateful<Div> {
    let hover = theme.hover;
    div()
        .id(id)
        .accessibility_id(format!("tool-{id}"))
        .role(Role::Button)
        .aria_label(name)
        .aria_selected(active)
        .h(px(if details { 28. } else { 24. }))
        .min_w(px(30.))
        .px(px(7.))
        .rounded(px(if details { 6. } else { 5. }))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(3.))
        .cursor_pointer()
        .when(active, |button| button.bg(theme.background))
        .when(!active, |button| {
            button.hover(move |button| button.bg(hover))
        })
        .child(icon)
        .when_some(badge, |button, text| {
            button.child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted)
                    .child(text),
            )
        })
}

pub fn group(buttons: Vec<AnyElement>, details: Option<AnyElement>, fill: Hsla) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .mr(px(7.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(1.))
                .p(px(2.))
                .rounded(px(7.))
                .bg(fill)
                .children(buttons),
        )
        .children(details)
}

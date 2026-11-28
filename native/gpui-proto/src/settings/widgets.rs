use super::*;

pub(super) fn column() -> Div {
    div().flex().flex_col().gap(px(12.)).min_w_0()
}
pub(crate) fn card(p: Palette) -> Div {
    column()
        .flex_none()
        .w_full()
        .p(px(16.))
        .rounded(px(8.))
        .border_1()
        .border_color(p.border)
        .bg(p.bg)
}
pub(super) fn row() -> Div {
    div()
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
}
pub(super) fn labels(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    p: Palette,
) -> Div {
    let detail = detail.into();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.into()),
        )
        .when(!detail.is_empty(), |v| v.child(hint(detail, p)))
}
pub(super) fn hint(s: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .text_size(px(13.))
        .line_height(px(19.))
        .text_color(p.muted)
        .child(s.into())
}
pub(super) fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: Palette,
) -> Stateful<Div> {
    let (id, label) = (id.into(), label.into());
    div()
        .id(id.clone())
        .accessibility_id(id.to_string())
        .role(Role::Button)
        .tab_stop(true)
        .aria_label(label.to_string())
        .flex_none()
        .cursor_pointer()
        .bg(p.control)
        .border_1()
        .border_color(p.border)
        .rounded(px(6.))
        .px(px(10.))
        .min_h(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .hover(move |s| s.bg(p.fill_hover))
        .child(label)
}
pub(crate) fn toggle(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
    p: Palette,
) -> Stateful<Div> {
    let (id, label) = (id.into(), label.into());
    div()
        .id(id.clone())
        .accessibility_id(id.to_string())
        .role(Role::Switch)
        .tab_stop(true)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .aria_label(label.to_string())
        .flex_none()
        .w(px(32.))
        .h(px(19.))
        .cursor_pointer()
        .flex()
        .items_center()
        .child(
            div()
                .w_full()
                .h(px(19.))
                .p(px(2.))
                .rounded_full()
                .flex()
                .bg(if on { p.primary } else { p.faint })
                .when(on, |d| d.justify_end())
                .child(div().size(px(15.)).rounded_full().bg(white())),
        )
}

impl Dialog {
    pub(super) fn settings_toggle(
        &mut self,
        id: &str,
        label: &str,
        on: bool,
        patch: Value,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let highlighted = self.target_is(id);
        let anchor = self.scroll_anchor(id);
        toggle(id.to_owned(), label.to_owned(), on, self.p)
            .anchor_scroll(Some(anchor))
            // The desktop switch control is 24 px tall. Together with the
            // card's 12 px rhythm, this preserves its 36 px row cadence.
            .h(px(24.))
            .items_center()
            .when(highlighted, |d| {
                d.bg(self.p.primary.opacity(0.28))
                    .border_2()
                    .border_color(self.p.primary)
            })
            .when(!enabled || self.saving, |d| d.opacity(0.45))
            .when(enabled && !self.saving, |d| {
                d.on_click(cx.listener(move |s, _, _, cx| s.patch(patch.clone(), cx)))
            })
    }

    pub(super) fn select(
        &mut self,
        id: impl Into<String>,
        options: Vec<(String, String)>,
        value: &str,
        on_pick: impl Fn(&mut Dialog, &str, &mut Window, &mut Context<Dialog>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let active = options
            .iter()
            .find(|(k, _)| k == value)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| value.to_owned());
        let id = id.into();
        let opened = self.popup.as_ref() == Some(&id);
        let upwards = self.draft["menuUpwards"] == true;
        let height = (options.len() as f32 * 26. + 8.).min(244.);
        let highlighted = self.target_is(&id);
        let anchor = self.scroll_anchor(&id);
        let trigger = id.clone();
        let pick = std::rc::Rc::new(on_pick);
        div()
            .relative()
            .flex_none()
            .child(
                button(id.clone(), active, p)
                    .anchor_scroll(Some(anchor))
                    .gap(px(8.))
                    .min_w(px(if id == "default-shell" { 192. } else { 52. }))
                    .justify_between()
                    .child(icon("chevrons-up-down", 12., p.muted))
                    .when(highlighted, |d| {
                        d.bg(p.primary.opacity(0.22))
                            .border_2()
                            .border_color(p.primary)
                    })
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        let bottom = (f32::from(w.viewport_size().height)
                            + (f32::from(w.viewport_size().height) * 0.9).min(610.))
                            * 0.5;
                        s.draft["menuUpwards"] =
                            json!(f32::from(e.position().y) + height + 14. > bottom);
                        s.popup = (!opened).then(|| trigger.clone());
                        cx.notify()
                    })),
            )
            .when(opened, |d| {
                d.child(
                    deferred(
                        div()
                            .id(SharedString::from(format!("{id}-options")))
                            .occlude()
                            .absolute()
                            .when(upwards, |d| d.bottom(px(27.)))
                            .when(!upwards, |d| d.top(px(27.)))
                            .right_0()
                            .min_w(px(192.))
                            .max_h(px(244.))
                            .overflow_y_scroll()
                            .p(px(4.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(p.border)
                            .bg(p.control)
                            .shadow_md()
                            .children(options.into_iter().map(|(key, label)| {
                                let pick = pick.clone();
                                button(format!("{id}-{key}"), label, p)
                                    .w_full()
                                    .justify_start()
                                    .border_0()
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.popup = None;
                                        pick(s, &key, w, cx);
                                        cx.notify()
                                    }))
                            })),
                    )
                    .with_priority(2),
                )
            })
    }
    pub(super) fn field(
        &mut self,
        id: &str,
        initial: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let field = self
            .fields
            .entry(id.to_owned())
            .or_insert_with(|| {
                cx.new(|cx| {
                    let mut field = InputState::new(w, cx);
                    field.set_value(initial.to_owned(), w, cx);
                    field
                })
            })
            .clone();
        if self.target_is(id) {
            field.update(cx, |field, cx| field.focus(w, cx));
        }
        field
    }
    pub(super) fn value(&self, id: &str, cx: &App) -> String {
        self.fields
            .get(id)
            .map(|f| f.read(cx).value().to_string())
            .unwrap_or_default()
    }
}

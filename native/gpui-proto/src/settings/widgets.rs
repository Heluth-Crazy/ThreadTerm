use super::*;
use threadterm_mac as mac;

pub(super) fn column() -> Div {
    div().flex().flex_col().gap(px(12.)).min_w_0()
}
/// A settings card: a `mac::group` (same fill, radius and hairline as the grouped rows elsewhere in Settings) with
/// 16 px padding and 12 px between its rows.
pub(crate) fn card(p: Palette) -> Div {
    mac::group(p.into())
        .flex_none()
        .w_full()
        .p(px(16.))
        .gap(px(12.))
}
/// The hairline between rows of a `card`: the card's padding is its inset (a `mac::inset_separator` here would add
/// its own and start right of the text).
pub(crate) fn divider(p: Palette) -> Div {
    let t: mac::Tokens = p.into();
    div().flex_none().h(px(1.)).bg(t.hairline())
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

fn popup_next_index(key: &str, current: usize, len: usize) -> Option<usize> {
    match key {
        "down" => Some((current + 1) % len),
        "up" => Some((current + len - 1) % len),
        "home" => Some(0),
        "end" => Some(len - 1),
        _ => None,
    }
}

impl Dialog {
    pub(super) fn popup_trigger_focus(&mut self, id: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.popup_triggers
            .entry(id.to_owned())
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::popup_next_index;

    #[test]
    fn popup_navigation_advances_theme_and_default_shell_choices() {
        let theme_choices = ["system", "light", "dark", "preset:code-blue-light"];
        let shell_choices = ["system", "powershell", "cmd"];

        assert_eq!(popup_next_index("down", 0, theme_choices.len()), Some(1));
        assert_eq!(popup_next_index("end", 0, theme_choices.len()), Some(3));
        assert_eq!(popup_next_index("down", 2, shell_choices.len()), Some(0));
        assert_eq!(popup_next_index("home", 2, shell_choices.len()), Some(0));
    }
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
    button_as(id, label, p, mac::ButtonKind::Default)
}
/// The buttons of an inline confirmation (standard §2): right-aligned, 取消 secondary, the action filled.
pub(super) fn confirm_row() -> Div {
    div()
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.))
}
pub(super) fn button_as(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: Palette,
    kind: mac::ButtonKind,
) -> Stateful<Div> {
    let (id, label) = (id.into(), label.into());
    // The design system's push button, as the selects beside it: same height, edge, hover, press and focus ring
    // (the hand-made one had a heavier border and no focus ring).
    mac::style_button(
        div()
            .id(id.clone())
            .accessibility_id(id.to_string())
            .role(Role::Button)
            .tab_stop(true)
            .aria_label(label.to_string()),
        p.into(),
        kind,
    )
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
        .h(px(mac::FIELD_HEIGHT))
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
        let focus = self.popup_trigger_focus(id, cx);
        let tokens: mac::Tokens = self.p.into();
        let interactive = enabled && !self.saving;
        toggle(id.to_owned(), label.to_owned(), on, self.p)
            .track_focus(&focus)
            .focus_visible(move |d| mac::focus_ring(d, tokens))
            .anchor_scroll(Some(anchor))
            .items_center()
            .when(highlighted, |d| {
                d.bg(self.p.primary.opacity(0.28))
                    .border_2()
                    .border_color(self.p.primary)
            })
            .when(!interactive, |d| {
                d.opacity(0.45).cursor_default().tab_stop(false)
            })
            .when(interactive, |d| {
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
        let selected_value = value.to_owned();
        let active = options
            .iter()
            .find(|(k, _)| k == value)
            .map(|(_, l)| l.clone())
            .unwrap_or_else(|| value.to_owned());
        let id = id.into();
        let opened = self.popup.as_ref() == Some(&id);
        let popup_position = self.popup_position.filter(|_| opened);
        let bounds = mac::MenuTrigger::default();
        let highlighted = self.target_is(&id);
        let anchor = self.scroll_anchor(&id);
        let trigger = id.clone();
        let pick = std::rc::Rc::new(on_pick);
        let selected_index = options
            .iter()
            .position(|(key, _)| key == value)
            .unwrap_or(0);
        let popup_index = self.popup_index.min(options.len().saturating_sub(1));
        let popup_keyboard = self.popup_keyboard;
        let trigger_focus = self.popup_trigger_focus(&id, cx);
        let popup_focus = self.popup_focus.clone();
        let tokens: mac::Tokens = p.into();
        let control = div()
            .id(SharedString::from(id.clone()))
            .accessibility_id(id.clone())
            .role(Role::Button)
            .tab_stop(true)
            .aria_expanded(opened)
            .aria_label(active.clone())
            .child(div().min_w_0().truncate().child(active));
        div()
            .relative()
            .flex_none()
            .child(
                bounds
                    .track(mac::menu_trigger(
                        mac::style_button(control, tokens, mac::ButtonKind::Default),
                        opened,
                    ))
                    .border_color(tokens.hairline())
                    .px(px(10.))
                    .text_size(px(12.))
                    .track_focus(&trigger_focus)
                    .anchor_scroll(Some(anchor))
                    .gap(px(8.))
                    .min_w(px(if id == "default-shell" { 132. } else { 52. }))
                    .when(id == "settings-theme", |control| control.w(px(160.)))
                    .justify_between()
                    .child(icon("chevrons-up-down", 12., p.muted))
                    .when(highlighted, |d| {
                        d.bg(p.primary.opacity(0.22))
                            .border_2()
                            .border_color(p.primary)
                    })
                    .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                        s.popup_position = bounds.bounds();
                        s.popup = (!opened).then(|| trigger.clone());
                        s.popup_index = selected_index;
                        s.popup_keyboard = event.is_keyboard();
                        if s.popup.is_some() {
                            s.popup_scroll = ScrollHandle::new();
                            s.popup_scroll.scroll_to_item(selected_index);
                            popup_focus.focus(w, cx);
                        } else {
                            s.popup_trigger_focus(&trigger, cx).focus(w, cx);
                        }
                        cx.notify()
                    })),
            )
            .when_some(popup_position, |d, position| {
                let keyboard_id = id.clone();
                let outside_id = id.clone();
                let keyboard_options = options.clone();
                let keyboard_pick = pick.clone();
                d.child(
                    deferred(
                        mac::menu_below(position, mac::MenuAlignment::Trailing).child(
                            mac::menu(p.into())
                                .id(SharedString::from(format!("{id}-options")))
                                .accessibility_id(format!("{id}-options"))
                                .role(Role::ListBox)
                                .track_focus(&self.popup_focus)
                                .min_w(px(192.))
                                .max_h(px(244.))
                                .overflow_y_scroll()
                                .track_scroll(&self.popup_scroll)
                                .on_mouse_down_out(cx.listener(move |s, event: &MouseDownEvent, w, cx| {
                                    if s.popup.as_ref() == Some(&outside_id) && !position.contains(&event.position) {
                                        s.popup = None;
                                        s.popup_position = None;
                                        s.popup_trigger_focus(&outside_id, cx).focus(w, cx);
                                        cx.notify();
                                    }
                                }))
                                .capture_key_down(cx.listener(
                                    move |s, event: &KeyDownEvent, w, cx| {
                                        let key = event.keystroke.key.as_str();
                                        let current = s
                                            .popup_index
                                            .min(keyboard_options.len().saturating_sub(1));
                                        let next = match key {
                                            "escape" => {
                                                s.popup = None;
                                                s.popup_trigger_focus(&keyboard_id, cx)
                                                    .focus(w, cx);
                                                None
                                            }
                                            "enter" if !keyboard_options.is_empty() => {
                                                let value = keyboard_options[current].0.clone();
                                                s.popup = None;
                                                keyboard_pick(s, &value, w, cx);
                                                s.popup_trigger_focus(&keyboard_id, cx)
                                                    .focus(w, cx);
                                                None
                                            }
                                            _ => popup_next_index(
                                                key,
                                                current,
                                                keyboard_options.len(),
                                            ),
                                        };
                                        if next.is_none() && !matches!(key, "escape" | "enter") {
                                            return;
                                        }
                                        if let Some(index) = next {
                                            s.popup_keyboard = true;
                                            s.popup_index = index;
                                            s.popup_scroll.scroll_to_item(index);
                                        }
                                        cx.notify();
                                        cx.stop_propagation();
                                    },
                                ))
                                .children(options.into_iter().enumerate().map(
                                    |(index, (key, label))| {
                                        let pick = pick.clone();
                                        let trigger_id = id.clone();
                                        mac::menu_choice(
                                            format!("{id}-{key}"),
                                            label.clone(),
                                            p.into(),
                                            key == selected_value,
                                            popup_keyboard && index == popup_index,
                                        )
                                        .accessibility_id(format!("{id}-option-{key}"))
                                        .role(Role::ListBoxOption)
                                        .focusable(false)
                                        .w_full()
                                        .on_click(
                                            cx.listener(move |s, _, w, cx| {
                                                s.popup = None;
                                                pick(s, &key, w, cx);
                                                s.popup_trigger_focus(&trigger_id, cx).focus(w, cx);
                                                cx.notify()
                                            }),
                                        )
                                    },
                                )),
                        ),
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
        field
    }
    pub(super) fn value(&self, id: &str, cx: &App) -> String {
        self.fields
            .get(id)
            .map(|f| f.read(cx).value().to_string())
            .unwrap_or_default()
    }
}

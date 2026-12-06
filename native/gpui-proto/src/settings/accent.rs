use super::*;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::Sizable;

const SWATCH_NAMES: [(&str, &str); 9] = [
    ("蓝色", "Blue"),
    ("紫色", "Purple"),
    ("粉色", "Pink"),
    ("红色", "Red"),
    ("橙色", "Orange"),
    ("黄色", "Yellow"),
    ("绿色", "Green"),
    ("青色", "Teal"),
    ("灰色", "Grey"),
];

impl Dialog {
    fn save_accent(&mut self, accent: String, cx: &mut Context<Self>) {
        self.draft["accentPreview"] = json!(accent);
        self.update_appearance_preview(cx);
        self.appearance_patch_then(
            json!({"appearanceAccent":accent}),
            move |s, cx| {
                if s.draft["accentPreview"] == accent {
                    s.draft["accentPreview"] = Value::Null;
                    s.update_appearance_preview(cx);
                }
            },
            cx,
        );
    }

    fn accept_custom_accent(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(accent) = colors::normalize(&self.value("accent-hex", cx)) else {
            self.issue = Some(
                tr(
                    self.store.read(cx).zh(),
                    "请输入十六进制颜色。",
                    "Enter a hex color.",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        self.draft["accentCustom"] = Value::Null;
        self.save_accent(accent, cx);
        self.popup_trigger_focus("accent-custom", cx).focus(w, cx);
    }

    pub(super) fn close_custom_accent(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.draft["accentCustom"].is_null() {
            return false;
        }
        if let Some(picker) = self.color_pickers.get("accent-hex")
            && picker.read(cx).is_open()
        {
            picker.update(cx, |picker, cx| picker.set_open(false, cx));
            return true;
        }
        self.draft["accentCustom"] = Value::Null;
        self.draft["accentPreview"] = Value::Null;
        self.update_appearance_preview(cx);
        self.popup_trigger_focus("accent-custom", cx).focus(w, cx);
        cx.notify();
        true
    }

    fn open_custom_accent(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.draft["accentCustom"] = json!(true);
        let subscribe = !self.fields.contains_key("accent-hex");
        let field = self.field("accent-hex", "", w, cx);
        let hex = format!("#{:06x}", crate::palette::packed(self.p.primary));
        field.update(cx, |field, cx| {
            field.set_value(hex, w, cx);
            field.focus(w, cx);
        });
        if subscribe {
            self._subscriptions
                .push(
                    cx.subscribe_in(&field, w, |s, _, e: &InputEvent, w, cx| match e {
                        InputEvent::Change if !s.draft["accentCustom"].is_null() => {
                            if let Some(accent) = colors::normalize(&s.value("accent-hex", cx)) {
                                s.draft["accentPreview"] = json!(accent);
                                s.update_appearance_preview(cx);
                            }
                        }
                        InputEvent::PressEnter { .. } => s.accept_custom_accent(w, cx),
                        _ => {}
                    }),
                );
        }
        cx.notify();
    }

    pub(super) fn quick_accent(
        &mut self,
        zh: bool,
        narrow: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let settings = &self.store.read(cx).settings;
        let active = self.draft["accentPreview"]
            .as_str()
            .or(settings.appearance_accent.as_deref())
            .unwrap_or("theme")
            .to_owned();
        let custom_open = self.draft["accentCustom"] == true;
        let anchor = self.scroll_anchor("settings-accent");
        let highlighted = self.target_is("settings-accent");
        let focus = self.popup_trigger_focus("accent-custom", cx);
        let theme_label = tr(zh, "随主题", "Use theme");
        let mut choices = div().flex().flex_wrap().items_center().gap(px(3.)).child(
            appearance::appearance_choice(
                "accent-theme".into(),
                theme_label.into(),
                active == "theme",
                p,
            )
            .h(px(28.))
            .px(px(6.))
            .child(theme_label)
            .on_click(cx.listener(|s, _, _, cx| {
                s.draft["accentCustom"] = Value::Null;
                s.save_accent("theme".into(), cx);
            })),
        );
        for ((cn, en), rgb_value) in SWATCH_NAMES.into_iter().zip(mac::APPEARANCE_ACCENTS) {
            let value = format!("#{rgb_value:06x}");
            let label = tr(zh, cn, en);
            let selected = value == active;
            choices = choices.child(
                appearance::appearance_choice(
                    format!("accent-{}", en.to_ascii_lowercase()),
                    label.into(),
                    selected,
                    p,
                )
                .size(px(28.))
                .p_0()
                .child(div().size(px(18.)).rounded_full().bg(rgb(rgb_value)))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.draft["accentCustom"] = Value::Null;
                    s.save_accent(value.clone(), cx)
                })),
            );
        }
        choices = choices.child(
            mac::button(
                "accent-custom",
                tr(zh, "自定义", "Custom"),
                t,
                mac::ButtonKind::Default,
            )
            .h(px(28.))
            .px(px(6.))
            .track_focus(&focus)
            .aria_expanded(custom_open)
            // A second click folds the custom row away again.
            .on_click(cx.listener(move |s, _, w, cx| {
                if custom_open {
                    s.draft["accentCustom"] = Value::Null;
                    cx.notify();
                } else {
                    s.open_custom_accent(w, cx);
                }
            })),
        );
        let mut body = div()
            .id("settings-anchor-accent")
            .anchor_scroll(Some(anchor))
            .when(highlighted, |body| body.border_1().border_color(p.primary))
            .child(
                appearance::appearance_row(narrow)
                    .child(labels(tr(zh, "强调色", "Accent colour"), "", p))
                    .child(choices),
            );
        if custom_open {
            let field = self.field("accent-hex", "", w, cx);
            let picker = self
                .color_pickers
                .entry("accent-hex".into())
                .or_insert_with(|| {
                    let picker = cx.new(|cx| ColorPickerState::new(w, cx).default_value(p.primary));
                    let input = field.clone();
                    self._subscriptions.push(cx.subscribe_in(
                        &picker,
                        w,
                        move |s, _, e: &ColorPickerEvent, w, cx| {
                            if let ColorPickerEvent::Change(Some(color)) = e {
                                let hex = format!("#{:06x}", crate::palette::packed(*color));
                                input.update(cx, |field, cx| field.set_value(hex, w, cx));
                                s.draft["accentPreview"] = json!(hex_value(*color));
                                s.update_appearance_preview(cx);
                            }
                        },
                    ));
                    picker
                })
                .clone();
            body = body.child(
                appearance::appearance_row(narrow)
                    .child(labels(tr(zh, "色值", "Hex colour"), "", p))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                ColorPicker::new(&picker)
                                    .with_size(px(mac::FIELD_HEIGHT))
                                    .accessibility_label(tr(
                                        zh,
                                        "自定义强调色选色器",
                                        "Custom accent colour picker",
                                    )),
                            )
                            .child(
                                div().w(px(92.)).child(
                                    mac::inline_control(Input::new(&field))
                                        .accessibility_id("accent-hex")
                                        .aria_label(tr(
                                            zh,
                                            "强调色十六进制值",
                                            "Accent hex colour",
                                        )),
                                ),
                            )
                            .child(
                                mac::button(
                                    "accent-apply",
                                    tr(zh, "应用", "Apply"),
                                    t,
                                    mac::ButtonKind::Primary,
                                )
                                .on_click(cx.listener(|s, _, w, cx| s.accept_custom_accent(w, cx))),
                            )
                            .child(
                                mac::button(
                                    "accent-cancel",
                                    tr(zh, "取消", "Cancel"),
                                    t,
                                    mac::ButtonKind::Default,
                                )
                                .on_click(cx.listener(
                                    |s, _, w, cx| {
                                        s.close_custom_accent(w, cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
        div().child(
            body.child(
                appearance::appearance_row(narrow)
                    .child(hint(tr(zh, "预览", "Preview"), p))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                mac::style_button(
                                    div().id("accent-preview-button"),
                                    t,
                                    mac::ButtonKind::Primary,
                                )
                                .cursor_default()
                                .child(tr(zh, "按钮", "Button")),
                            )
                            .child(
                                div()
                                    .w(px(32.))
                                    .h(px(19.))
                                    .rounded_full()
                                    .bg(t.accent_fill())
                                    .p(px(2.))
                                    .flex()
                                    .justify_end()
                                    .child(div().size(px(15.)).rounded_full().bg(t.on_accent)),
                            )
                            .child(
                                div()
                                    .text_color(mac::label_ink(p.primary, t.group_fill()))
                                    .underline()
                                    .child(tr(zh, "链接", "Link")),
                            )
                            .child(
                                mac::focus_ring(mac::field(t), t)
                                    .child(tr(zh, "焦点", "Focus")),
                            ),
                    ),
            ),
        )
    }
}

fn hex_value(color: Hsla) -> String {
    format!("#{:06x}", crate::palette::packed(color))
}

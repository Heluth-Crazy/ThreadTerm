use super::*;
use crate::browser::styles::{self, PreviewEdits, StyleEdit, StyleProperty};

pub(super) struct StylePanel {
    filter: Entity<InputState>,
    value: Entity<InputState>,
    session: Option<StyleSession>,
    _filter_sub: Subscription,
    _value_sub: Subscription,
}

struct StyleSession {
    key: PageKey,
    location: u64,
    node_ref: String,
    transaction: u64,
    inspect_request: Option<u64>,
    properties: Vec<StyleProperty>,
    selected: Option<String>,
    preview: PreviewEdits,
    error: Option<&'static str>,
}

impl StylePanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Browser>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx));
        let value = cx.new(|cx| InputState::new(window, cx));
        let filter_sub = cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify());
        let value_sub = cx.subscribe(&value, |_, _, _: &InputEvent, cx| cx.notify());
        Self {
            filter,
            value,
            session: None,
            _filter_sub: filter_sub,
            _value_sub: value_sub,
        }
    }

    pub(super) fn edits(&self) -> &[StyleEdit] {
        self.session
            .as_ref()
            .map_or(&[], |session| session.preview.edits())
    }

    pub(super) fn is_pending(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.preview.is_pending())
    }

    pub(super) fn is_open(&self) -> bool {
        self.session.is_some()
    }
}

impl Browser {
    fn css_disabled(&self, note: &Annotation) -> Option<&'static str> {
        if note.target.kind != PageTargetKind::Element {
            Some(tr(
                self.zh,
                "仅元素支持 CSS",
                "CSS is available for elements only",
            ))
        } else if note.stale
            || note.source_gone
            || self.page_fence.ready_key().as_ref() != Some(&note.page)
            || note.target.node_ref.is_none()
        {
            Some(tr(
                self.zh,
                "元素已变化，请重新选取",
                "Element changed. Select it again",
            ))
        } else {
            None
        }
    }

    fn open_design_css(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.design.styles.session.is_some() {
            return;
        }
        let Some(note) = self.design.edit() else {
            return;
        };
        if self.css_disabled(note).is_some() {
            return;
        }
        let key = note.page.clone();
        let Some(node_ref) = note.target.node_ref.clone() else {
            return;
        };
        let request = self.design.request();
        self.design.styles.session = Some(StyleSession {
            key: key.clone(),
            location: self.page_fence.location_revision(),
            node_ref: node_ref.clone(),
            transaction: request,
            inspect_request: Some(request),
            properties: Vec::new(),
            selected: None,
            preview: Default::default(),
            error: None,
        });
        self.design
            .styles
            .filter
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.design
            .styles
            .filter
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        self.send_page_design(
            &key,
            request,
            json!({"type":"design.inspect", "nodeRef":node_ref}),
        );
        cx.notify();
    }

    pub(in crate::browser) fn revert_design_styles(&mut self) {
        if let Some(session) = self.design.styles.session.take() {
            let request = self.design.request();
            self.send_page_design(
                &session.key,
                request,
                json!({
                    "type":"design.revertStyles", "txnId":session.transaction
                }),
            );
        }
    }

    pub(super) fn apply_style_properties(
        &mut self,
        key: &PageKey,
        request: u64,
        node_ref: &str,
        properties: Vec<StyleProperty>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.design.styles.session.as_mut() else {
            return;
        };
        if &session.key != key
            || session.location != self.page_fence.location_revision()
            || session.inspect_request != Some(request)
            || session.node_ref != node_ref
        {
            return;
        }
        session.inspect_request = None;
        if properties.is_empty() {
            session.error = Some(tr(
                self.zh,
                "元素已变化，请重新选取",
                "Element changed. Select it again",
            ));
        } else if properties.len() <= 128 && properties.iter().all(styles::valid_computed) {
            session.properties = properties;
        }
        cx.notify();
    }

    fn select_style_property(
        &mut self,
        property: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.design.styles.session.as_mut() else {
            return;
        };
        let Some(computed) = session.properties.iter().find(|row| row.name == property) else {
            return;
        };
        let value = session
            .preview
            .edits()
            .iter()
            .find(|row| row.property == property)
            .map_or_else(|| computed.value.clone(), |row| row.after.clone());
        session.selected = Some(property.to_owned());
        session.error = None;
        self.design
            .styles
            .value
            .update(cx, |input, cx| input.set_value(value, window, cx));
        cx.notify();
    }

    fn request_style_preview(&mut self, supplied: Option<&str>, cx: &mut Context<Self>) {
        let seq = self.design.request();
        let field = self.design.styles.value.read(cx).value();
        let value = supplied.unwrap_or(field.as_ref());
        let Some(session) = self.design.styles.session.as_mut() else {
            return;
        };
        if session.location != self.page_fence.location_revision() {
            return;
        }
        let Some(property) = session.selected.clone() else {
            return;
        };
        let Some(value) = styles::validated(&property, value) else {
            session.error = Some(tr(self.zh, "输入有效的 CSS 值", "Enter a valid CSS value"));
            cx.notify();
            return;
        };
        session.error = None;
        session.preview.expect(&property, seq);
        let key = session.key.clone();
        let command = json!({
            "type":"design.previewStyle", "txnId":session.transaction, "nodeRef":session.node_ref,
            "property":property, "value":value, "seq":seq,
        });
        self.send_page_design(&key, seq, command);
        cx.notify();
    }

    pub(super) fn accept_style_result(
        &mut self,
        key: &PageKey,
        request: u64,
        result: styles::StyleResult,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.design.styles.session.as_mut() else {
            return;
        };
        if &session.key != key
            || session.location != self.page_fence.location_revision()
            || result.txn_id != session.transaction
            || result.seq != request
            || !styles::editable(&result.property)
            || result.before.len() > 240
            || result.after.len() > 240
        {
            return;
        }
        let edit = result.error.is_none().then(|| StyleEdit {
            property: result.property.clone(),
            before_computed: result.before,
            after: result.after,
        });
        if session.preview.accept(&result.property, result.seq, edit) {
            session.error = match result.error.as_deref() {
                Some("changed") => Some(tr(
                    self.zh,
                    "元素已变化，请重新选取",
                    "Element changed. Select it again",
                )),
                Some(_) => Some(tr(self.zh, "输入有效的 CSS 值", "Enter a valid CSS value")),
                None => None,
            };
            cx.notify();
        }
    }

    pub(super) fn render_design_styles(
        &self,
        note: &Annotation,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zh = self.zh;
        let tokens = self.p.into();
        let label = tr(zh, "CSS 属性", "CSS properties");
        if self.design.styles.session.is_none() {
            return if let Some(reason) = self.css_disabled(note) {
                div()
                    .id("design-css-disabled")
                    .accessibility_id("design-css-disabled")
                    .role(Role::Status)
                    .aria_label(reason)
                    .text_size(px(11.))
                    .text_color(self.p.muted)
                    .child(reason)
                    .into_any_element()
            } else {
                mac::button("design-css", label, tokens, mac::ButtonKind::Default)
                    .on_click(
                        cx.listener(|browser, _, window, cx| browser.open_design_css(window, cx)),
                    )
                    .into_any_element()
            };
        }
        let session = self.design.styles.session.as_ref().unwrap();
        let filter = self
            .design
            .styles
            .filter
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let rows = session
            .properties
            .iter()
            .filter(|row| row.name.contains(&filter))
            .map(|row| {
                let name = row.name.clone();
                let edit = session
                    .preview
                    .edits()
                    .iter()
                    .find(|edit| edit.property == name);
                let saved_edit = note.style_edits.iter().find(|edit| edit.property == name);
                let value = edit.or(saved_edit).map_or_else(
                    || row.value.clone(),
                    |edit| format!("{} → {}", edit.before_computed, edit.after),
                );
                let label = format!("{name} {value}");
                let cells = div()
                    .flex()
                    .items_center()
                    .w_full()
                    .gap(px(5.))
                    .min_w_0()
                    .child(div().w(px(100.)).flex_none().truncate().child(name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(self.p.muted)
                            .child(value),
                    );
                if styles::editable(&name) {
                    mac::style_button(
                        Button::new(format!("css-property-{name}")),
                        tokens,
                        if session.selected.as_ref() == Some(&name) {
                            mac::ButtonKind::Default
                        } else {
                            mac::ButtonKind::Row
                        },
                    )
                    .accessibility_id(SharedString::from(format!("css-property-{name}")))
                    .accessibility_label(label)
                    .line_height(px(17.))
                    .w_full()
                    .flex_none()
                    .child(cells)
                    .on_click(cx.listener(move |browser, _, window, cx| {
                        browser.select_style_property(&name, window, cx)
                    }))
                    .into_any_element()
                } else {
                    div()
                        .h(px(mac::BUTTON_HEIGHT))
                        .flex_none()
                        .text_size(px(11.))
                        .line_height(px(17.))
                        .px(px(7.))
                        .flex()
                        .items_center()
                        .child(cells)
                        .into_any_element()
                }
            })
            .collect::<Vec<_>>();
        let empty = rows.is_empty() && session.inspect_request.is_none() && session.error.is_none();
        let pane_height = self.design.pane_height.get();
        let card_height = if self.design.side_card.get() {
            pane_height
        } else {
            pane_height * 0.76
        };
        // Keep the note, preview controls, and footer visible beside the live page.
        let rows_height = (card_height - px(255.)).clamp(px(24.), px(192.));
        div()
            .id("design-css-card")
            .accessibility_id("design-css-card")
            .role(Role::Group)
            .aria_label(label)
            .flex()
            .flex_col()
            .gap(px(5.))
            .min_h_0()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
            .child(
                // Inside a field the input draws no frame of its own (one border, not two).
                mac::field(tokens).child(
                    Input::new(&self.design.styles.filter)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .px_0()
                        .accessibility_id("design-css-filter")
                        .aria_label(tr(zh, "筛选 CSS 属性", "Filter CSS properties")),
                ),
            )
            .when(session.inspect_request.is_some(), |el| {
                el.child(div().text_size(px(11.)).text_color(self.p.muted).child(tr(
                    zh,
                    "正在读取 CSS 属性…",
                    "Reading CSS properties…",
                )))
            })
            .when(empty, |el| {
                el.child(div().text_size(px(11.)).text_color(self.p.muted).child(tr(
                    zh,
                    "没有匹配属性",
                    "No matching properties",
                )))
            })
            .child(
                div()
                    .id("css-property-rows")
                    .max_h(rows_height)
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .children(
                session
                    .selected
                    .as_deref()
                    .map(|property| self.style_value_editor(property, tokens, cx)),
            )
            .children(session.error.map(|reason| {
                div()
                    .text_size(px(11.))
                    .text_color(self.p.muted)
                    .child(reason)
            }))
            .into_any_element()
    }

    fn style_value_editor(
        &self,
        property: &str,
        tokens: mac::Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(choices) = styles::choices(property) {
            // Keep enum values in one tab-reachable native selector.  A wrapping
            // cloud made the last value jump to a second line in the narrow card
            // and is especially awkward when selecting `display` by keyboard.
            let selected = self.design.styles.session.as_ref().and_then(|session| {
                session
                    .preview
                    .edits()
                    .iter()
                    .find(|edit| edit.property == property)
                    .map(|edit| edit.after.as_str())
                    .or_else(|| {
                        session
                            .properties
                            .iter()
                            .find(|row| row.name == property)
                            .map(|row| row.value.as_str())
                    })
            });
            return mac::group(tokens)
                .id("css-value-choices")
                .accessibility_id("css-value-choices")
                .role(Role::Group)
                .aria_label(property.to_owned())
                // A segment track: 24 px choices inside 2 px padding make the 28 px row, nothing clipped (§1).
                .h(px(mac::BUTTON_HEIGHT))
                .flex_row()
                .items_center()
                .px(px(2.))
                .gap(px(2.))
                .overflow_x_scroll()
                .children(
                    choices
                        .iter()
                        .map(|choice| {
                            let choice = *choice;
                            let active = selected == Some(choice);
                            mac::button(format!("css-value-{choice}"), choice, tokens, mac::ButtonKind::Ghost)
                            .h(px(24.))
                            .when(active, |b| b.bg(tokens.selected).text_color(tokens.text).hover(move |s| s.bg(tokens.selected)))
                            .role(Role::RadioButton)
                            .aria_toggled(if active {
                                Toggled::True
                            } else {
                                Toggled::False
                            })
                            .on_click(cx.listener(
                                move |browser, _, _, cx| {
                                    browser.request_style_preview(Some(choice), cx);
                                },
                            ))
                        })
                        .collect::<Vec<_>>(),
                )
                .into_any_element();
        }
        div()
            .flex()
            .items_center()
            .gap(px(5.))
            .child(
                mac::field(tokens).flex_1().min_w_0().child(
                    Input::new(&self.design.styles.value)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .px_0()
                        .accessibility_id("design-css-value")
                        .aria_label(property.to_owned()),
                ),
            )
            .child(
                mac::button(
                    "design-css-preview",
                    tr(self.zh, "预览", "Preview"),
                    tokens,
                    mac::ButtonKind::Default,
                )
                .on_click(cx.listener(|browser, _, _, cx| browser.request_style_preview(None, cx))),
            )
            .into_any_element()
    }
}

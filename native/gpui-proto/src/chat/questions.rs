//! Local question controls and reply receipts for the transcript approval card.
use super::*;
use crate::turns::questions::{
    FieldKind, FormField, PendingAnswer, Question, QuestionCard, QuestionForm, active_fields,
    initial_values, submit_response, web_url,
};
use gpui_kit::component::input::{Input, InputContentType, InputState};
use serde_json::Map;

enum Reply {
    Editing,
    Sending,
    Checking(PendingAnswer),
    CheckAgain(PendingAnswer),
    Retry(PendingAnswer),
    Sent,
}

fn checked_reply(answer: PendingAnswer, status: Option<&str>) -> Reply {
    match status {
        Some("pending") => Reply::Retry(answer),
        Some("submitting") | None => Reply::CheckAgain(answer),
        Some(_) => Reply::Sent,
    }
}

enum Editor {
    Line(Entity<InputState>, bool),
    Multiline(Entity<TextareaState>),
}

impl Editor {
    fn value(&self, cx: &App) -> SharedString {
        match self {
            Self::Line(input, _) => input.read(cx).value(),
            Self::Multiline(input) => input.read(cx).value(),
        }
    }

    fn focus(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Line(input, _) => input.read(cx).focus_handle(cx),
            Self::Multiline(input) => input.read(cx).focus_handle(cx),
        }
    }

    fn composing(&self, window: &mut Window, cx: &mut App) -> bool {
        if !self.focus(cx).is_focused(window) {
            return false;
        }
        match self {
            Self::Line(input, _) => input.update(cx, |editor, cx| {
                editor.marked_text_range(window, cx).is_some()
            }),
            Self::Multiline(input) => input.update(cx, |editor, cx| {
                editor.marked_text_range(window, cx).is_some()
            }),
        }
    }
}

pub(super) struct QuestionDraft {
    turn_id: Option<String>,
    editors: HashMap<String, Editor>,
    values: Map<String, Value>,
    other: HashSet<String>,
    reply: Reply,
    invalid: bool,
}

impl QuestionDraft {
    fn new(card: &QuestionCard, turn_id: Option<String>) -> Self {
        let values = initial_values(card);
        let mut other = HashSet::new();
        if let QuestionForm::Form { fields, .. } = &card.form {
            other.extend(
                fields
                    .iter()
                    .filter(|field| {
                        field.kind == FieldKind::String
                            && field.custom
                            && !field.options.is_empty()
                            && values
                                .get(&field.id)
                                .and_then(Value::as_str)
                                .is_some_and(|value| {
                                    !field.options.iter().any(|option| option.value == value)
                                })
                    })
                    .map(|field| field.id.clone()),
            );
        }
        Self {
            turn_id,
            editors: HashMap::new(),
            values,
            other,
            reply: Reply::Editing,
            invalid: false,
        }
    }

    fn values(&self, card: &QuestionCard, cx: &App) -> Map<String, Value> {
        let mut values = self.values.clone();
        match &card.form {
            QuestionForm::Questions(questions) => {
                for question in questions {
                    if !question.allow_other
                        || (!question.options.is_empty() && !self.other.contains(&question.id))
                    {
                        continue;
                    }
                    let Some(editor) = self.editors.get(&question.id) else {
                        continue;
                    };
                    let custom = editor.value(cx);
                    if custom.trim().is_empty() {
                        if !question.multi {
                            values.remove(&question.id);
                        }
                        continue;
                    }
                    let mut answers = values
                        .get(&question.id)
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let value = Value::String(custom.to_string());
                    if question.multi {
                        if !answers.contains(&value) {
                            answers.push(value);
                        }
                    } else {
                        answers = vec![value];
                    }
                    values.insert(question.id.clone(), Value::Array(answers));
                }
            }
            QuestionForm::Form { fields, .. } => {
                for field in fields {
                    if field.kind == FieldKind::String
                        && !field.options.is_empty()
                        && !self.other.contains(&field.id)
                    {
                        continue;
                    }
                    let Some(editor) = self.editors.get(&field.id) else {
                        continue;
                    };
                    let text = editor.value(cx);
                    if text.is_empty() {
                        values.remove(&field.id);
                    } else {
                        let value = match field.kind {
                            FieldKind::Integer | FieldKind::Number => text
                                .trim()
                                .parse::<serde_json::Number>()
                                .map(Value::Number)
                                .unwrap_or_else(|_| Value::String(text.to_string())),
                            _ => Value::String(text.to_string()),
                        };
                        values.insert(field.id.clone(), value);
                    }
                }
                let active = active_fields(fields, &values);
                values.retain(|id, _| active.iter().any(|field| field.id == *id));
            }
            _ => {}
        }
        values
    }
}

pub(super) fn question_title(card: &QuestionCard) -> Option<String> {
    match &card.form {
        QuestionForm::Questions(questions) => questions.first().map(|q| prompt(q).to_owned()),
        QuestionForm::Form { message, .. } | QuestionForm::Url { message, .. } => {
            (!message.trim().is_empty()).then(|| message.clone())
        }
        QuestionForm::Unsupported { .. } => None,
    }
}

fn prompt(question: &Question) -> &str {
    if question.question.is_empty() {
        &question.header
    } else {
        &question.question
    }
}

fn field_input_kind(field: &FormField) -> Option<bool> {
    match field.kind {
        FieldKind::String if field.options.is_empty() || field.custom => Some(!field.secret),
        FieldKind::Number | FieldKind::Integer => Some(false),
        _ => None,
    }
}

fn edit_selection(
    values: &mut Map<String, Value>,
    id: &str,
    value: Value,
    multi: bool,
    may_clear: bool,
) {
    if multi {
        let mut selected = values
            .get(id)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if let Some(index) = selected.iter().position(|selected| *selected == value) {
            selected.remove(index);
        } else {
            selected.push(value);
        }
        values.insert(id.to_owned(), Value::Array(selected));
    } else if may_clear && values.get(id) == Some(&value) {
        values.remove(id);
    } else {
        values.insert(id.to_owned(), value);
    }
}

impl ChatView {
    pub(super) fn reconcile_questions(&mut self, snapshot: bool) {
        if self.question_drafts.is_empty() {
            return;
        }
        self.question_drafts.retain(|id, draft| {
            let request = self
                .turns
                .iter()
                .flat_map(|turn| &turn.approvals)
                .find(|request| request.approval_id == *id && request.turn_id == draft.turn_id);
            request.map_or(!snapshot, |request| request.status == "pending")
        });
    }

    fn question_changed(&mut self, approval: &str, cx: &mut Context<Self>) {
        if let Some(draft) = self.question_drafts.get_mut(approval) {
            draft.invalid = false;
        }
        if let Some(index) = self.turns.iter().rposition(|turn| {
            turn.approvals
                .iter()
                .any(|request| request.approval_id == approval)
        }) {
            self.list.remeasure_items(index..index + 1);
        }
        cx.notify();
    }

    fn ensure_question_editor(
        &mut self,
        approval: &str,
        field: &str,
        multiline: bool,
        secret: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self
            .question_drafts
            .get_mut(approval)
            .expect("question state");
        if draft.editors.contains_key(field) {
            return;
        }
        let initial = draft
            .values
            .get(field)
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
            })
            .unwrap_or_default();
        let approval_key = approval.to_owned();
        let editor = if multiline {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 6)
                    .submit_on_enter(false)
            });
            input.update(cx, |input, cx| input.set_value(initial, window, cx));
            cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.question_changed(&approval_key, cx);
                }
            })
            .detach();
            Editor::Multiline(input)
        } else {
            let input = cx.new(|cx| InputState::new(window, cx).masked(secret));
            input.update(cx, |input, cx| input.set_value(initial, window, cx));
            cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.question_changed(&approval_key, cx);
                }
            })
            .detach();
            Editor::Line(input, secret)
        };
        draft.editors.insert(field.to_owned(), editor);
    }

    fn question_editor(
        &self,
        approval: &str,
        field: &str,
        label: &str,
        enabled: bool,
        cx: &App,
    ) -> AnyElement {
        let typography = mac::Typography::current(cx);
        let editor = &self.question_drafts[approval].editors[field];
        let id = format!("question-input-{approval}-{field}");
        let label = label.to_owned();
        let tokens = self.p.into();
        let frame = mac::field(tokens)
            .track_focus(&editor.focus(cx))
            .w_full()
            .h_auto()
            .min_h(px(mac::FIELD_HEIGHT))
            .py(px(4.));
        match editor {
            Editor::Line(input, secret) => frame
                .child(
                    composer_text(
                        Input::new(input)
                        .appearance(false)
                        .bordered(false)
                        .disabled(!enabled)
                        .when(*secret, |input| {
                            input.content_type(InputContentType::Password)
                        })
                        .accessibility_id(id)
                        .aria_label(label)
                        .w_full()
                        .px_0(),
                        &typography,
                    ),
                )
                .into_any_element(),
            Editor::Multiline(input) => frame
                .child(
                    composer_text(
                        Textarea::new(input)
                        .appearance(false)
                        .bordered(false)
                        .disabled(!enabled)
                        .accessibility_id(id)
                        .aria_label(label)
                        .w_full()
                        .px_0(),
                        &typography,
                    ),
                )
                .into_any_element(),
        }
    }

    fn question_pick(
        &self,
        id: String,
        label: &str,
        selected: bool,
        multi: bool,
        enabled: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let tokens: mac::Tokens = self.p.into();
        let typography = mac::Typography::current(cx);
        mac::style_button(
            div()
                .id(SharedString::from(id.clone()))
                .accessibility_id(id.clone())
                .role(if multi {
                    Role::CheckBox
                } else {
                    Role::RadioButton
                })
                .aria_toggled(if selected {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .aria_label(label.to_owned()),
            tokens,
            mac::ButtonKind::Ghost,
        )
        .w_full()
        .min_w_0()
        .h_auto()
        .min_h(px(mac::BUTTON_HEIGHT))
        .py(px(3.))
        .justify_start()
        .when(selected, |row| row.bg(tokens.selected))
        .when(enabled, |row| row.track_focus(&self.control_focus(&id, cx)))
        .when(!enabled, |row| {
            row.opacity(0.55).cursor_default().aria_description(tr(
                self.zh,
                "当前不可选",
                "Unavailable",
            ))
        })
        .child(div().flex_none().child(icon(
            match (multi, selected) {
                (true, true) => "square-check",
                (true, false) => "square",
                (false, true) => "circle-dot",
                (false, false) => "circle",
            },
            14.,
            if selected {
                tokens.accent
            } else {
                tokens.muted
            },
        )))
        .child(body_text(div().min_w_0().whitespace_normal(), &typography).child(label.to_owned()))
    }

    fn question_heading(&self, id: String, title: &str, cx: &App) -> Stateful<Div> {
        let tokens = self.p.into();
        let typography = mac::Typography::current(cx);
        body_text(div(), &typography)
            .id(SharedString::from(id.clone()))
            .role(Role::Heading)
            .aria_label(title.to_owned())
            .track_focus(&self.control_focus(&id, cx))
            .focus_visible(move |style| mac::focus_ring(style, tokens))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title.to_owned())
    }

    fn toggle_other(
        &mut self,
        approval: &str,
        field: &str,
        multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable(cx) || self.busy.is_some() {
            return;
        }
        let Some(draft) = self.question_drafts.get_mut(approval) else {
            return;
        };
        if !matches!(draft.reply, Reply::Editing) {
            return;
        }
        if multi && draft.other.remove(field) {
            self.question_changed(approval, cx);
            return;
        }
        draft.other.insert(field.to_owned());
        if !multi {
            draft.values.remove(field);
        }
        let focus = draft.editors.get(field).map(|editor| editor.focus(cx));
        self.question_changed(approval, cx);
        if let Some(focus) = focus {
            window.on_next_frame(move |window, cx| focus.focus(window, cx));
        }
    }

    fn render_choice_question(
        &self,
        approval: &str,
        question: &Question,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = &question.id;
        let draft = &self.question_drafts[approval];
        let chosen = draft.values.get(id).and_then(Value::as_array);
        let custom = draft.other.contains(id);
        let row = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(self.question_heading(
                format!("approval-question-{approval}-{id}"),
                prompt(question),
                cx,
            ))
            .children(question.options.iter().enumerate().map(|(index, label)| {
                let selected =
                    chosen.is_some_and(|values| values.iter().any(|value| value == label.as_str()));
                let approval = approval.to_owned();
                let qid = id.clone();
                let value = Value::String(label.clone());
                let multi = question.multi;
                let options = question.options.clone();
                let key = format!("pick-{approval}-{qid}-{label}");
                self.question_pick(key, label, selected, multi, enabled, cx)
                    .when(enabled, |row| {
                        let arrow_approval = approval.clone();
                        let arrow_qid = qid.clone();
                        row.when(!multi, |row| {
                            row.on_key_down(cx.listener(
                                move |this, event: &KeyDownEvent, window, cx| {
                                    let count = options.len();
                                    let next = match event.keystroke.key.as_str() {
                                        "left" | "up" => (index + count - 1) % count,
                                        "right" | "down" => (index + 1) % count,
                                        _ => return,
                                    };
                                    let label = &options[next];
                                    this.pick_question_option(
                                        &arrow_approval,
                                        &arrow_qid,
                                        Value::String(label.clone()),
                                        false,
                                        cx,
                                    );
                                    this.control_focus(
                                        &format!("pick-{arrow_approval}-{arrow_qid}-{label}"),
                                        cx,
                                    )
                                    .focus(window, cx);
                                    window.prevent_default();
                                    cx.stop_propagation();
                                },
                            ))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick_question_option(&approval, &qid, value.clone(), multi, cx);
                        }))
                    })
            }))
            .when(
                question.allow_other && !question.options.is_empty(),
                |row| {
                    let approval = approval.to_owned();
                    let field = id.clone();
                    let multi = question.multi;
                    row.child(
                        self.question_pick(
                            format!("other-{approval}-{field}"),
                            tr(self.zh, "其他", "Other"),
                            custom,
                            multi,
                            enabled,
                            cx,
                        )
                        .when(enabled, |row| {
                            row.on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_other(&approval, &field, multi, window, cx);
                            }))
                        }),
                    )
                },
            )
            .when(
                question.allow_other && (question.options.is_empty() || custom),
                |row| {
                    let label = if question.options.is_empty() {
                        prompt(question)
                    } else {
                        tr(self.zh, "其他答案", "Other answer")
                    };
                    row.child(self.question_editor(approval, id, label, enabled, cx))
                },
            );
        row.into_any_element()
    }

    fn pick_question_option(
        &mut self,
        approval: &str,
        id: &str,
        value: Value,
        multi: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.writable(cx) || self.busy.is_some() {
            return;
        }
        let Some(draft) = self.question_drafts.get_mut(approval) else {
            return;
        };
        if !matches!(draft.reply, Reply::Editing) {
            return;
        }
        if !multi {
            draft.other.remove(id);
            draft
                .values
                .insert(id.to_owned(), Value::Array(vec![value]));
        } else {
            edit_selection(&mut draft.values, id, value, true, false);
        }
        self.question_changed(approval, cx);
    }

    fn render_form_field(
        &self,
        approval: &str,
        field: &FormField,
        current: Option<&Value>,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = &field.id;
        let zh = self.zh;
        let tokens: mac::Tokens = self.p.into();
        let typography = mac::Typography::current(cx);
        let title = if field.required {
            format!("{} · {}", field.title, tr(zh, "必填", "Required"))
        } else {
            field.title.clone()
        };
        let row = body_text(div(), &typography)
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex().flex_wrap().items_baseline().gap_x(px(6.))
                    .child(div().min_w_0().child(field.title.clone()))
                    .when(field.required, |row| row.child(
                        div().text_size(px(12.)).line_height(px(18.))
                            .text_color(tokens.muted).child(tr(zh, "必填", "Required")),
                    )),
            )
            .when(!field.description.is_empty(), |row| {
                row.child(
                    secondary_text(div().min_w_0(), &typography)
                        .text_color(tokens.muted)
                        .child(field.description.clone()),
                )
            });
        let custom = field.kind == FieldKind::String && field.custom && !field.options.is_empty();
        let other = self.question_drafts[approval].other.contains(id);
        if !custom && field_input_kind(field).is_some() {
            return row
                .child(self.question_editor(approval, id, &title, enabled, cx))
                .into_any_element();
        }
        let choices = match field.kind {
            FieldKind::Boolean => vec![
                (tr(zh, "是", "Yes").to_owned(), Value::Bool(true)),
                (tr(zh, "否", "No").to_owned(), Value::Bool(false)),
            ],
            FieldKind::External => vec![(tr(zh, "已完成", "Done").to_owned(), Value::Bool(true))],
            FieldKind::String | FieldKind::Enum | FieldKind::MultiEnum => field
                .options
                .iter()
                .map(|option| (option.label.clone(), Value::String(option.value.clone())))
                .collect(),
            _ => Vec::new(),
        };
        row.children(
            choices
                .into_iter()
                .enumerate()
                .map(|(index, (label, value))| {
                    let multi = field.kind == FieldKind::MultiEnum;
                    let selected = current.is_some_and(|current| {
                        if multi {
                            current
                                .as_array()
                                .is_some_and(|values| values.contains(&value))
                        } else {
                            current == &value
                        }
                    });
                    let approval = approval.to_owned();
                    let id = id.clone();
                    let may_clear = !field.required;
                    self.question_pick(
                        format!("form-pick-{approval}-{id}-{index}"),
                        &label,
                        selected,
                        multi,
                        enabled,
                        cx,
                    )
                    .when(enabled, |row| {
                        row.on_click(cx.listener(move |this, _, _, cx| {
                            if !this.writable(cx) || this.busy.is_some() {
                                return;
                            }
                            let Some(draft) = this.question_drafts.get_mut(&approval) else {
                                return;
                            };
                            if !matches!(draft.reply, Reply::Editing) {
                                return;
                            }
                            draft.other.remove(&id);
                            edit_selection(&mut draft.values, &id, value.clone(), multi, may_clear);
                            this.question_changed(&approval, cx);
                        }))
                    })
                }),
        )
        .when(custom, |row| {
            let approval = approval.to_owned();
            let id = id.clone();
            let other_id = format!("form-other-{approval}-{id}");
            row.child(
                self.question_pick(other_id, tr(zh, "其他", "Other"), other, false, enabled, cx)
                    .when(enabled, |pick| {
                        pick.on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_other(&approval, &id, false, window, cx);
                        }))
                    }),
            )
        })
        .when(custom && other, |row| {
            row.child(self.question_editor(
                approval,
                id,
                tr(zh, "其他答案", "Other answer"),
                enabled,
                cx,
            ))
        })
        .into_any_element()
    }

    pub(super) fn render_question(
        &mut self,
        request: &turns::Approval,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let approval = request.approval_id.as_str();
        let zh = self.zh;
        let tokens: mac::Tokens = self.p.into();
        let typography = mac::Typography::current(cx);
        let mut body = body_text(mac::group(tokens), &typography)
            .id(SharedString::from(format!("request-{approval}")))
            .accessibility_id(format!("request-{approval}"))
            .role(Role::Group)
            .aria_label(title.clone())
            .mt(px(14.))
            .w_full()
            .max_w(px(560.))
            .p(px(12.))
            .gap(px(6.));
        let heading = |this: &Self, title: &str, cx: &App| {
            this.question_heading(format!("question-title-{approval}"), title, cx)
        };
        let Some(card) = &request.question else {
            return body
                .child(heading(self, &title, cx))
                .child(tr(
                    zh,
                    "此请求的格式暂不支持。",
                    "This request format is not supported.",
                ))
                .into_any_element();
        };
        let draft = self
            .question_drafts
            .entry(approval.to_owned())
            .or_insert_with(|| QuestionDraft::new(card, request.turn_id.clone()));
        if draft.turn_id != request.turn_id {
            *draft = QuestionDraft::new(card, request.turn_id.clone());
        }
        let writable = self.writable(cx) && request.turn_id.is_some();
        let idle = self.busy.is_none();
        let editing = matches!(self.question_drafts[approval].reply, Reply::Editing);
        let enabled = writable && idle && editing && card.answerable;
        if editing && card.answerable {
            match &card.form {
                QuestionForm::Questions(questions) => {
                    for question in questions.iter().filter(|q| q.allow_other) {
                        self.ensure_question_editor(
                            approval,
                            &question.id,
                            !question.secret,
                            question.secret,
                            window,
                            cx,
                        );
                    }
                }
                QuestionForm::Form { fields, .. } => {
                    let values = self.question_drafts[approval].values(card, cx);
                    for field in active_fields(fields, &values)
                        .into_iter()
                        .filter(|field| !field.hidden)
                    {
                        if let Some(multiline) = field_input_kind(field) {
                            self.ensure_question_editor(
                                approval,
                                &field.id,
                                multiline,
                                field.secret,
                                window,
                                cx,
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        if !card.blocking {
            body = body.child(secondary_text(div(), &typography).text_color(tokens.muted).child(tr(
                zh,
                "可以稍后回答。",
                "You can answer later.",
            )));
        }
        if card.auto_resolution_ms.is_some() {
            body = body.child(secondary_text(div(), &typography).text_color(tokens.muted).child(tr(
                zh,
                "此请求会自动结束。",
                "This request closes automatically.",
            )));
        }
        let draft = &self.question_drafts[approval];
        let show_form = editing || matches!(draft.reply, Reply::Sending);
        let issue = match &draft.reply {
            Reply::Sending => Some(tr(zh, "正在提交…", "Submitting…")),
            Reply::Checking(_) => Some(tr(
                zh,
                "正在核对提交结果…",
                "Checking whether your answer was sent…",
            )),
            Reply::CheckAgain(_) => Some(tr(
                zh,
                "暂时无法核对提交结果。",
                "The answer status couldn’t be checked.",
            )),
            Reply::Retry(_) => Some(tr(
                zh,
                "请求仍在等待，可以重试刚才的应答。",
                "The question is still open. You can retry the same answer.",
            )),
            Reply::Sent => Some(tr(zh, "已提交", "Submitted")),
            Reply::Editing if !card.answerable => {
                Some(card.unsupported_reason.as_deref().unwrap_or(tr(
                    zh,
                    "此请求只能忽略。",
                    "This request can only be dismissed.",
                )))
            }
            Reply::Editing if !writable => {
                Some(tr(zh, "此会话当前为只读。", "This session is read-only."))
            }
            Reply::Editing if !idle => Some(tr(
                zh,
                "正在处理另一项操作。",
                "Another action is in progress.",
            )),
            Reply::Editing if draft.invalid => Some(tr(
                zh,
                "应答未通过验证，请检查后再提交。",
                "The answer was rejected. Check the fields and try again.",
            )),
            Reply::Editing => None,
        };
        let values = draft.values(card, cx);
        let complete = submit_response(card, &values).is_ok();
        if show_form && card.answerable {
            match &card.form {
                QuestionForm::Questions(questions) => {
                    body = body.children(questions.iter().map(|question| {
                        self.render_choice_question(approval, question, enabled, cx)
                    }));
                }
                QuestionForm::Form { fields, .. } => {
                    body = body.child(heading(self, &title, cx)).children(
                        active_fields(fields, &values)
                            .into_iter()
                            .filter(|field| !field.hidden)
                            .map(|field| {
                                self.render_form_field(
                                    approval,
                                    field,
                                    values.get(&field.id),
                                    enabled,
                                    cx,
                                )
                            }),
                    );
                }
                QuestionForm::Url { url, .. } => {
                    let target = web_url(url);
                    let open = self.on_link.clone();
                    body = body
                        .child(heading(self, &title, cx))
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(tokens.muted)
                                .truncate()
                                .child(url.clone()),
                        )
                        .child(
                            div().flex().child(
                                self.question_action(
                                    format!("open-{approval}"),
                                    tr(zh, "打开链接", "Open link"),
                                    mac::ButtonKind::Default,
                                    writable && target.is_some() && open.is_some(),
                                    cx,
                                )
                                .on_click(move |_, window, cx| {
                                    if let (Some(open), Some(target)) = (&open, &target) {
                                        open(target.as_str().to_owned(), window, cx);
                                    }
                                }),
                            ),
                        );
                }
                QuestionForm::Unsupported { .. } => {}
            }
        } else {
            body = body.child(heading(self, &title, cx));
        }
        let approval_id = approval.to_owned();
        let submit_id = approval_id.clone();
        let retry_id = approval_id.clone();
        let dismiss_id = approval_id.clone();
        let submit_label = if matches!(card.form, QuestionForm::Url { .. }) {
            tr(zh, "已完成", "Done")
        } else {
            tr(zh, "提交", "Submit")
        };
        let actions =
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(6.))
                .pt(px(6.))
                .when(show_form && card.can_dismiss, |actions| {
                    actions.child(
                        self.question_action(
                            format!("dismiss-{approval}"),
                            tr(zh, "忽略", "Dismiss"),
                            mac::ButtonKind::Default,
                            writable && idle && editing,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_question(&dismiss_id, true, cx)
                        })),
                    )
                })
                .when(show_form && card.answerable, |actions| {
                    actions.child(
                        self.question_action(
                            format!("submit-{approval}"),
                            submit_label,
                            mac::ButtonKind::Primary,
                            enabled && complete,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.start_question(&submit_id, false, cx)
                        })),
                    )
                })
                .when(
                    matches!(draft.reply, Reply::Retry(_) | Reply::CheckAgain(_)),
                    |actions| {
                        actions.child(
                            self.question_action(
                                format!("retry-{approval}"),
                                if matches!(draft.reply, Reply::Retry(_)) {
                                    tr(zh, "重试提交", "Retry answer")
                                } else {
                                    tr(zh, "核对提交", "Check answer status")
                                },
                                mac::ButtonKind::Default,
                                writable && idle,
                                cx,
                            )
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.retry_question(&retry_id, cx)
                                }),
                            ),
                        )
                    },
                );
        body.key_context("ChatQuestion")
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "enter"
                    || !event.keystroke.modifiers.control
                    || event.is_held
                    || this.question_drafts.get(&approval_id).is_some_and(|draft| {
                        draft
                            .editors
                            .values()
                            .any(|editor| editor.composing(window, cx))
                    })
                {
                    return;
                }
                this.start_question(&approval_id, false, cx);
                window.prevent_default();
                cx.stop_propagation();
            }))
            .when_some(
                issue.or_else(|| {
                    (enabled && !complete).then_some(tr(
                        zh,
                        "请填写必填项并检查答案格式。",
                        "Complete the required fields and check the answer format.",
                    ))
                }),
                |body, issue| {
                    body.child(
                        secondary_text(div().min_w_0(), &typography)
                            .text_color(tokens.muted)
                            .child(issue.to_owned()),
                    )
                },
            )
            .child(actions)
            .into_any_element()
    }

    fn pending_question(&self, approval: &str) -> Option<&turns::Approval> {
        let draft = self.question_drafts.get(approval)?;
        self.turns
            .iter()
            .rev()
            .flat_map(|turn| &turn.approvals)
            .find(|request| {
                request.approval_id == approval
                    && request.status == "pending"
                    && request.turn_id == draft.turn_id
            })
    }

    fn start_question(&mut self, approval: &str, dismiss: bool, cx: &mut Context<Self>) {
        if self.busy.is_some() || !self.writable(cx) {
            return;
        }
        let Some(request) = self.pending_question(approval) else {
            return;
        };
        let (Some(card), Some(turn)) = (&request.question, request.turn_id.clone()) else {
            return;
        };
        let Some(draft) = self.question_drafts.get(approval) else {
            return;
        };
        if !matches!(draft.reply, Reply::Editing) {
            return;
        }
        let response = if dismiss && card.can_dismiss {
            crate::turns::questions::dismiss_response()
        } else if !dismiss {
            let Ok(response) = submit_response(card, &draft.values(card, cx)) else {
                return;
            };
            response
        } else {
            return;
        };
        self.send_question(
            turn,
            approval.to_owned(),
            PendingAnswer::new(response, operation_id()),
            cx,
        );
    }

    fn retry_question(&mut self, approval: &str, cx: &mut Context<Self>) {
        if self.busy.is_some() || !self.writable(cx) {
            return;
        }
        let Some(turn) = self
            .pending_question(approval)
            .and_then(|request| request.turn_id.clone())
        else {
            return;
        };
        let Some(draft) = self.question_drafts.get_mut(approval) else {
            return;
        };
        match std::mem::replace(&mut draft.reply, Reply::Editing) {
            Reply::Retry(answer) => self.send_question(turn, approval.to_owned(), answer, cx),
            Reply::CheckAgain(answer) => {
                self.check_question_receipt(turn, approval.to_owned(), answer, cx)
            }
            reply => draft.reply = reply,
        }
    }

    fn send_question(
        &mut self,
        turn: String,
        approval: String,
        mut answer: PendingAnswer,
        cx: &mut Context<Self>,
    ) {
        let Some(epoch) = self.epoch(cx) else {
            return;
        };
        let Some(draft) = self.question_drafts.get_mut(&approval) else {
            return;
        };
        draft.reply = Reply::Sending;
        self.busy = Some(approval.clone());
        let request = self.store.read(cx).request("chat.answer", json!({
            "sessionId": self.session_id, "turnId": turn, "approvalId": approval,
            "leaseEpoch": epoch, "operationId": answer.operation_id, "response": answer.response,
        }));
        self.question_changed(&approval, cx);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                if this.busy.as_deref() == Some(&approval) {
                    this.busy = None;
                }
                let Some(draft) = this
                    .question_drafts
                    .get_mut(&approval)
                    .filter(|draft| draft.turn_id.as_deref() == Some(turn.as_str()))
                else {
                    cx.notify();
                    return;
                };
                match result {
                    Ok(_) => {
                        draft.reply = Reply::Sent;
                        draft.editors.clear();
                        draft.values.clear();
                        draft.other.clear();
                    }
                    Err(error)
                        if !answer.uncertain
                            && matches!(
                                error.code.as_deref(),
                                Some("answer_invalid" | "answer_unsupported")
                            ) =>
                    {
                        this.question_changed(&approval, cx);
                        let draft = this
                            .question_drafts
                            .get_mut(&approval)
                            .expect("question state");
                        draft.reply = Reply::Editing;
                        draft.invalid = true;
                        return;
                    }
                    Err(_) => {
                        answer.mark_uncertain();
                        this.check_question_receipt(turn, approval.clone(), answer, cx);
                    }
                }
                this.question_changed(&approval, cx);
            });
        })
        .detach();
    }

    fn check_question_receipt(
        &mut self,
        turn: String,
        approval: String,
        answer: PendingAnswer,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.question_drafts.get_mut(&approval) else {
            return;
        };
        draft.reply = Reply::Checking(answer);
        let request = self
            .store
            .read(cx)
            .request("chat.snapshot", json!({"sessionId": self.session_id}));
        cx.spawn(async move |this, cx| {
            let result = request
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<ChatSnapshot>(value).ok());
            let _ = this.update(cx, |this, cx| {
                let Some(draft) = this
                    .question_drafts
                    .get_mut(&approval)
                    .filter(|draft| draft.turn_id.as_deref() == Some(turn.as_str()))
                else {
                    return;
                };
                let Reply::Checking(answer) = std::mem::replace(&mut draft.reply, Reply::Editing)
                else {
                    return;
                };
                let status = result.as_ref().and_then(|snapshot| {
                    snapshot
                        .items
                        .iter()
                        .rev()
                        .filter(|item| item.turn_id.as_deref() == Some(turn.as_str()))
                        .flat_map(|item| item.parts.iter().rev())
                        .find(|part| {
                            part.kind == "approval"
                                && part
                                    .data
                                    .as_ref()
                                    .and_then(|data| data["approvalId"].as_str())
                                    == Some(approval.as_str())
                        })
                        .map(|part| part.status.as_deref().unwrap_or("pending"))
                });
                draft.reply = checked_reply(answer, status);
                if matches!(draft.reply, Reply::Sent) {
                    draft.values.clear();
                    draft.editors.clear();
                    draft.other.clear();
                    this.load(cx);
                }
                this.question_changed(&approval, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{PendingAnswer, Reply, checked_reply};
    use serde_json::json;

    #[test]
    fn uncertain_question_checks_for_receipt_before_retrying_its_exact_response() {
        let response = json!({"action":"submit","values":{"token":["fixture-secret"]}});
        let mut answer = PendingAnswer::new(response.clone(), "original-operation".into());
        answer.mark_uncertain();
        let Reply::CheckAgain(answer) = checked_reply(answer, None) else {
            panic!("missing snapshot cannot authorize a retry");
        };
        let Reply::Retry(answer) = checked_reply(answer, Some("pending")) else {
            panic!("pending receipt check should allow a replay");
        };
        assert!(answer.uncertain);
        assert_eq!(answer.operation_id, "original-operation");
        assert_eq!(answer.response, response);
        assert!(matches!(
            checked_reply(answer, Some("answered")),
            Reply::Sent
        ));
    }
}

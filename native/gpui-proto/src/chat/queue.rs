use super::*;

#[derive(Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Item {
    id: String,
    text: String,
    state: String,
    error: Option<String>,
    revision: i64,
    images: Vec<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Queue {
    pub(super) items: Vec<Item>,
    pub(super) paused: bool,
    blocked: Option<String>,
    pause_reason: Option<String>,
}

#[derive(Default)]
pub(super) struct Controls {
    generation: u64,
    busy: Option<(String, String)>,
    edit: Option<(Item, Entity<TextareaState>)>,
    remove_error: Option<(String, String)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RemoveFailure {
    Retry,
    AlreadySending,
    AlreadyGone,
}

pub(super) fn remove_failure(code: Option<&str>, message: &str) -> RemoveFailure {
    let known = [code.unwrap_or(""), message].join(" ");
    if known.contains("queue_item_sending") {
        RemoveFailure::AlreadySending
    } else if known.contains("queue_item_not_found") {
        RemoveFailure::AlreadyGone
    } else {
        RemoveFailure::Retry
    }
}

impl Queue {
    fn status(&self, zh: bool, running: bool) -> Option<&'static str> {
        let labels = match self.blocked.as_deref().or(self.pause_reason.as_deref()) {
            Some("approval") => ("Waiting for your approval", "等待你批准"),
            Some("question") | Some("answer") | Some("userInput") | Some("elicitation") => ("Waiting for your answer", "等待你回答"),
            _ if self.paused => ("Queue paused", "队列已暂停"),
            Some("plan") => ("Waiting for your plan review", "等待你审阅计划"),
            Some("working") if !running => ("Agent is still working", "代理仍在运行"),
            Some("unavailable") => ("Sending is unavailable", "暂时无法发送"),
            _ => return None,
        };
        Some(if zh { labels.1 } else { labels.0 })
    }
}

impl ChatView {
    fn apply_queue(&mut self, state: Value, cx: &mut Context<Self>) {
        if let Ok(queue) = serde_json::from_value::<Queue>(state) {
            if self.queue_controls.edit.as_ref().is_some_and(|(item, _)| !queue.items.iter().any(|it| it.id == item.id)) {
                self.queue_controls.edit = None;
            }
            self.queue = queue;
            cx.notify();
        }
    }

    pub(super) fn read_queue(&mut self, cx: &mut Context<Self>) {
        // The receipt refreshes after a mutation. A concurrent change notification must
        // never remove the pending withdrawal row before its own receipt arrives.
        if self.queue_controls.busy.is_some() {
            return;
        }
        self.queue_controls.generation += 1;
        let ticket = self.queue_controls.generation;
        let request = self.store.read(cx).request("chat.queue.read", json!({"sessionId": self.session_id}));
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                if this.queue_controls.generation != ticket {
                    return;
                }
                match result {
                    Ok(state) => this.apply_queue(state, cx),
                    Err(e) => {
                        this.notice = Some(e.message);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn change_queue(&mut self, action: &'static str, id: String, mut params: Value, cx: &mut Context<Self>) {
        if !self.writable(cx) || self.queue_controls.busy.is_some() {
            return;
        }
        let Some(epoch) = self.epoch(cx) else { return };
        params["sessionId"] = json!(self.session_id);
        params["operationId"] = json!(operation_id());
        params["leaseEpoch"] = json!(epoch);
        if !id.is_empty() {
            params["itemId"] = json!(id);
        }
        self.queue_controls.generation += 1;
        self.queue_controls.busy = Some((action.into(), id.clone()));
        self.queue_controls.remove_error = None;
        let request = self.store.read(cx).request(&format!("chat.queue.{action}"), params);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_queue_receipt(action, id, result, cx);
                this.read_queue(cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Completes a queue action without optimistically removing its row. A failed
    /// withdrawal remains actionable, while the two race receipts explain where it went.
    fn finish_queue_receipt(
        &mut self,
        action: &str,
        id: String,
        result: Result<Value, threadterm_client::RequestError>,
        cx: &mut Context<Self>,
    ) {
        self.queue_controls.busy = None;
        match result {
            Ok(state) => {
                if action == "update" {
                    self.queue_controls.edit = None;
                }
                self.apply_queue(state, cx);
            }
            Err(e) => {
                if action == "remove" {
                    match remove_failure(e.code.as_deref(), &e.message) {
                        RemoveFailure::AlreadySending => {
                            self.notice = Some(
                                if self.zh {
                                    "这条消息已开始发送，无法撤回。"
                                } else {
                                    "This prompt has started sending and cannot be withdrawn."
                                }
                                .into(),
                            )
                        }
                        RemoveFailure::AlreadyGone => {
                            self.notice = Some(
                                if self.zh {
                                    "消息已离开队列，可能已开始发送。请查看会话记录。"
                                } else {
                                    "This prompt has left the queue and may have started. Check the transcript."
                                }
                                .into(),
                            )
                        }
                        RemoveFailure::Retry => self.queue_controls.remove_error = Some((id, e.message)),
                    }
                } else {
                    self.notice = Some(e.message);
                }
            }
        }
        cx.notify();
    }

    fn queue_button(
        &self,
        id: String,
        label: &str,
        enabled: bool,
        cx: &mut Context<Self>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let p = self.p;
        let primary = id == "queue-resume";
        let focus = self.control_focus(&id, cx);
        div()
            .id(SharedString::from(id.clone()))
            .accessibility_id(id)
            .track_focus(&focus)
            .focus_visible(move |s| s.border_2().border_color(p.primary))
            .role(Role::Button)
            .aria_label(label.to_owned())
            .h(px(22.))
            .flex_none()
            .px(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .border_1()
            .border_color(p.border)
            .bg(p.control)
            .text_size(px(12.))
            .text_color(p.text)
            .when(primary, |s| s.bg(p.primary).border_color(p.primary).text_color(p.on_accent))
            .when(!enabled, |s| s.opacity(0.45))
            .when(enabled, |s| {
                s.cursor_pointer()
                    .hover(move |s| s.bg(if primary { p.primary.opacity(0.9) } else { p.fill_hover }))
                    .active(move |s| s.bg(if primary { p.primary.opacity(0.8) } else { p.fill_selected }))
                    .on_click(cx.listener(move |s, _, w, cx| click(s, w, cx)))
            })
            .child(label.to_owned())
            .into_any_element()
    }

    pub(super) fn render_queue(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.queue.items.is_empty() {
            return None;
        }
        let (p, zh) = (self.p, self.zh);
        let say = |en, cn| if zh { cn } else { en };
        let enabled = self.writable(cx) && self.queue_controls.busy.is_none();
        let paused = self.queue.paused;
        let reason = if self.queue.blocked.as_deref() == Some("approval")
            && self
                .turns
                .iter()
                .any(|turn| turn.approvals.iter().any(|request| request.status == "pending" && matches!(request.interaction.as_str(), "question" | "userInput" | "elicitation")))
        {
            Some(if zh { "等待你回答" } else { "Waiting for your answer" })
        } else {
            self.queue.status(zh, self.active_turn(cx).is_some())
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_h(px(22.))
            .child(div().font_weight(FontWeight::BOLD).child(if zh {
                format!("队列中（{}）", self.queue.items.len())
            } else {
                format!("Queued ({})", self.queue.items.len())
            }))
            .when_some(reason, |s, reason| {
                s.child(div().text_size(px(12.)).text_color(p.muted).child(reason))
            })
            .when(paused, |header| {
                header.child(self.queue_button(
                    "queue-resume".into(),
                    say("Resume queue", "恢复队列"),
                    enabled && !self.stopped(cx),
                    cx,
                    move |s, _, cx| s.change_queue("resume", String::new(), json!({}), cx),
                ))
            });
        let mut rows = div().id("queue-items").mt(px(8.)).max_h(px(200.)).overflow_y_scroll().flex().flex_col().gap(px(4.));
        for (at, item) in self.queue.items.iter().enumerate() {
            let base = div().flex_none().border_t_1().border_color(p.border).pt(px(4.));
            if let Some((original, editor)) = self.queue_controls.edit.as_ref().filter(|(entry, _)| entry.id == item.id) {
                let (id, revision) = (original.id.clone(), original.revision);
                let save_editor = editor.clone();
                let save = self.queue_button(
                    format!("save-{id}"),
                    say("Save", "保存"),
                    enabled && !editor.read(cx).value().trim().is_empty(),
                    cx,
                    move |s, _, cx| {
                        let text = save_editor.read(cx).value().trim().to_owned();
                        s.change_queue("update", id.clone(), json!({"text":text,"expectedRevision":revision}), cx);
                    },
                );
                let cancel =
                    self.queue_button(format!("cancel-{}", item.id), say("Cancel", "取消"), enabled, cx, |s, _, cx| {
                        s.queue_controls.edit = None;
                        cx.notify()
                    });
                rows = rows.child(
                    base.flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(Textarea::new(editor))
                        .child(div().flex().gap(px(6.)).child(save).child(cancel)),
                );
                continue;
            }
            let removing = self.queue_controls.busy.as_ref().is_some_and(|(action, id)| action == "remove" && *id == item.id);
            let failed = self.queue_controls.remove_error.as_ref().filter(|(id, _)| id == &item.id);
            let can_change = enabled && item.state != "sending";
            let edit_item = item.clone();
            let mut actions = div().flex().flex_none().gap(px(6.)).items_center().child(self.queue_button(
                format!("edit-{}", item.id),
                say("Edit", "编辑"),
                can_change,
                cx,
                move |s, w, cx| {
                    let editor = cx.new(|cx| TextareaState::new(w, cx).auto_grow(3, 6));
                    editor.update(cx, |e, cx| {
                        e.set_value(edit_item.text.clone(), w, cx);
                        e.focus(w, cx)
                    });
                    s.queue_controls.edit = Some((edit_item.clone(), editor));
                    cx.notify();
                },
            ));
            let id = item.id.clone();
            let label = if removing {
                say("Withdrawing…", "撤回中")
            } else if failed.is_some() {
                say("Retry", "重试")
            } else {
                say("Withdraw", "撤回")
            };
            actions = actions.child(self.queue_button(format!("unqueue-{id}"), label, can_change, cx, move |s, _, cx| {
                s.change_queue("remove", id.clone(), json!({}), cx)
            }));
            if self.queue.items.len() > 1 {
                for (key, label, index) in [
                    ("up", say("Up", "上移"), at.checked_sub(1)),
                    ("down", say("Down", "下移"), (at + 1 < self.queue.items.len()).then_some(at + 1)),
                ] {
                    let id = item.id.clone();
                    actions = actions.child(self.queue_button(
                        format!("{key}-{id}"),
                        label,
                        can_change && index.is_some(),
                        cx,
                        move |s, _, cx| s.change_queue("move", id.clone(), json!({"toIndex":index}), cx),
                    ));
                }
            }
            if self.queue.blocked.is_none() {
                let id = item.id.clone();
                actions = actions.child(self.queue_button(
                    format!("dispatch-{id}"),
                    say("Send now", "立即发送"),
                    can_change,
                    cx,
                    move |s, _, cx| s.change_queue("send", id.clone(), json!({}), cx),
                ));
            }
            let mut summary = item.text.lines().next().unwrap_or_default().trim().to_string();
            if summary.is_empty() {
                summary = say("Images only", "仅图片").into();
            }
            if !item.images.is_empty() {
                summary.push_str(&if zh {
                    format!(" · {} 张图片", item.images.len())
                } else {
                    format!(" · {} image(s)", item.images.len())
                });
            }
            let status = failed.map(|(_, reason)| reason.as_str()).or_else(|| match item.state.as_str() {
                "sending" => Some(say("Sending…", "正在发送…")),
                "failed" => Some(item.error.as_deref().unwrap_or(say("Send failed", "发送失败"))),
                _ => None,
            });
            rows = rows.child(
                base.flex()
                    .items_end()
                    .gap(px(6.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(summary))
                            .when_some(status, |s, msg| {
                                s.child(div().text_size(px(11.)).text_color(p.danger).child(msg.to_owned()))
                            }),
                    )
                    .child(actions),
            );
        }
        Some(
            div()
                .id("chat-queue")
                .accessibility_id("chat-queue")
                .role(Role::Group)
                .w_full()
                .max_w(px(CHAT_COLUMN))
                .flex_none()
                .rounded(px(14.))
                .border_1()
                .border_color(p.border)
                .bg(p.bg)
                .px(px(12.))
                .py(px(8.))
                .mb(px(8.))
                .text_size(px(13.))
                .text_color(p.text)
                .child(header)
                .child(rows)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Queue;
    #[test]
    fn pending_approval_explains_a_paused_queue() {
        let queue: Queue=serde_json::from_value(serde_json::json!({"paused":true,"blocked":"approval","pauseReason":"user","items":[{"id":"a","revision":3,"text":"one"}]})).unwrap();
        assert_eq!(queue.status(true, false), Some("等待你批准"));
        assert_eq!(queue.items[0].revision, 3);
    }

    #[test]
    fn a_question_names_an_answer_and_manual_pause_uses_one_label() {
        let waiting: Queue = serde_json::from_value(serde_json::json!({"blocked":"question"})).unwrap();
        let paused: Queue = serde_json::from_value(serde_json::json!({"paused":true,"pauseReason":"user"})).unwrap();
        assert_eq!(waiting.status(true, false), Some("等待你回答"));
        assert_eq!(paused.status(true, false), Some("队列已暂停"));
    }
}

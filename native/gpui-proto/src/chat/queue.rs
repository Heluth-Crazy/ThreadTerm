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

/// What 立即发送 does while a turn runs (#87).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SendNow {
    /// Into the running turn as extra input; the turn goes on.
    Insert,
    /// A note the agent reads at its next check; the turn goes on.
    Note,
    /// The turn stops, then the message goes as the next one.
    StopAndSend,
}

impl SendNow {
    fn key(self) -> &'static str {
        match self {
            Self::Insert => "insert",
            Self::Note => "note",
            Self::StopAndSend => "stop-send",
        }
    }

    /// The button and the sentence saying what it does to the running turn.
    fn words(self, zh: bool) -> (&'static str, &'static str) {
        match (self, zh) {
            (Self::Insert, true) => ("立即插入", "作为补充交给正在进行的这一轮，不会停止它"),
            (Self::Insert, false) => ("Insert now", "Give it to the running turn as extra input; the turn goes on"),
            (Self::Note, true) => ("作为备注发送", "代理下次检查备注时读到，不会停止这一轮"),
            (Self::Note, false) => ("Send as note", "The agent reads it at its next check; the turn goes on"),
            (Self::StopAndSend, true) => ("停止并发送", "先停止正在进行的这一轮，再发送这条消息"),
            (Self::StopAndSend, false) => ("Stop and send", "Stop the running turn, then send this message"),
        }
    }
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
                        this.notice = Some(super::raw_notice(e.message));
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
                    self.notice = Some(super::raw_notice(e.message));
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
        // Standard §2: a row's one way forward (send now, save) is the soft secondary; edit, withdraw and the moves
        // beside it are ghost, so five equal fills no longer line up in one row.
        let lead = ["dispatch-", "send-now-", "save-"].iter().any(|prefix| id.starts_with(prefix));
        let kind = if lead { mac::ButtonKind::Default } else { mac::ButtonKind::Ghost };
        mac::button(SharedString::from(id.clone()), label.to_owned(), self.p.into(), kind)
            .track_focus(&self.control_focus(&id, cx))
            .accessibility_id(id)
            .disabled(!enabled)
            .on_click(cx.listener(move |s, _, w, cx| click(s, w, cx)))
            .into_any_element()
    }

    /// How a queued message can go now while a turn runs (#87), as the provider allows: into the turn (native steer,
    /// `chat.steer` with the queue item), as a note it reads at its next check, or after stopping the turn.
    fn send_now_action(&self) -> SendNow {
        match self.ui.steer.as_str() {
            "native" => SendNow::Insert,
            "note" => SendNow::Note,
            _ => SendNow::StopAndSend,
        }
    }

    /// Sends one queued message during the live turn. The row stays until the runtime has taken it; a failure keeps
    /// it with the reason under it.
    fn send_queued_now(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable(cx) || self.queue_controls.busy.is_some() {
            return;
        }
        let Some(epoch) = self.epoch(cx) else { return };
        let Some(item) = self.queue.items.iter().find(|item| item.id == id).cloned() else { return };
        let Some(turn_id) = self.active_turn(cx).and_then(|turn| turn.turn_id.clone()) else {
            // The turn ended meanwhile: an ordinary send.
            return self.change_queue("send", id, json!({}), cx);
        };
        let zh = self.zh;
        let action = self.send_now_action();
        if action == SendNow::Note && (item.text.chars().count() > 4000 || !item.images.is_empty()) {
            self.queue_controls.remove_error = Some((id, if zh {
                "备注只能是 4,000 字以内的文字，不能带图片。".into()
            } else {
                "A note is text of at most 4,000 characters, without images.".into()
            }));
            cx.notify();
            return;
        }
        self.queue_controls.generation += 1;
        self.queue_controls.busy = Some((action.key().into(), id.clone()));
        self.queue_controls.remove_error = None;
        let store = self.store.clone();
        let session = self.session_id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = match action {
                SendNow::Insert => store.read_with(cx, |store, _| store.request("chat.steer", json!({
                    "sessionId": session, "turnId": turn_id, "text": item.text, "queueItemId": item.id,
                    "operationId": operation_id(), "leaseEpoch": epoch,
                }))).await,
                SendNow::Note => match store.read_with(cx, |store, _| store.request("chat.feedback.add", json!({
                    "sessionId": session, "turnId": turn_id, "text": item.text, "operationId": operation_id(), "leaseEpoch": epoch,
                }))).await {
                    Ok(_) => store.read_with(cx, |store, _| store.request("chat.queue.remove", json!({
                        "sessionId": session, "itemId": item.id, "operationId": operation_id(), "leaseEpoch": epoch,
                    }))).await,
                    Err(error) => Err(error),
                },
                SendNow::StopAndSend => match store.read_with(cx, |store, _| store.request("chat.cancel", json!({"sessionId": session, "turnId": turn_id, "leaseEpoch": epoch}))).await {
                    Ok(_) => {
                        // Wait for the turn to end (15 s at most), then send this message first.
                        let mut ended = false;
                        for _ in 0..75 {
                            ended = this.update(cx, |this, cx| this.active_turn(cx).is_none()).unwrap_or(true);
                            if ended {
                                break;
                            }
                            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                        }
                        if ended {
                            store.read_with(cx, |store, _| store.request("chat.queue.send", json!({
                                "sessionId": session, "itemId": item.id, "operationId": operation_id(), "leaseEpoch": epoch,
                            }))).await
                        } else {
                            Err(threadterm_client::RequestError {
                                code: Some("turn_still_running".into()),
                                message: if zh { "这一轮没有停下，消息仍在队列中。".into() } else { "The turn did not stop; the message is still queued.".into() },
                            })
                        }
                    }
                    Err(error) => Err(error),
                },
            };
            let _ = this.update(cx, |this, cx| {
                this.queue_controls.busy = None;
                if let Err(error) = outcome {
                    let message = if error.code.as_deref() == Some("turn_changed") || error.message.contains("turn_changed") {
                        if zh { "这一轮在插入前已经结束，消息仍在队列中。".into() } else { "The turn ended before the message was inserted; it is still queued.".into() }
                    } else {
                        error.message
                    };
                    this.queue_controls.remove_error = Some((item.id.clone(), message));
                }
                this.read_queue(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_queue(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.queue.items.is_empty() {
            return None;
        }
        let (p, zh) = (self.p, self.zh);
        let typography = mac::Typography::current(cx);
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
            .child(div().flex_none().font_weight(FontWeight::BOLD).child(if zh {
                format!("队列中（{}）", self.queue.items.len())
            } else {
                format!("Queued ({})", self.queue.items.len())
            }))
            .when_some(reason, |s, reason| {
                s.child(secondary_text(div(), &typography).text_color(p.muted).child(reason))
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
                        .child(composer_text(Textarea::new(editor), &typography))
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
            } else if self.active_turn(cx).is_some() {
                // #87: during the turn the message can still go now; the button says how, its tip what it does.
                let action = self.send_now_action();
                let (label, tip) = action.words(zh);
                let busy_here = self.queue_controls.busy.as_ref().is_some_and(|(_, busy)| *busy == item.id);
                let id = item.id.clone();
                actions = actions.child(
                    div()
                        .id(SharedString::from(format!("send-now-tip-{id}")))
                        .tooltip(move |w, cx| crate::tooltip(tip, w, cx))
                        .child(self.queue_button(
                            format!("send-now-{id}"),
                            if busy_here { say("Sending…", "正在发送…") } else { label },
                            can_change,
                            cx,
                            move |s, w, cx| s.send_queued_now(id.clone(), w, cx),
                        )),
                );
            }
            let summary = item.text.lines().next().unwrap_or_default().trim();
            let reason = failed.map(|(_, reason)| reason.as_str()).or(item.error.as_deref().filter(|_| item.state == "failed"));
            let status = match item.state.as_str() {
                "sending" => Some(say("Sending…", "正在发送…")),
                "failed" if reason.is_none() => Some(say("Send failed", "发送失败")),
                _ => None,
            };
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
                            .when(!summary.is_empty(), |row| {
                                // A queued message stays one line, cut with an ellipsis, as before the font settings.
                                row.child(body_text(div().min_w_0().truncate(), &typography).child(summary.to_owned()))
                            })
                            .when(summary.is_empty(), |row| row.child(say("Images only", "仅图片")))
                            .when(!item.images.is_empty(), |row| row.child(
                                div().text_size(px(11.)).line_height(px(16.)).text_color(p.muted).child(if zh {
                                    format!("{} 张图片", item.images.len())
                                } else {
                                    format!("{} image(s)", item.images.len())
                                }),
                            ))
                            .when_some(status, |s, msg| {
                                s.child(div().text_size(px(11.)).text_color(p.danger).child(msg.to_owned()))
                            })
                            .when_some(reason, |row, reason| {
                                row.child(secondary_text(div().min_w_0(), &typography)
                                    .text_color(p.danger).child(reason.to_owned()))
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
                .line_height(px(19.))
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

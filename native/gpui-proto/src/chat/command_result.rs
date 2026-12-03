//! Read-only slash commands during a turn (#82). `/status` and its kind (the agent lists them in
//! `inputCapabilities.readOnlyCommands`) go to `chat.command` at once instead of the queue: the runtime answers them
//! from the agent's own state, records nothing and leaves the running turn alone. The answer shows above the
//! composer until it is dismissed or replaced.

use super::*;

pub(super) struct CommandResult {
    command: String,
    text: String,
    status: Option<Value>,
}

impl CommandResult {
    fn from_reply(reply: &Value, zh: bool) -> Self {
        let text = zh
            .then(|| reply.pointer("/localizedText/zh-CN").and_then(Value::as_str))
            .flatten()
            .or_else(|| reply.get("text").and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned();
        Self {
            command: reply.get("command").and_then(Value::as_str).unwrap_or_default().to_owned(),
            text,
            status: reply.get("status").filter(|status| status.is_object()).cloned(),
        }
    }
}

/// `/name` with no arguments, when the agent answers `name` outside a turn.
pub(super) fn read_only_name<'a>(raw: &'a str, read_only: &[String]) -> Option<&'a str> {
    let name = raw.strip_prefix('/').filter(|rest| !rest.is_empty() && !rest.contains(char::is_whitespace))?;
    read_only.iter().any(|command| command.eq_ignore_ascii_case(name)).then_some(name)
}

impl ChatView {
    /// During a live turn, a read-only command goes to `chat.command` and its answer shows at once. Anything else,
    /// and any refusal (an older runtime, an agent that cannot answer now), takes the usual path: the queue.
    pub(super) fn try_read_only_command(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if std::mem::take(&mut self.read_only_fallback)
            || self.active_turn(cx).is_none()
            || !self.attachments.is_empty()
            || !self.file_contexts.is_empty()
            || !self.mention_context.is_empty()
            || read_only_name(raw, &self.ui.read_only).is_none()
        {
            return false;
        }
        self.busy = Some("command".into());
        self.notice = None;
        let request = self.store.read(cx).request("chat.command", json!({"sessionId": self.session_id, "text": raw}));
        cx.spawn_in(window, async move |this, cx| {
            let outcome = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match outcome {
                    Ok(reply) => {
                        this.command_result = Some(CommandResult::from_reply(&reply, this.zh));
                        this.composer.update(cx, |composer, cx| composer.set_value("", window, cx));
                        // The / menu's "已填入，提交后执行" is done with: the command ran.
                        this.status_message = None;
                        this.menu_dismissed = None;
                        this.save_draft(cx);
                    }
                    Err(_) => {
                        this.read_only_fallback = true;
                        this.send(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        true
    }

    pub(super) fn render_command_result(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let result = self.command_result.as_ref()?;
        let (p, zh) = (self.p, self.zh);
        let typography = mac::Typography::current(cx);
        let body = match &result.status {
            Some(status) => self.render_status_card(status, &typography),
            None => secondary_text(div(), &typography).text_color(p.text).child(result.text.clone()).into_any_element(),
        };
        let close = if zh { "关闭结果" } else { "Close the result" };
        Some(
            mac::group(p.into())
                .id("command-result")
                .accessibility_id("command-result")
                .role(Role::Group)
                .aria_label(format!("/{}", result.command))
                .w_full()
                .max_w(px(CHAT_COLUMN))
                .mb(px(8.))
                .px(px(12.))
                .py(px(8.))
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(format!("/{}", result.command)))
                        .child(
                            div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(p.muted).child(if zh {
                                "没有发给模型，当前回合照常进行"
                            } else {
                                "Not sent to the model; the turn goes on"
                            }),
                        )
                        .child(
                            mac::icon_button("command-result-close", close, p.into(), icon("x", 12., p.muted))
                                .accessibility_id("command-result-close")
                                .size(px(22.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.command_result = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(div().id("command-result-body").max_h(px(260.)).overflow_y_scroll().child(body))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{CommandResult, read_only_name};
    use serde_json::json;

    #[test]
    fn only_bare_listed_commands_are_answered_now() {
        let listed = vec!["status".to_owned(), "help".to_owned()];
        assert_eq!(read_only_name("/status", &listed), Some("status"));
        assert_eq!(read_only_name("/STATUS", &listed), Some("STATUS"));
        for text in ["/status now", "/compact", "status", "/", "/help me"] {
            assert_eq!(read_only_name(text, &listed), None, "{text}");
        }
        assert_eq!(read_only_name("/status", &[]), None, "an agent that lists none");
    }

    #[test]
    fn the_answer_reads_in_the_interface_language() {
        let reply = json!({"command":"help","text":"Chat commands","localizedText":{"en":"Chat commands","zh-CN":"聊天命令"}});
        assert_eq!(CommandResult::from_reply(&reply, true).text, "聊天命令");
        assert_eq!(CommandResult::from_reply(&reply, false).text, "Chat commands");
        let status = json!({"command":"status","text":"Model: x","status":{"kind":"status"}});
        assert!(CommandResult::from_reply(&status, true).status.is_some());
    }
}

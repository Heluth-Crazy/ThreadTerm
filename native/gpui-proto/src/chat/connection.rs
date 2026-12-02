use super::*;

const DETAILS: &str = "\0connection";
const RECOVERY_DETAILS: &str = "\0recovery-details";
const RECOVERY_TECHNICAL: &str = "\0recovery-technical";

fn recovery_details_open(choosing: Option<&str>) -> bool {
    matches!(choosing, Some(RECOVERY_DETAILS | RECOVERY_TECHNICAL))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoveryKind {
    SignIn,
    Continue,
    Reconnect,
    RetrySend,
    ReloadHistory,
}

fn recovery_kind(connection: &str, error: &Value, stopped: bool) -> RecoveryKind {
    let detail = format!("{} {}", error["code"].as_str().unwrap_or_default(), error["message"].as_str().unwrap_or_default()).to_lowercase();
    if detail.contains("unauthenticated") || detail.contains("sign in") || detail.contains("login") {
        RecoveryKind::SignIn
    } else if stopped || connection == "released" {
        RecoveryKind::Continue
    } else {
        RecoveryKind::Reconnect
    }
}

impl ChatView {
    pub(super) fn apply_connection(&mut self, state: Value) {
        self.connection = state["phase"].as_str().unwrap_or_default().to_owned();
        if state["error"]["message"].as_str().is_some_and(|m| self.notice.as_deref() == Some(m)) {
            self.notice = None;
        }
        // A successful sign-in/reconnect clears the old auth diagnosis while
        // retaining the exact failed send for a now-valid retry.
        if self.connection == "ready" {
            if let Some(pending) = &mut self.failed_send {
                if matches!(recovery_kind("failed", &serde_json::json!({"message": pending.error}), false), RecoveryKind::SignIn) {
                    pending.error.clear();
                }
            }
        }
        self.connection_details = state;
    }

    fn reconnect(&mut self, cx: &mut Context<Self>) {
        if !self.writable(cx) || self.connecting {
            return;
        }
        self.choosing = None;
        self.resume = true;
        self.connection = "disconnected".into();
        self.maybe_connect(cx);
        cx.notify();
    }

    /// A single, compact recovery surface directly above the composer. Raw runtime
    /// errors remain available on demand, rather than turning the whole chat red.
    pub(super) fn recovery_bar(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let typography = mac::Typography::current(cx);
        let stopped = self.stopped(cx);
        let session = self.store.read(cx).session(&self.session_id).cloned()?;
        let released = session.released;
        let history_error = match &self.phase {
            Phase::Failed(message) => Some(message.clone()),
            _ => None,
        };
        if self.failed_send.is_none()
            && history_error.is_none()
            && !matches!(self.connection.as_str(), "failed" | "unavailable")
            && !stopped
            && !released
        {
            return None;
        }
        let p = self.p;
        let zh = self.zh;
        let err = &self.connection_details["error"];
        let kind = if let Some(pending) = &self.failed_send {
            // An authentication failure is fixed by sign-in, never by replaying
            // the same request against an unauthenticated provider.
            let failed_error = serde_json::json!({"message": pending.error});
            match recovery_kind("failed", &failed_error, false) {
                RecoveryKind::SignIn => RecoveryKind::SignIn,
                _ => RecoveryKind::RetrySend,
            }
        } else if history_error.is_some() {
            RecoveryKind::ReloadHistory
        } else {
            recovery_kind(&self.connection, err, stopped || released)
        };
        let provider = self
            .store
            .read(cx)
            .providers
            .iter()
            .find(|candidate| candidate.id == session.provider)
            .map(|candidate| candidate.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| session.provider.clone());
        let (message, action) = match kind {
            RecoveryKind::SignIn => (
                if zh { format!("{provider} 需要重新登录") } else { format!("{provider} needs to sign in again") },
                if zh { format!("登录 {provider}") } else { format!("Sign in to {provider}") },
            ),
            RecoveryKind::Continue => (
                if zh { "会话已停止，可以继续".into() } else { "The session is stopped and can continue".into() },
                if zh { "继续".into() } else { "Continue".into() },
            ),
            RecoveryKind::Reconnect => (
                if zh { "会话未能载入".into() } else { "The session could not load".into() },
                if zh { "重新连接".into() } else { "Reconnect".into() },
            ),
            RecoveryKind::RetrySend => (
                if zh { "消息未能发出".into() } else { "The message could not be sent".into() },
                if zh { "重试这条".into() } else { "Retry this message".into() },
            ),
            RecoveryKind::ReloadHistory => (
                if zh { "会话未能载入".into() } else { "The session could not load".into() },
                if zh { "重新载入".into() } else { "Reload".into() },
            ),
        };
        let raw_error = self.failed_send.as_ref().map(|pending| pending.error.clone()).filter(|error| !error.is_empty())
            .or(history_error)
            .or_else(|| err["message"].as_str().map(|message| match err["code"].as_str() {
                Some(code) => format!("{code}: {message}"),
                None => message.to_owned(),
            }))
            .unwrap_or_else(|| if released { if zh { "会话已释放".into() } else { "Session resources were released".into() } } else { String::new() });
        let thread_id = self.connection_details["nativeId"].as_str().or(session.native_id.as_deref()).unwrap_or_default();
        let raw_details = if thread_id.is_empty() { raw_error } else { format!("{raw_error}\nthread: {thread_id}") };
        let details_open = recovery_details_open(self.choosing.as_deref());
        let technical_open = self.choosing.as_deref() == Some(RECOVERY_TECHNICAL);
        let action_focus = self.control_focus("recovery-action", cx);
        let details_focus = self.control_focus("recovery-details", cx);
        let trigger_bounds = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        Some(
            div()
                .relative()
                .w_full()
                .max_w(px(CHAT_COLUMN))
                .mx(px(12.))
                .mb(px(8.))
                .px(px(14.))
                // Status, not chat text: one 40 px line at interface size whatever the chat size.
                .h(px(40.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .bg(p.warning.opacity(if p.dark { 0.18 } else { 0.12 }))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(p.text)
                .child(icon("circle-alert", 15., p.warning))
                .child(div().flex_1().min_w_0().truncate().child(message.clone()))
                .when(matches!(kind, RecoveryKind::ReloadHistory | RecoveryKind::SignIn) || self.writable(cx) && self.busy.is_none(), |s| {
                    s.child(
                        mac::button("recovery-action", action, p.into(), mac::ButtonKind::Primary)
                            .track_focus(&action_focus)
                            .accessibility_id("recovery-action")
                            .on_click(cx.listener(move |s, _, window, cx| match kind {
                                // Sign-in is surfaced here even when the provider requires an
                                // external flow. Shell binds the provider's existing flow.
                                RecoveryKind::SignIn => {
                                    if let Some(open_sign_in) = s.on_sign_in.clone() {
                                        open_sign_in(window, cx);
                                    } else {
                                        s.notice = Some(if s.zh { "请在智能体设置中完成登录后重新连接。" } else { "Finish signing in from agent settings, then reconnect." }.into());
                                        s.choosing = Some(RECOVERY_DETAILS.into());
                                        cx.notify();
                                    }
                                }
                                RecoveryKind::Continue => s.reconnect(cx),
                                RecoveryKind::Reconnect => s.reconnect(cx),
                                RecoveryKind::RetrySend => s.retry_failed_send(window, cx),
                                RecoveryKind::ReloadHistory => s.load(cx),
                            })),
                    )
                })
                .child(
                    div().on_children_prepainted({
                        let bounds = trigger_bounds.clone();
                        move |children, _, _| {
                            if let Some(trigger) = children.first() { bounds.set(*trigger); }
                        }
                    }).child(mac::button("recovery-details", if details_open { if zh { "收起" } else { "Hide" } } else if zh { "详情" } else { "Details" },
                        p.into(), mac::ButtonKind::Ghost)
                        .track_focus(&details_focus)
                        .accessibility_id("recovery-details")
                        .accessibility_label(if zh { "错误详情" } else { "Error details" })
                        .aria_expanded(details_open)
                        .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" && recovery_details_open(s.choosing.as_deref()) {
                                s.choosing = None;
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(|s, _, window, cx| {
                            s.choosing = (!recovery_details_open(s.choosing.as_deref())).then(|| RECOVERY_DETAILS.into());
                            s.control_focus("recovery-details", cx).focus(window, cx);
                            cx.notify();
                        }))),
                )
                .when(details_open, |s| {
                    let viewport = window.viewport_size();
                    let technical_focus = self.control_focus("recovery-technical", cx);
                    let technical_label = if zh { "技术细节" } else { "Technical details" };
                    let panel = mac::popover(p.into())
                        .id("recovery-popover").role(Role::Dialog)
                        .accessibility_id("recovery-popover")
                        .aria_label(if zh { "错误详情" } else { "Error details" })
                        .w((viewport.width - px(16.)).clamp(px(1.), px(360.)))
                        .p(px(10.))
                        .text_size(px(11.5))
                        .text_color(p.muted)
                        .on_key_down(cx.listener({
                            let details_focus = details_focus.clone();
                            let technical_focus = technical_focus.clone();
                            move |this, event: &KeyDownEvent, window, cx| {
                                if event.keystroke.key == "escape" {
                                    if this.choosing.as_deref() == Some(RECOVERY_TECHNICAL) {
                                        this.choosing = Some(RECOVERY_DETAILS.into());
                                        window.focus(&technical_focus, cx);
                                    } else {
                                        this.choosing = None;
                                        window.focus(&details_focus, cx);
                                    }
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }
                        }))
                        .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if !trigger_bounds.get().contains(&event.position) {
                                this.choosing = None;
                                cx.notify();
                            }
                        }))
                        .child(div().text_size(px(12.5)).text_color(p.text).child(message))
                        .when(!raw_details.is_empty(), |panel| panel.child(
                            mac::button("recovery-technical", if technical_open { if zh { "收起技术细节" } else { "Hide technical details" } } else { technical_label }, p.into(), mac::ButtonKind::Ghost)
                                .accessibility_id("recovery-technical")
                                .accessibility_label(technical_label)
                                .aria_expanded(technical_open)
                                .track_focus(&technical_focus)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.choosing = Some(if technical_open { RECOVERY_DETAILS } else { RECOVERY_TECHNICAL }.into());
                                    window.focus(&technical_focus, cx);
                                    cx.notify();
                                })),
                        ))
                        .when(technical_open, |panel| panel
                            .child(code_text(div().id("recovery-error-text").min_h_0()
                                .max_h((viewport.height * 0.36).min(px(260.))).overflow_y_scroll(), &typography)
                                .child(raw_details.clone()))
                            .child(mac::button("copy-recovery-error", if zh { "复制错误" } else { "Copy error" }, p.into(), mac::ButtonKind::Default)
                                .accessibility_id("copy-recovery-error").mt(px(6.))
                                .track_focus(&self.control_focus("copy-recovery-error", cx))
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(raw_details.clone())))))
                        .when(kind == RecoveryKind::RetrySend, |details| {
                            details.child(mac::button("edit-failed-send", if zh { "编辑这条消息" } else { "Edit this message" }, p.into(), mac::ButtonKind::Ghost)
                                .accessibility_id("edit-failed-send").mt(px(6.))
                                .track_focus(&self.control_focus("edit-failed-send", cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.restore_failed_send(window, cx);
                                    this.choosing = None;
                                    this.composer.read(cx).focus_handle(cx).focus(window, cx);
                                })))
                        });
                    s.child(deferred(div().absolute().right_0().top_0().child(
                        anchored().anchor(Anchor::BottomRight).offset(point(px(0.), px(-4.)))
                            .snap_to_window_with_margin(px(8.)).child(panel)
                    )))
                })
                .into_any_element(),
        )
    }

    pub(super) fn connection_chip(&self, cx: &mut Context<Self>) -> AnyElement {
        let (zh, p) = (self.zh, self.p);
        let (en, cn, color) = match self.connection.as_str() {
            "ready" => ("Connected", "已连接", p.running),
            "failed" => ("Error", "出错", p.danger),
            "connecting" => ("Connecting", "连接中", p.warning),
            "unavailable" => ("Unavailable", "不可用", p.faint),
            _ => ("Disconnected", "已断开", p.faint),
        };
        let label = if zh { cn } else { en };
        let open = self.choosing.as_deref() == Some(DETAILS);
        let tip = format!("{} · {label}", if zh { "连接" } else { "Connection" });
        let focus = self.control_focus("connection-chip", cx);
        let trigger_bounds = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let trigger = mac::round_icon_button("connection-chip", tip, p.into(),
            div().size(px(8.)).rounded_full().bg(color), mac::RoundButtonKind::Ghost, mac::BUTTON_HEIGHT)
            .accessibility_id("connection-chip")
            .track_focus(&focus)
            .aria_expanded(open)
            .when(open, |s| s.bg(p.fill_selected))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && s.choosing.as_deref() == Some(DETAILS) {
                    s.choosing = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|s, _, window, cx| {
                s.choosing = if s.choosing.as_deref() == Some(DETAILS) { None } else { Some(DETAILS.into()) };
                s.control_focus("connection-chip", cx).focus(window, cx);
                cx.notify()
            }));
        div()
            .relative()
            .flex_none()
            .on_children_prepainted({
                let bounds = trigger_bounds.clone();
                move |children, _, _| {
                    if let Some(trigger) = children.first() { bounds.set(*trigger); }
                }
            })
            .child(trigger)
            .when(open, |d| {
                let mut card = mac::popover(p.into())
                    .id("connection-details")
                    .accessibility_id("connection-details")
                    .role(Role::Dialog)
                    .aria_label(if zh { "连接详情" } else { "Connection details" })
                    .p(px(12.)).w(px(300.)).gap(px(7.))
                    .text_size(px(12.))
                    .text_color(p.text)
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            s.choosing = None;
                            window.focus(&focus, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_mouse_down_out(cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                        if !trigger_bounds.get().contains(&event.position) {
                            s.choosing = None;
                            cx.notify();
                        }
                    }))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(if zh { "连接" } else { "Connection" }));
                let session = self.store.read(cx).session(&self.session_id);
                let mut rows = vec![(if zh { "状态" } else { "State" }, label.to_string(), false)];
                if let Some(s) = session {
                    if let Some(cwd) = &s.worktree_path {
                        rows.push((
                            if zh { "工作目录" } else { "Working directory" },
                            cwd.trim_start_matches(r"\\?\").to_owned(),
                            true,
                        ));
                    }
                    if let Some(id) = self.connection_details["nativeId"].as_str().or(s.native_id.as_deref()) {
                        rows.push((if zh { "智能体会话" } else { "Agent session" }, id.to_owned(), true));
                    }
                    let provider = self.store.read(cx).providers.iter().find(|c| c.id == s.provider);
                    let name = provider
                        .map(|c| format!("{} {}", c.name, c.version.as_deref().unwrap_or_default()).trim().to_owned())
                        .unwrap_or_else(|| crate::tiles::usage_provider_name(&s.provider).to_owned());
                    rows.push((if zh { "智能体" } else { "Agent" }, name, false));
                }
                for (key, value, copy) in rows {
                    card = card.child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .items_center()
                            .child(div().flex_none().text_color(p.muted).child(key))
                            .child(div().flex_1().min_w_0().truncate().child(value.clone()))
                            .when(copy, |s| {
                                s.child(
                                    mac::button(SharedString::from(format!("copy-{key}")), if zh { "复制" } else { "Copy" }, p.into(), mac::ButtonKind::Ghost)
                                        .accessibility_label(if zh { format!("复制{key}") } else { format!("Copy {key}") })
                                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(value.clone()))),
                                )
                            }),
                    );
                }
                let can = self.writable(cx) && self.active_turn(cx).is_none() && !self.connecting && self.busy.is_none();
                card = card
                    .child(
                        mac::button("reconnect", if zh { "重新连接" } else { "Reconnect" }, p.into(), mac::ButtonKind::Default)
                            .disabled(!can)
                            .on_click(cx.listener(|s, _, _, cx| s.reconnect(cx))),
                    )
                    .child(div().text_size(px(11.)).text_color(p.muted).child(if zh {
                        "重新连接会中断当前回合。请先停止。"
                    } else {
                        "Reconnecting interrupts the current turn. Stop it first."
                    }));
                d.child(deferred(div().absolute().right_0().top_0().child(
                    anchored().anchor(Anchor::BottomRight).offset(point(px(0.), px(-4.)))
                        .snap_to_window_with_margin(px(8.)).child(card)
                )))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{RECOVERY_DETAILS, RECOVERY_TECHNICAL, RecoveryKind, recovery_details_open, recovery_kind};
    use serde_json::Value;
    #[test]
    fn recovery_action_follows_the_actual_cause() {
        assert_eq!(recovery_kind("failed", &serde_json::json!({"message":"unauthenticated"}), false), RecoveryKind::SignIn);
        assert_eq!(recovery_kind("failed", &serde_json::json!({"message":"thread not loaded"}), false), RecoveryKind::Reconnect);
        assert_eq!(recovery_kind("ready", &Value::Null, true), RecoveryKind::Continue);
    }

    #[test]
    fn technical_details_are_nested_in_recovery_details_only() {
        assert!(recovery_details_open(Some(RECOVERY_DETAILS)));
        assert!(recovery_details_open(Some(RECOVERY_TECHNICAL)));
        assert!(!recovery_details_open(Some(super::DETAILS)));
        assert!(!recovery_details_open(None));
    }
}

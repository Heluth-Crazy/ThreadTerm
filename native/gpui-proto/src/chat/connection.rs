use super::*;

const DETAILS: &str = "\0connection";
const CONNECTION_TECHNICAL: &str = "\0connection-technical";
const RECOVERY_DETAILS: &str = "\0recovery-details";
const RECOVERY_TECHNICAL: &str = "\0recovery-technical";

fn recovery_details_open(choosing: Option<&str>) -> bool {
    matches!(choosing, Some(RECOVERY_DETAILS | RECOVERY_TECHNICAL))
}

fn connection_details_open(choosing: Option<&str>) -> bool {
    matches!(choosing, Some(DETAILS | CONNECTION_TECHNICAL))
}

fn connection_diagnostics(cwd: Option<&str>, native_id: Option<&str>, zh: bool) -> String {
    let cwd = cwd.map(|path| path.trim_start_matches(r"\\?\"));
    let labels = if zh {
        ["工作目录", "智能体会话"]
    } else {
        ["Working directory", "Agent session"]
    };
    labels.into_iter().zip([cwd, native_id])
        .filter_map(|(label, value)| {
            value.filter(|value| !value.is_empty()).map(|value| format!("{label}: {value}"))
        })
        .collect::<Vec<_>>()
        .join("\n")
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
        if state["error"]["message"].as_str().is_some_and(|m| {
            self.notice.as_deref().map(|notice| notice.strip_prefix(super::RAW_NOTICE).unwrap_or(notice)) == Some(m)
        }) {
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
                if zh { "会话已中断，可以继续".into() } else { "The session is stopped and can continue".into() },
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
                            div().mt(px(6.)).child(mac::technical_details(
                                "recovery-technical",
                                raw_details.clone(),
                                technical_open,
                                zh,
                                p.into(),
                                Some(&technical_focus),
                                cx,
                                cx.listener({
                                    let technical_focus = technical_focus.clone();
                                    move |this, _, window, cx| {
                                    this.choosing = Some(if technical_open { RECOVERY_DETAILS } else { RECOVERY_TECHNICAL }.into());
                                    window.focus(&technical_focus, cx);
                                    cx.notify();
                                }}),
                            )),
                        ))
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

    fn escape_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = if self.choosing.as_deref() == Some(CONNECTION_TECHNICAL) {
            self.choosing = Some(DETAILS.into());
            "connection-technical-toggle"
        } else {
            self.choosing = None;
            "connection-chip"
        };
        self.control_focus(focus, cx).focus(window, cx);
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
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
        let open = connection_details_open(self.choosing.as_deref());
        let technical_open = self.choosing.as_deref() == Some(CONNECTION_TECHNICAL);
        let tip = format!("{} · {label}", if zh { "连接" } else { "Connection" });
        let focus = self.control_focus("connection-chip", cx);
        let trigger_bounds = Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let trigger = mac::round_icon_button("connection-chip", tip, p.into(),
            div().size(px(8.)).rounded_full().bg(color), mac::RoundButtonKind::Ghost, mac::BUTTON_HEIGHT)
            .accessibility_id("connection-chip")
            .track_focus(&focus)
            .aria_expanded(open)
            .when(open, |s| s.bg(p.fill_selected))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && connection_details_open(s.choosing.as_deref()) {
                    s.escape_connection(window, cx);
                }
            }))
            .on_click(cx.listener(|s, _, window, cx| {
                s.choosing = (!connection_details_open(s.choosing.as_deref())).then(|| DETAILS.into());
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
                let store = self.store.read(cx);
                let session = store.session(&self.session_id);
                let cwd = session.and_then(|session| session.worktree_path.as_deref());
                let native_id = self.connection_details["nativeId"].as_str()
                    .filter(|id| !id.is_empty())
                    .or_else(|| session.and_then(|session| session.native_id.as_deref()));
                let diagnostics = connection_diagnostics(cwd, native_id, zh);
                let row = |key| div().flex().gap(px(6.)).items_center()
                    .child(div().flex_none().text_color(p.muted).child(key));
                let mut card = mac::popover(p.into())
                    .id("connection-details")
                    .accessibility_id("connection-details")
                    .role(Role::Dialog)
                    .aria_label(if zh { "连接详情" } else { "Connection details" })
                    .p(px(12.)).w(px(300.)).gap(px(7.))
                    .text_size(px(12.))
                    .text_color(p.text)
                    .capture_key_down(cx.listener(|s, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            s.escape_connection(window, cx);
                        }
                    }))
                    .on_mouse_down_out(cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                        if !trigger_bounds.get().contains(&event.position) {
                            s.choosing = None;
                            cx.notify();
                        }
                    }))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(if zh { "连接" } else { "Connection" }))
                    .child(row(if zh { "状态" } else { "State" }).child(label));
                if let Some(session) = session {
                    let provider = &session.provider;
                    let name = store.providers.iter().find(|entry| entry.id == *provider)
                        .map_or_else(|| crate::tiles::usage_provider_name(provider), |entry| entry.name.as_str());
                    card = card.child(
                        row(if zh { "智能体" } else { "Agent" })
                            .child(div().flex_none().child(crate::tile(provider, 16., &p)))
                            .child(div().flex_1().min_w_0().truncate().child(name.to_owned())),
                    );
                }
                if !diagnostics.is_empty() {
                    let technical_focus = self.control_focus("connection-technical-toggle", cx);
                    card = card.child(mac::technical_details(
                        "connection-technical",
                        diagnostics,
                        technical_open,
                        zh,
                        p.into(),
                        Some(&technical_focus),
                        cx,
                        cx.listener({
                            let technical_focus = technical_focus.clone();
                            move |s, _, window, cx| {
                                s.choosing = Some(if technical_open { DETAILS } else { CONNECTION_TECHNICAL }.into());
                                technical_focus.focus(window, cx);
                                cx.notify();
                            }
                        }),
                    ));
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
    use super::{
        CONNECTION_TECHNICAL, DETAILS, RECOVERY_DETAILS, RECOVERY_TECHNICAL, RecoveryKind,
        connection_details_open, connection_diagnostics, recovery_details_open, recovery_kind,
    };

    #[test]
    fn connection_details_collect_diagnostics_in_one_localized_entry() {
        assert_eq!(
            connection_diagnostics(Some(r"\\?\D:\project"), Some("sample-id"), true),
            "工作目录: D:\\project\n智能体会话: sample-id"
        );
        assert_eq!(connection_diagnostics(None, Some("sample-id"), false), "Agent session: sample-id");
        assert!(connection_diagnostics(None, Some(""), true).is_empty());
    }

    #[test]
    fn connection_keeps_the_popover_open_for_its_technical_fold() {
        assert!(connection_details_open(Some(DETAILS)));
        assert!(connection_details_open(Some(CONNECTION_TECHNICAL)));
        assert!(!connection_details_open(Some(RECOVERY_TECHNICAL)));
        assert!(!connection_details_open(None));
    }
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

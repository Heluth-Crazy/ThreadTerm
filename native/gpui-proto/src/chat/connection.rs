use super::*;

const DETAILS: &str = "\0connection";

impl ChatView {
    pub(super) fn apply_connection(&mut self, state: Value) {
        self.connection = state["phase"].as_str().unwrap_or_default().to_owned();
        if state["error"]["message"].as_str().is_some_and(|m| self.notice.as_deref() == Some(m)) {
            self.notice = None;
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

    pub(super) fn connection_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.connection != "failed" {
            return None;
        }
        let p = self.p;
        let session = self.store.read(cx).session(&self.session_id)?;
        let zh = self.zh;
        let err = &self.connection_details["error"];
        let message =
            err["message"].as_str().unwrap_or(if zh { "无法连接智能体" } else { "Could not connect to the agent" }).to_owned();
        Some(
            div()
                .mx(px(16.))
                .mb(px(8.))
                .px(px(12.))
                .py(px(8.))
                .min_h(px(44.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(p.border)
                .bg(p.raised)
                .text_size(px(12.))
                .text_color(p.danger)
                .child(crate::tiles::tile(&session.provider, 18., &p))
                .child(div().min_w_0().child(message))
                .when(err["retryable"].as_bool() != Some(false) && self.writable(cx), |s| {
                    s.child(
                        div()
                            .id("retry-connection")
                            .role(Role::Button)
                            .accessibility_id("retry-connection")
                            .px(px(11.))
                            .text_size(px(12.5))
                            .h(px(26.))
                            .flex_none()
                            .rounded(px(6.))
                            .bg(p.control)
                            .text_color(p.text)
                            .flex()
                            .items_center()
                            .border_1()
                            .border_color(p.border)
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .on_click(cx.listener(|s, _, _, cx| s.reconnect(cx)))
                            .child(if zh { "重试连接" } else { "Retry connection" }),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn connection_chip(&self, cx: &mut Context<Self>) -> AnyElement {
        let (zh, p) = (self.zh, self.p);
        let (en, cn, color) = match self.connection.as_str() {
            "ready" => ("Connected", "已连接", p.running),
            "failed" => ("Error", "错误", p.danger),
            "connecting" => ("Connecting", "连接中", p.warning),
            "unavailable" => ("Unavailable", "不可用", p.faint),
            _ => ("Disconnected", "已断开", p.faint),
        };
        let label = if zh { cn } else { en };
        let open = self.choosing.as_deref() == Some(DETAILS);
        let tip = format!("{} · {label}", if zh { "连接" } else { "Connection" });
        let trigger = div()
            .id("connection-chip")
            .accessibility_id("connection-chip")
            .role(Role::Button)
            .aria_label(tip.clone())
            .tooltip(move |w, cx| crate::tooltip(tip.clone(), w, cx))
            .size(px(26.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(open, |s| s.bg(p.fill_selected))
            .cursor_pointer()
            .hover(move |s| s.bg(p.fill_hover))
            .on_click(cx.listener(|s, _, _, cx| {
                s.choosing = if s.choosing.as_deref() == Some(DETAILS) { None } else { Some(DETAILS.into()) };
                cx.notify()
            }))
            .child(div().size(px(8.)).rounded_full().bg(color));
        div()
            .relative()
            .flex_none()
            .child(trigger)
            .when(open, |d| {
                let mut card = div()
                    .id("connection-details")
                    .occlude()
                    .role(Role::Dialog)
                    .p(px(12.))
                    .w(px(300.))
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.control)
                    .rounded(px(12.))
                    .shadow_md()
                    .text_size(px(12.))
                    .text_color(p.text)
                    .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                        s.choosing = None;
                        cx.notify()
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
                        rows.push((if zh { "Provider 会话" } else { "Provider session" }, id.to_owned(), true));
                    }
                    let provider = self.store.read(cx).providers.iter().find(|c| c.id == s.provider);
                    let name = provider
                        .map(|c| format!("{} {}", c.name, c.version.as_deref().unwrap_or_default()).trim().to_owned())
                        .unwrap_or_else(|| s.provider.clone());
                    rows.push(("Provider", name, false));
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
                                    div()
                                        .id(SharedString::from(format!("copy-{key}")))
                                        .cursor_pointer()
                                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(value.clone())))
                                        .child(if zh { "复制" } else { "Copy" }),
                                )
                            }),
                    );
                }
                let can = self.writable(cx) && self.active_turn(cx).is_none() && !self.connecting && self.busy.is_none();
                card = card
                    .child(
                        div()
                            .id("reconnect")
                            .role(Role::Button)
                            .rounded(px(6.))
                            .px(px(8.))
                            .py(px(3.))
                            .bg(p.soft)
                            .when(!can, |s| s.opacity(0.45))
                            .when(can, |s| s.cursor_pointer().on_click(cx.listener(|s, _, _, cx| s.reconnect(cx))))
                            .child(if zh { "重新连接" } else { "Reconnect" }),
                    )
                    .child(div().text_size(px(11.)).text_color(p.muted).child(if zh {
                        "重新连接会中断当前回合。请先停止。"
                    } else {
                        "Reconnecting interrupts the current turn. Stop it first."
                    }));
                d.child(deferred(div().absolute().bottom(px(32.)).right_0().child(card)))
            })
            .into_any_element()
    }
}

use super::{Access, Browser, Intent, State};
use gpui_kit::{base::Button, prelude::FluentBuilder as _, *};
use threadterm_mac as mac;

fn tr(zh: bool, chinese: &'static str, english: &'static str) -> &'static str {
    if zh { chinese } else { english }
}

impl Browser {
    pub(crate) fn render_agent_slot(
        &self,
        _page: Option<super::PageKey>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = self.p.into();
        let zh = self.zh;
        let access = self.agent.grant.active().map(|(intent, _)| intent.access);
        let label = match access {
            None => tr(zh, "智能体：关闭", "Agent: Off"),
            Some(Access::Read) => tr(zh, "智能体：只读", "Agent: Read"),
            Some(Access::Control) => tr(zh, "智能体：控制", "Agent: Control"),
        };
        let compact = self.agent.width < 560.;
        let (icon, text) = match (compact, access) {
            (true, None) => ("bot-off", None),
            (true, Some(Access::Read)) => ("bot", Some(tr(zh, "只读", "Read"))),
            (true, Some(Access::Control)) => ("bot", Some(tr(zh, "控制", "Control"))),
            (false, _) => ("bot", Some(label)),
        };
        mac::style_button(
            Button::new("browser-agent"),
            tokens,
            if access.is_some() {
                mac::ButtonKind::Default
            } else {
                mac::ButtonKind::Ghost
            },
        )
        .accessibility_id("browser-agent")
        .accessibility_label(label)
        .aria_expanded(self.agent.overlays_page())
        .track_focus(&self.agent.anchor)
        .flex_none()
        .relative()
        .text_size(px(12.))
        .line_height(px(17.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(crate::icon(icon, 15., self.p.text))
                .children(text),
        )
        .child(super::super::track_pointer_bounds(self.agent.anchor_bounds.clone()))
        .on_hover(cx.listener(move |browser, hovered: &bool, _, cx| {
            browser.hover_tool(label, *hovered, cx);
        }))
        .on_click(cx.listener(|browser, _, window, cx| {
            browser.clear_tooltip(cx);
            if browser.agent.overlays_page() {
                browser.close_agent_overlay(window, cx);
            } else {
                browser.take_keyboard();
                browser.agent.error = None;
                browser.agent.menu_open = true;
                browser.agent.menu_first.focus(window, cx);
                cx.notify();
            }
        }))
        .into_any_element()
    }

    pub(in crate::browser) fn render_agent_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tokens = self.p.into();
        let zh = self.zh;
        let body = match &self.agent.grant.state {
            State::Confirming(intent) => self.agent_confirmation(intent, false, cx),
            State::Attaching(intent) => self.agent_confirmation(intent, true, cx),
            _ if self.agent.menu_open => {
                let access = self.agent.grant.active().map(|(intent, _)| intent.access);
                let off = tr(zh, "关闭", "Off");
                let read = tr(zh, "只读", "Read");
                let control = tr(zh, "控制", "Control");
                mac::menu(tokens)
                    .id("browser-agent-menu")
                    .accessibility_id("browser-agent-menu")
                    .role(Role::Menu)
                    .aria_label(tr(zh, "智能体页面权限", "Agent page access"))
                    .w(px(172.))
                    .max_w_full()
                    .child(
                        mac::menu_item("browser-agent-off", off, tokens, access.is_none(), false)
                            .track_focus(&self.agent.menu_first)
                            .child(off)
                            .on_click(cx.listener(|browser, _, window, cx| {
                                browser.agent_off(cx);
                                browser.agent.anchor.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        mac::menu_item(
                            "browser-agent-read",
                            read,
                            tokens,
                            access == Some(Access::Read),
                            false,
                        )
                        .child(read)
                        .on_click(cx.listener(|browser, _, window, cx| {
                            browser.choose_agent_access(Access::Read, window, cx)
                        })),
                    )
                    .child(
                        mac::menu_item(
                            "browser-agent-control",
                            control,
                            tokens,
                            access == Some(Access::Control),
                            false,
                        )
                        .child(control)
                        .on_click(cx.listener(|browser, _, window, cx| {
                            browser.choose_agent_access(Access::Control, window, cx)
                        })),
                    )
                    .into_any_element()
            }
            _ => {
                let reason = self.agent.error?;
                let message = match reason {
                    "page" => tr(
                        zh,
                        "请先打开 HTTP 或 HTTPS 网页",
                        "Open an HTTP or HTTPS page first",
                    ),
                    "session" => tr(zh, "会话控制权已失效", "Session control is unavailable"),
                    "registration" => {
                        tr(zh, "无法授权此网页", "Could not grant access to this page")
                    }
                    _ => tr(zh, "连接已断开", "Browser connection lost"),
                };
                return Some(
                    div()
                        .id("browser-agent-error")
                        .accessibility_id("browser-agent-error")
                        .role(Role::Label)
                        .aria_label(message)
                        .flex_none()
                        .px(px(12.))
                        .py(px(6.))
                        .text_size(px(12.))
                        .text_color(self.p.muted)
                        .child(message)
                        .into_any_element(),
                );
            }
        };
        Some(
            div()
                .id("browser-agent-layer")
                .track_focus(&self.agent.layer_focus)
                .flex_none()
                .flex()
                .relative()
                .justify_end()
                .p(px(8.))
                .on_mouse_down_out(cx.listener(|browser, event: &MouseDownEvent, window, cx| {
                    if !browser.agent.contains_pointer(event.position)
                        && !browser.design_chrome_contains(event.position)
                    {
                        browser.close_agent_overlay(window, cx);
                    }
                }))
                .child(body)
                .child(super::super::track_pointer_bounds(self.agent.layer_bounds.clone()))
                .into_any_element(),
        )
    }

    fn agent_confirmation(
        &self,
        intent: &Intent,
        attaching: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = self.p.into();
        let zh = self.zh;
        let title = if attaching {
            tr(zh, "正在授权…", "Granting access…")
        } else {
            match intent.access {
                Access::Read => tr(
                    zh,
                    "允许此会话读取此页？",
                    "Allow this session to read this page?",
                ),
                Access::Control => tr(
                    zh,
                    "允许此会话点击、输入和导航？",
                    "Allow this session to click, type and navigate?",
                ),
            }
        };
        let name = self
            .agent
            .store
            .as_ref()
            .and_then(|store| store.read(cx).session(&intent.page.source_session_id))
            .map(|session| session.title.trim())
            .filter(|name| !name.is_empty())
            .unwrap_or(&intent.page.source_session_id)
            .to_owned();
        let site = url::Url::parse(&intent.origin)
            .ok()
            .and_then(|url| {
                Some(format!(
                    "{}://{}:{}",
                    url.scheme(),
                    url.host_str()?,
                    url.port_or_known_default()?
                ))
            })
            .unwrap_or_else(|| intent.origin.clone());
        let id = if attaching {
            "browser-agent-granting"
        } else {
            "browser-agent-confirm"
        };
        mac::group(tokens)
            .id(id)
            .accessibility_id(id)
            .role(Role::Dialog)
            .aria_label(title)
            .w_full()
            .when(self.agent.width >= 376., |card| card.max_w(px(360.)))
            .child(
                mac::group_row()
                    .flex_col()
                    .items_start()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(div().text_size(px(12.)).line_height(px(17.)).child(name))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(self.p.muted)
                            .child(site),
                    ),
            )
            .child(mac::inset_separator(tokens))
            .child(
                mac::group_row()
                    .justify_end()
                    .child(
                        mac::button(
                            "browser-agent-cancel",
                            tr(zh, "取消", "Cancel"),
                            tokens,
                            mac::ButtonKind::Default,
                        )
                        .track_focus(&self.agent.cancel)
                        .on_click(cx.listener(|browser, _, window, cx| {
                            browser.close_agent_overlay(window, cx)
                        })),
                    )
                    .when(!attaching, |row| {
                        row.child(
                            mac::button(
                                "browser-agent-allow",
                                tr(zh, "允许", "Allow"),
                                tokens,
                                mac::ButtonKind::Primary,
                            )
                            .on_click(cx.listener(
                                |browser, _, window, cx| browser.confirm_agent_access(window, cx),
                            )),
                        )
                    }),
            )
            .into_any_element()
    }

    pub(super) fn agent_error(
        &mut self,
        reason: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agent.error = Some(reason);
        self.agent.anchor.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_agent_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.agent.overlays_page() {
            return;
        }
        if self.agent.pending_intent() {
            self.agent_off(cx);
        }
        self.agent.menu_open = false;
        self.agent.anchor.focus(window, cx);
        cx.notify();
    }

    pub(in crate::browser) fn agent_escape(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.agent.overlays_page() {
            return false;
        }
        self.close_agent_overlay(window, cx);
        true
    }

    pub(in crate::browser) fn agent_child_focus(&mut self, cx: &mut Context<Self>) {
        if self.agent.overlays_page() && !self.design.open && self.page_has_focus() {
            if self.agent.pending_intent() {
                self.agent_off(cx);
            }
            self.agent.menu_open = false;
            cx.notify();
        }
    }
}

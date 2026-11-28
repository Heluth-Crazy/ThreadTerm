//! The pages beside the sessions: 设置 (settings), 待处理 (inbox) and 所有终端 (all terminals).
//!
//! Settings write through `settings.update` (the runtime keeps them; the snapshot that follows confirms them). The
//! switches and their defaults follow `notificationPreferences.ts` and `taskIslandModel.ts::islandPreferences`.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::palette::Palette;
use crate::shell::Shell;
use crate::store::{Store, StoreEvent, actionable};
use crate::{icon, tile};

pub(crate) fn section(title: &str, p: Palette) -> Div {
    div().flex_none().mt(px(26.)).mb(px(8.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(p.faint).child(SharedString::from(title.to_owned()))
}

pub(crate) fn row(p: Palette) -> Div {
    div().flex_none().min_h(px(48.)).px(px(14.)).py(px(8.)).flex().items_center().gap(px(12.)).border_b_1().border_color(p.border)
}

pub(crate) fn card(p: Palette) -> Div {
    div().flex_none().rounded(px(12.)).border_1().border_color(p.border).bg(p.raised).overflow_hidden().flex().flex_col()
}

pub(crate) fn labels(title: &str, detail: Option<&str>, p: Palette) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(div().text_size(px(13.)).text_color(p.text).child(SharedString::from(title.to_owned())))
        .when_some(detail.map(str::to_owned), |this, detail| this.child(div().text_size(px(11.5)).text_color(p.muted).child(SharedString::from(detail))))
}

pub(crate) fn switch(id: impl Into<ElementId>, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex_none()
        .w(px(38.))
        .h(px(22.))
        .rounded_full()
        .p(px(2.))
        .cursor_pointer()
        .bg(if on { p.running } else { p.fill_selected })
        .flex()
        .when(on, |this| this.justify_end())
        .child(div().size(px(18.)).rounded_full().bg(hsla(0., 0., 1., 1.)).shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., 0.25),
            offset: point(px(0.), px(1.)),
            blur_radius: px(2.),
            spread_radius: px(0.),
            inset: false,
        }]))
}

/// A segmented control: `(value, label)` options, the current value, and what to patch when one is picked.
fn segments(id: &str, options: &[(&str, &str)], current: &str, p: Palette, on_pick: impl Fn(String, &mut App) + 'static) -> Div {
    let on_pick = std::rc::Rc::new(on_pick);
    div().flex_none().flex().p(px(2.)).rounded(px(8.)).bg(p.fill_hover).children(options.iter().map(|(value, label)| {
        let selected = *value == current;
        let pick = on_pick.clone();
        let value = (*value).to_owned();
        div()
            .id(SharedString::from(format!("{id}-{value}"))).accessibility_id(format!("{id}-{value}")).role(Role::Button).aria_label((*label).to_owned())
            .px(px(10.))
            .h(px(24.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .text_size(px(12.))
            .cursor_pointer()
            .when(selected, |this| this.bg(p.control).text_color(p.text).font_weight(FontWeight::SEMIBOLD))
            .when(!selected, |this| this.text_color(p.muted))
            .on_click(move |_, _, cx| pick(value.clone(), cx))
            .child(SharedString::from((*label).to_owned()))
    }))
}

pub struct SettingsPage {
    shell: WeakEntity<Shell>,
    store: Entity<Store>,
    pub p: Palette,
    show_shortcut: Entity<InputState>,
    float_shortcut: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsPage {
    pub fn new(store: Entity<Store>, shell: WeakEntity<Shell>, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shortcuts = store.read(cx).settings.shortcuts.clone().unwrap_or_default();
        let value = |key: &str, default: &str| shortcuts.get(key).and_then(Value::as_str).unwrap_or(default).to_owned();
        let (show, float) = (value("showMainWindow", "CommandOrControl+Shift+Space"), value("floatLastSession", "CommandOrControl+Shift+O"));
        let show_shortcut = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(show, window, cx);
            state
        });
        let float_shortcut = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(float, window, cx);
            state
        });
        let subscriptions = vec![
            cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Changed) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&show_shortcut, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.save_shortcuts(cx);
                }
            }),
            cx.subscribe_in(&float_shortcut, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.save_shortcuts(cx);
                }
            }),
        ];
        Self { shell, store, p, show_shortcut, float_shortcut, _subscriptions: subscriptions }
    }

    fn save_shortcuts(&mut self, cx: &mut Context<Self>) {
        let show = self.show_shortcut.read(cx).value().trim().to_owned();
        let float = self.float_shortcut.read(cx).value().trim().to_owned();
        let current = self.store.read(cx).settings.shortcuts.clone().unwrap_or_default();
        let mut next = current.as_object().cloned().unwrap_or_default();
        next.insert("showMainWindow".into(), json!(show));
        next.insert("floatLastSession".into(), json!(float));
        if Value::Object(next.clone()) != current {
            self.store.update(cx, |store, cx| store.update_settings(json!({"shortcuts": next}), cx));
        }
    }

    fn set_notification(store: &Entity<Store>, key: &str, value: Value, cx: &mut App) {
        let mut next = store.read(cx).settings.notifications.clone().and_then(|v| v.as_object().cloned()).unwrap_or_default();
        next.insert(key.to_owned(), value);
        store.update(cx, |store, cx| store.update_settings(json!({"notifications": next}), cx));
    }
}

impl SettingsPage {
    /// 智能体 (`AgentsSettings.tsx`, the reading part): each agent, whether it is installed and signed in, its version;
    /// 检查 asks the runtime to detect them again (`provider.refresh`). Installing and signing in run in a terminal
    /// in the desktop app; here the command can be copied.
    fn render_agents(&self, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let say = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let providers = self.store.read(cx).providers.clone();
        let store = self.store.clone();
        card(p)
            .child(
                row(p)
                    .child(labels(
                        say("Agent CLIs", "智能体命令行"),
                        Some(&format!("{} {}", providers.iter().filter(|a| a.installed).count(), say("installed", "个已安装"))),
                        p,
                    ))
                    .child(
                        div()
                            .id("agents-check")
                            .px(px(12.))
                            .h(px(26.))
                            .rounded(px(7.))
                            .bg(p.soft)
                            .flex()
                            .items_center()
                            .text_size(px(12.))
                            .text_color(p.text)
                            .cursor_pointer()
                            .on_click(move |_, _, cx| {
                                store.update(cx, |store, cx| store.write("provider.refresh", json!({}), cx));
                            })
                            .child(say("Check", "检查")),
                    ),
            )
            .children(providers.into_iter().enumerate().map(|(at, agent)| {
                let (state, color): (&str, Hsla) = match (agent.installed, agent.auth.as_deref()) {
                    (false, _) => (say("Not installed", "未安装"), p.muted),
                    (true, Some("authenticated")) => (say("Signed in", "已登录"), p.running),
                    (true, Some("unauthenticated")) => (say("Not signed in", "未登录"), rgb(0xff9f0a).into()),
                    (true, _) => (say("Sign-in status unknown", "登录状态未知"), p.muted),
                };
                let detail = [agent.version.clone(), agent.reason.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                let command = if agent.installed { agent.sign_in.clone() } else { agent.install.clone() }
                    .and_then(|c| c.get("display").and_then(Value::as_str).map(str::to_owned));
                row(p)
                    .child(tile(&agent.id, 22., &p))
                    .child(labels(&agent.name, (!detail.is_empty()).then_some(detail.as_str()), p))
                    .child(div().px(px(8.)).h(px(20.)).rounded_full().bg(color.opacity(0.14)).flex().items_center().text_size(px(11.)).text_color(color).child(state))
                    .when_some(command, |this, command| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("copy-agent-{at}")))
                                .size(px(26.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.fill_hover))
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(command.clone())))
                                .child(icon("copy", 13., p.muted)),
                        )
                    })
            }))
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let settings = self.store.read(cx).settings.clone();
        let zh = settings.language.as_deref() != Some("en");
        let say = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let notifications = settings.notifications.clone().unwrap_or_default();
        let flag = |key: &str, default: bool| notifications.get(key).and_then(Value::as_bool).unwrap_or(default);
        let store = self.store.clone();
        let toggle = move |key: &'static str, on: bool| {
            let store = store.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| SettingsPage::set_notification(&store, key, json!(!on), cx)
        };
        let theme = settings.theme.clone().unwrap_or_else(|| "system".into());
        let language = settings.language.clone().unwrap_or_else(|| "zh-CN".into());
        let (s1, s2, s3) = (self.store.clone(), self.store.clone(), self.store.clone());
        let (s4, s5) = (self.store.clone(), self.store.clone());
        let lightweight = settings.lightweight_mode;
        div()
            .id("settings-page")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(640.))
                    .py(px(28.))
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).text_color(p.text).child(say("Settings", "设置")))
                    .when(!self.store.read(cx).is_peer() && self.store.read(cx).endpoint().is_some(), |page| {
                        let shell = self.shell.clone();
                        page.child(card(p).mt(px(16.)).child(row(p).id("settings-computers").cursor_pointer().on_click(move |_, window, cx| {
                            let _ = shell.update(cx, |shell, cx| shell.show_page(crate::shell::Page::Computers, window, cx));
                        }).child(icon("monitor", 16., p.primary)).child(labels(say("Computers", "电脑"), None, p)).child(icon("chevron-right", 14., p.faint))))
                    })
                    .child(section(say("Appearance", "外观"), p))
                    .child(
                        card(p)
                            .child(row(p).child(labels(say("Theme", "主题"), None, p)).child(segments(
                                "theme",
                                &[("light", say("Light", "浅色")), ("dark", say("Dark", "深色")), ("system", say("System", "跟随系统"))],
                                &theme,
                                p,
                                move |value, cx| s1.update(cx, |store, cx| store.update_settings(json!({"theme": value}), cx)),
                            )))
                            .child(row(p).border_b_0().child(labels(say("Language", "语言"), None, p)).child(segments(
                                "language",
                                &[("zh-CN", "中文"), ("en", "English")],
                                &language,
                                p,
                                move |value, cx| s2.update(cx, |store, cx| store.update_settings(json!({"language": value}), cx)),
                            ))),
                    )
                    .child(section(say("Notifications", "通知"), p))
                    .child(
                        card(p)
                            .child(
                                row(p)
                                    .child(labels(say("Allow system notifications", "允许系统通知"), Some(say("Only while ThreadTerm is not in front", "只在 ThreadTerm 不在前台时弹出")), p))
                                    .child(switch("native", flag("native", false), p).on_click(toggle("native", flag("native", false)))),
                            )
                            .child(row(p).child(labels(say("Needs you", "需要你处理时"), None, p)).child(switch("attention", flag("attention", true), p).on_click(toggle("attention", flag("attention", true)))))
                            .child(row(p).child(labels(say("Finished", "完成时"), None, p)).child(switch("completed", flag("completed", true), p).on_click(toggle("completed", flag("completed", true)))))
                            .child(row(p).border_b_0().child(labels(say("Sound", "声音"), None, p)).child(switch("sound", flag("sound", false), p).on_click(toggle("sound", flag("sound", false))))),
                    )
                    .child(section(say("Task island", "任务岛"), p))
                    .child(
                        card(p)
                            .child(
                                row(p)
                                    .child(labels(say("Task island", "任务岛"), Some(say("Shows running and waiting tasks at the top of the screen while ThreadTerm is in the background", "ThreadTerm 在后台时，在屏幕顶部显示运行中和需要你处理的任务")), p))
                                    .child(switch("island", flag("island", true), p).on_click(toggle("island", flag("island", true)))),
                            )
                            .child(row(p).child(labels(say("When something needs you", "需要你处理时"), None, p)).child(segments(
                                "island-alert",
                                &[("true", say("Expand", "展开提醒")), ("false", say("Color only", "只变颜色"))],
                                if flag("islandAlert", true) { "true" } else { "false" },
                                p,
                                move |value, cx| SettingsPage::set_notification(&s3, "islandAlert", json!(value == "true"), cx),
                            )))
                            .child(row(p).border_b_0().child(labels(say("System notifications", "系统通知"), Some(say("While the island is on", "任务岛开着时")), p)).child(segments(
                                "island-toasts",
                                &[("false", say("Don't show", "不再弹出")), ("true", say("Show as usual", "照常弹出"))],
                                if flag("islandToasts", false) { "true" } else { "false" },
                                p,
                                move |value, cx| SettingsPage::set_notification(&s4, "islandToasts", json!(value == "true"), cx),
                            ))),
                    )
                    .child(section(say("Shortcuts", "快捷键"), p))
                    .child(
                        card(p)
                            .child(
                                row(p)
                                    .child(labels(say("Show ThreadTerm", "显示 ThreadTerm"), Some(say("Global; Enter to save", "全局可用，回车保存")), p))
                                    .child(div().w(px(240.)).child(Input::new(&self.show_shortcut))),
                            )
                            .child(
                                row(p)
                                    .border_b_0()
                                    .child(labels(say("Bring back the last session", "回到最近的会话"), None, p))
                                    .child(div().w(px(240.)).child(Input::new(&self.float_shortcut))),
                            ),
                    )
                    .child(section(say("Agents", "智能体"), p))
                    .child(self.render_agents(zh, cx))
                    .child(section(say("Performance", "性能"), p))
                    .child(
                        card(p).child(
                            row(p)
                                .border_b_0()
                                .child(labels(say("Lightweight mode", "轻量模式"), Some(say("No task island; fewer background windows", "不显示任务岛，少开后台窗口")), p))
                                .child(switch("lightweight", lightweight, p).on_click(move |_, _, cx| {
                                    s5.update(cx, |store, cx| store.update_settings(json!({"lightweightMode": !lightweight}), cx))
                                })),
                        ),
                    ),
            )
    }
}

/// 待处理: what needs the user, newest first; a click opens the session and marks the entry read.
pub struct InboxPage {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    show_all: bool,
    _subscription: Subscription,
}

impl InboxPage {
    pub fn new(store: Entity<Store>, shell: WeakEntity<Shell>, p: Palette, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::Changed) {
                cx.notify();
            }
        });
        Self { store, shell, p, show_all: false, _subscription: subscription }
    }
}

/// `inboxVisibility.ts::inboxEventGroup` words.
pub(crate) fn inbox_label(kind: &str, zh: bool) -> (&'static str, Hsla) {
    let orange: Hsla = rgb(0xff9f0a).into();
    let red: Hsla = rgb(0xff453a).into();
    let green: Hsla = rgb(0x30d158).into();
    let gray: Hsla = rgb(0x8e8e93).into();
    match kind {
        "approval" | "waiting" | "attention" | "quiet" => (if zh { "等你处理" } else { "Needs you" }, orange),
        "error" | "failed" => (if zh { "出错了" } else { "Failed" }, red),
        "reply" | "completed" => (if zh { "已完成" } else { "Done" }, green),
        "interrupted" | "stalled" => (if zh { "已中断" } else { "Interrupted" }, gray),
        _ => (if zh { "通知" } else { "Notice" }, gray),
    }
}

impl Render for InboxPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let store = self.store.read(cx);
        let zh = store.zh();
        let mut items: Vec<_> = store.inbox_items.iter().filter(|item| self.show_all || actionable(item)).cloned().collect();
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let sessions: Vec<_> = items.iter().map(|item| store.session(&item.session_id).cloned()).collect();
        let unread: Vec<String> = store.inbox_items.iter().filter(|item| actionable(item)).map(|item| item.id.clone()).collect();
        let show_all = self.show_all;
        let store_for_all = self.store.clone();
        div()
            .id("inbox-page")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(720.))
                    .py(px(28.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .mb(px(12.))
                            .child(div().flex_1().text_size(px(20.)).font_weight(FontWeight::BOLD).text_color(p.text).child(if zh { "待处理" } else { "Inbox" }))
                            .child(segments(
                                "inbox-filter",
                                &[("open", if zh { "需要处理" } else { "Open" }), ("all", if zh { "全部" } else { "All" })],
                                if show_all { "all" } else { "open" },
                                p,
                                {
                                    let page = cx.weak_entity();
                                    move |value, cx| {
                                        let _ = page.update(cx, |page, cx| {
                                            page.show_all = value == "all";
                                            cx.notify();
                                        });
                                    }
                                },
                            ))
                            .when(!unread.is_empty(), |this| {
                                this.child(
                                    div()
                                        .id("read-all")
                                        .px(px(10.))
                                        .h(px(26.))
                                        .rounded(px(7.))
                                        .bg(p.soft)
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.))
                                        .text_color(p.text)
                                        .cursor_pointer()
                                        .on_click(move |_, _, cx| {
                                            let ids = unread.clone();
                                            store_for_all.update(cx, |store, cx| store.read_inbox(ids, cx));
                                        })
                                        .child(if zh { "全部标为已读" } else { "Mark all read" }),
                                )
                            }),
                    )
                    .when(items.is_empty(), |this| {
                        this.child(div().pt(px(80.)).flex().justify_center().text_color(p.muted).child(if zh { "没有需要你处理的事" } else { "Nothing needs you" }))
                    })
                    .children(items.into_iter().zip(sessions).map(|(item, session)| {
                        let (label, color) = inbox_label(&item.kind, zh);
                        let (id, session_id) = (item.id.clone(), item.session_id.clone());
                        let group_id=session.as_ref().and_then(|s|s.group.as_ref()).map(|g|g.id.clone());
                        let (store, shell) = (self.store.clone(), self.shell.clone());
                        let title = if item.title.is_empty() { session.as_ref().map(|s| s.title.clone()).unwrap_or_default() } else { item.title.clone() };
                        let provider = session.as_ref().map(|s| s.provider.clone()).unwrap_or_default();
                        div()
                            .id(SharedString::from(format!("inbox-{}", item.id))).accessibility_id(format!("inbox-{}", item.id)).role(Role::Button).aria_label(title.clone())
                            .flex_none()
                            .h(px(52.))
                            .px(px(14.))
                            .rounded(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .bg(p.raised)
                            .border_1()
                            .border_color(p.border)
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .on_click(move |_, window, cx| {
                                store.update(cx, |store, cx| store.read_inbox(vec![id.clone()], cx));
                                let _ = shell.update(cx, |shell, cx| if let Some(g)=&group_id {shell.open_group(g,window,cx)}else{shell.open_session(session_id.clone(), window, cx)});
                            })
                            .child(tile(&provider, 22., &p))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().truncate().text_size(px(13.)).font_weight(if item.read { FontWeight::NORMAL } else { FontWeight::SEMIBOLD }).text_color(p.text).child(SharedString::from(title)))
                                    .child(div().text_size(px(11.5)).text_color(p.muted).child(SharedString::from(item.created_at.chars().take(16).collect::<String>().replace('T', " ")))),
                            )
                            .child(div().px(px(8.)).h(px(20.)).rounded_full().bg(color.opacity(0.14)).flex().items_center().text_size(px(11.)).text_color(color).child(label))
                            .child(icon("chevron-right", 13., p.faint))
                    })),
            )
    }
}

/// 所有终端: every terminal session (shells and agent CLIs), running first.
pub struct TerminalsPage {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    _subscription: Subscription,
}

impl TerminalsPage {
    pub fn new(store: Entity<Store>, shell: WeakEntity<Shell>, p: Palette, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::Changed) {
                cx.notify();
            }
        });
        Self { store, shell, p, _subscription: subscription }
    }
}

impl Render for TerminalsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let store = self.store.read(cx);
        let zh = store.zh();
        let mut sessions: Vec<_> = store.sessions.iter().filter(|s| s.mode == "terminal" && !s.archived).cloned().collect();
        sessions.sort_by(|a, b| (b.status == "running").cmp(&(a.status == "running")).then(b.updated_at.cmp(&a.updated_at)));
        let projects = store.projects.clone();
        div()
            .id("terminals-page")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .child(
                div()
                    .w(px(720.))
                    .py(px(28.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().mb(px(12.)).text_size(px(20.)).font_weight(FontWeight::BOLD).text_color(p.text).child(if zh { "所有终端" } else { "All terminals" }))
                    .when(sessions.is_empty(), |this| this.child(div().pt(px(80.)).flex().justify_center().text_color(p.muted).child(if zh { "还没有终端" } else { "No terminals yet" })))
                    .children(sessions.into_iter().map(|session| {
                        let shell = self.shell.clone();
                        let id = session.id.clone();
                        let running = session.status == "running";
                        let project = session.project_id.as_ref().and_then(|id| projects.iter().find(|p| &p.id == id)).map(|p| p.name.clone()).unwrap_or_default();
                        let agent = session.terminal_agent.clone().unwrap_or_else(|| "shell".into());
                        let status = match session.status.as_str() {
                            "running" => if zh { "运行中" } else { "Running" },
                            "exited" => if zh { "已退出" } else { "Exited" },
                            "error" => if zh { "出错" } else { "Error" },
                            "interrupted" => if zh { "已中断" } else { "Interrupted" },
                            _ => if zh { "空闲" } else { "Idle" },
                        };
                        div()
                            .id(SharedString::from(format!("terminal-{}", session.id)))
                            .flex_none()
                            .h(px(46.))
                            .px(px(14.))
                            .rounded(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .bg(p.raised)
                            .border_1()
                            .border_color(p.border)
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .on_click(move |_, window, cx| {
                                let _ = shell.update(cx, |shell, cx| shell.open_session(id.clone(), window, cx));
                            })
                            .child(tile(&agent, 20., &p))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(p.text).child(SharedString::from(session.title.clone())))
                            .child(div().text_size(px(11.5)).text_color(p.muted).child(SharedString::from(project)))
                            .child(div().w(px(56.)).text_size(px(11.5)).text_color(if running { p.running } else { p.muted }).child(status))
                    })),
            )
    }
}

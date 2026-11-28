use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;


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
                            .child(crate::settings::terminal_icons::mark(&agent,20.,p,&self.store.read(cx).settings))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(p.text).child(SharedString::from(session.title.clone())))
                            .child(div().text_size(px(11.5)).text_color(p.muted).child(SharedString::from(project)))
                            .child(div().w(px(56.)).text_size(px(11.5)).text_color(if running { p.running } else { p.muted }).child(status))
                    })),
            )
    }
}

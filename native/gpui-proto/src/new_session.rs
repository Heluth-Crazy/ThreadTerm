//! 新建对话: pick an agent and a project, create a chat session (`session.create`, mode `chat`) and open it.
//!
//! Shown as a panel over the main window. Only installed agents that can chat are offered, as the desktop's
//! session-create dialog does; the project defaults to the one of the open session.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;
use threadterm_client::protocol::Session;

use crate::palette::Palette;
use crate::shell::Shell;
use crate::store::{Store, operation_id};
use crate::{icon, tile};

pub struct NewSession {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    p: Palette,
    zh: bool,
    project: Option<String>,
    pub(crate) cwd: Option<String>,
    busy: bool,
    error: Option<String>,
}

impl NewSession {
    pub fn new(store: Entity<Store>, shell: WeakEntity<Shell>, p: Palette, zh: bool, project: Option<String>) -> Self {
        Self { store, shell, p, zh, project, cwd: None, busy: false, error: None }
    }

    /// `mode`: `chat` with an agent, or `terminal` with the `shell` provider (新建终端).
    fn create(&mut self, provider: String, cx: &mut Context<Self>) {
        let mode = if provider == "shell" { "terminal" } else { "chat" };
        let store = self.store.read(cx);
        let project = self.project.as_ref().and_then(|id| store.projects.iter().find(|p| &p.id == id)).cloned();
        let Some(project) = project.or_else(|| store.projects.first().cloned()) else {
            self.error = Some(if self.zh { "先添加一个项目".into() } else { "Add a project first".into() });
            cx.notify();
            return;
        };
        self.busy = true;
        let request = store.request(
            "session.create",
            json!({"projectId": project.id, "cwd": self.cwd.as_ref().unwrap_or(&project.path), "provider": provider, "mode": mode, "operationId": operation_id()}),
        );
        let (store, shell) = (self.store.clone(), self.shell.clone());
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let created = match outcome {
                Ok(value) => serde_json::from_value::<Session>(value).map_err(|error| error.to_string()),
                Err(error) => Err(error.message),
            };
            match created {
                Ok(session) => {
                    let id = session.id.clone();
                    store.update(cx, |store, cx| {
                        if store.session(&id).is_none() {
                            store.sessions.push(session);
                        }
                        store.reload_soon(cx);
                        cx.notify();
                    });
                    let _ = shell.update(cx, |shell, cx| shell.created(id, cx));
                }
                Err(message) => {
                    let _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        this.error = Some(message);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for NewSession {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let store = self.store.read(cx);
        let mut agents: Vec<(String, String)> = vec![("shell".into(), if zh { "终端".into() } else { "Terminal".into() })];
        agents.extend(store.providers.iter().filter(|a| a.installed && a.chat).map(|a| (a.id.clone(), a.name.clone())));
        let projects: Vec<(String, String)> = store.projects.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
        let current = self.project.clone().or_else(|| projects.first().map(|(id, _)| id.clone()));
        let shell = self.shell.clone();
        div()
            .w(px(440.))
            .p(px(18.))
            .rounded(px(14.))
            .bg(p.raised)
            .border_1()
            .border_color(p.border)
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.3), offset: point(px(0.), px(12.)), blur_radius: px(40.), spread_radius: px(0.), inset: false }])
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(if zh { "新建" } else { "New session" }))
                    .child(
                        div()
                            .id("close-new")
                            .size(px(24.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .on_click(move |_, _, cx| {
                                let _ = shell.update(cx, |shell, cx| shell.close_picker(cx));
                            })
                            .child(icon("x", 14., p.muted)),
                    ),
            )
            .child(div().text_size(px(12.)).text_color(p.muted).child(if zh { "项目" } else { "Project" }))
            .child(div().flex().flex_wrap().gap(px(6.)).children(projects.into_iter().map(|(id, name)| {
                let selected = current.as_deref() == Some(id.as_str());
                div()
                    .id(SharedString::from(format!("project-choice-{id}")))
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .when(selected, |this| this.bg(p.primary.opacity(0.16)).text_color(p.primary))
                    .when(!selected, |this| this.bg(p.soft).text_color(p.text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cwd = None;
                        this.project = Some(id.clone());
                        cx.notify();
                    }))
                    .child(icon("folder", 13., if selected { p.primary } else { p.muted }))
                    .child(SharedString::from(name))
            })))
            .child(div().text_size(px(12.)).text_color(p.muted).child(if zh { "智能体" } else { "Agent" }))
            .child(div().flex().flex_col().gap(px(4.)).children(agents.into_iter().map(|(id, name)| {
                let busy = self.busy;
                let provider = id.clone();
                div()
                    .id(SharedString::from(format!("agent-choice-{id}")))
                    .h(px(36.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(!busy, |this| this.cursor_pointer().hover(move |s| s.bg(p.fill_hover)))
                    .when(busy, |this| this.opacity(0.5))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.busy {
                            this.create(provider.clone(), cx);
                        }
                    }))
                    .child(tile(&id, 20., &p))
                    .child(div().flex_1().text_size(px(13.)).text_color(p.text).child(SharedString::from(name)))
                    .child(icon("chevron-right", 13., p.faint))
            })))
            .child(
                div().id("new-group").accessibility_id("new-group").role(Role::Button)
                    .aria_label(if zh { "群聊" } else { "Group chat" })
                    .h(px(34.)).px(px(10.)).rounded(px(8.)).flex().items_center().gap(px(10.))
                    .cursor_pointer().hover(move |s| s.bg(p.fill_hover))
                    .child(icon("users", 20., p.primary)).child(if zh { "群聊" } else { "Group chat" })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        let _ = s.shell.update(cx, |shell, cx| shell.start_group(current.clone(), None, w, cx));
                    })),
            )
            .when_some(self.error.clone(), |this, error| this.child(div().text_size(px(12.)).text_color(rgb(0xff6961)).child(SharedString::from(error))))
    }
}

//! The header's ⓘ and ⋯ (`SessionWorkspace.tsx`): the session details panel on the right (session information with
//! 配置, 关注, 整理: pin, bookmark, archive, intent; 全屏), the ⋯ menu (配置, 切换会话), and the configuration dialog
//! (`SessionConfigDialog.tsx`: provider, mode, folder, executable, arguments, title; save, rerun in a new session, or
//! stop then rerun). Not here: pinned documents (`SessionDocuments`) and the retry settings (`RetrySettings`).

use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::Session;

use super::Shell;
use super::menus::display_path;
use crate::icon;
use crate::store::operation_id;

pub struct ConfigForm {
    session_id: String,
    loaded: bool,
    revision: i64,
    provider: String,
    mode: String,
    project_id: Option<String>,
    cwd: Entity<InputState>,
    executable: Entity<InputState>,
    args: Entity<TextareaState>,
    title: Entity<InputState>,
    busy: bool,
    /// Stop then rerun was pressed once; the second press confirms.
    confirm_stop: bool,
    issue: Option<String>,
}

fn active(session: &Session) -> bool {
    !session.read_only && matches!(session.status.as_str(), "starting" | "running" | "idle" | "waiting")
}

impl Shell {
    fn active_session(&self) -> Option<Session> {
        self.active.as_ref().and_then(|id| self.sessions.iter().find(|s| &s.id == id)).cloned()
    }

    /// ⓘ: the details panel takes the right side (the workbench closes), or closes.
    pub(super) fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.details_open = !self.details_open;
        if self.details_open {
            self.browser_open = false;
        }
        if self.details_open && let Some(workbench) = self.wb() {
            workbench.update(cx, |workbench, cx| workbench.hide(cx));
        }
        cx.notify();
    }

    fn organize_active(&mut self, patch: Value, cx: &mut Context<Self>) {
        let Some(session) = self.active_session() else { return };
        let mut params = json!({"sessionId": session.id, "expectedRevision": session.organization_revision, "operationId": operation_id()});
        if let (Some(params), Some(patch)) = (params.as_object_mut(), patch.as_object()) {
            params.extend(patch.clone());
        }
        let request = self.store.read(cx).request("session.organize", params);
        let store = self.store.clone();
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            store.update(cx, |store, cx| store.reload_soon(cx));
            if let Err(error) = outcome {
                let text = if error.message.is_empty() { (if zh { "会话更新失败。" } else { "Session update failed." }).to_owned() } else { error.message };
                let _ = this.update(cx, |this, cx| this.show_issue(text, cx));
            }
        })
        .detach();
    }

    pub(super) fn render_details(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.details_open {
            return None;
        }
        let session = self.active_session()?;
        let p = self.p;
        let zh = self.zh;
        let t = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let path = session
            .worktree_path
            .clone()
            .or_else(|| self.projects.iter().find(|p| Some(&p.id) == session.project_id.as_ref()).map(|p| p.path.clone()))
            .unwrap_or_default();
        let state = match crate::sidebar::attention(&session) {
            "needs" => t("Needs you", "等待你处理"),
            "running" => t("Working", "工作中"),
            "failed" => t("Failed", "失败"),
            _ if crate::sidebar::ended(&session) => t("Ended", "已结束"),
            _ => t("Idle", "空闲"),
        };
        let block = |title: &'static str| {
            div()
                .px(px(14.))
                .py(px(12.))
                .border_b_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.muted).child(title))
        };
        let button = |id: &'static str, glyph: &'static str, label: String, on: bool| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(10.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.5))
                .cursor_pointer()
                .when(on, |this| this.bg(p.primary.opacity(0.14)).text_color(p.primary))
                .when(!on, |this| this.bg(p.control).text_color(p.text))
                .hover(move |s| s.opacity(0.85))
                .child(icon(glyph, 13., if on { p.primary } else { p.muted }))
                .child(SharedString::from(label))
        };
        let intent = session.intent.clone().unwrap_or_else(|| "none".into());
        let live = active(&session);
        let s = session.clone();
        Some(
            div()
                .id("details")
                .size_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .bg(p.bg)
                .text_color(p.text)
                .child(
                    div()
                        .flex_none()
                        .h(px(44.))
                        .px(px(14.))
                        .border_b_1()
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .child(div().flex_1().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(t("Session details", "会话详情")))
                        .child(
                            div()
                                .id("details-close")
                                .size(px(24.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.fill_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.details_open = false;
                                    cx.notify();
                                }))
                                .child(icon("x", 14., p.muted)),
                        ),
                )
                .child(
                    block(t("Session information", "会话信息"))
                        .child(div().flex().child(div().px(px(8.)).py(px(2.)).rounded(px(10.)).bg(p.soft).text_size(px(11.5)).text_color(p.muted).child(state)))
                        .child(div().text_size(px(13.)).child(SharedString::from(session.title.clone())))
                        .child(div().font_family(crate::MONO_FONT).text_size(px(11.5)).text_color(p.faint).child(SharedString::from(display_path(&path))))
                        .child(div().flex().child(button("details-config", "settings", t("Configure", "配置").into(), false).on_click(cx.listener(|this, _, window, cx| this.open_config(window, cx))))),
                )
                .child(block(t("Following", "重点关注")).child(div().flex().child(
                    button(
                        "details-follow",
                        "star",
                        if session.followed { t("Following · Unfollow", "已关注 · 点击取消") } else { t("Follow session", "关注此会话") }.into(),
                        session.followed,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let request = this.store.read(cx).request("session.update", json!({"sessionId": s.id, "followed": !s.followed, "operationId": operation_id()}));
                        let store = this.store.clone();
                        cx.spawn(async move |_, cx| {
                            let _ = request.await;
                            store.update(cx, |store, cx| store.reload_soon(cx));
                        })
                        .detach();
                    })),
                )))
                .child(
                    block(t("Organize", "整理"))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .child(button("details-pin", "pin", t("Pin", "固定").into(), session.pinned).on_click({
                                    let pinned = session.pinned;
                                    cx.listener(move |this, _, _, cx| this.organize_active(json!({"pinned": !pinned}), cx))
                                }))
                                .child(button("details-bookmark", "bookmark", t("Bookmark", "书签").into(), session.bookmarked).on_click({
                                    let marked = session.bookmarked;
                                    cx.listener(move |this, _, _, cx| this.organize_active(json!({"bookmarked": !marked}), cx))
                                }))
                                .child(button("details-archive", "archive", t("Archive", "归档").into(), session.archived).when(live, |this| this.opacity(0.45)).when(!live, |this| {
                                    let archived = session.archived;
                                    this.on_click(cx.listener(move |this, _, _, cx| this.organize_active(json!({"archived": !archived}), cx)))
                                })),
                        )
                        .when(live, |this| this.child(div().text_size(px(11.5)).text_color(p.faint).child(t("End the session before archiving", "结束会话后可归档"))))
                        .child(div().text_size(px(11.5)).text_color(p.muted).child(t("Intent", "意图")))
                        .child(div().flex().flex_wrap().gap(px(6.)).children(
                            [("none", "No intent", "无"), ("review", "Review", "评审"), ("fix", "Fix", "修复"), ("research", "Research", "调研"), ("test", "Test", "测试"), ("docs", "Documentation", "文档")]
                                .into_iter()
                                .map(|(value, en, cn)| {
                                    let on = intent == value;
                                    div()
                                        .id(SharedString::from(format!("intent-{value}")))
                                        .h(px(24.))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.))
                                        .cursor_pointer()
                                        .when(on, |this| this.bg(p.primary.opacity(0.14)).text_color(p.primary))
                                        .when(!on, |this| this.bg(p.soft).text_color(p.text))
                                        .on_click(cx.listener(move |this, _, _, cx| this.organize_active(json!({"intent": value}), cx)))
                                        .child(if zh { cn } else { en })
                                }),
                        )),
                )
                .child(block(t("View", "视图")).child(div().flex().child(
                    button("details-fullscreen", "maximize-2", if session.mode == "chat" { t("Fullscreen", "全屏") } else { t("Fullscreen terminal", "全屏终端") }.into(), false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fullscreen = true;
                            this.details_open = false;
                            cx.notify();
                        })),
                )))
                .into_any_element(),
        )
    }

    // ── ⋯ menu ──────────────────────────────────────────────────────────────────────────────────

    pub(super) fn render_more_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.more_menu?;
        let p = self.p;
        let zh = self.zh;
        let item = |id: &'static str, glyph: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.5))
                .text_color(p.text)
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
                .child(icon(glyph, 13., p.muted))
                .child(label)
        };
        Some(
            div()
                .id("more-scrim")
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.more_menu = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("more-menu")
                        .absolute()
                        .left(at.x - px(160.))
                        .top(at.y + px(14.))
                        .w(px(180.))
                        .p(px(4.))
                        .rounded(px(9.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.25), offset: point(px(0.), px(6.)), blur_radius: px(18.), spread_radius: px(0.), inset: false }])
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(item("more-config", "settings", if zh { "配置" } else { "Configure" }).on_click(cx.listener(|this, _, window, cx| {
                            this.more_menu = None;
                            this.open_config(window, cx);
                        })))
                        .child(item("more-switch", "square-terminal", if zh { "切换会话" } else { "Switch session" }).on_click(cx.listener(|this, _, window, cx| {
                            this.more_menu = None;
                            this.open_command(window, cx);
                        }))),
                )
                .into_any_element(),
        )
    }

    // ── 配置 ────────────────────────────────────────────────────────────────────────────────────

    pub(super) fn open_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.active_session() else { return };
        let zh = self.zh;
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let form = ConfigForm {
            session_id: session.id.clone(),
            loaded: false,
            revision: 0,
            provider: session.provider.clone(),
            mode: session.mode.clone(),
            project_id: session.project_id.clone(),
            cwd: input("", window, cx),
            executable: input(if zh { "使用提供方默认值" } else { "Provider default" }, window, cx),
            args: cx.new(|cx| TextareaState::new(window, cx).placeholder(if zh { "每行一个参数" } else { "One argument per line" }).auto_grow(3, 6)),
            title: input("", window, cx),
            busy: false,
            confirm_stop: false,
            issue: None,
        };
        self.config = Some(form);
        let request = self.store.read(cx).request("session.config.read", json!({"sessionId": session.id}));
        cx.spawn_in(window, async move |this, cx| {
            let outcome = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(form) = this.config.as_mut() else { return };
                match outcome {
                    Ok(config) => form.fill(&config, window, cx),
                    Err(error) => form.issue = Some(if error.message.is_empty() { (if zh { "无法读取此会话配置。" } else { "Unable to read this session configuration." }).into() } else { error.message }),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `session.config.save`; then, for a rerun, `session.stop` (when asked) and `session.rerun`, opening the new one.
    fn save_config(&mut self, rerun: Option<bool>, cx: &mut Context<Self>) {
        let zh = self.zh;
        let Some(form) = self.config.as_mut() else { return };
        if form.busy || !form.loaded {
            return;
        }
        if rerun == Some(true) && !form.confirm_stop {
            form.confirm_stop = true;
            cx.notify();
            return;
        }
        form.busy = true;
        form.issue = None;
        let text = |state: &Entity<InputState>, cx: &App| state.read(cx).value().trim().to_owned();
        let args: Vec<String> = form.args.read(cx).value().lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect();
        let (title, executable) = (text(&form.title, cx), text(&form.executable, cx));
        let mut params = json!({
            "sessionId": form.session_id,
            "provider": form.provider,
            "mode": form.mode,
            "cwd": text(&form.cwd, cx),
            "args": args,
            "expectedRevision": form.revision,
            "operationId": operation_id(),
        });
        if let Some(project) = &form.project_id {
            params["projectId"] = json!(project);
        }
        if !title.is_empty() {
            params["title"] = json!(title);
        }
        if !executable.is_empty() {
            params["executable"] = json!(executable);
        }
        let id = form.session_id.clone();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let save = store.read_with(cx, |store, _| store.request("session.config.save", params));
            let saved = match save.await {
                Ok(saved) => saved,
                Err(error) => {
                    let message = if error.message.is_empty() { (if zh { "配置未保存。" } else { "Configuration was not saved." }).to_owned() } else { error.message };
                    let _ = this.update(cx, |this, cx| this.config_failed(message, cx));
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = this.config.as_mut() {
                    form.revision = saved.get("revision").and_then(Value::as_i64).unwrap_or(form.revision);
                }
                cx.notify();
            });
            let Some(stop_first) = rerun else {
                let _ = this.update(cx, |this, cx| {
                    this.config = None;
                    cx.notify();
                });
                store.update(cx, |store, cx| store.reload_soon(cx));
                return;
            };
            if stop_first {
                let stop = store.read_with(cx, |store, _| store.request("session.stop", json!({"sessionId": id, "operationId": operation_id()})));
                let _ = stop.await;
            }
            let request = store.read_with(cx, |store, _| store.request("session.rerun", json!({"sessionId": id, "operationId": operation_id()})));
            match request.await {
                Ok(created) => {
                    let session: Option<Session> = serde_json::from_value(created).ok();
                    if let Some(session) = session {
                        let new_id = session.id.clone();
                        store.update(cx, |store, cx| {
                            if store.session(&new_id).is_none() {
                                store.sessions.push(session);
                            }
                            store.reload_soon(cx);
                        });
                        let _ = this.update(cx, |this, cx| {
                            this.config = None;
                            this.created(new_id, cx);
                        });
                    }
                }
                Err(error) => {
                    let message = if error.message.is_empty() { (if zh { "无法重新运行此会话。" } else { "Unable to rerun this session." }).to_owned() } else { error.message };
                    let _ = this.update(cx, |this, cx| this.config_failed(message, cx));
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn config_failed(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(form) = self.config.as_mut() {
            form.busy = false;
            form.confirm_stop = false;
            form.issue = Some(message);
        }
        cx.notify();
    }

    pub(super) fn render_config(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.config.as_ref()?;
        let session = self.sessions.iter().find(|s| s.id == form.session_id).cloned();
        let p = self.p;
        let zh = self.zh;
        let t = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let store = self.store.read(cx);
        // `agentIds` + shell + custom; providers that are not installed cannot be chosen.
        let mut providers: Vec<(String, String, bool)> = store.providers.iter().map(|p| (p.id.clone(), p.name.clone(), p.installed)).collect();
        for (id, name) in [("shell", t("Terminal", "终端")), ("custom", t("Custom", "自定义"))] {
            if !providers.iter().any(|(p, _, _)| p == id) {
                providers.push((id.into(), name.into(), true));
            }
        }
        let chip = |id: String, label: String, on: bool, enabled: bool| {
            div()
                .id(SharedString::from(id))
                .h(px(26.))
                .px(px(9.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .text_size(px(12.))
                .when(on, |this| this.bg(p.primary.opacity(0.16)).text_color(p.primary))
                .when(!on, |this| this.bg(p.soft).text_color(p.text))
                .when(!enabled, |this| this.opacity(0.4))
                .when(enabled, |this| this.cursor_pointer())
                .child(SharedString::from(label))
        };
        let field = |label: &'static str| div().text_size(px(11.5)).text_color(p.muted).child(label);
        let button = |id: &'static str, text: String, kind: u8| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(12.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .text_size(px(12.5))
                .cursor_pointer()
                .map(|this| match kind {
                    1 => this.bg(p.primary).text_color(rgb(0xffffff)),
                    2 => this.bg(rgb(0xff453a)).text_color(rgb(0xffffff)),
                    _ => this.bg(p.control).text_color(p.text),
                })
                .when(form.busy, |this| this.opacity(0.5))
                .child(SharedString::from(text))
        };
        let live = session.as_ref().is_some_and(active);
        let body = if !form.loaded && form.issue.is_none() {
            div().text_size(px(12.5)).text_color(p.muted).child(t("Loading configuration…", "正在加载配置…")).into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(field(t("Provider", "提供方")))
                .child(div().flex().flex_wrap().gap(px(6.)).children(providers.into_iter().map(|(id, name, installed)| {
                    let value = id.clone();
                    chip(format!("config-provider-{id}"), name, form.provider == id, installed).when(installed, |this| {
                        this.on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(form) = this.config.as_mut() {
                                form.provider = value.clone();
                            }
                            cx.notify();
                        }))
                    })
                })))
                .child(field(t("Mode", "模式")))
                .child(div().flex().gap(px(6.)).children([("terminal", t("Terminal", "终端")), ("chat", t("Structured chat", "结构化聊天"))].into_iter().map(|(mode, label)| {
                    chip(format!("config-mode-{mode}"), label.into(), form.mode == mode, true).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(form) = this.config.as_mut() {
                            form.mode = mode.into();
                        }
                        cx.notify();
                    }))
                })))
                .child(field(t("Working directory", "工作目录")))
                .child(Input::new(&form.cwd))
                .child(field(t("Executable", "可执行文件")))
                .child(Input::new(&form.executable))
                .child(field(t("Arguments", "参数")))
                .child(Textarea::new(&form.args))
                .child(field(t("Title", "标题")))
                .child(Input::new(&form.title))
                .when(form.confirm_stop, |this| {
                    this.child(div().text_size(px(12.)).text_color(rgb(0xff9f0a)).child(t(
                        "End this active session and create a new session from its saved configuration? Press again to confirm.",
                        "结束此活动会话，并按其已保存的配置创建新会话？再按一次确认。",
                    )))
                })
                .into_any_element()
        };
        Some(
            div()
                .id("config-scrim")
                .absolute()
                .inset_0()
                .bg(hsla(0., 0., 0., 0.35))
                .flex()
                .justify_center()
                .items_start()
                .pt(px(70.))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    if !this.config.as_ref().is_some_and(|f| f.busy) {
                        this.config = None;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .id("config")
                        .w(px(520.))
                        .max_h(px(720.))
                        .overflow_y_scroll()
                        .p(px(18.))
                        .rounded(px(12.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(t("Session configuration", "会话配置")))
                                .when_some(session.as_ref().map(|s| s.title.clone()), |this, title| this.child(div().truncate().text_size(px(12.)).text_color(p.muted).child(SharedString::from(title)))),
                        )
                        .child(body)
                        .when_some(form.issue.clone(), |this, issue| this.child(div().text_size(px(12.)).text_color(rgb(0xff453a)).child(SharedString::from(issue))))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(button("config-cancel", t("Cancel", "取消").into(), 0).on_click(cx.listener(|this, _, _, cx| {
                                    this.config = None;
                                    cx.notify();
                                })))
                                .child(button("config-save", t("Save configuration", "保存配置").into(), 1).on_click(cx.listener(|this, _, _, cx| this.save_config(None, cx))))
                                .child(if live {
                                    button("config-stop-rerun", t("Stop then rerun", "停止后重新运行").into(), 2).on_click(cx.listener(|this, _, _, cx| this.save_config(Some(true), cx)))
                                } else {
                                    button("config-rerun", t("Rerun in new session", "在新会话中重新运行").into(), 0).on_click(cx.listener(|this, _, _, cx| this.save_config(Some(false), cx)))
                                }),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl ConfigForm {
    fn fill(&mut self, config: &Value, window: &mut Window, cx: &mut App) {
        let text = |key: &str| config.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        self.revision = config.get("revision").and_then(Value::as_i64).unwrap_or(0);
        self.provider = text("provider");
        self.mode = text("mode");
        self.project_id = config.get("projectId").and_then(Value::as_str).map(str::to_owned);
        let args = config.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")).unwrap_or_default();
        let (cwd, executable, title) = (display_path(&text("cwd")), text("executable"), text("title"));
        self.cwd.update(cx, |s, cx| s.set_value(cwd, window, cx));
        self.executable.update(cx, |s, cx| s.set_value(executable, window, cx));
        self.title.update(cx, |s, cx| s.set_value(title, window, cx));
        self.args.update(cx, |s, cx| s.set_value(args, window, cx));
        self.loaded = true;
    }
}

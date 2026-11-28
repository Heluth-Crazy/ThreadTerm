//! The sidebar's right-click menus (`CatalogActions.tsx`): a session's, a project's and a branch's, with the rename
//! and delete dialogs they open. Catalogue changes read the entry's current revision first, as the desktop does, so a
//! session settled and restored before is not refused as stale.
//!
//! Not here yet: 导出为 Markdown (ChatExportDialog), 从原生历史修复, the project's archive / move / discover entries.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::{ProviderCapability, Session};

use super::Shell;
use crate::icon;
use crate::palette::Palette;
use crate::store::operation_id;

/// What a right-click opened: a session, a project or a branch (worktree path), and where.
#[derive(Clone)]
pub enum MenuTarget {
    Session(String),
    Project(String),
    Branch { project_id: String, path: String, name: String },
}

pub enum Dialog {
    /// 添加项目 (`AddProjectDialog.tsx`): the folder picked, and its display name (the folder's, until edited).
    AddProject { path: String, input: Entity<InputState>, busy: bool, issue: Option<String>, _sub: Subscription },
    Rename { session: Option<String>, project: Option<String>, input: Entity<InputState>, busy: bool, issue: Option<String>, _sub: Subscription },
    Delete { id: String, title: String, active: bool, busy: bool, issue: Option<String> },
}

/// `sessionRelease.ts::LIVE_SESSION_STATUSES`.
fn live(session: &Session) -> bool {
    !session.read_only && matches!(session.status.as_str(), "starting" | "running" | "idle" | "waiting")
}

/// `releaseBlockedReason`: why 停止（释放资源） is unavailable, if it is.
pub fn release_blocked(session: &Session, providers: &[ProviderCapability], zh: bool) -> Option<String> {
    let text = |en: &str, cn: &str| Some(if zh { cn.to_owned() } else { en.to_owned() });
    if !live(session) {
        return text("The session is not running.", "此会话未在运行。");
    }
    let activity = session.activity.as_ref().map(|a| a.state.as_str()).unwrap_or_default();
    if session.status == "starting"
        || (session.mode == "chat" && matches!(session.status.as_str(), "running" | "waiting"))
        || matches!(activity, "running" | "awaiting_approval" | "awaiting_parent")
    {
        return text("This session is working or waiting for your answer.", "此会话正在工作或在等待你的处理。");
    }
    if session.native_id.is_none() {
        return text("This session could not be continued later, so it cannot be stopped.", "此会话之后无法继续，所以不能停止。");
    }
    let capability = providers.iter().find(|p| p.id == session.provider)?;
    if session.mode == "terminal" && capability.terminal_resume_capture.as_deref() == Some("none") {
        return text("This tool cannot continue a terminal later, so it cannot be stopped.", "此工具之后无法继续终端，所以不能停止。");
    }
    None
}

/// `releaseErrorText`: a refused stop in the reader's language, never the runtime code.
fn release_error(message: &str, zh: bool) -> String {
    const REASONS: &[(&str, &str, &str)] = &[
        ("working or waiting for your answer", "This session is working or waiting for your answer.", "此会话正在工作或在等待你的处理。"),
        ("pending request", "Answer or dismiss its pending request first.", "请先回答或关闭它待处理的请求。"),
        ("queued messages", "Send or remove its queued messages first.", "请先发送或删除它排队中的消息。"),
        ("background task", "A background task is still running. Stop it first.", "后台任务仍在运行，请先停止它。"),
        ("the session is busy", "This session is busy right now.", "此会话正忙。"),
        ("read-only history", "Read-only history has nothing to stop.", "只读历史记录无需停止。"),
        ("no native session id", "This session could not be continued later, so it cannot be stopped.", "此会话之后无法继续，所以不能停止。"),
        ("cannot resume a terminal", "This tool cannot continue a terminal later, so it cannot be stopped.", "此工具之后无法继续终端，所以不能停止。"),
    ];
    let lower = message.to_lowercase();
    match REASONS.iter().find(|(needle, _, _)| lower.contains(needle)) {
        Some((_, en, cn)) => if zh { cn } else { en }.to_string(),
        None => if zh { "此会话现在无法停止。" } else { "This session can't be stopped right now." }.to_owned(),
    }
}

/// The path a user copies or opens: never the runtime's extended-length `\\?\` form.
pub fn display_path(path: &str) -> String {
    path.strip_prefix(r"\\?\").or_else(|| path.strip_prefix("//?/")).unwrap_or(path).to_owned()
}

fn frame(id: &'static str, at: Point<Pixels>, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .left(at.x)
        .top(at.y)
        .w(px(220.))
        .p(px(4.))
        .rounded(px(9.))
        .bg(p.raised)
        .border_1()
        .border_color(p.border)
        .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.25), offset: point(px(0.), px(6.)), blur_radius: px(18.), spread_radius: px(0.), inset: false }])
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn item(key: &str, glyph: &str, label: &str, p: Palette, danger: bool, disabled: bool) -> Stateful<Div> {
    let color: Hsla = if danger { rgb(0xff453a).into() } else { p.text };
    div()
        .id(SharedString::from(format!("menu-{key}")))
        .h(px(28.))
        .px(px(8.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(12.5))
        .text_color(color)
        .when(disabled, |this| this.opacity(0.45))
        .when(!disabled, |this| this.cursor_pointer().hover(move |s| s.bg(p.fill_hover)))
        .child(icon(glyph, 13., if danger { color } else { p.muted }))
        .child(SharedString::from(label.to_owned()))
}

fn separator(p: Palette) -> Div {
    div().my(px(4.)).h(px(1.)).bg(p.border)
}

fn label(text: String, p: Palette) -> Div {
    div().px(px(8.)).py(px(4.)).truncate().text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.muted).child(SharedString::from(text))
}

fn note(text: &str, p: Palette) -> Div {
    div().px(px(8.)).py(px(4.)).text_size(px(11.)).text_color(p.faint).child(SharedString::from(text.to_owned()))
}

impl Shell {
    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.menu = None;
        cx.notify();
    }

    fn open_folder(&mut self, path: String, cx: &mut Context<Self>) {
        let _ = std::process::Command::new("explorer").arg(display_path(&path)).spawn();
        self.menu = None;
        cx.notify();
    }

    /// One catalogue write; a refusal shows in the corner note, success re-reads the snapshot.
    fn send(&mut self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        self.menu = None;
        let request = self.store.read(cx).request(method, params);
        let store = self.store.clone();
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            store.update(cx, |store, cx| store.reload_soon(cx));
            if let Err(error) = outcome {
                let text = if method == "session.releaseResources" {
                    release_error(&error.message, zh)
                } else if error.message.contains("attention_not_actionable") || error.message.contains("activity_revision_conflict") {
                    (if zh { "会话状态已更新，请查看后重试。" } else { "Session status changed; review it and try again." }).to_owned()
                } else {
                    error.message
                };
                let _ = this.update(cx, |this, cx| this.show_issue(text, cx));
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn show_issue(&mut self, text: String, cx: &mut Context<Self>) {
        self.menu_issue = Some(text);
        self.menu_issue_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(6)).await;
            let _ = this.update(cx, |this, cx| {
                this.menu_issue = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// `catalog.visibility.update` with the entry's current revision (`catalog.visibility.list`, else the session's
    /// organisation revision).
    pub(super) fn set_visibility(&mut self, kind: &'static str, ids: Vec<String>, visibility: &'static str, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let list = self.store.read(cx).request("catalog.visibility.list", json!({}));
        cx.spawn(async move |this, cx| {
            let rows = list.await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
            for id in ids {
                let revision = rows
                    .iter()
                    .find(|r| r.get("kind").and_then(Value::as_str) == Some(kind) && r.get("id").and_then(Value::as_str) == Some(id.as_str()))
                    .and_then(|r| r.get("revision").and_then(Value::as_i64))
                    .or_else(|| store.read_with(cx, |store, _| store.session(&id).map(|s| s.organization_revision)))
                    .unwrap_or(0);
                let request = store.read_with(cx, |store, _| {
                    store.request("catalog.visibility.update", json!({"kind": kind, "id": id, "visibility": visibility, "expectedRevision": revision, "operationId": operation_id()}))
                });
                if let Err(error) = request.await {
                    let _ = this.update(cx, |this, cx| this.show_issue(error.message, cx));
                }
            }
            store.update(cx, |store, cx| store.reload_soon(cx));
        })
        .detach();
    }

    fn organize(&mut self, session: &Session, patch: Value, cx: &mut Context<Self>) {
        let mut params = json!({"sessionId": session.id, "expectedRevision": session.organization_revision, "operationId": operation_id()});
        if let (Some(params), Some(patch)) = (params.as_object_mut(), patch.as_object()) {
            params.extend(patch.clone());
        }
        self.send("session.organize", params, cx);
    }

    fn begin_rename(&mut self, session: Option<String>, project: Option<String>, current: String, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(current, window, cx);
            state
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_rename(cx);
            }
        });
        self.dialog = Some(Dialog::Rename { session, project, input, busy: false, issue: None, _sub: sub });
        cx.notify();
    }

    fn save_rename(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Rename { session, project, input, busy, .. }) = self.dialog.as_mut() else { return };
        let name: String = input.read(cx).value().trim().chars().take(60).collect();
        if name.is_empty() || *busy {
            return;
        }
        *busy = true;
        let (session, project) = (session.clone(), project.clone());
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let outcome = match (session, project) {
                (Some(id), _) => {
                    let request = store.read_with(cx, |store, _| store.request("session.update", json!({"sessionId": id, "title": name, "operationId": operation_id()})));
                    request.await.map(|_| ())
                }
                (None, Some(id)) => {
                    // `project.update` takes the project's current revision (from the snapshot).
                    let snapshot = store.read_with(cx, |store, _| store.request("runtime.snapshot", json!({})));
                    let revision = snapshot
                        .await
                        .ok()
                        .and_then(|s| s.get("projects")?.as_array()?.iter().find(|p| p.get("id").and_then(Value::as_str) == Some(id.as_str()))?.get("revision")?.as_i64())
                        .unwrap_or(0);
                    let request = store.read_with(cx, |store, _| store.request("project.update", json!({"id": id, "name": name, "expectedRevision": revision, "operationId": operation_id()})));
                    request.await.map(|_| ())
                }
                _ => Ok(()),
            };
            store.update(cx, |store, cx| store.reload_soon(cx));
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(()) => this.dialog = None,
                    Err(error) => {
                        if let Some(Dialog::Rename { busy, issue, .. }) = this.dialog.as_mut() {
                            *busy = false;
                            *issue = Some(error.message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// 添加项目: pick a folder (`prompt_for_paths`), then confirm its name in the dialog.
    pub(super) fn add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let path = path.to_string_lossy().to_string();
            let _ = this.update_in(cx, |this, window, cx| {
                let name = path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or_default().to_owned();
                let input = cx.new(|cx| {
                    let mut state = InputState::new(window, cx);
                    state.set_value(name, window, cx);
                    state
                });
                input.update(cx, |input, cx| input.focus(window, cx));
                let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.save_project(cx);
                    }
                });
                this.dialog = Some(Dialog::AddProject { path, input, busy: false, issue: None, _sub: sub });
                cx.notify();
            });
        })
        .detach();
    }

    fn save_project(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::AddProject { path, input, busy, .. }) = self.dialog.as_mut() else { return };
        if *busy {
            return;
        }
        *busy = true;
        let name = input.read(cx).value().trim().to_owned();
        let mut params = json!({"path": path, "operationId": operation_id()});
        if !name.is_empty() {
            params["name"] = json!(name);
        }
        let request = self.store.read(cx).request("project.add", params);
        let store = self.store.clone();
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            store.update(cx, |store, cx| store.reload_soon(cx));
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(_) => this.dialog = None,
                    Err(error) => {
                        if let Some(Dialog::AddProject { busy, issue, .. }) = this.dialog.as_mut() {
                            *busy = false;
                            *issue = Some(if error.message.is_empty() { (if zh { "项目未添加。" } else { "Project was not added." }).to_owned() } else { error.message });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pin_project(&mut self, id: String, cx: &mut Context<Self>) {
        self.menu = None;
        let store = self.store.clone();
        let snapshot = self.store.read(cx).request("runtime.snapshot", json!({}));
        cx.spawn(async move |this, cx| {
            let project = snapshot.await.ok().and_then(|s| s.get("projects")?.as_array()?.iter().find(|p| p.get("id").and_then(Value::as_str) == Some(id.as_str())).cloned());
            let Some(project) = project else { return };
            let pinned = project.get("pinned").and_then(Value::as_bool).unwrap_or(false);
            let revision = project.get("revision").and_then(Value::as_i64).unwrap_or(0);
            let request = store.read_with(cx, |store, _| store.request("project.update", json!({"id": id, "pinned": !pinned, "expectedRevision": revision, "operationId": operation_id()})));
            let outcome = request.await;
            store.update(cx, |store, cx| store.reload_soon(cx));
            if let Err(error) = outcome {
                let _ = this.update(cx, |this, cx| this.show_issue(error.message, cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// 删除 a session's catalogue entry; a live session is ended first (`session.stop`), as 结束并删除 does.
    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Delete { id, active, busy, .. }) = self.dialog.as_mut() else { return };
        if *busy {
            return;
        }
        *busy = true;
        let (id, active) = (id.clone(), *active);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            if active {
                let stop = store.read_with(cx, |store, _| store.request("session.stop", json!({"sessionId": id, "operationId": operation_id()})));
                if let Err(error) = stop.await {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(Dialog::Delete { busy, issue, .. }) = this.dialog.as_mut() {
                            *busy = false;
                            *issue = Some(error.message);
                        }
                        cx.notify();
                    });
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.dialog = None;
                this.set_visibility("session", vec![id], "removed", cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (target, at) = self.menu.clone()?;
        let p = self.p;
        let zh = self.zh;
        let t = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let card = match target {
            MenuTarget::Session(id) => {
                let session = self.sessions.iter().find(|s| s.id == id)?.clone();
                let path = session
                    .worktree_path
                    .clone()
                    .or_else(|| self.projects.iter().find(|p| Some(&p.id) == session.project_id.as_ref()).map(|p| p.path.clone()))
                    .unwrap_or_default();
                let archived = session.archived || self.visibility.get(&("session".to_owned(), id.clone())).is_some_and(|v| v == "archived");
                let blocked = live(&session).then(|| release_blocked(&session, &self.store.read(cx).providers, zh));
                let awaiting = session.activity.as_ref().is_some_and(|a| a.state == "awaiting_input");
                let s = session.clone();
                let (copy_path, open_path) = (path.clone(), path);
                let (open_id, release_id, settle_id, ack, follow, mark, pin) = (id.clone(), id.clone(), id.clone(), s.clone(), s.clone(), s.clone(), s.clone());
                let (rename_id, rename_title, delete) = (id.clone(), session.title.clone(), s.clone());
                frame("session-menu", at, p)
                    .child(label(session.title.clone(), p))
                    .child(item("open", "square-arrow-out-up-right", t("Open", "打开"), p, false, false).on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        this.open_session(open_id.clone(), window, cx);
                    })))
                    .when(session.mode == "chat" && session.group.is_none() && !archived, |menu| {
                        let source = id.clone();
                        menu.child(item("start-group", "users", t("Start group chat…", "开始群聊…"), p, false, false).on_click(cx.listener(move |this, _, window, cx| {
                            this.menu = None;
                            this.start_group(None, Some(source.clone()), window, cx);
                        })))
                    })
                    .child(item("copy-path", "copy", t("Copy directory path", "复制目录路径"), p, false, false).on_click(cx.listener(move |this, _, _, cx| this.copy(display_path(&copy_path), cx))))
                    .child(item("open-folder", "folder", t("Open directory", "查看目录"), p, false, false).on_click(cx.listener(move |this, _, _, cx| this.open_folder(open_path.clone(), cx))))
                    .child(
                        item("pin", "pin", if session.pinned { t("Unpin from quick switch", "取消固定快捷选择") } else { t("Pin to quick switch", "固定到快捷选择") }, p, false, false)
                            .on_click(cx.listener(move |this, _, _, cx| this.organize(&pin, json!({"pinned": !pin.pinned}), cx))),
                    )
                    .child(separator(p))
                    .when_some(blocked, |this, blocked| {
                        let disabled = blocked.is_some();
                        this.child(item("release", "power", t("Stop (release resources)", "停止（释放资源）"), p, false, disabled).when(!disabled, |this| {
                            this.on_click(cx.listener(move |this, _, _, cx| {
                                this.send("session.releaseResources", json!({"sessionId": release_id, "operationId": operation_id()}), cx)
                            }))
                        }))
                        .when_some(blocked, |this, reason| this.child(note(&reason, p)))
                    })
                    .child(if archived {
                        item("unsettle", "undo-2", t("Back to the list", "回到列表"), p, false, false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                this.set_visibility("session", vec![settle_id.clone()], "active", cx);
                                cx.notify();
                            }))
                            .into_any_element()
                    } else {
                        item("settle", "check", t("Settle", "收尾"), p, false, false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                this.settle(&settle_id, cx);
                                cx.notify();
                            }))
                            .into_any_element()
                    })
                    .child(item("delete", "trash-2", t("Delete", "删除"), p, true, false).on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.dialog = Some(Dialog::Delete { id: delete.id.clone(), title: delete.title.clone(), active: live(&delete), busy: false, issue: None });
                        cx.notify();
                    })))
                    .child(separator(p))
                    .when(awaiting, |this| {
                        this.child(item("ack", "check-check", t("Mark handled", "标记已处理"), p, false, false).on_click(cx.listener(move |this, _, _, cx| {
                            let revision = ack.activity.as_ref().map(|a| a.revision).unwrap_or(0);
                            this.send("session.attention.acknowledge", json!({"sessionId": ack.id, "expectedRevision": revision, "operationId": operation_id()}), cx)
                        })))
                    })
                    .child(
                        item("follow", "eye", if session.followed { t("Unfollow", "取消关注") } else { t("Follow", "关注") }, p, false, false).on_click(cx.listener(move |this, _, _, cx| {
                            this.send("session.update", json!({"sessionId": follow.id, "followed": !follow.followed, "operationId": operation_id()}), cx)
                        })),
                    )
                    .child(
                        item("bookmark", "bookmark", if session.bookmarked { t("Remove bookmark", "移除书签") } else { t("Bookmark", "添加书签") }, p, false, false)
                            .on_click(cx.listener(move |this, _, _, cx| this.organize(&mark, json!({"bookmarked": !mark.bookmarked}), cx))),
                    )
                    .child(item("rename", "pencil", t("Rename session", "重命名会话"), p, false, false).on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_rename(Some(rename_id.clone()), None, rename_title.clone(), window, cx)
                    })))
                    .child(note(t("Local catalogue only; files and Agent CLI history are retained.", "仅本应用归档，不影响磁盘或 Agent CLI"), p))
            }
            MenuTarget::Project(id) => {
                let project = self.projects.iter().find(|p| p.id == id)?.clone();
                let (copy_path, open_path, terminal_project, rename_id, pin_id) = (project.path.clone(), project.path.clone(), id.clone(), id.clone(), id.clone());
                let name = project.name.clone();
                frame("project-menu", at, p)
                    .child(label(project.name.clone(), p))
                    .child(item("copy-path", "copy", t("Copy directory path", "复制目录路径"), p, false, false).on_click(cx.listener(move |this, _, _, cx| this.copy(display_path(&copy_path), cx))))
                    .child(item("open-folder", "folder", t("Open directory", "查看目录"), p, false, false).on_click(cx.listener(move |this, _, _, cx| this.open_folder(open_path.clone(), cx))))
                    .child(item("rename", "pencil", t("Rename project", "重命名项目"), p, false, false).on_click(cx.listener(move |this, _, window, cx| {
                        this.begin_rename(None, Some(rename_id.clone()), name.clone(), window, cx)
                    })))
                    .child(item("pin", if project.pinned { "pin-off" } else { "pin" }, if project.pinned { t("Unpin project", "取消置顶") } else { t("Pin project to the top", "置顶项目") }, p, false, false).on_click(cx.listener(move |this, _, _, cx| this.pin_project(pin_id.clone(), cx))))
                    .child(separator(p))
                    .child(item("new-terminal", "plus", t("New terminal", "新建终端"), p, false, false).on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.new_terminal(terminal_project.clone(), None, cx);
                    })))
            }
            MenuTarget::Branch { project_id, path, name } => {
                let (copy_path, open_path, branch, terminal_path) = (path.clone(), path.clone(), name.clone(), path.clone());
                frame("branch-menu", at, p)
                    .child(label(name.clone(), p))
                    .child(item("copy-path", "copy", t("Copy directory path", "复制目录路径"), p, false, false).on_click(cx.listener(move |this, _, _, cx| this.copy(display_path(&copy_path), cx))))
                    .child(item("copy-branch", "git-branch", t("Copy branch name", "复制分支名"), p, false, false).on_click(cx.listener(move |this, _, _, cx| this.copy(branch.clone(), cx))))
                    .child(item("open-folder", "folder", t("Open directory", "查看目录"), p, false, false).on_click(cx.listener(move |this, _, _, cx| this.open_folder(open_path.clone(), cx))))
                    .child(separator(p))
                    .child(item("new-terminal", "plus", t("New terminal", "新建终端"), p, false, false).on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.new_terminal(project_id.clone(), Some(terminal_path.clone()), cx);
                    })))
            }
        };
        Some(
            div()
                .id("menu-scrim")
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
                .child(card)
                .into_any_element(),
        )
    }

    /// 新建终端 in a project or one of its worktrees (`session.create` with the shell provider), opened as a tab.
    fn new_terminal(&mut self, project_id: String, path: Option<String>, cx: &mut Context<Self>) {
        let cwd = path.or_else(|| self.projects.iter().find(|p| p.id == project_id).map(|p| p.path.clone()));
        let Some(cwd) = cwd else { return };
        let request = self.store.read(cx).request(
            "session.create",
            json!({"projectId": project_id, "cwd": cwd, "provider": "shell", "mode": "terminal", "operationId": operation_id()}),
        );
        let store = self.store.clone();
        cx.spawn(async move |this, cx| match request.await {
            Ok(value) => {
                if let Ok(session) = serde_json::from_value::<Session>(value) {
                    let id = session.id.clone();
                    store.update(cx, |store, cx| {
                        if store.session(&id).is_none() {
                            store.sessions.push(session);
                        }
                        store.reload_soon(cx);
                    });
                    let _ = this.update(cx, |this, cx| this.created(id, cx));
                }
            }
            Err(error) => {
                let _ = this.update(cx, |this, cx| this.show_issue(error.message, cx));
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.dialog.as_ref()?;
        let p = self.p;
        let zh = self.zh;
        let t = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let button = |id: &'static str, text: &'static str, primary: bool, danger: bool| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(12.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .text_size(px(12.5))
                .cursor_pointer()
                .map(|this| match (primary, danger) {
                    (_, true) => this.bg(rgb(0xff453a)).text_color(rgb(0xffffff)),
                    (true, _) => this.bg(p.primary).text_color(rgb(0xffffff)),
                    _ => this.bg(p.control).text_color(p.text),
                })
                .child(text)
        };
        let (title, body, footer): (&str, AnyElement, AnyElement) = match dialog {
            Dialog::AddProject { path, input, busy, issue, .. } => (
                t("Add project", "添加项目"),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(p.muted).child(t("Choose a local directory. No command is started automatically.", "选择本地目录，不会自动运行命令。")))
                    .child(div().text_size(px(11.5)).text_color(p.faint).child(t("Directory", "目录路径")))
                    .child(div().font_family(crate::MONO_FONT).text_size(px(12.)).text_color(p.text).child(SharedString::from(display_path(path))))
                    .child(div().text_size(px(11.5)).text_color(p.faint).child(t("Name", "名称")))
                    .child(Input::new(input))
                    .when_some(issue.clone(), |this, issue| this.child(div().text_size(px(12.)).text_color(rgb(0xff453a)).child(SharedString::from(issue))))
                    .into_any_element(),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("dialog-cancel", t("Cancel", "取消"), false, false).on_click(cx.listener(|this, _, _, cx| {
                        this.dialog = None;
                        cx.notify();
                    })))
                    .child(
                        button("dialog-add", if *busy { t("Adding…", "正在添加…") } else { t("Add project", "添加项目") }, true, false)
                            .on_click(cx.listener(|this, _, _, cx| this.save_project(cx))),
                    )
                    .into_any_element(),
            ),
            Dialog::Rename { session, input, busy, issue, .. } => (
                if session.is_some() { t("Rename session", "重命名会话") } else { t("Rename project", "重命名项目") },
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(p.muted).child(t("Update the display name in ThreadTerm.", "更新 ThreadTerm 中的显示名称。")))
                    .child(Input::new(input))
                    .when_some(issue.clone(), |this, issue| this.child(div().text_size(px(12.)).text_color(rgb(0xff453a)).child(SharedString::from(issue))))
                    .into_any_element(),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("dialog-cancel", t("Cancel", "取消"), false, false).on_click(cx.listener(|this, _, _, cx| {
                        this.dialog = None;
                        cx.notify();
                    })))
                    .child(button("dialog-save", t("Save", "保存"), true, false).when(*busy, |this| this.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.save_rename(cx))))
                    .into_any_element(),
            ),
            Dialog::Delete { title, active, busy, issue, .. } => (
                if *active { t("End sessions before deleting", "会话需要结束后才可删除") } else { t("Delete catalogue entry", "删除目录记录") },
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(p.text)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(title.clone())))
                    .child(if *active {
                        t("This session is active and will be ended before its catalogue entry is removed.", "此会话仍在活动，结束后会删除该目录记录。")
                    } else {
                        t("Remove this entry from the ThreadTerm catalogue.", "从 ThreadTerm 目录中删除此记录。")
                    })
                    .child(div().text_size(px(12.)).text_color(p.muted).child(t(
                        "Files and Agent CLI history are retained. Only this catalogue record is removed.",
                        "磁盘文件和 Agent CLI 历史会保留；仅删除本应用中的目录记录。",
                    )))
                    .when_some(issue.clone(), |this, issue| this.child(div().text_size(px(12.)).text_color(rgb(0xff453a)).child(SharedString::from(issue))))
                    .into_any_element(),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("dialog-cancel", t("Cancel", "取消"), false, false).on_click(cx.listener(|this, _, _, cx| {
                        this.dialog = None;
                        cx.notify();
                    })))
                    .child(
                        button("dialog-delete", if *active { t("End and delete", "结束并删除") } else { t("Confirm delete", "确认删除") }, false, true)
                            .when(*busy, |this| this.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_delete(cx))),
                    )
                    .into_any_element(),
            ),
        };
        Some(
            div()
                .id("dialog-scrim")
                .absolute()
                .inset_0()
                .bg(hsla(0., 0., 0., 0.35))
                .flex()
                .justify_center()
                .items_start()
                .pt(px(140.))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    let busy = matches!(
                        this.dialog,
                        Some(Dialog::Rename { busy: true, .. } | Dialog::Delete { busy: true, .. } | Dialog::AddProject { busy: true, .. })
                    );
                    if !busy {
                        this.dialog = None;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .id("dialog")
                        .w(px(400.))
                        .p(px(18.))
                        .rounded(px(12.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title))
                        .child(body)
                        .child(div().flex().justify_end().child(footer)),
                )
                .into_any_element(),
        )
    }

    /// A refused menu action, in the bottom-left corner for a few seconds.
    pub(super) fn render_issue(&self) -> Option<AnyElement> {
        let issue = self.menu_issue.clone()?;
        let p = self.p;
        Some(
            div()
                .absolute()
                .left(px(260.))
                .bottom(px(16.))
                .max_w(px(420.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(p.raised)
                .border_1()
                .border_color(rgb(0xff453a))
                .text_size(px(12.5))
                .text_color(p.text)
                .child(SharedString::from(issue))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{display_path, release_blocked};
    use threadterm_client::protocol::Session;

    fn session(value: serde_json::Value) -> Session {
        let mut base = serde_json::json!({"id": "s", "title": "t", "provider": "codex", "mode": "chat", "status": "idle"});
        base.as_object_mut().unwrap().extend(value.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn release_follows_the_desktop_rules() {
        let idle = session(serde_json::json!({"nativeId": "n"}));
        assert_eq!(release_blocked(&idle, &[], true), None);
        assert_eq!(release_blocked(&session(serde_json::json!({})), &[], true).as_deref(), Some("此会话之后无法继续，所以不能停止。"));
        assert_eq!(release_blocked(&session(serde_json::json!({"status": "running", "nativeId": "n"})), &[], true).as_deref(), Some("此会话正在工作或在等待你的处理。"));
        assert_eq!(release_blocked(&session(serde_json::json!({"status": "exited"})), &[], false).as_deref(), Some("The session is not running."));
    }

    #[test]
    fn paths_are_copied_without_the_verbatim_prefix() {
        assert_eq!(display_path(r"\\?\D:\project\x"), r"D:\project\x");
        assert_eq!(display_path("D:/a"), "D:/a");
    }
}

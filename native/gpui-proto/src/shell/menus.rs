//! The sidebar's right-click menus (`CatalogActions.tsx`): a session's, a project's and a branch's, with the rename
//! and delete dialogs they open. Catalogue changes read the entry's current revision first, as the desktop does, so a
//! session settled and restored before is not refused as stale.
//!
//! Export, repair, project discovery and catalogue actions intentionally stay
//! here so their confirmation and scope checks match the menus that expose them.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::time::Duration;
use threadterm_client::protocol::{ChatItem, ChatSnapshot, ProviderCapability, Session};
use threadterm_workbench::Scope as WbScope;

use super::Shell;
use crate::icon;
use crate::new_session::DraftScope;
use crate::palette::Palette;
use crate::store::operation_id;
use threadterm_mac as mac;

/// What a right-click opened: a session, a project or a branch (worktree path), and where.
#[derive(Clone, PartialEq, Eq)]
pub enum MenuTarget {
    Session(String),
    Tab(String),
    Project(String),
    ProjectCreate(String),
    Branch {
        project_id: String,
        path: String,
        name: String,
    },
}

pub(super) enum Dialog {
    /// 添加项目 (`AddProjectDialog.tsx`): the folder picked, and its display name (the folder's, until edited).
    AddProject {
        path: String,
        input: Entity<InputState>,
        busy: bool,
        issue: Option<String>,
        _sub: Subscription,
    },
    Rename {
        session: Option<String>,
        project: Option<String>,
        input: Entity<InputState>,
        busy: bool,
        issue: Option<String>,
        _sub: Subscription,
    },
    Delete {
        id: String,
        title: String,
        active: bool,
        busy: bool,
        issue: Option<String>,
    },
    Handoff(Entity<super::handoff::HandoffDialog>),
    CatalogueVisibility {
        kind: &'static str,
        id: String,
        title: String,
        visibility: &'static str,
        project_id: Option<String>,
        worktree_path: Option<String>,
        sessions: Vec<(String, String)>,
        busy: bool,
        issue: Option<String>,
    },
    Repair {
        id: String,
        title: String,
        busy: bool,
        issue: Option<String>,
    },
    /// Quit with sessions still open (#81, `quitConfirmation.ts`): stopping the runtime stops them.
    Quit {
        busy: bool,
        issue: Option<String>,
    },
    Discover {
        project_id: String,
        path: String,
        worktrees: Vec<(String, String, bool)>,
    },
}

fn markdown_title(title: &str) -> String {
    title.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_")
}

fn chat_markdown(session: &Session, items: &[ChatItem]) -> String {
    let mut out = format!("# {}\n\n", session.title);
    out.push_str(&format!(
        "- Provider: {}\n- Created: {}\n\n",
        session.provider, session.created_at
    ));
    for item in items {
        let role = match item.role.as_str() {
            "user" => "User",
            "assistant" => "Assistant",
            "tool" => "Tool",
            _ => "System",
        };
        out.push_str(&format!("## {role}\n\n"));
        for part in &item.parts {
            if let Some(text) = part.text.as_deref().filter(|text| !text.trim().is_empty()) {
                if part.kind == "thinking" {
                    out.push_str("<details><summary>Thinking</summary>\n\n");
                }
                out.push_str(text.trim());
                out.push_str("\n\n");
                if part.kind == "thinking" {
                    out.push_str("</details>\n\n");
                }
            } else if part.kind == "tool" {
                let name = part.tool_name.as_deref().unwrap_or("tool");
                out.push_str(&format!(
                    "`{name}`{}\n\n",
                    part.status
                        .as_deref()
                        .map(|status| format!(" · {status}"))
                        .unwrap_or_default()
                ));
            }
        }
    }
    out
}

/// `sessionRelease.ts::LIVE_SESSION_STATUSES`.
pub(super) fn live(session: &Session) -> bool {
    !session.read_only
        && matches!(
            session.status.as_str(),
            "starting" | "running" | "idle" | "waiting"
        )
}

fn idle_menu_label(result: &Value, zh: bool) -> Option<String> {
    let rows = result["sessions"].as_array()?;
    let idle = rows.iter().filter(|row| row["idle"] == true);
    let count = idle.clone().count();
    if count == 0 {
        return None;
    }
    let memory = result["memoryBytes"].as_u64().map(|_| {
        let bytes = idle
            .map(|row| row["memoryBytes"].as_u64().unwrap_or(0))
            .sum::<u64>();
        match bytes {
            0..1024 => format!("{bytes} B"),
            1024..1048576 => format!("{:.1} KB", bytes as f64 / 1024.),
            1048576..1073741824 => format!("{:.1} MB", bytes as f64 / 1048576.),
            _ => format!("{:.1} GB", bytes as f64 / 1073741824.),
        }
    });
    let memory = memory.map(|size| format!(" · {size}")).unwrap_or_default();
    Some(if zh {
        format!("停止空闲会话（{count}{memory}）")
    } else {
        format!("Stop idle sessions ({count}{memory})")
    })
}

/// `releaseBlockedReason`: why 停止（释放资源） is unavailable, if it is.
pub fn release_blocked(
    session: &Session,
    providers: &[ProviderCapability],
    zh: bool,
) -> Option<String> {
    let text = |en: &str, cn: &str| Some(if zh { cn.to_owned() } else { en.to_owned() });
    if !live(session) {
        return text("The session is not running.", "此会话未在运行。");
    }
    let activity = session
        .activity
        .as_ref()
        .map(|a| a.state.as_str())
        .unwrap_or_default();
    if session.status == "starting"
        || (session.mode == "chat" && matches!(session.status.as_str(), "running" | "waiting"))
        || matches!(
            activity,
            "running" | "awaiting_approval" | "awaiting_parent"
        )
    {
        return text(
            "This session is working or waiting for your answer.",
            "此会话正在工作或在等待你的处理。",
        );
    }
    if session.native_id.is_none() {
        return text(
            "This session could not be continued later, so it cannot be stopped.",
            "此会话之后无法继续，所以不能停止。",
        );
    }
    let capability = providers.iter().find(|p| p.id == session.provider)?;
    if session.mode == "terminal" && capability.terminal_resume_capture.as_deref() == Some("none") {
        return text(
            "This tool cannot continue a terminal later, so it cannot be stopped.",
            "此工具之后无法继续终端，所以不能停止。",
        );
    }
    None
}

/// `releaseErrorText`: a refused stop in the reader's language, never the runtime code.
fn release_error(message: &str, zh: bool) -> String {
    const REASONS: &[(&str, &str, &str)] = &[
        (
            "working or waiting for your answer",
            "This session is working or waiting for your answer.",
            "此会话正在工作或在等待你的处理。",
        ),
        (
            "pending request",
            "Answer or dismiss its pending request first.",
            "请先回答或关闭它待处理的请求。",
        ),
        (
            "queued messages",
            "Send or remove its queued messages first.",
            "请先发送或删除它排队中的消息。",
        ),
        (
            "background task",
            "A background task is still running. Stop it first.",
            "后台任务仍在运行，请先停止它。",
        ),
        (
            "the session is busy",
            "This session is busy right now.",
            "此会话正忙。",
        ),
        (
            "read-only history",
            "Read-only history has nothing to stop.",
            "只读历史记录无需停止。",
        ),
        (
            "no native session id",
            "This session could not be continued later, so it cannot be stopped.",
            "此会话之后无法继续，所以不能停止。",
        ),
        (
            "cannot resume a terminal",
            "This tool cannot continue a terminal later, so it cannot be stopped.",
            "此工具之后无法继续终端，所以不能停止。",
        ),
    ];
    let lower = message.to_lowercase();
    match REASONS.iter().find(|(needle, _, _)| lower.contains(needle)) {
        Some((_, en, cn)) => if zh { cn } else { en }.to_string(),
        None => if zh {
            "此会话现在无法停止。"
        } else {
            "This session can't be stopped right now."
        }
        .to_owned(),
    }
}

/// The path a user copies or opens: never the runtime's extended-length `\\?\` form.
pub fn display_path(path: &str) -> String {
    path.strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"))
        .unwrap_or(path)
        .to_owned()
}

fn frame(id: &'static str, viewport: Size<Pixels>, p: Palette) -> Stateful<Div> {
    menu_frame(id, p)
        .max_w((viewport.width - px(16.)).max(px(0.)))
        .max_h((viewport.height - px(16.)).max(px(0.)))
}

fn menu_frame(id: &'static str, p: Palette) -> Stateful<Div> {
    mac::menu(p.into())
        .id(id)
        .accessibility_id(id)
        .role(Role::Menu)
        .w(px(280.))
        .overflow_y_scroll()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn close_other_tabs_enabled(tab_count: usize) -> bool {
    tab_count > 1
}

fn item(
    key: &str,
    glyph: &str,
    label: &str,
    p: Palette,
    danger: bool,
    disabled: bool,
) -> gpui_kit::base::Button {
    item_with_state(key, glyph, label, p, danger, disabled, false)
}

fn item_with_state(
    key: &str,
    glyph: &str,
    label: &str,
    p: Palette,
    danger: bool,
    disabled: bool,
    active: bool,
) -> gpui_kit::base::Button {
    let t: mac::Tokens = p.into();
    // The supplied danger token is a button fill. Menu ink needs a darker
    // light-theme red and a brighter dark-theme red to keep 4.5:1 on both
    // opaque menu materials.
    let danger_ink = if p.dark {
        p.danger.blend(white().opacity(0.25))
    } else {
        t.danger_fill()
    };
    let color = if active {
        p.on_accent
    } else if danger {
        danger_ink
    } else {
        p.text
    };
    let icon_color = if danger { danger_ink } else { p.muted };
    let icon = icon(glyph, 15., icon_color).relative().top(px(1.));
    let icon = if disabled {
        icon
    } else {
        mac::menu_ink(icon, icon_color, active)
    };
    mac::menu_item(
        SharedString::from(format!("menu-{key}")),
        SharedString::from(label.to_owned()),
        t,
        active,
        disabled,
    )
    .accessibility_id(SharedString::from(format!("menu-{key}")))
    .aria_label(SharedString::from(label.to_owned()))
    .text_color(color)
    .gap(px(9.))
    .child(icon)
    .child(SharedString::from(label.to_owned()))
}

fn separator(p: Palette) -> Div {
    mac::separator(p.into())
}

fn label(text: String, p: Palette) -> Div {
    mac::menu_header(text, p.into()).truncate()
}

fn note(text: &str, p: Palette) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .py(px(4.))
        .text_size(px(11.))
        .text_color(p.faint)
        .child(SharedString::from(text.to_owned()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionAction {
    Open,
    Rename,
    Details,
    Pin,
    Follow,
    Run,
    Browser,
    Group,
    Device,
    Settle,
    Stop,
    Repair,
    Delete,
}

const SESSION_ACTIONS: [SessionAction; 13] = {
    use SessionAction::*;
    [
        Open,
        Rename,
        Details,
        Pin,
        Follow,
        Run,
        Browser,
        Group,
        Device,
        Settle,
        Stop,
        Repair,
        Delete,
    ]
};

/// The header, tabs and catalogue use one menu. Its overlay supplies the viewport bounds.
pub fn session_menu(shell: &Shell, session_id: &str, cx: &mut Context<Shell>) -> Stateful<Div> {
    use SessionAction::*;
    let p = shell.p;
    let mut card = menu_frame("session-menu", p).track_scroll(&shell.menu_scroll);
    let Some(session) = shell.sessions.iter().find(|s| s.id == session_id) else {
        return card;
    };
    let archived = shell.store.read(cx).page_visibility(session) == "archived";
    for (index, action) in SESSION_ACTIONS.into_iter().enumerate() {
        let (key, glyph, cn, en, shortcut) = match action {
            Open => ("open", "message-square", "打开", "Open", "Enter"),
            Rename => ("rename", "square-pen", "重命名", "Rename", "F2"),
            Details => (
                "details",
                "info",
                "会话详情",
                "Session details",
                "Alt Enter",
            ),
            Pin if session.pinned => ("pin", "pin", "取消固定到侧栏", "Unpin from sidebar", ""),
            Pin => ("pin", "pin", "固定到侧栏", "Pin to sidebar", ""),
            Follow if session.followed => (
                "follow",
                "bell",
                "取消关注关键进展",
                "Unfollow key updates",
                "",
            ),
            Follow => ("follow", "bell", "关注关键进展", "Follow key updates", ""),
            Run => ("run", "play", "在此运行…", "Run here…", ""),
            Browser => (
                "browser",
                "globe",
                "打开浏览器…",
                "Open browser…",
                "Ctrl Alt /",
            ),
            Group if session.group.is_some() => ("group", "users", "打开群聊", "Open group chat", ""),
            Group => ("group", "users", "转为群聊…", "Convert to group chat…", ""),
            Device => (
                "other-device",
                "monitor",
                "在其他设备打开…",
                "Open on another device…",
                "",
            ),
            Settle if archived => ("unsettle", "undo-2", "回到列表", "Back to the list", ""),
            Settle => ("settle", "check", "收尾", "Settle", "Ctrl Shift A"),
            Stop => ("release", "circle-stop", "停止进程", "Stop process", ""),
            Repair => (
                "repair",
                "wrench",
                "修复原生历史…",
                "Repair native history…",
                "",
            ),
            Delete => ("delete", "trash-2", "删除记录…", "Delete record…", ""),
        };
        if matches!(action, Run | Settle | Repair | Delete) {
            card = card.child(separator(p));
        }
        let id = session.id.clone();
        let disabled = (action == Stop && !live(session))
            || (action == Repair
                && (session.mode != "chat" || shell.store.read(cx).epoch(&id).is_none()))
            || (action == Run
                && session.project_id.is_none()
                && !shell.chosen_folders.contains_key(&id));
        card = card.child(
            item_with_state(
                key,
                glyph,
                if shell.zh { cn } else { en },
                p,
                action == Delete,
                disabled,
                shell.menu_index == Some(index),
            )
            .when(!shortcut.is_empty(), |b| {
                b.child(div().flex_1()).child(mac::shortcut(
                    shortcut,
                    p.into(),
                    shell.menu_index == Some(index),
                ))
            })
            .when(!disabled, |b| {
                b.on_click(cx.listener(move |shell, _, window, cx| {
                    shell.apply_session_menu_action(&id, action, window, cx);
                }))
            }),
        );
    }
    card
}

impl Shell {
    pub(super) fn open_session_menu(
        &mut self,
        id: &str,
        at: impl Into<mac::MenuPosition>,
        cx: &mut Context<Self>,
    ) {
        self.open_catalogue_menu(MenuTarget::Session(id.to_owned()), at, cx);
    }

    pub(super) fn open_tab_menu(
        &mut self,
        id: &str,
        at: impl Into<mac::MenuPosition>,
        cx: &mut Context<Self>,
    ) {
        self.open_catalogue_menu(MenuTarget::Tab(id.to_owned()), at, cx);
    }

    fn apply_session_menu_action(
        &mut self,
        id: &str,
        action: SessionAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use SessionAction::*;
        let Some(s) = self.sessions.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        self.menu = None;
        match action {
            Open => self.open_session(s.id, window, cx),
            Rename => self.begin_rename(Some(s.id), None, s.title, window, cx),
            Pin => self.organize(&s, json!({"pinned": !s.pinned}), cx),
            Follow => self.send(
                "session.update",
                json!({"sessionId": id, "followed": !s.followed, "operationId": operation_id()}),
                cx,
            ),
            Run if s.project_id.is_none() && !self.chosen_folders.contains_key(&s.id) => {
                self.show_issue(
                    if self.zh {
                        "请先为此会话选择文件夹。".into()
                    } else {
                        "Choose a folder for this session first.".into()
                    },
                    cx,
                );
            }
            Run => {
                self.open_session(s.id.clone(), window, cx);
                self.open_surface(
                    super::right_panel::Surface::Terminal {
                        session_id: (s.mode == "terminal").then_some(s.id),
                    },
                    window,
                    cx,
                );
            }
            Browser => {
                self.open_session(s.id, window, cx);
                self.open_session_browser(window, cx);
            }
            Group if s.group.is_some() => self.open_group(&s.group.unwrap().id, window, cx),
            Group => self.start_group(s.project_id, Some(s.id), window, cx),
            Device => {
                self.open_handoff(&s, window, cx);
            }
            Details => {
                self.open_session(s.id, window, cx);
                self.open_surface(super::right_panel::Surface::Details, window, cx);
            }
            Settle if self.store.read(cx).page_visibility(&s) == "archived" => {
                self.unsettle(id, cx)
            }
            Settle => self.settle(id, cx),
            Stop if live(&s) => self.send(
                "session.stop",
                json!({"sessionId": id, "force": true, "operationId": operation_id()}),
                cx,
            ),
            Stop => {}
            Repair => self.repair_chat(s.id, cx),
            Delete => {
                self.dialog = Some(Dialog::Delete {
                    active: live(&s),
                    id: s.id,
                    title: s.title,
                    busy: false,
                    issue: None,
                })
            }
        }
        if self.dialog.is_some() {
            // Input sheets select their field first; the non-input sheets
            // begin on their first enabled action instead of the covered page.
            self.cycle_catalogue_dialog_focus(false, window, cx);
        }
        cx.notify();
    }

    pub(super) fn catalogue_menu_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dialog.is_some() {
            if e.keystroke.key == "tab"
                && let Some(Dialog::Handoff(view)) = &self.dialog
            {
                view.update(cx, |view, cx| {
                    view.cycle_focus(e.keystroke.modifiers.shift, window, cx)
                });
                cx.stop_propagation();
                return true;
            }
            if e.keystroke.key == "tab" {
                self.cycle_catalogue_dialog_focus(e.keystroke.modifiers.shift, window, cx);
                cx.stop_propagation();
                return true;
            }
            if e.keystroke.key == "escape" {
                let busy = matches!(
                    self.dialog,
                    Some(
                        Dialog::Rename { busy: true, .. }
                            | Dialog::Delete { busy: true, .. }
                            | Dialog::CatalogueVisibility { busy: true, .. }
                            | Dialog::AddProject { busy: true, .. }
                            | Dialog::Repair { busy: true, .. }
                            | Dialog::Quit { busy: true, .. }
                    )
                );
                if !busy {
                    self.dialog = None;
                    self.restore_focus(window, cx);
                    cx.notify();
                }
                cx.stop_propagation();
                return true;
            }
            return false;
        }
        let key = &e.keystroke;
        let Some((target, _)) = self.menu.clone() else {
            if self.covered() || !self.catalogue_state.tree_focus.is_focused(window) {
                return false;
            }
            let action = match key.key.as_str() {
                "f2" => SessionAction::Rename,
                "enter" if key.modifiers.alt && !key.modifiers.control && !key.modifiers.shift => {
                    SessionAction::Details
                }
                "/" | "slash"
                    if key.modifiers.control && key.modifiers.alt && !key.modifiers.shift =>
                {
                    SessionAction::Browser
                }
                "a" if key.modifiers.control && key.modifiers.shift && !key.modifiers.alt => {
                    SessionAction::Settle
                }
                _ => return false,
            };
            if let Some(id) = self.catalogue_state.focused_session().map(str::to_owned) {
                self.apply_session_menu_action(&id, action, window, cx);
                cx.stop_propagation();
                return true;
            }
            return false;
        };
        if key.key == "escape" {
            self.menu = None;
            self.restore_focus(window, cx);
        } else if let MenuTarget::Session(id) = target {
            let n = SESSION_ACTIONS.len();
            match key.key.as_str() {
                "up" | "down" | "tab" => {
                    let backwards = key.key == "up" || (key.key == "tab" && key.modifiers.shift);
                    let index = self
                        .menu_index
                        .map_or(if backwards { n - 1 } else { 0 }, |i| {
                            if backwards {
                                (i + n - 1) % n
                            } else {
                                (i + 1) % n
                            }
                        });
                    self.menu_index = Some(index);
                    self.menu_scroll.scroll_to_item(
                        index + [5, 9, 12].iter().filter(|&&at| at <= index).count(),
                    );
                }
                "enter" | "space" => self.apply_session_menu_action(
                    &id,
                    SESSION_ACTIONS[self.menu_index.unwrap_or(0)],
                    window,
                    cx,
                ),
                "f2" => self.apply_session_menu_action(&id, SessionAction::Rename, window, cx),
                "a" if key.modifiers.control && key.modifiers.shift => {
                    self.apply_session_menu_action(&id, SessionAction::Settle, window, cx)
                }
                _ => return false,
            }
        } else {
            match key.key.as_str() {
                "up" => window.focus_prev(cx),
                "down" => window.focus_next(cx),
                _ => return false,
            }
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    /// `tab_group` orders the sheet relative to its neighbours but is not a
    /// modal trap. Keep the small generic-sheet control set explicit so Tab
    /// and Shift+Tab never reach the obscured catalogue.
    fn cycle_catalogue_dialog_focus(
        &self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.dialog.as_ref() else { return };
        let mut controls = Vec::with_capacity(3);
        match dialog {
            Dialog::AddProject { path, input, busy, .. } => {
                if path.is_empty() && !busy { controls.push(self.dialog_action_focus.clone()); }
                controls.push(input.read(cx).focus_handle(cx));
                controls.push(self.dialog_cancel_focus.clone());
                if !path.is_empty() && !busy { controls.push(self.dialog_primary_focus.clone()); }
            }
            Dialog::Rename { input, busy, .. } => {
                controls.push(input.read(cx).focus_handle(cx));
                controls.push(self.dialog_cancel_focus.clone());
                if !busy { controls.push(self.dialog_primary_focus.clone()); }
            }
            Dialog::Discover { .. } => {
                controls.push(self.dialog_action_focus.clone());
                controls.push(self.dialog_cancel_focus.clone());
            }
            Dialog::Delete { busy, .. }
            | Dialog::CatalogueVisibility { busy, .. }
            | Dialog::Repair { busy, .. }
            | Dialog::Quit { busy, .. } => {
                controls.push(self.dialog_cancel_focus.clone());
                if !busy { controls.push(self.dialog_primary_focus.clone()); }
            }
            Dialog::Handoff(_) => return,
        }
        let Some(next) = (!controls.is_empty()).then(|| {
            let active = controls.iter().position(|handle| handle.is_focused(window));
            match (active, backwards) {
                (Some(index), true) => (index + controls.len() - 1) % controls.len(),
                (Some(index), false) => (index + 1) % controls.len(),
                (None, true) => controls.len() - 1,
                (None, false) => 0,
            }
        }) else { return };
        controls[next].focus(window, cx);
    }
}

impl Shell {
    pub(super) fn open_catalogue_menu(
        &mut self,
        target: MenuTarget,
        at: impl Into<mac::MenuPosition>,
        cx: &mut Context<Self>,
    ) {
        self.menu_request = self.menu_request.wrapping_add(1);
        self.menu_index = None;
        self.menu_scroll.scroll_to_top_of_item(0);
        self.menu_needs_focus = true;
        let generation = self.menu_request;
        self.menu_idle = None;
        let request = match &target {
            MenuTarget::Project(id) => Some(("session.processes", json!({"projectId": id}))),
            MenuTarget::Branch {
                project_id, path, ..
            } => Some((
                "session.processes",
                json!({"projectId": project_id, "worktreePath": path}),
            )),
            // A tab menu is intentionally local: it must not fetch or expose
            // the broader catalogue-management action set.
            MenuTarget::Session(_) | MenuTarget::Tab(_) | MenuTarget::ProjectCreate(_) => None,
        };
        self.menu = Some((target, at.into()));
        if let Some((method, params)) = request {
            let result = self.store.read(cx).request(method, params);
            cx.spawn(async move |this, cx| {
                if let Ok(result) = result.await {
                    let _ = this.update(cx, |this, cx| {
                        if this.menu.is_some() && this.menu_request == generation {
                            this.menu_idle = idle_menu_label(&result, this.zh);
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }
    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.menu = None;
        cx.notify();
    }

    fn open_folder(&mut self, path: String, cx: &mut Context<Self>) {
        let _ = std::process::Command::new("explorer")
            .arg(display_path(&path))
            .spawn();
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
                } else if error.message.contains("attention_not_actionable")
                    || error.message.contains("activity_revision_conflict")
                {
                    (if zh {
                        "会话状态已更新，请查看后重试。"
                    } else {
                        "Session status changed; review it and try again."
                    })
                    .to_owned()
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
        self.show_notice(text, false, cx);
    }

    pub(super) fn show_notice(&mut self, text: String, neutral: bool, cx: &mut Context<Self>) {
        self.neutral_notice = neutral;
        self.menu_issue = Some(text);
        self.menu_issue_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(6))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.menu_issue = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// `catalog.visibility.update` with the entry's current revision (`catalog.visibility.list`, else the session's
    /// organisation revision).
    pub(super) fn set_visibility(
        &mut self,
        kind: &'static str,
        ids: Vec<String>,
        visibility: &'static str,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.clone();
        let list = self
            .store
            .read(cx)
            .request("catalog.visibility.list", json!({}));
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

    pub(super) fn begin_rename(
        &mut self,
        session: Option<String>,
        project: Option<String>,
        current: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        self.dialog = Some(Dialog::Rename {
            session,
            project,
            input,
            busy: false,
            issue: None,
            _sub: sub,
        });
        cx.notify();
    }

    fn save_rename(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Rename {
            session,
            project,
            input,
            busy,
            ..
        }) = self.dialog.as_mut()
        else {
            return;
        };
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

    /// Add-project starts in the app sheet. Folder selection is a progressive
    /// action, so the owner window stays visually continuous until the user asks.
    pub(crate) fn add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_project(cx);
            }
        });
        self.dialog = Some(Dialog::AddProject {
            path: String::new(),
            input,
            busy: false,
            issue: None,
            _sub: sub,
        });
        cx.notify();
    }

    fn choose_project_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let path = path.to_string_lossy().to_string();
            let _ = this.update_in(cx, |this, window, cx| {
                let name = path
                    .trim_end_matches(['\\', '/'])
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                if let Some(Dialog::AddProject {
                    path: selected,
                    input,
                    issue,
                    ..
                }) = this.dialog.as_mut()
                {
                    *selected = path;
                    *issue = None;
                    input.update(cx, |input, cx| {
                        input.set_value(name, window, cx);
                        input.focus(window, cx);
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_project(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::AddProject {
            path, input, busy, ..
        }) = self.dialog.as_mut()
        else {
            return;
        };
        if *busy {
            return;
        }
        if path.is_empty() {
            if let Some(Dialog::AddProject { issue, .. }) = self.dialog.as_mut() {
                *issue = Some(
                    if self.zh {
                        "请先选择项目文件夹。"
                    } else {
                        "Choose a project folder first."
                    }
                    .into(),
                );
            }
            cx.notify();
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
                            *issue = Some(if error.message.is_empty() {
                                (if zh {
                                    "项目未添加。"
                                } else {
                                    "Project was not added."
                                })
                                .to_owned()
                            } else {
                                error.message
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn pin_project(&mut self, id: String, cx: &mut Context<Self>) {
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

    /// Reorder only within the desktop's pinned/unpinned group. The catalog is
    /// read immediately before writing so a concurrent catalog edit cannot
    /// accidentally overwrite a newer order.
    fn move_project(&mut self, id: String, direction: isize, cx: &mut Context<Self>) {
        self.menu = None;
        let catalog = self
            .store
            .read(cx)
            .request("project.catalog.list", json!({}));
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let Some(mut rows) = catalog.await.ok().and_then(|value| value.as_array().cloned()) else {
                return;
            };
            let Some(current) = rows.iter().find(|row| row.get("id").and_then(Value::as_str) == Some(id.as_str())).cloned() else {
                return;
            };
            let pinned = current.get("pinned").and_then(Value::as_bool).unwrap_or(false);
            rows.retain(|row| row.get("pinned").and_then(Value::as_bool).unwrap_or(false) == pinned);
            rows.sort_by(|a, b| a.get("sortOrder").and_then(Value::as_f64).partial_cmp(&b.get("sortOrder").and_then(Value::as_f64)).unwrap_or(std::cmp::Ordering::Equal));
            let Some(at) = rows.iter().position(|row| row.get("id").and_then(Value::as_str) == Some(id.as_str())) else { return };
            let target = at as isize + direction;
            if !(0..rows.len() as isize).contains(&target) { return; }
            rows.swap(at, target as usize);
            for (sort_order, row) in rows.iter().enumerate() {
                let Some(project_id) = row.get("id").and_then(Value::as_str) else { continue };
                if row.get("sortOrder").and_then(Value::as_i64) == Some(sort_order as i64) { continue; }
                let revision = row.get("revision").and_then(Value::as_i64).unwrap_or(0);
                let request = store.read_with(cx, |store, _| store.request("project.update", json!({"id": project_id, "sortOrder": sort_order, "expectedRevision": revision, "operationId": operation_id()})));
                if let Err(error) = request.await {
                    let _ = this.update(cx, |this, cx| this.show_issue(error.message, cx));
                    break;
                }
            }
            store.update(cx, |store, cx| store.reload_soon(cx));
        }).detach();
        cx.notify();
    }

    /// Repair needs the active lease, just as it does in the desktop client.
    /// The menu only offers it for an open, controlled chat.
    fn repair_chat(&mut self, id: String, cx: &mut Context<Self>) {
        self.menu = None;
        if self.store.read(cx).epoch(&id).is_none() {
            self.show_issue(
                if self.zh {
                    "请先打开并取得此对话的控制权，再修复。"
                } else {
                    "Open this chat and take control before repairing it."
                }
                .into(),
                cx,
            );
            return;
        };
        let title = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .map(|session| session.title.clone())
            .unwrap_or_else(|| id.clone());
        self.dialog = Some(Dialog::Repair {
            id,
            title,
            busy: false,
            issue: None,
        });
        cx.notify();
    }

    /// Quit from the tray (#81), as the desktop app's `requestQuit`: the window comes forward; with sessions still open
    /// (starting, running, idle or waiting) the user confirms that they stop; then the runtime stops with the app.
    pub(super) fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.dialog, Some(Dialog::Quit { .. })) {
            return;
        }
        let store = self.store.read(cx);
        let active = !quit_sessions(&store.sessions).is_empty();
        if active && store.client().is_some() {
            self.dialog = Some(Dialog::Quit { busy: false, issue: None });
            self.dialog_cancel_focus.focus(window, cx);
            cx.notify();
        } else {
            self.stop_runtime_and_quit(cx);
        }
    }

    /// `runtime.shutdown`, then quit once the runtime has closed the connection (at most 12 s, as the desktop waits
    /// for its pipe). Meanwhile the store neither reconnects nor starts the runtime again. Without a runtime the app
    /// just quits.
    pub(super) fn stop_runtime_and_quit(&mut self, cx: &mut Context<Self>) {
        if let Some(Dialog::Quit { busy: true, .. }) = self.dialog {
            return;
        }
        if let Some(Dialog::Quit { busy, issue }) = self.dialog.as_mut() {
            *busy = true;
            *issue = None;
        }
        let store = self.store.clone();
        let request = store.update(cx, |store, _| {
            store.client().is_some().then(|| {
                store.quitting = true;
                store.request("runtime.shutdown", json!({"operationId": operation_id()}))
            })
        });
        let Some(request) = request else {
            cx.quit();
            return;
        };
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let mut closed = store.read_with(cx, |store, _| store.client().is_none());
            if outcome.is_ok() {
                for _ in 0..120 {
                    if closed {
                        break;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                    closed = store.read_with(cx, |store, _| store.client().is_none());
                }
            }
            let _ = this.update(cx, |this, cx| {
                if closed {
                    cx.quit();
                    return;
                }
                // The runtime refused or kept running: say so and stay connected as before.
                let zh = this.zh;
                this.store.update(cx, |store, _| store.quitting = false);
                let message: String = if zh { "后台运行时没有退出，请稍后重试。" } else { "The background runtime did not exit. Try again." }.into();
                if let Some(Dialog::Quit { busy, issue }) = this.dialog.as_mut() {
                    *busy = false;
                    *issue = Some(message);
                } else {
                    this.dialog = Some(Dialog::Quit { busy: false, issue: Some(message) });
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_repair(&mut self, cx: &mut Context<Self>) {
        let Some((id, busy)) = self.dialog.as_ref().and_then(|dialog| match dialog {
            Dialog::Repair { id, busy, .. } => Some((id.clone(), *busy)),
            _ => None,
        }) else {
            return;
        };
        if busy {
            return;
        }
        let Some(lease_epoch) = self.store.read(cx).epoch(&id) else {
            let zh = self.zh;
            if let Some(Dialog::Repair { issue, .. }) = self.dialog.as_mut() {
                *issue = Some(
                    if zh {
                        "控制权已失效，请重新打开会话后再试。"
                    } else {
                        "Control was lost. Reopen the chat and try again."
                    }
                    .into(),
                );
            }
            cx.notify();
            return;
        };
        if let Some(Dialog::Repair { busy, .. }) = self.dialog.as_mut() {
            *busy = true;
        }
        let request = self.store.read(cx).request(
            "chat.repair",
            json!({"sessionId": id, "leaseEpoch": lease_epoch, "operationId": operation_id()}),
        );
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            store.update(cx, |store, cx| store.reload_soon(cx));
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(_) => this.dialog = None,
                    Err(error) => {
                        if let Some(Dialog::Repair { busy, issue, .. }) = this.dialog.as_mut() {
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

    fn export_chat(&mut self, session: Session, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(client) = self.store.read(cx).client() else {
            self.show_issue(
                if self.zh {
                    "未连接到运行时。"
                } else {
                    "The runtime is disconnected."
                }
                .into(),
                cx,
            );
            return;
        };
        let folder = session.worktree_path.clone().or_else(|| {
            self.projects
                .iter()
                .find(|p| Some(&p.id) == session.project_id.as_ref())
                .map(|p| p.path.clone())
        });
        let directory = folder
            .map(std::path::PathBuf::from)
            .filter(|p| !self.store.read(cx).is_peer() && p.is_dir())
            .or_else(|| std::env::var_os("USERPROFILE").map(std::path::PathBuf::from))
            .unwrap_or_default();
        let selected = cx.prompt_for_new_path(
            &directory,
            Some(&format!("{}.md", markdown_title(&session.title))),
        );
        let session_id = session.id.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = selected.await else {
                return;
            };
            let mut before = None;
            let mut items = Vec::new();
            loop {
                let mut request = json!({"sessionId": session_id});
                if let Some(cursor) = before.as_ref() {
                    request["before"] = json!(cursor);
                }
                let page = match client.call::<ChatSnapshot>("chat.snapshot", request).await {
                    Ok(page) => page,
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| this.show_issue(error.to_string(), cx));
                        return;
                    }
                };
                before = page.next_before.clone();
                let earlier = page.has_earlier;
                items.splice(0..0, page.items);
                if !earlier || before.is_none() {
                    break;
                }
            }
            let markdown = chat_markdown(&session, &items);
            let result = cx
                .background_spawn(async move {
                    use std::io::Write as _;
                    let write = || -> std::io::Result<()> {
                        let dir = path
                            .parent()
                            .ok_or_else(|| std::io::Error::other("Missing export folder"))?;
                        let mut file = tempfile::NamedTempFile::new_in(dir)?;
                        file.write_all(markdown.as_bytes())?;
                        file.flush()?;
                        file.persist(&path)?;
                        Ok(())
                    };
                    write().map_err(|error| error.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => this.show_issue(
                    if this.zh {
                        "已导出 Markdown。"
                    } else {
                        "Markdown exported."
                    }
                    .into(),
                    cx,
                ),
                Err(error) => this.show_issue(error, cx),
            });
        })
        .detach();
        cx.notify();
    }

    /// 删除 a session's catalogue entry; a live session is ended first (`session.stop`), as 结束并删除 does.
    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Delete {
            id, active, busy, ..
        }) = self.dialog.as_mut()
        else {
            return;
        };
        if *busy {
            return;
        }
        *busy = true;
        let (id, active) = (id.clone(), *active);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            if active {
                let stop = store.read_with(cx, |store, _| {
                    store.request(
                        "session.stop",
                        json!({"sessionId": id, "operationId": operation_id()}),
                    )
                });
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

    pub(super) fn render_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (target, at) = self.menu.clone()?;
        let project_create_trigger = match (&target, at) {
            (MenuTarget::ProjectCreate(_), mac::MenuPosition::Beside(bounds)) => Some(bounds),
            _ => None,
        };
        let viewport = window.viewport_size();
        let p = self.p;
        let zh = self.zh;
        let t = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let card = match target {
            MenuTarget::Session(id) => session_menu(self, &id, cx)
                .max_w((viewport.width - px(16.)).max(px(0.)))
                .max_h((viewport.height - px(16.)).max(px(0.))),
            MenuTarget::Tab(id) => {
                let close_tab = id.clone();
                let close_others = id.clone();
                let other_tabs = close_other_tabs_enabled(self.tabs.len());
                mac::menu(p.into())
                    .id("workspace-tab-menu")
                    .accessibility_id("workspace-tab-menu")
                    .role(Role::Menu)
                    .aria_label(t("Tab actions", "标签操作"))
                    .w(px(220.))
                    .child(
                        mac::menu_item(
                            "workspace-tab-close",
                            t("Close tab", "关闭标签"),
                            p.into(),
                            false,
                            false,
                        )
                        .child(mac::menu_ink(icon("x", 13., p.muted), p.muted, false))
                        .child(t("Close tab", "关闭标签"))
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                shell.menu = None;
                                shell.close_tab(&close_tab, window, cx);
                            },
                        )),
                    )
                    .child(
                        mac::menu_item(
                            "workspace-tab-close-others",
                            t("Close other tabs", "关闭其他标签"),
                            p.into(),
                            false,
                            !other_tabs,
                        )
                        .child(mac::menu_ink(icon("x", 13., p.muted), p.muted, false))
                        .child(t("Close other tabs", "关闭其他标签"))
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                if !close_other_tabs_enabled(shell.tabs.len()) {
                                    return;
                                }
                                let tabs = shell.tabs.clone();
                                shell.menu = None;
                                for tab in tabs.into_iter().filter(|tab| tab != &close_others) {
                                    shell.close_tab(&tab, window, cx);
                                }
                            },
                        )),
                    )
            }
            MenuTarget::ProjectCreate(id) => {
                let group = id.clone();
                frame("project-create-menu", viewport, p)
                    .w(px(184.))
                    .child(
                        item("project-create-session", "message-square", t("New session", "新建会话"), p, false, false)
                            .accessibility_id("project-create-session")
                            .tab_stop(true)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.menu = None;
                                this.open_new_draft(DraftScope {
                                    project_id: Some(id.clone()),
                                    ..Default::default()
                                }, window, cx);
                            })),
                    )
                    .child(
                        item("project-create-group", "users", t("New group chat", "新建群聊"), p, false, false)
                            .accessibility_id("project-create-group")
                            .tab_stop(true)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_group(Some(group.clone()), None, window, cx);
                            })),
                    )
            }
            MenuTarget::Project(id) => {
                let project = self.projects.iter().find(|p| p.id == id)?.clone();
                let local_machine = self.machine.is_none();
                let (copy_path, open_path, terminal_project, rename_id, pin_id) = (
                    project.path.clone(),
                    project.path.clone(),
                    id.clone(),
                    id.clone(),
                    id.clone(),
                );
                let name = project.name.clone();
                let archive_project = id.clone();
                let remove_project = id.clone();
                let release_project = id.clone();
                let move_up = id.clone();
                let move_down = id.clone();
                let archive_title = project.name.clone();
                let remove_title = project.name.clone();
                let project_scope = WbScope {
                    project_id: id.clone(),
                    worktree_path: None,
                };
                // `worktree.list` is the same source the desktop discovery sheet
                // presents. It is already refreshed with every catalog reload.
                let discovered: Vec<_> = self
                    .trees
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .map(|tree| {
                        (
                            tree.path.clone(),
                            tree.branch
                                .clone()
                                .unwrap_or_else(|| t("Local directory", "本地目录").to_owned()),
                            tree.missing,
                        )
                    })
                    .collect();
                let archived_trees: Vec<_> = self
                    .trees
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .filter(|tree| {
                        self.visibility
                            .get(&(String::from("worktree"), tree.id.clone()))
                            .is_some_and(|state| state == "archived")
                    })
                    .map(|tree| {
                        (
                            tree.id.clone(),
                            tree.branch
                                .clone()
                                .unwrap_or_else(|| t("Local directory", "本地目录").to_owned()),
                        )
                    })
                    .collect();

                let discover_project = id.clone();
                let discover_path = project.path.clone();
                let discover_worktrees = discovered.clone();
                frame("project-menu", viewport, p)
                    .child(label(project.name.clone(), p))
                    .child(item("open-project", "folder", t("Open project page", "打开项目页"), p, false, false).on_click(cx.listener(move |this, _, _, cx| {
                        this.open_catalogue(project_scope.clone(), cx);
                    })))
                    .child(
                        item(
                            "copy-path",
                            "copy",
                            t("Copy directory path", "复制目录路径"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.copy(display_path(&copy_path), cx)
                        })),
                    )
                    .when(local_machine, |menu| menu.child(
                        item(
                            "open-folder",
                            "folder",
                            t("Open directory", "查看目录"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_folder(open_path.clone(), cx)
                        })),
                    ))
                    .child(separator(p))
                    .child(item("refresh-project", "refresh-cw", t("Refresh directory status", "刷新目录状态"), p, false, false).on_click(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        this.store.update(cx, |store, cx| store.reload_soon(cx));
                        cx.notify();
                    })))
                    .child(item("discover-worktrees", "git-branch", t("Discover existing worktrees", "发现已有分支工作树"), p, false, false).on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        this.dialog = Some(Dialog::Discover { project_id: discover_project.clone(), path: discover_path.clone(), worktrees: discover_worktrees.clone() });
                        this.cycle_catalogue_dialog_focus(false, window, cx);
                        cx.notify();
                    })))
                    .child(
                        item(
                            "rename",
                            "pencil",
                            t("Rename project", "重命名项目"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.begin_rename(
                                    None,
                                    Some(rename_id.clone()),
                                    name.clone(),
                                    window,
                                    cx,
                                )
                            },
                        )),
                    )
                    .child(
                        item(
                            "pin",
                            if project.pinned { "pin-off" } else { "pin" },
                            if project.pinned {
                                t("Unpin project", "取消置顶")
                            } else {
                                t("Pin project to the top", "置顶项目")
                            },
                            p,
                            false,
                            false,
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.pin_project(pin_id.clone(), cx)),
                        ),
                    )
                    .child(item("move-project-up", "arrow-up", t("Move up", "向上移动"), p, false, false).on_click(cx.listener(move |this, _, _, cx| {
                        this.move_project(move_up.clone(), -1, cx);
                    })))
                    .child(item("move-project-down", "arrow-down", t("Move down", "向下移动"), p, false, false).on_click(cx.listener(move |this, _, _, cx| {
                        this.move_project(move_down.clone(), 1, cx);
                    })))
                    .child(separator(p))
                    .child(
                        item(
                            "new-terminal",
                            "plus",
                            t("New terminal", "新建终端"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.new_terminal(terminal_project.clone(), None, cx);
                        })),
                    )
                    .when_some(self.menu_idle.as_deref(), |card, summary| card.child(
                        item("stop-idle", "x", summary, p, false, false).on_click(cx.listener(move |this, _, _, cx| {
                            this.send("session.releaseIdle", json!({"projectId": release_project, "operationId": operation_id()}), cx);
                        }))
                    ))
                    .child(separator(p))
                    .child(item("archive-project", "archive", t("Archive", "归档"), p, false, false).on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_catalogue_visibility("project", archive_project.clone(), archive_title.clone(), "archived", Some(archive_project.clone()), None, window, cx);
                    })))
                    .child(item("delete-project", "trash-2", t("Delete", "删除"), p, true, false).on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_catalogue_visibility("project", remove_project.clone(), remove_title.clone(), "removed", Some(remove_project.clone()), None, window, cx);
                    })))
                    .when(!archived_trees.is_empty(), |card| {
                        card.child(separator(p))
                            .child(label(t("Archived branches", "归档的分支").to_owned(), p))
                            .children(archived_trees.into_iter().map(|(worktree, name)| {
                                item(&format!("restore-branch-{worktree}"), "git-branch", &name, p, false, false)
                                    .child(div().flex_1())
                                    .child(t("Restore", "恢复"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.menu = None;
                                        this.set_visibility("worktree", vec![worktree.clone()], "active", cx);
                                        cx.notify();
                                    }))
                            }))
                    })
            }
            MenuTarget::Branch {
                project_id,
                path,
                name,
            } => {
                let local_machine = self.machine.is_none();
                let (copy_path, open_path, branch, terminal_path, draft_path, run_path) = (
                    path.clone(),
                    path.clone(),
                    name.clone(),
                    path.clone(),
                    path.clone(),
                    path.clone(),
                );
                let draft_project = project_id.clone();
                let run_project = project_id.clone();
                let worktree_id = self.trees.get(&project_id).and_then(|trees| {
                    trees
                        .iter()
                        .find(|tree| {
                            crate::sidebar::canonical(&tree.path)
                                == crate::sidebar::canonical(&path)
                        })
                        .map(|tree| tree.id.clone())
                })?;
                let archive_worktree = worktree_id.clone();
                let remove_worktree = worktree_id;
                let idle_project = project_id.clone();
                let idle_path = path.clone();
                let archive_project = project_id.clone();
                let remove_project = project_id.clone();
                let archive_path = path.clone();
                let remove_path = path.clone();
                let archive_title = name.clone();
                let remove_title = name.clone();
                let branch_scope = WbScope {
                    project_id: project_id.clone(),
                    worktree_path: Some(path.clone()),
                };
                frame("branch-menu", viewport, p)
                    .child(label(name.clone(), p))
                    .child(
                        item(
                            "open-branch",
                            "git-branch",
                            t("Open branch page", "打开分支页"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_catalogue(branch_scope.clone(), cx);
                        })),
                    )
                    .child(
                        item(
                            "copy-path",
                            "copy",
                            t("Copy directory path", "复制目录路径"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.copy(display_path(&copy_path), cx)
                        })),
                    )
                    .child(
                        item(
                            "copy-branch",
                            "git-branch",
                            t("Copy branch name", "复制分支名"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.copy(branch.clone(), cx))),
                    )
                    .when(local_machine, |menu| menu.child(
                        item(
                            "open-folder",
                            "folder",
                            t("Open directory", "查看目录"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_folder(open_path.clone(), cx)
                        })),
                    ))
                    .child(
                        item(
                            "refresh-branch",
                            "refresh-cw",
                            t("Refresh directory status", "刷新目录状态"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            this.store.update(cx, |store, cx| store.reload_soon(cx));
                            cx.notify();
                        })),
                    )
                    .child(separator(p))
                    .child(
                        item("new-session", "square-pen", t("New session", "新会话"), p, false, false)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.menu = None;
                                this.open_new_draft(
                                    DraftScope {
                                        machine: Some(this.machine.as_ref().map_or("local", |m| &m.id).to_owned()),
                                        project_id: Some(draft_project.clone()),
                                        worktree_path: Some(draft_path.clone()),
                                        agent: None,
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        item(
                            "new-terminal",
                            "plus",
                            t("New terminal", "新建终端"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.new_terminal(project_id.clone(), Some(terminal_path.clone()), cx);
                        })),
                    )
                    .child(
                        item("run-here", "play", t("Run here…", "在此运行…"), p, false, false)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.run_here(run_project.clone(), run_path.clone(), window, cx);
                            })),
                    )
                    .child(separator(p))
                    .when_some(self.menu_idle.as_deref(), |card, summary| card.child(
                        item("stop-idle", "x", summary, p, false, false).on_click(cx.listener(move |this, _, _, cx| {
                            this.send("session.releaseIdle", json!({"projectId": idle_project, "worktreePath": idle_path, "operationId": operation_id()}), cx);
                        }))
                    ))
                    .child(
                        item(
                            "archive-branch",
                            "archive",
                            t("Archive", "归档"),
                            p,
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm_catalogue_visibility(
                                "worktree",
                                archive_worktree.clone(),
                                archive_title.clone(),
                                "archived",
                                Some(archive_project.clone()),
                                Some(archive_path.clone()),
                                window,
                                cx,
                            );
                        })),
                    )
                    .child(separator(p))
                    .child(
                        item(
                            "delete-branch",
                            "trash-2",
                            t("Delete", "删除"),
                            p,
                            true,
                            false,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm_catalogue_visibility(
                                "worktree",
                                remove_worktree.clone(),
                                remove_title.clone(),
                                "removed",
                                Some(remove_project.clone()),
                                Some(remove_path.clone()),
                                window,
                                cx,
                            );
                        })),
                    )
                    .child(note(
                        t(
                            "Local catalogue only; files and Agent CLI history are retained.",
                            "仅本应用归档，不影响磁盘或 Agent CLI",
                        ),
                        p,
                    ))
            }
        };
        Some(
            div()
                .id("menu-scrim")
                .track_focus(&self.menu_focus)
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        // Leave the menu open until its trigger handles the toggle click.
                        if project_create_trigger.is_some_and(|bounds| bounds.contains(&event.position)) {
                            return;
                        }
                        this.menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }),
                )
                .child(deferred(
                    at.anchor().child(card.with_animation(
                        "catalogue-menu-fade",
                        Animation::new(Duration::from_millis(120)),
                        |card, t| card.opacity(t),
                    )),
                ))
                .into_any_element(),
        )
    }

    /// Create a shell terminal directly in the clicked catalogue scope.
    pub(super) fn new_terminal(
        &mut self,
        project_id: String,
        path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.iter().find(|p| p.id == project_id) else {
            return;
        };
        let cwd = path.unwrap_or_else(|| project.path.clone());
        let title = if self.zh {
            "本地终端"
        } else {
            "Local terminal"
        };
        let opener_session = self.active.clone();
        let opener_page = self.page;
        let opener_scope = self.catalogue_scope.clone();
        self.menu = None;
        let request = self.store.read(cx).request(
            "session.create",
            json!({
                "projectId": project_id,
                "cwd": cwd,
                "provider": "shell",
                "mode": "terminal",
                "title": title,
                "operationId": operation_id(),
            }),
        );
        let store = self.store.clone();
        cx.spawn(async move |this, cx| match request.await {
            Ok(value) => {
                let Ok(session) = serde_json::from_value::<Session>(value) else {
                    store.update(cx, |store, cx| store.reload_soon(cx));
                    return;
                };
                let id = session.id.clone();
                store.update(cx, |store, cx| {
                    if store.session(&id).is_none() {
                        store.sessions.push(session);
                    }
                    store.reload_soon(cx);
                    cx.notify();
                });
                let _ = this.update(cx, |this, cx| {
                    if this.page == opener_page
                        && this.active == opener_session
                        && this.catalogue_scope == opener_scope
                    {
                        this.sync(cx);
                        this.pending_open = Some(id);
                    } else {
                        this.created_notices.push((id, None));
                    }
                    cx.notify();
                });
            }
            Err(error) => {
                let _ = this.update(cx, |this, cx| this.show_issue(error.message, cx));
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_dialog(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.dialog.as_ref()?;
        let viewport = window.viewport_size();
        let inset = px(mac::SHEET_TOP);
        let p = self.p;
        let tokens: mac::Tokens = p.into();
        let zh = self.zh;
        let t = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let button = |id: &'static str, text: &'static str, primary: bool, danger: bool| {
            let focus = match id {
                "dialog-cancel" => self.dialog_cancel_focus.clone(),
                "dialog-choose-folder" => self.dialog_action_focus.clone(),
                _ => self.dialog_primary_focus.clone(),
            };
            let enabled = match (id, dialog) {
                ("dialog-add", Dialog::AddProject { path, busy, .. }) => !path.is_empty() && !busy,
                (_, Dialog::Rename { busy, .. }
                    | Dialog::Delete { busy, .. }
                    | Dialog::CatalogueVisibility { busy, .. }
                    | Dialog::Repair { busy, .. }
                    | Dialog::Quit { busy, .. }) if id != "dialog-cancel" => !busy,
                _ => true,
            };
            mac::button(
                id,
                text,
                tokens,
                if danger {
                    mac::ButtonKind::Destructive
                } else if primary {
                    mac::ButtonKind::Primary
                } else {
                    mac::ButtonKind::Default
                },
            )
            .accessibility_id(id)
            .aria_label(text)
            .when(enabled, |button| button.focusable(true).track_focus(&focus).tab_stop(true))
        };
        let quit = matches!(dialog, Dialog::Quit { .. });
        let (title, body, footer): (&str, AnyElement, AnyElement) = match dialog {
            Dialog::AddProject { path, input, busy, issue, .. } => (
                t("Add project", "添加项目"),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(12.)).text_color(p.muted).child(t("Choose a local directory. No command is started automatically.", "选择本地目录，不会自动运行命令。")))
                    .child(div().text_size(px(11.5)).text_color(p.faint).child(t("Directory", "目录路径")))
                    .when(path.is_empty(), |body| body.child(
                        button("dialog-choose-folder", t("Choose folder…", "选择文件夹…"), false, false)
                            .on_click(cx.listener(|this, _, window, cx| this.choose_project_folder(window, cx))),
                    ))
                    .when(!path.is_empty(), |body| body.child(
                        div().font_family(crate::MONO_FONT).text_size(px(12.)).text_color(p.text).child(SharedString::from(display_path(path))),
                    ))
                    .child(div().text_size(px(11.5)).text_color(p.faint).child(t("Name", "名称")))
                    .child(Input::new(input))
                    .when_some(issue.clone(), |this, issue| this.child(div().text_size(px(12.)).text_color(rgb(0xff453a)).child(SharedString::from(issue))))
                    .into_any_element(),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("dialog-cancel", t("Cancel", "取消"), false, false).on_click(cx.listener(|this, _, window, cx| {
                        this.dialog = None;
                        this.restore_focus(window, cx);
                        cx.notify();
                    })))
                    .child(
                        button("dialog-add", if *busy { t("Adding…", "正在添加…") } else { t("Add project", "添加项目") }, true, false)
                            .disabled(path.is_empty() || *busy)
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
                    .child(div().text_size(px(11.5)).text_color(p.faint).child(t("Name", "名称")))
                    .child(Input::new(input))
                    .when_some(issue.clone(), |this, issue| this.child(div().text_size(px(12.)).text_color(rgb(0xff453a)).child(SharedString::from(issue))))
                    .into_any_element(),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("dialog-cancel", t("Cancel", "取消"), false, false).on_click(cx.listener(|this, _, window, cx| {
                        this.dialog = None;
                        this.restore_focus(window, cx);
                        cx.notify();
                    })))
                    .child(button("dialog-save", t("Save", "保存"), true, false).when(*busy, |this| this.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.save_rename(cx))))
                    .into_any_element(),
            ),
            Dialog::CatalogueVisibility { title, visibility, sessions, busy, issue, .. } => (
                if *visibility == "archived" { t("Archive catalogue entry", "归档目录记录") } else { t("Remove catalogue entry", "删除目录记录") },
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(p.text)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(title.clone())))
                    .child(if *visibility == "archived" {
                        t("Hide this entry from the active catalogue. You can restore it later.", "从活动目录中隐藏此记录，之后可以恢复。")
                    } else {
                        t("Remove this entry from the ThreadTerm catalogue.", "从 ThreadTerm 目录中删除此记录。")
                    })
                    .when(!sessions.is_empty(), |body| body
                        .child(if *visibility == "removed" {
                            t("These sessions will end before deletion.", "删除前将结束下列会话。")
                        } else {
                            t("Release these sessions and archive the entry.", "释放下列会话并归档此记录。")
                        })
                        .children(sessions.iter().map(|(_, title)| div().pl(px(10.)).text_size(px(12.)).child(title.clone())))
                    )
                    .child(div().text_size(px(12.)).text_color(p.muted).child(t("Files and Agent CLI history are retained.", "磁盘文件和 Agent CLI 历史会保留。")))
                    .when_some(issue.clone(), |this, issue| this.child(div().text_size(px(12.)).text_color(rgb(0xff453a)).child(SharedString::from(issue))))
                    .into_any_element(),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("dialog-cancel", t("Cancel", "取消"), false, false).on_click(cx.listener(|this, _, window, cx| {
                        this.dialog = None;
                        this.restore_focus(window, cx);
                        cx.notify();
                    })))
                    .child(button("dialog-catalogue-visibility", if *busy { t("Working…", "正在处理…") } else if *visibility == "archived" { t("Archive", "归档") } else { if sessions.is_empty() { t("Delete", "删除") } else { t("End sessions and delete", "结束会话并删除") } }, *visibility == "archived", *visibility == "removed").when(*busy, |this| this.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.apply_catalogue_visibility(cx))))
                    .into_any_element(),
            ),
            Dialog::Discover { project_id, path, worktrees } => (
                t("Discover existing worktrees", "发现已有分支工作树"),
                div()
                    .id("discover-worktrees-list")
                    .track_focus(&self.dialog_action_focus)
                    .tab_stop(true)
                    .flex()
                    .flex_col()
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .gap(px(6.))
                    .text_size(px(12.5))
                    .text_color(p.text)
                    .child(div().text_size(px(12.)).text_color(p.muted).child(SharedString::from(display_path(path))))
                    .when(worktrees.is_empty(), |this| this.child(div().text_color(p.muted).child(t("No worktrees were found.", "未发现工作树。"))))
                    .children(worktrees.iter().enumerate().map(|(i, (worktree_path, name, missing))| {
                        let scope = WbScope { project_id: project_id.clone(), worktree_path: Some(worktree_path.clone()) };
                        item(&format!("discovered-worktree-{i}"), "git-branch", name, p, false, false)
                            .h(px(48.))
                            .child(div().flex_1().truncate().text_size(px(11.)).text_color(p.muted).child(display_path(worktree_path)))
                            .when(*missing, |row| row.child(t("Missing", "目录缺失")))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_catalogue(scope.clone(), cx)))
                    }))
                    .into_any_element(),
                div().flex().justify_end().child(button("dialog-cancel", t("Cancel", "取消"), false, false).on_click(cx.listener(|this, _, window, cx| {
                    this.dialog = None;
                    this.restore_focus(window, cx);
                    cx.notify();
                }))).into_any_element(),
            ),
            Dialog::Repair { title, busy, issue, .. } => (
                t("Repair from native history", "从原生历史修复"),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(p.text)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(title.clone())))
                    .child(t("The local transcript will be replaced by the agent's saved record. Some local details may be lost: tool details, subagent cards, question answers, usage and timings. A backup of the current transcript is kept, and pending requests will expire.", "本地对话记录将被代理保存的记录替换。部分本地细节可能丢失：工具详情、子代理卡片、问题回答、用量和耗时。当前记录会保留一份备份，待处理的请求将过期。"))
                    .child(div().text_color(p.muted).child(t("Queued prompts, drafts and review checkpoints are not changed. This only reads the agent's saved history; it does not send a prompt or continue the conversation.", "排队的提示词、草稿和审查检查点不受影响。此操作仅读取代理保存的历史，不会发送提示词，也不会继续对话。")))
                    .when_some(issue.clone(), |this, issue| this.child(div().text_size(px(12.)).text_color(rgb(0xff453a)).child(SharedString::from(issue))))
                    .into_any_element(),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("dialog-cancel", t("Cancel", "取消"), false, false).on_click(cx.listener(|this, _, window, cx| {
                        this.dialog = None;
                        this.restore_focus(window, cx);
                        cx.notify();
                    })))
                    .child(button("dialog-repair", if *busy { t("Repairing…", "正在修复…") } else { t("Repair", "修复") }, true, false).when(*busy, |this| this.opacity(0.5)).on_click(cx.listener(|this, _, _, cx| this.confirm_repair(cx))))
                    .into_any_element(),
            ),
            // #94: one line on what stops, the sessions themselves (at most three), then what each button does.
            Dialog::Quit { busy, issue } => {
                const SHOWN: usize = 3;
                let store = self.store.read(cx);
                let open = quit_sessions(&store.sessions);
                let count = open.len();
                let rows: Vec<(String, String, &str)> = open
                    .iter()
                    .take(SHOWN)
                    .map(|session| {
                        let state = match session.status.as_str() {
                            "running" => t("Running", "运行中"),
                            "waiting" => t("Waiting for you", "等你处理"),
                            "starting" => t("Starting", "启动中"),
                            _ => t("Idle", "空闲"),
                        };
                        let name = if session.title.trim().is_empty() { session.provider.clone() } else { session.title.clone() };
                        (session.provider.clone(), name, state)
                    })
                    .collect();
                let lead = match (count, zh) {
                    (1, true) => "有 1 个会话还在运行，退出会结束它。".to_owned(),
                    (n, true) => format!("有 {n} 个会话还在运行，退出会全部结束。"),
                    (1, false) => "1 session is still running. Exiting ends it.".to_owned(),
                    (n, false) => format!("{n} sessions are still running. Exiting ends them all."),
                };
                let label_width = px(if zh { 60. } else { 104. });
                // Each sentence on its own line, so a line breaks between sentences rather than inside a word.
                let choice = |label: &'static str, lines: [&'static str; 2], tint: Hsla| {
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(div().flex_none().w(label_width).font_weight(FontWeight::SEMIBOLD).text_color(tint).child(label))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .text_color(p.muted)
                                .children(lines.into_iter().filter(|line| !line.is_empty()).map(|line| div().child(line))),
                        )
                };
                (
                    t("Exit ThreadTerm?", "退出 ThreadTerm？"),
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(p.text)
                        .child(div().id("quit-summary").accessibility_id("quit-summary").role(Role::Label).aria_label(lead.clone()).child(lead))
                        .when(count > 0, |body| {
                            body.child(
                                mac::group(tokens)
                                    .id("quit-sessions")
                                    .accessibility_id("quit-sessions")
                                    .role(Role::List)
                                    .aria_label(t("Sessions that will end", "将结束的会话"))
                                    .py(px(4.))
                                    .children(rows.into_iter().enumerate().map(|(i, (provider, name, state))| {
                                        div()
                                            .id(("quit-session", i))
                                            .accessibility_id(format!("quit-session-{i}"))
                                            .role(Role::ListItem)
                                            .aria_label(format!("{name} · {state}"))
                                            .h(px(30.))
                                            .px(px(12.))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .text_size(px(12.5))
                                            .child(crate::tiles::tile(&provider, 16., &p))
                                            .child(div().flex_1().min_w_0().truncate().child(name))
                                            .child(div().flex_none().text_size(px(12.)).text_color(p.muted).child(state))
                                    }))
                                    .when(count > SHOWN, |list| {
                                        list.child(
                                            div()
                                                .h(px(26.))
                                                .px(px(12.))
                                                .flex()
                                                .items_center()
                                                .text_size(px(12.))
                                                .text_color(p.muted)
                                                .child(if zh {
                                                    format!("还有 {} 个", count - SHOWN)
                                                } else {
                                                    format!("{} more", count - SHOWN)
                                                }),
                                        )
                                    }),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .text_size(px(12.5))
                                .line_height(px(18.))
                                .child(choice(
                                    t("Keep running", "继续运行"),
                                    [t("Stay open. Sessions and background work go on.", "不退出，会话和后台任务照常进行。"), ""],
                                    p.text,
                                ))
                                .child(choice(
                                    t("Exit application", "退出应用"),
                                    [
                                        t("End these sessions and the background runtime, then close ThreadTerm.", "结束这些会话和后台运行时，再关闭 ThreadTerm。"),
                                        t("Chats are kept; you can continue them later.", "对话记录会保留，之后可以继续。"),
                                    ],
                                    p.danger,
                                )),
                        )
                        .when_some(issue.clone(), |this, issue| this.child(div().text_size(px(12.)).text_color(p.danger).child(SharedString::from(issue))))
                        .into_any_element(),
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("dialog-cancel", t("Keep running", "继续运行"), false, false).min_w(px(96.)).on_click(cx.listener(|this, _, window, cx| {
                            this.dialog = None;
                            this.restore_focus(window, cx);
                            cx.notify();
                        })))
                        .child(
                            button("dialog-quit", if *busy { t("Exiting…", "正在退出…") } else { t("Exit application", "退出应用") }, false, true)
                                .min_w(px(96.))
                                .when(*busy, |this| this.opacity(0.5))
                                .on_click(cx.listener(|this, _, _, cx| this.stop_runtime_and_quit(cx))),
                        )
                        .into_any_element(),
                )
            }
            Dialog::Handoff(view) => (
                t("Open on another device", "在其他设备打开"),
                view.clone().into_any_element(),
                div().into_any_element(),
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
                    .child(button("dialog-cancel", t("Cancel", "取消"), false, false).on_click(cx.listener(|this, _, window, cx| {
                        this.dialog = None;
                        this.restore_focus(window, cx);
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
            mac::scrim()
                .id("dialog-scrim")
                .flex()
                .justify_center()
                .items_start()
                .pt(inset)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        let busy = matches!(
                            this.dialog,
                            Some(
                                Dialog::Rename { busy: true, .. }
                                    | Dialog::Delete { busy: true, .. }
                                    | Dialog::CatalogueVisibility { busy: true, .. }
                                    | Dialog::AddProject { busy: true, .. }
                                    | Dialog::Repair { busy: true, .. }
                                    | Dialog::Quit { busy: true, .. }
                            )
                        );
                        if !busy {
                            this.dialog = None;
                            this.restore_focus(window, cx);
                            cx.notify();
                        }
                    }),
                )
                .child(mac::sheet_slide(
                    "catalogue-dialog-slide",
                    mac::dialog("dialog", title, tokens)
                        // Keep keyboard traversal inside the active sheet.
                        .tab_group()
                        .w(px(if quit { 440. } else { 560. }))
                        .max_w((viewport.width - px(24.)).max(px(0.)))
                        .max_h((viewport.height - inset - px(12.)).max(px(0.)))
                        .overflow_y_scroll()
                        .gap(px(14.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            mac::dialog_header()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .when(quit, |row| row.child(mac::alert_icon(p.warning, icon("power", 16., p.warning))))
                                        .child(
                                            div()
                                                .text_size(px(15.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text)
                                                .child(title),
                                        ),
                                )
                                .when(matches!(dialog, Dialog::Handoff(_)), |el| {
                                    el.child(
                                        div()
                                            .id("handoff-close")
                                            .accessibility_id("handoff-close")
                                            .role(Role::Button)
                                            .aria_label(t("Close", "关闭"))
                                            .size(px(24.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(5.))
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(p.fill_hover))
                                            .child(icon("x", 14., p.muted))
                                            .on_click(cx.listener(|shell, _, w, cx| {
                                                shell.close_handoff(w, cx)
                                            })),
                                    )
                                }),
                        )
                        .child(mac::dialog_body().child(body))
                        .when(!matches!(dialog, Dialog::Handoff(_)), |el| {
                            el.child(mac::dialog_footer().child(footer))
                        }),
                ))
                .into_any_element(),
        )
    }

    /// A refused menu action, in the bottom-left corner for a few seconds.
    pub(super) fn render_issue(&self) -> Option<AnyElement> {
        let issue = self.menu_issue.clone()?;
        let p = self.p;
        let neutral = self.neutral_notice;
        Some(
            mac::popover(p.into())
                .id("shell-notice")
                .accessibility_id("shell-notice")
                .role(if neutral { Role::Status } else { Role::Alert })
                .aria_label(issue.clone())
                .absolute()
                .left(px(260.))
                .bottom(px(16.))
                .max_w(px(420.))
                .px(px(12.))
                .py(px(8.))
                .border_color(if neutral {
                    p.border
                } else {
                    rgb(0xff453a).into()
                })
                .text_size(px(12.5))
                .text_color(p.text)
                .child(SharedString::from(issue))
                .into_any_element(),
        )
    }
}

/// The sessions Exit ends (#81, #94): open ones (starting, running, idle or waiting), busiest first. A read-only session
/// has no process to stop (the runtime marks it idle when it starts).
fn quit_sessions(sessions: &[Session]) -> Vec<&Session> {
    let rank = |status: &str| match status {
        "running" | "waiting" => 0,
        "starting" => 1,
        _ => 2,
    };
    let mut open: Vec<&Session> = sessions
        .iter()
        .filter(|session| {
            !session.read_only && matches!(session.status.as_str(), "starting" | "running" | "idle" | "waiting")
        })
        .collect();
    open.sort_by_key(|session| rank(&session.status));
    open
}

#[cfg(test)]
mod tests {
    use super::{
        chat_markdown, close_other_tabs_enabled, display_path, idle_menu_label, markdown_title, quit_sessions,
        release_blocked,
    };
    use threadterm_client::protocol::{ChatItem, Session};

    fn session(value: serde_json::Value) -> Session {
        let mut base = serde_json::json!({"id": "s", "title": "t", "provider": "codex", "mode": "chat", "status": "idle"});
        base.as_object_mut()
            .unwrap()
            .extend(value.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn quit_lists_open_sessions_busiest_first_and_skips_read_only_ones() {
        let sessions = [
            session(serde_json::json!({"id": "idle"})),
            session(serde_json::json!({"id": "archived", "readOnly": true})),
            session(serde_json::json!({"id": "ended", "status": "exited"})),
            session(serde_json::json!({"id": "starting", "status": "starting"})),
            session(serde_json::json!({"id": "running", "status": "running"})),
            session(serde_json::json!({"id": "waiting", "status": "waiting"})),
        ];
        let ids: Vec<&str> = quit_sessions(&sessions).iter().map(|session| session.id.as_str()).collect();
        assert_eq!(ids, ["running", "waiting", "starting", "idle"]);
        assert!(quit_sessions(&sessions[1..3]).is_empty());
    }

    #[test]
    fn release_follows_the_desktop_rules() {
        let idle = session(serde_json::json!({"nativeId": "n"}));
        assert_eq!(release_blocked(&idle, &[], true), None);
        assert_eq!(
            release_blocked(&session(serde_json::json!({})), &[], true).as_deref(),
            Some("此会话之后无法继续，所以不能停止。")
        );
        assert_eq!(
            release_blocked(
                &session(serde_json::json!({"status": "running", "nativeId": "n"})),
                &[],
                true
            )
            .as_deref(),
            Some("此会话正在工作或在等待你的处理。")
        );
        assert_eq!(
            release_blocked(
                &session(serde_json::json!({"status": "exited"})),
                &[],
                false
            )
            .as_deref(),
            Some("The session is not running.")
        );
    }

    #[test]
    fn tab_context_only_enables_close_others_when_membership_has_another_tab() {
        assert!(!close_other_tabs_enabled(0));
        assert!(!close_other_tabs_enabled(1));
        assert!(close_other_tabs_enabled(2));
    }

    #[test]
    fn idle_process_count_and_memory_follow_runtime_eligibility() {
        let rows = serde_json::json!({"memoryBytes":999999999,"sessions":[
            {"idle":false,"memoryBytes":10000},{"idle":true,"memoryBytes":492306432}
        ]});
        assert_eq!(
            idle_menu_label(&rows, true).as_deref(),
            Some("停止空闲会话（1 · 469.5 MB）")
        );
        assert_eq!(
            idle_menu_label(&serde_json::json!({"sessions":[{"idle":true}]}), false).as_deref(),
            Some("Stop idle sessions (1)")
        );
        assert_eq!(
            idle_menu_label(&serde_json::json!({"sessions":[{"idle":false}]}), false),
            None
        );
    }

    #[test]
    fn paths_are_copied_without_the_verbatim_prefix() {
        assert_eq!(display_path(r"\\?\D:\project\x"), r"D:\project\x");
        assert_eq!(display_path("D:/a"), "D:/a");
    }

    #[test]
    fn markdown_export_keeps_roles_thinking_and_tool_outcomes() {
        let chat = session(
            serde_json::json!({"title": "Design / notes", "createdAt": "2026-11-28T10:00:00Z"}),
        );
        let items: Vec<ChatItem> = serde_json::from_value(serde_json::json!([
            {"id":"u","role":"user","parts":[{"type":"text","text":"Please inspect it."}]},
            {"id":"a","role":"assistant","parts":[{"type":"thinking","text":"Checking."},{"type":"text","text":"It is ready."}]},
            {"id":"t","role":"tool","parts":[{"type":"tool","toolName":"Read","status":"completed"}]}
        ])).unwrap();
        let markdown = chat_markdown(&chat, &items);
        assert!(markdown.starts_with("# Design / notes\n"));
        assert!(markdown.contains("## User\n\nPlease inspect it."));
        assert!(markdown.contains("<details><summary>Thinking</summary>"));
        assert!(markdown.contains("`Read` · completed"));
        assert_eq!(
            markdown_title(r#"A/B:C*D?E\"F<G>H|I"#),
            "A_B_C_D_E__F_G_H_I"
        );
    }
}

//! Persistent terminal drawer for a chat session.
//!
//! A [`TerminalView`] represents an already-created runtime terminal session.  The
//! drawer owns only presentation state and never closes a process when it hides.
//! Right-panel terminals reserve their session id here so that the same GPUI entity
//! is not rendered by two parents at once.

use super::*;
use threadterm_mac as mac;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use crate::widgets_status::StatusWord;

const DEFAULT_HEIGHT: f32 = 280.;
const NOMINAL_MIN_HEIGHT: f32 = 180.;

#[derive(Default)]
pub(super) struct DrawerState {
    open_for_chat: HashSet<String>,
    height: Option<f32>,
    drag: Option<(f32, f32)>,
    active: HashMap<String, String>,
    split: HashMap<String, DrawerSplit>,
    panel_owned: HashSet<String>,
    visible_in_tools: HashSet<String>,
    pending_bind: Option<String>,
    creating_for_chat: Option<String>,
    panel_creating: bool,
    creation_failed_for: HashSet<String>,
    create_requested_for: HashSet<String>,
    issue: Option<String>,
}

struct DrawerSplit {
    axis: Axis,
    terminal: String,
}

impl DrawerState {
    fn height(&self, available: f32) -> f32 {
        let maximum = (available * 0.75).floor().max(0.).min(available);
        self.height.unwrap_or(DEFAULT_HEIGHT).min(maximum)
    }

    fn active_for(&self, session_id: &str) -> Option<&str> {
        self.active.get(session_id).map(String::as_str)
    }

    fn open_for(&self, session_id: &str) -> bool {
        self.open_for_chat.contains(session_id)
    }
}

fn terminal_hosted(panel: Option<&str>, drawer: Option<&str>, id: &str) -> bool {
    panel == Some(id) || drawer == Some(id)
}

fn drawer_height_limits(available: f32) -> (f32, f32) {
    let maximum = (available * 0.75).floor().max(0.).min(available);
    // A short chat column wins over T3's nominal 180 px minimum.
    (NOMINAL_MIN_HEIGHT.min(maximum), maximum)
}

fn terminal_is_live(session: &Session) -> bool {
    !session.archived
        && !session.read_only
        && session.mode == "terminal"
        && matches!(
            session.status.as_str(),
            "starting" | "running" | "idle" | "waiting"
        )
}

impl Shell {
    /// Load the persisted drawer presentation after `ContentState::restore` has
    /// installed the active chat's panel state.
    pub(crate) fn restore_terminal_drawer_preferences(&mut self) {
        let Some(chat) = self.active.clone() else {
            return;
        };
        let Some(state) = self.content.sessions.get(&chat) else {
            return;
        };
        if state.drawer_open {
            self.drawer.open_for_chat.insert(chat.clone());
        }
        if let Some(id) = &state.drawer_terminal {
            self.drawer.active.insert(chat, id.clone());
        }
        self.drawer.height = state.drawer_height;
    }

    fn persist_terminal_drawer_preferences(&mut self, chat: &str) {
        let open = self.drawer.open_for(chat);
        let terminal = self.drawer.active_for(chat).map(str::to_owned);
        let height = self.drawer.height;
        if let Some(state) = self.content.sessions.get_mut(chat) {
            state.drawer_open = open;
            state.drawer_terminal = terminal;
            state.drawer_height = height;
        }
        self.persist_panel();
    }

    /// Toggle the drawer. Opening creates a shell session only after looking for a
    /// reusable terminal in the active chat's exact project/worktree scope.
    pub fn toggle_terminal_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.active.clone() else {
            return;
        };
        self.dismiss_overview_popover();
        if !self.drawer.open_for_chat.insert(chat.clone()) {
            self.drawer.open_for_chat.remove(&chat);
        }
        self.drawer.issue = None;
        self.persist_terminal_drawer_preferences(&chat);
        if self.drawer.open_for(&chat) {
            self.drawer.create_requested_for.insert(chat.clone());
            self.ensure_drawer_terminal(window, cx);
        }
        cx.notify();
    }

    /// Called from `Shell::render` while a Window is available. The create reply is
    /// asynchronous, whereas `TerminalView::new` needs this Window for focus and
    /// input registration.
    pub(crate) fn prepare_terminal_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.drawer_visible().then(|| self.drawer_active_terminal_id().map(str::to_owned)).flatten();
        let split = self.drawer_visible().then(|| self.drawer_split().map(|split| split.terminal.clone())).flatten();
        for id in [self.drawer.pending_bind.take(), selected, split].into_iter().flatten() {
            if !self.terminals.contains_key(&id) && self.sessions.iter().any(|s| s.id == id && s.mode == "terminal") {
                self.bind_terminal(&id, window, cx);
            }
        }
        if self.drawer_visible()
            && self.drawer_active_terminal_id().is_none()
            && self.drawer.creating_for_chat.is_none()
            && self
                .active
                .as_deref()
                .map_or(true, |chat| !self.drawer.creation_failed_for.contains(chat))
        {
            self.ensure_drawer_terminal(window, cx);
        }
    }

    pub(crate) fn drawer_active_terminal_id(&self) -> Option<&str> {
        let chat = self.active.as_deref()?;
        self.drawer.active_for(chat)
    }

    fn drawer_split(&self) -> Option<&DrawerSplit> {
        self.drawer.split.get(self.active.as_deref()?)
    }

    fn split_terminal_drawer(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.active.clone() else { return };
        if let Some(split) = self.drawer.split.get_mut(&owner) {
            split.axis = axis;
            cx.notify();
            return;
        }
        let Some(id) = self.drawer_candidates().into_iter().find(|candidate| {
            Some(candidate.id.as_str()) != self.drawer_active_terminal_id()
                && !self.pane_keeps_visible(&candidate.id)
        }).map(|candidate| candidate.id.clone()) else {
            return;
        };
        if !self.terminals.contains_key(&id) {
            self.bind_terminal(&id, window, cx);
        }
        self.drawer.split.insert(owner, DrawerSplit { axis, terminal: id });
        cx.notify();
    }

    fn close_drawer_view(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.active.clone() else { return };
        if let Some(split) = self.drawer.split.remove(&owner) {
            if !secondary {
                self.select_drawer_terminal(split.terminal, window, cx);
            }
            cx.notify();
        } else if !secondary && self.drawer_visible() {
            self.toggle_terminal_drawer(window, cx);
        }
    }

    pub(crate) fn drawer_visible(&self) -> bool {
        self.active
            .as_deref()
            .is_some_and(|chat| self.drawer.open_for(chat))
            && self.page == Page::Session
    }

    pub(crate) fn drawer_height(&self, available_chat_height: f32) -> f32 {
        self.drawer.height(available_chat_height)
    }

    /// A right-panel tab calls this before mounting a terminal. It prevents the
    /// drawer from mounting the same entity and keeps its process/lease alive.
    fn reserve_terminal_for_panel(&mut self, id: &str) {
        self.drawer.panel_owned.insert(id.to_owned());
    }

    pub(crate) fn release_terminal_from_panel(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.drawer.panel_owned.remove(id) {
            cx.notify();
        }
    }

    /// Surface ownership is calculated each render. Permanent reservations would
    /// leave a terminal unavailable to the drawer after its panel tab closes.
    pub(crate) fn begin_terminal_mount_pass(&mut self) {
        self.drawer.panel_owned.clear();
    }

    /// Renew leases as visible only while their terminal actually has a host.
    /// Hiding a view retains its entity, scrollback and process.
    pub(super) fn sync_drawer_leases(&mut self, panel: bool, drawer: bool, cx: &mut Context<Self>) {
        let mut visible = HashSet::new();
        if panel
            && let Some(Content::Terminal {
                session_id: Some(id),
            }) = self.selected_content()
        {
            visible.insert(id.clone());
        }
        if drawer {
            if let Some(id) = self.drawer_active_terminal_id() {
                visible.insert(id.to_owned());
            }
            if let Some(split) = self.drawer_split() {
                visible.insert(split.terminal.clone());
            }
        }
        if visible == self.drawer.visible_in_tools {
            return;
        }
        let old = std::mem::replace(&mut self.drawer.visible_in_tools, visible);
        let updates: Vec<_> = old
            .union(&self.drawer.visible_in_tools)
            .map(|id| {
                let on_screen = self.drawer.visible_in_tools.contains(id)
                    || (self.page == Page::Session && self.active.as_ref() == Some(id))
                    || self.pane_keeps_visible(id);
                (id.clone(), on_screen)
            })
            .collect();
        self.store.update(cx, |store, _| {
            for (id, visible) in updates {
                store.set_visible(&id, visible);
            }
        });
    }

    /// Store reconciliation removes dead session references while retaining each
    /// chat's drawer visibility and selected terminal across chat switches.
    pub(crate) fn reconcile_terminal_drawer(&mut self) {
        let chats: HashSet<_> = self
            .sessions
            .iter()
            .filter(|session| !session.archived)
            .map(|session| session.id.as_str())
            .chain(self.rooms.keys().map(String::as_str))
            .collect();
        let terminals: HashSet<_> = self
            .sessions
            .iter()
            .filter(|session| session.mode == "terminal" && !session.archived)
            .map(|session| session.id.as_str())
            .collect();
        self.drawer
            .open_for_chat
            .retain(|chat| chats.contains(chat.as_str()));
        self.drawer.active.retain(|chat, terminal| {
            chats.contains(chat.as_str()) && terminals.contains(terminal.as_str())
        });
        self.drawer.split.retain(|chat, split| {
            chats.contains(chat.as_str()) && terminals.contains(split.terminal.as_str())
        });
        if self
            .drawer
            .pending_bind
            .as_deref()
            .is_some_and(|id| !terminals.contains(id))
        {
            self.drawer.pending_bind = None;
        }
    }

    /// The panel may use a dedicated terminal view after reserving it above.
    pub(crate) fn panel_terminal(&self, id: &str) -> Option<Entity<TerminalView>> {
        self.terminals.get(id).map(|(view, _)| view.clone())
    }

    /// The terminal launcher uses this to make an existing scoped terminal the
    /// panel surface. A missing result deliberately leaves the panel in its
    /// creation/selection state instead of stealing the drawer's terminal.
    pub(crate) fn resolve_panel_terminal(&self) -> Option<String> {
        let candidates = self.scoped_terminals();
        if let Some(own) = candidates
            .iter()
            .find(|s| Some(s.id.as_str()) == self.active.as_deref())
        {
            return Some(own.id.clone());
        }
        match candidates.as_slice() {
            [only] => Some(only.id.clone()),
            _ => None,
        }
    }

    /// The full-height terminal surface in the right panel. Callers retain the
    /// selected id in their tab state. Reserving the id before rendering keeps a
    /// single `TerminalView` entity mounted at a time.
    pub(crate) fn render_panel_terminal(
        &mut self,
        id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(id) = id else {
            return self.render_panel_terminal_launcher(window, cx);
        };
        if !self.scoped_terminals().iter().any(|s| s.id == id) {
            return self.render_panel_terminal_launcher(window, cx);
        }
        self.reserve_terminal_for_panel(id);
        if !self.terminals.contains_key(id) {
            self.bind_terminal(id, window, cx);
        }
        match self.panel_terminal(id) {
            Some(terminal) => div()
                .size_full()
                .min_h_0()
                .child(terminal)
                .into_any_element(),
            None => drawer_placeholder(
                if self.zh {
                    "正在连接终端…"
                } else {
                    "Connecting the terminal…"
                },
                self.p,
            ),
        }
    }

    /// The main session body must yield its `TerminalView` while a right-panel
    /// terminal tab or the drawer hosts the same runtime terminal.
    pub(crate) fn terminal_hosted_in_tool(&self, id: &str) -> bool {
        let panel = self
            .panel_open()
            .then(|| self.selected_content())
            .flatten()
            .and_then(|item| match item {
                Content::Terminal {
                    session_id: Some(selected),
                } => Some(selected.as_str()),
                _ => None,
            });
        let drawer = self
            .drawer_visible()
            .then(|| self.drawer_active_terminal_id())
            .flatten();
        terminal_hosted(panel, drawer, id)
            || (self.drawer_visible() && self.drawer_split().is_some_and(|split| split.terminal == id))
    }

    fn select_panel_terminal(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .sessions
            .iter()
            .any(|session| session.id == id && session.mode == "terminal")
        {
            return;
        }
        self.replace_active_panel_terminal(id.clone(), cx);
        self.reserve_terminal_for_panel(&id);
        if !self.terminals.contains_key(&id) {
            self.bind_terminal(&id, window, cx);
        }
    }

    fn render_panel_terminal_launcher(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let choices: Vec<(String, String)> = self
            .scoped_terminals()
            .into_iter()
            .map(|terminal| (terminal.id.clone(), terminal.title.clone()))
            .collect();
        let mut launcher = div()
            .w_full()
            .max_w(px(320.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if zh {
                        "选择终端"
                    } else {
                        "Select a terminal"
                    }),
            );
        for (id, title) in choices {
            launcher = launcher.child(
                div()
                    .id(SharedString::from(format!("panel-terminal-{id}")))
                    .accessibility_id(format!("panel-terminal-{id}"))
                    .role(Role::Button)
                    .aria_label(if zh {
                        format!("在侧边面板中打开终端 {title}")
                    } else {
                        format!("Open terminal {title} in the side panel")
                    })
                    .h(px(mac::BUTTON_HEIGHT))
                    .px(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .hover(move |row| row.bg(p.fill_hover))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.select_panel_terminal(id.clone(), window, cx);
                    }))
                    .child(crate::icons::duotone(crate::icons::Duotone::Terminal, 16., p.muted))
                    .child(div().truncate().child(title)),
            );
        }
        let action = if self.drawer.panel_creating {
            if zh {
                "正在创建终端…"
            } else {
                "Creating terminal…"
            }
        } else {
            if zh { "新建终端" } else { "New terminal" }
        };
        launcher = launcher.child(
            div()
                .id("panel-create-terminal")
                .accessibility_id("panel-create-terminal")
                .role(Role::Button)
                .aria_label(if zh {
                    "新建侧边面板终端"
                } else {
                    "Create terminal in side panel"
                })
                .h(px(mac::BUTTON_HEIGHT))
                .mt(px(4.))
                .px(px(10.))
                .rounded(px(7.))
                .border_1()
                .border_color(p.border)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .when(!self.drawer.panel_creating, |row| {
                    row.cursor_pointer()
                        .hover(move |row| row.bg(p.fill_hover))
                        .on_click(cx.listener(|shell, _, _, cx| shell.create_panel_terminal(cx)))
                })
                .when(self.drawer.panel_creating, |row| row.opacity(0.64))
                .child(crate::icon("plus", 14., p.muted))
                .child(action),
        );
        if let Some(issue) = &self.drawer.issue {
            launcher = launcher.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.danger)
                    .child(issue.clone()),
            );
        }
        let _ = window;
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .px(px(24.))
            .child(launcher)
            .into_any_element()
    }

    fn create_panel_terminal(&mut self, cx: &mut Context<Self>) {
        if self.drawer.panel_creating {
            return;
        }
        let Some(owner) = self.active.clone() else {
            return;
        };
        let Some((project_id, cwd)) = self.run_scope() else {
            self.drawer.issue = Some(
                if self.zh {
                    "此会话没有可用的工作目录"
                } else {
                    "This session has no available worktree"
                }
                .into(),
            );
            return;
        };
        let Some(client) = self.store.read(cx).client() else {
            self.drawer.issue = Some(
                if self.zh {
                    "正在连接运行时"
                } else {
                    "Connecting to the runtime"
                }
                .into(),
            );
            return;
        };
        self.drawer.panel_creating = true;
        let title = if self.zh {
            "ThreadTerm 终端"
        } else {
            "ThreadTerm terminal"
        };
        let request=client.request("session.create",json!({"projectId":project_id,"cwd":cwd,"provider":"shell","mode":"terminal","title":title,"operationId":uuid::Uuid::new_v4().to_string()}));
        let store = self.store.clone();
        cx.spawn(async move |this, cx| match request.await {
            Ok(value) => {
                let parsed = serde_json::from_value::<Session>(value);
                let _ = this.update(cx, |shell, cx| {
                    shell.drawer.panel_creating = false;
                    match parsed {
                        Ok(session) => {
                            let id = session.id.clone();
                            store.update(cx, |store, cx| {
                                if store.session(&id).is_none() {
                                    store.sessions.push(session.clone());
                                }
                                store.reload_soon(cx);
                            });
                            shell.sessions.retain(|known| known.id != id);
                            shell.sessions.push(session);
                            let waiting = shell.active.as_deref() == Some(owner.as_str())
                                && shell
                                    .content
                                    .sessions
                                    .get(&owner)
                                    .and_then(|state| state.selected())
                                    .is_some_and(|item| {
                                        matches!(item, Content::Terminal { session_id: None })
                                    });
                            if waiting {
                                shell.replace_active_panel_terminal(id.clone(), cx);
                                shell.drawer.pending_bind = Some(id);
                            }
                        }
                        Err(_) => {
                            shell.drawer.issue = Some(
                                if shell.zh {
                                    "终端创建返回了无效数据"
                                } else {
                                    "Terminal creation returned invalid data"
                                }
                                .into(),
                            )
                        }
                    };
                    cx.notify();
                });
            }
            Err(error) => {
                let _ = this.update(cx, |shell, cx| {
                    shell.drawer.panel_creating = false;
                    shell.drawer.issue = Some(error.message);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn select_drawer_terminal(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.active.clone() else {
            return;
        };
        if self.drawer.panel_owned.contains(&id)
            || !self
                .sessions
                .iter()
                .any(|session| session.id == id && session.mode == "terminal")
        {
            return;
        }
        if self.drawer.split.get(&chat).is_some_and(|split| split.terminal == id) {
            if let Some(previous) = self.drawer.active.get(&chat).filter(|previous| *previous != &id).cloned() {
                self.drawer.split.get_mut(&chat).expect("selected split").terminal = previous;
            } else {
                self.drawer.split.remove(&chat);
            }
        }
        self.drawer.active.insert(chat, id.clone());
        if let Some(chat) = self.active.as_deref().map(str::to_owned) {
            self.persist_terminal_drawer_preferences(&chat);
        }
        if !self.terminals.contains_key(&id) {
            self.bind_terminal(&id, window, cx);
        }
        cx.notify();
    }

    /// A run's terminal belongs in the owning chat's drawer. This preserves the
    /// conversation selection while giving the run output a real terminal view.
    pub(crate) fn open_run_output(
        &mut self,
        terminal_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.active.clone() else {
            return;
        };
        if !self
            .sessions
            .iter()
            .any(|session| session.id == terminal_id && session.mode == "terminal")
        {
            return;
        }
        if self.panel_open()
            && matches!(self.selected_content(),
            Some(Content::Terminal { session_id: Some(id) }) if id == &terminal_id)
        {
            self.toggle_right_panel(window, cx);
        }
        self.drawer.panel_owned.remove(&terminal_id);
        self.drawer.open_for_chat.insert(chat);
        self.select_drawer_terminal(terminal_id, window, cx);
    }

    fn drawer_candidates(&self) -> Vec<&Session> {
        self.scoped_terminals()
            .into_iter()
            .filter(|terminal| !self.drawer.panel_owned.contains(&terminal.id))
            .collect()
    }

    fn scoped_terminals(&self) -> Vec<&Session> {
        let Some((project, cwd)) = self.run_scope() else {
            return Vec::new();
        };
        let scope = run::RunScope { project, cwd };
        let mut candidates: Vec<_> = self
            .sessions
            .iter()
            .filter(|terminal| {
                terminal.mode == "terminal"
                    && !terminal.archived
                    && run::session_in_run_scope(terminal, &scope, &self.projects)
            })
            .collect();
        candidates
            .sort_by_key(|terminal| (!terminal_is_live(terminal), terminal.title.to_lowercase()));
        candidates
    }

    fn ensure_drawer_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.active.clone() else {
            self.drawer.issue = Some(
                if self.zh {
                    "请先打开一个会话"
                } else {
                    "Open a session first"
                }
                .into(),
            );
            return;
        };
        if self.drawer.active_for(&chat).is_some() {
            return;
        }
        if self
            .sessions
            .iter()
            .any(|session| session.id == chat && session.mode == "terminal")
        {
            self.drawer.active.insert(chat.clone(), chat.clone());
            if !self.terminals.contains_key(&chat) {
                self.bind_terminal(&chat, window, cx);
            }
            self.persist_terminal_drawer_preferences(&chat);
            return;
        }
        if self.drawer.creation_failed_for.contains(&chat) {
            return;
        }
        if let Some(existing) = self
            .drawer_candidates()
            .first()
            .map(|session| session.id.clone())
        {
            self.drawer.active.insert(chat.clone(), existing.clone());
            self.persist_terminal_drawer_preferences(&chat);
            if !self.terminals.contains_key(&existing) {
                self.bind_terminal(&existing, window, cx);
            }
            return;
        }
        if !self.drawer.create_requested_for.contains(&chat) {
            return;
        }
        self.start_drawer_process(chat, cx);
    }

    fn start_drawer_process(&mut self, chat: String, cx: &mut Context<Self>) {
        if self.drawer.creating_for_chat.is_some() {
            return;
        }
        let Some((project_id, cwd)) = self.run_scope() else {
            self.drawer.issue = Some(
                if self.zh {
                    "此会话没有可用的工作目录"
                } else {
                    "This session has no available worktree"
                }
                .into(),
            );
            return;
        };
        let Some(client) = self.store.read(cx).client() else {
            self.drawer.issue = Some(
                if self.zh {
                    "正在连接运行时"
                } else {
                    "Connecting to the runtime"
                }
                .into(),
            );
            return;
        };
        self.drawer.creating_for_chat = Some(chat.clone());
        let title = if self.zh {
            "ThreadTerm 终端"
        } else {
            "ThreadTerm terminal"
        };
        let request = client.request(
            "session.create",
            json!({
                "projectId": project_id,
                "cwd": cwd,
                "provider": "shell",
                "mode": "terminal",
                "title": title,
                "operationId": uuid::Uuid::new_v4().to_string(),
            }),
        );
        let store = self.store.clone();
        cx.spawn(async move |this, cx| match request.await {
            Ok(value) => {
                let parsed = serde_json::from_value::<Session>(value);
                let _ = this.update(cx, |shell, cx| {
                    shell.drawer.creating_for_chat = None;
                    match parsed {
                        Ok(session) => {
                            shell.drawer.creation_failed_for.remove(&chat);
                            shell.drawer.create_requested_for.remove(&chat);
                            let id = session.id.clone();
                            store.update(cx, |store, cx| {
                                if store.session(&id).is_none() {
                                    store.sessions.push(session.clone());
                                }
                                store.reload_soon(cx);
                            });
                            if shell.active.as_deref() == Some(chat.as_str())
                                && shell.drawer.open_for(&chat)
                            {
                                shell.sessions.retain(|known| known.id != id);
                                shell.sessions.push(session);
                                shell.drawer.active.insert(chat.clone(), id.clone());
                                shell.drawer.pending_bind = Some(id);
                                shell.persist_terminal_drawer_preferences(&chat);
                            }
                        }
                        Err(_) => {
                            shell.drawer.creation_failed_for.insert(chat.clone());
                            shell.drawer.issue = Some(
                                if shell.zh {
                                    "终端创建返回了无效数据"
                                } else {
                                    "Terminal creation returned invalid data"
                                }
                                .into(),
                            )
                        }
                    }
                    cx.notify();
                });
            }
            Err(error) => {
                let _ = this.update(cx, |shell, cx| {
                    shell.drawer.creating_for_chat = None;
                    shell.drawer.creation_failed_for.insert(chat.clone());
                    shell.drawer.issue = Some(error.message);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn retry_drawer_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.active.clone() else {
            return;
        };
        self.drawer.creation_failed_for.remove(&chat);
        self.drawer.create_requested_for.insert(chat);
        self.drawer.issue = None;
        self.ensure_drawer_terminal(window, cx);
    }

    fn create_drawer_terminal(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.active.clone() else {
            return;
        };
        self.drawer.creation_failed_for.remove(&chat);
        self.drawer.issue = None;
        self.start_drawer_process(chat, cx);
    }

    /// Renders below the chat/composer. `available` is the actual remaining chat
    /// column height, so narrow windows cap the drawer without covering the editor.
    pub(crate) fn render_terminal_drawer(
        &self,
        available: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.drawer_visible() {
            return None;
        }
        let p = self.p;
        let zh = self.zh;
        let height = self.drawer.height(available);
        let (minimum, maximum) = drawer_height_limits(available);
        let terminal_id = self.drawer_active_terminal_id().map(str::to_owned);
        let panel_owns = terminal_id
            .as_ref()
            .is_some_and(|id| self.drawer.panel_owned.contains(id));
        let terminal = terminal_id
            .as_ref()
            .filter(|_| !panel_owns)
            .and_then(|id| self.terminals.get(id))
            .map(|(view, _)| view.clone());
        let candidates = self.drawer_candidates();
        let split = self.drawer_split();
        let split_view = split.and_then(|split| {
            (!self.drawer.panel_owned.contains(&split.terminal) && !self.pane_keeps_visible(&split.terminal))
                .then(|| self.panel_terminal(&split.terminal)).flatten()
        });
        let t: mac::Tokens = p.into();

        let grip = div()
            .id("terminal-drawer-resize")
            .accessibility_id("terminal-drawer-resize")
            .role(Role::Splitter)
            .aria_label(if zh {
                "调整终端抽屉高度"
            } else {
                "Resize terminal drawer"
            })
            .aria_orientation(Orientation::Horizontal)
            .focusable()
            .tab_stop(true)
            .on_key_down(cx.listener(move |shell, event: &KeyDownEvent, _, cx| {
                let requested = match event.keystroke.key.as_str() {
                    "up" => height + 16.,
                    "down" => height - 16.,
                    "home" => DEFAULT_HEIGHT,
                    _ => return,
                };
                shell.drawer.height = Some(requested.clamp(minimum, maximum));
                if let Some(owner) = shell.active.clone() {
                    shell.persist_terminal_drawer_preferences(&owner);
                }
                cx.notify();
                cx.stop_propagation();
            }))
            .aria_value(format!("{height:.0}"))
            .absolute()
            .top(px(-4.))
            .left_0()
            .right_0()
            .h(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::ResizeUpDown)
            .child(div().w(px(16.)).h(px(6.)).rounded_full().bg(p.border))
            .hover(move |el| el.bg(p.primary.opacity(0.25)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |shell, event: &MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        shell.drawer.height = None;
                        shell.drawer.drag = None;
                        if let Some(chat) = shell.active.clone() {
                            shell.persist_terminal_drawer_preferences(&chat);
                        }
                    } else {
                        shell.drawer.drag = Some((f32::from(event.position.y), height));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            );

        let content: AnyElement = if let Some(terminal) = terminal {
            div().flex_1().min_h_0().child(terminal).into_any_element()
        } else if panel_owns {
            let label = if zh {
                "在抽屉中显示此终端"
            } else {
                "Show this terminal in the drawer"
            };
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    gpui_kit::base::Button::new("move-terminal-to-drawer")
                        .accessibility_label(label)
                        .h(px(28.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .bg(p.soft)
                        .child(label)
                        .on_click(cx.listener(|s, _, w, cx| s.toggle_right_panel(w, cx))),
                )
                .into_any_element()
        } else if self.drawer.creating_for_chat.is_some() {
            drawer_placeholder(
                if zh {
                    "正在创建 ThreadTerm 终端…"
                } else {
                    "Creating a ThreadTerm terminal…"
                },
                p,
            )
        } else {
            let label = self.drawer.issue.as_deref().unwrap_or(if zh {
                "没有可用的终端"
            } else {
                "No terminal is available"
            });
            let failed = self
                .active
                .as_deref()
                .is_some_and(|chat| self.drawer.creation_failed_for.contains(chat));
            let show_new = !failed && self.drawer.creating_for_chat.is_none();
            div()
                .flex_1()
                .min_h_0()
                .p(px(16.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .text_size(px(14.))
                .text_color(p.muted)
                .child(label.to_owned())
                .when(failed, |column| {
                    column.child(
                        div()
                            .id("retry-drawer-terminal")
                            .accessibility_id("retry-drawer-terminal")
                            .role(Role::Button)
                            .h(px(28.))
                            .px(px(10.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(p.border)
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(p.text)
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |row| row.bg(p.fill_hover))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.retry_drawer_terminal(window, cx)
                            }))
                            .child(if zh { "重试" } else { "Retry" }),
                    )
                })
                .when(show_new, |column| {
                    column.child(
                        div()
                            .id("create-drawer-terminal")
                            .accessibility_id("create-drawer-terminal")
                            .role(Role::Button)
                            .aria_label(if zh { "新建终端" } else { "New terminal" })
                            .h(px(28.))
                            .px(px(10.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(p.border)
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(p.text)
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.))
                            .hover(move |row| row.bg(p.fill_hover))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.create_drawer_terminal(window, cx)
                            }))
                            .child(crate::icon("plus", 14., p.muted))
                            .child(if zh { "新建终端" } else { "New terminal" }),
                    )
                })
                .into_any_element()
        };

        let selected = terminal_id.clone();
        let sessions = if candidates.len() > 1 {
            let store = self.store.read(cx);
            let choices = candidates.iter().map(|session| {
                let id = session.id.clone();
                let chosen = selected.as_deref() == Some(id.as_str())
                    || split.is_some_and(|split| split.terminal == id);
                let duplicate_title = candidates.iter().filter(|candidate| candidate.title == session.title).count() > 1;
                let worktree = session.worktree_path.as_deref()
                    .and_then(|path| std::path::Path::new(path).file_name())
                    .and_then(std::ffi::OsStr::to_str)
                    .or_else(|| session.project_id.as_deref().and_then(|id| {
                        self.projects.iter().find(|project| project.id == id).map(|project| project.name.as_str())
                    }))
                    .unwrap_or(if zh { "工作树" } else { "Worktree" });
                let (status, status_ink) = if session.run.is_some() {
                    (run::run_outcome(session, zh), p.muted)
                } else {
                    let word = StatusWord::display_for_session(session, store);
                    (word.label(zh).to_owned(), word.ink(p))
                };
                let detail = format!("{worktree} · {status}");
                let suffix = duplicate_title.then(|| {
                    let number = candidates.iter().filter(|candidate| candidate.title == session.title && candidate.id <= id).count();
                    format!("#{number}")
                });
                let label = format!("{}{} · {detail}", session.title, suffix.as_ref().map_or(String::new(), |suffix| format!(" {suffix}")));
                let tool_tip = label.clone();
                mac::list_row(SharedString::from(format!("drawer-terminal-{id}")), t, chosen)
                    .accessibility_id(format!("drawer-terminal-{id}"))
                    .aria_label(label)
                    .h(px(36.))
                    .gap(px(5.))
                    .text_size(px(12.))
                    .tooltip(move |w, cx| crate::tooltip(tool_tip.clone(), w, cx))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        shell.select_drawer_terminal(id.clone(), window, cx);
                    }))
                    .child(div().flex_1().min_w_0().flex().flex_col().justify_center()
                        .child(div().truncate().line_height(px(16.)).child(session.title.clone()))
                        .child(div().flex().min_w_0().gap(px(3.)).line_height(px(14.)).text_size(px(11.))
                            .child(div().min_w_0().truncate().text_color(p.muted).child(worktree.to_owned()))
                            .child(div().flex_none().text_color(status_ink).child(format!("· {status}")))))
                    .children(suffix.map(|suffix| div().flex_none().text_size(px(11.)).text_color(p.muted).child(suffix)))
                    .into_any_element()
            }).collect::<Vec<_>>();
            Some(mac::group(t)
                .id("terminal-drawer-session-list")
                .w(px(184.))
                .flex_none()
                .m(px(8.))
                .ml(px(0.))
                .p(px(4.))
                .overflow_y_scroll()
                .children(choices))
        } else {
            None
        };

        let session = terminal_id
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|s| &s.id == id));
        let title = session.map(|s| s.title.clone()).unwrap_or_else(|| {
            if zh {
                "终端".into()
            } else {
                "Terminal".into()
            }
        });
        let detail = session
            .and_then(|s| {
                let run = s.run.as_ref()?;
                let outcome = run::run_outcome(s, zh);
                Some(match run.get("command").and_then(|v| v.as_str()) {
                    Some(command) => format!("{outcome} · {command}"),
                    None => outcome,
                })
            })
            .unwrap_or_default();
        let control = |id: &'static str, label: &'static str, icon: &'static str| {
            mac::icon_button(id, label, t, crate::icon(icon, 14., p.muted))
                .accessibility_id(id)
                .size(px(22.))
        };
        let can_split = terminal_id.is_some() && (split.is_some() || candidates.iter().any(|candidate| {
            terminal_id.as_ref() != Some(&candidate.id) && !self.pane_keeps_visible(&candidate.id)
        }));
        let close_view = if zh { "关闭终端视图" } else { "Close terminal view" };
        let views = div().flex_1().min_w_0().min_h_0().flex()
            .when(split.is_some_and(|split| split.axis == Axis::Vertical), |views| views.flex_col())
            .child(div().flex_1().min_w_0().min_h_0().flex().flex_col().child(content))
            .when_some(split_view, |views, terminal| {
                views.child(div().flex_1().min_h_0().min_w_0().relative().flex().flex_col()
                    .border_1().border_color(t.hairline())
                    .child(terminal)
                    .child(control("drawer-close-secondary", close_view, "x").absolute().right(px(4.)).top(px(4.))
                        .bg(t.menu_fill())
                        .on_click(cx.listener(|shell, _, window, cx| shell.close_drawer_view(true, window, cx)))))
            });
        let bar = div()
            .h(px(30.))
            .flex_none()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(7.))
            .border_b_1()
            .border_color(p.border)
            .child(
                div().size(px(14.)).flex_none().relative().top(px(1.))
                    .child(crate::icons::duotone(crate::icons::Duotone::Terminal, 14., p.muted)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(detail),
            )
            .child(control("drawer-split-horizontal", if zh { "水平并排" } else { "Split side by side" }, "columns-2")
                .disabled(!can_split)
                .on_click(cx.listener(|shell, _, window, cx| shell.split_terminal_drawer(Axis::Horizontal, window, cx))))
            .child(control("drawer-split-vertical", if zh { "上下分割" } else { "Split above and below" }, "rows-2")
                .disabled(!can_split)
                .on_click(cx.listener(|shell, _, window, cx| shell.split_terminal_drawer(Axis::Vertical, window, cx))))
            .child(control("drawer-close-view", close_view, "panel-bottom-close")
                .disabled(terminal_id.is_none())
                .on_click(cx.listener(|shell, _, window, cx| shell.close_drawer_view(false, window, cx))))
            .child(
                control(
                    "drawer-new",
                    if zh { "新建终端" } else { "New terminal" },
                    "plus",
                )
                .on_click(cx.listener(|s, _, w, cx| s.create_drawer_terminal(w, cx))),
            )
            .child(
                control(
                    "drawer-close",
                    if zh {
                        "隐藏终端抽屉"
                    } else {
                        "Hide terminal drawer"
                    },
                    "x",
                )
                .on_click(cx.listener(|s, _, w, cx| s.toggle_terminal_drawer(w, cx))),
            );
        Some(
            div()
                .id("terminal-drawer")
                .accessibility_id("terminal-drawer")
                .relative()
                .flex_none()
                .h(px(height))
                .min_h(px(0.))
                .border_t_1()
                .border_color(p.border.opacity(0.8))
                .bg(p.bg)
                .flex()
                .flex_col()
                .child(bar)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(views)
                        .when_some(sessions, |row, sessions| row.child(sessions)),
                )
                .child(grip)
                .into_any_element(),
        )
    }

    /// Track the resize drag at the workspace root. The cursor can leave the
    /// drawer while increasing its height, so the drawer itself cannot own this
    /// listener without cutting the drag short at its top edge.
    pub(crate) fn track_drawer_resize(
        &self,
        root: Div,
        available: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let (minimum, maximum) = drawer_height_limits(available);
        root.on_mouse_move(cx.listener(move |shell, event: &MouseMoveEvent, _, cx| {
            let Some((origin, start)) = shell.drawer.drag else {
                return;
            };
            if event.pressed_button == Some(MouseButton::Left) {
                shell.drawer.height =
                    Some((start + origin - f32::from(event.position.y)).clamp(minimum, maximum));
            } else {
                shell.drawer.drag = None;
            }
            cx.notify();
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|shell, _, _, cx| {
                if shell.drawer.drag.take().is_some() {
                    if let Some(chat) = shell.active.clone() {
                        shell.persist_terminal_drawer_preferences(&chat);
                    }
                    cx.notify();
                }
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|shell, _, _, cx| {
                if shell.drawer.drag.take().is_some() {
                    if let Some(chat) = shell.active.clone() {
                        shell.persist_terminal_drawer_preferences(&chat);
                    }
                    cx.notify();
                }
            }),
        )
    }
}

fn drawer_placeholder(label: &str, p: Palette) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .p(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.))
        .text_color(p.muted)
        .child(label.to_owned())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_HEIGHT, DrawerState, drawer_height_limits, terminal_hosted};

    #[test]
    fn drawer_height_keeps_the_nominal_minimum_without_overflowing_a_short_chat() {
        assert_eq!(drawer_height_limits(600.), (180., 450.));
        assert_eq!(drawer_height_limits(120.), (90., 90.));
        assert_eq!(DEFAULT_HEIGHT, 280.);
    }

    #[test]
    fn drawer_selection_and_height_are_independent_per_chat_preferences() {
        let mut drawer = DrawerState::default();
        drawer.open_for_chat.insert("chat-a".into());
        drawer.active.insert("chat-a".into(), "terminal-a".into());
        drawer.height = Some(336.);
        assert!(drawer.open_for("chat-a"));
        assert_eq!(drawer.active_for("chat-a"), Some("terminal-a"));
        assert!(!drawer.open_for("chat-b"));
        assert_eq!(drawer.active_for("chat-b"), None);
        assert_eq!(drawer.height(900.), 336.);
    }

    #[test]
    fn failed_creation_requires_an_explicit_retry_request() {
        let mut drawer = DrawerState::default();
        drawer.creation_failed_for.insert("chat".into());
        assert!(drawer.creation_failed_for.contains("chat"));
        assert!(!drawer.create_requested_for.contains("chat"));
        drawer.creation_failed_for.remove("chat");
        drawer.create_requested_for.insert("chat".into());
        assert!(!drawer.creation_failed_for.contains("chat"));
        assert!(drawer.create_requested_for.contains("chat"));
    }

    #[test]
    fn one_terminal_entity_has_only_one_host_surface() {
        assert!(terminal_hosted(Some("terminal"), None, "terminal"));
        assert!(terminal_hosted(None, Some("terminal"), "terminal"));
        assert!(!terminal_hosted(Some("other"), Some("other"), "terminal"));
    }
}

//! The command palette (`CommandPalette.tsx`, Ctrl K or the sidebar's 搜索) and the bell's notifications popover
//! (`ShellMenus.tsx::NotificationMenu`).
//!
//! The palette lists actions, the workbench views (with a session open), projects and sessions; it filters on label,
//! detail and group as you type; ↑ ↓ select, Enter runs, Esc closes. The session order is captured when it opens, so
//! rows never move under the pointer. Design Mode follows the availability of a browser annotation host.

use std::collections::HashMap;

use super::{
    right_panel::{ReviewScope, Surface},
    sidebar_modes::SidebarMode,
};
use crate::icons::tool_icon;
use crate::new_session::DraftScope;
use crate::session_link::{SessionLink, parse_session_link};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use threadterm_client::protocol::{Session, group::GroupSummary};

use super::{Page, Shell};
use crate::{icon, sidebar};

actions!(threadterm, [OpenCommand]);

/// What a palette row does.
#[derive(Clone)]
enum Action {
    DesignMode,
    NewSession,
    NewGroup,
    Group(String),
    Terminals,
    Inbox,
    Settings,
    Sidebar(SidebarMode),
    Surface(Surface),
    Overview,
    TerminalDrawer,
    RightPanel,
    SearchMessages(String),
    Project(String),
    Session(String),
    SessionLink {
        session: SessionLink,
        target: LinkTarget,
    },
}

/// A link never gains authority from its text. It can only name this runtime,
/// a computer already present in the encrypted local registry, or nothing.
#[derive(Clone)]
enum LinkTarget {
    Current,
    Machine(String),
    Unpaired,
}

fn action_disabled(action: &Action) -> bool {
    matches!(
        action,
        Action::DesignMode
            | Action::SessionLink {
                target: LinkTarget::Unpaired,
                ..
            }
    )
}

struct Entry {
    key: String,
    group: &'static str,
    label: String,
    detail: String,
    glyph: &'static str,
    provider: Option<String>,
    tone: Option<Hsla>,
    action: Action,
}

pub struct Command {
    input: Entity<InputState>,
    active: usize,
    /// Keeps keyboard selection in the scrollable result viewport.
    results_scroll: ScrollHandle,
    /// Visited sessions first, then recency. The order is fixed when opened.
    order: HashMap<String, usize>,
    _sub: Subscription,
}

fn time(text: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(text).ok()
}

/// Freeze the ranking for the lifetime of the palette. A new runtime event can
/// update a label without moving the row the user is selecting.
pub(super) fn recent_session_ids(
    sessions: &[Session],
    groups: &[GroupSummary],
    recent: &[String],
) -> Vec<String> {
    let mut rows: Vec<_> = sessions
        .iter()
        .filter(|s| s.code_review.is_none() && s.group.is_none())
        .map(|s| (s.id.clone(), time(&s.updated_at)))
        .chain(
            groups
                .iter()
                .map(|g| (crate::group::tab_key(&g.id), time(&g.updated_at))),
        )
        .collect();
    rows.sort_by(|(a, at), (b, bt)| {
        let rank = |id| {
            recent
                .iter()
                .position(|key| key == id)
                .unwrap_or(usize::MAX)
        };
        rank(a).cmp(&rank(b)).then(bt.cmp(at)).then(a.cmp(b))
    });
    rows.into_iter().map(|(id, _)| id).collect()
}

impl Shell {
    fn session_link_entry(&self, session: SessionLink, cx: &App) -> Entry {
        let (target, machine) = if self
            .machine
            .as_ref()
            .is_some_and(|machine| machine.pin == session.host)
        {
            (
                LinkTarget::Current,
                self.machine.as_ref().unwrap().name.clone(),
            )
        } else if let Some(hub) = self.computers.as_ref() {
            let hub = hub.read(cx);
            if hub.local_pin().as_deref() == Some(session.host.as_str()) {
                (
                    if self.machine.is_some() {
                        LinkTarget::Machine("local".into())
                    } else {
                        LinkTarget::Current
                    },
                    if self.zh { "本机" } else { "This computer" }.into(),
                )
            } else if let Some((id, name)) = hub.machine_for_pin(&session.host) {
                (LinkTarget::Machine(id), name)
            } else {
                (
                    LinkTarget::Unpaired,
                    if self.zh {
                        "这台电脑还没有配对"
                    } else {
                        "This computer is not paired"
                    }
                    .into(),
                )
            }
        } else {
            (
                LinkTarget::Unpaired,
                if self.zh {
                    "这台电脑还没有配对"
                } else {
                    "This computer is not paired"
                }
                .into(),
            )
        };
        let title = if session.title.is_empty() {
            session.id.clone()
        } else {
            session.title.clone()
        };
        Entry {
            key: format!("session-link:{}", session.id),
            group: if self.zh {
                "会话链接"
            } else {
                "Session link"
            },
            label: if self.zh {
                "打开会话链接"
            } else {
                "Open session link"
            }
            .into(),
            detail: if matches!(target, LinkTarget::Unpaired) {
                format!("{title} · {machine}")
            } else if self.zh {
                format!("{title} · 来自 {machine}")
            } else {
                format!("{title} · From {machine}")
            },
            glyph: "external-link",
            provider: None,
            tone: None,
            action: Action::SessionLink { session, target },
        }
    }

    pub(super) fn open_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command.is_some() {
            return;
        }
        let zh = self.zh;
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if zh {
                "搜索会话和命令…"
            } else {
                "Search sessions and commands…"
            })
        });
        self.remember_focus(window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        let sub =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(command) = this.command.as_mut() {
                            command.active = 0;
                            command.results_scroll.scroll_to_item(0);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.run_active(window, cx),
                    _ => {}
                },
            );
        self.notifications_open = false;
        self.command = Some(Command {
            input,
            active: 0,
            results_scroll: ScrollHandle::new(),
            order: recent_session_ids(&self.sessions, &self.groups, &self.recent_sessions)
                .into_iter()
                .enumerate()
                .map(|(i, id)| (id, i))
                .collect(),
            _sub: sub,
        });
        cx.notify();
    }

    pub(super) fn close_command(&mut self, cx: &mut Context<Self>) {
        self.command = None;
        cx.notify();
    }

    fn entries(&self, cx: &App) -> Vec<Entry> {
        let zh = self.zh;
        let t = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let pending = self.store.read(cx).pending_count();
        let mut out = vec![
            Entry {
                key: "browser:design-mode".into(),
                group: t("Browser", "浏览器"),
                label: t("Toggle Design Mode", "切换设计模式").into(),
                detail: "Ctrl+Shift+D".into(),
                glyph: "pencil",
                provider: None,
                tone: None,
                action: Action::DesignMode,
            },
            Entry {
                key: "new".into(),
                group: t("Actions", "动作"),
                label: t("New session", "新会话").into(),
                detail: t("Start a draft", "打开会话草稿").into(),
                glyph: "plus",
                provider: None,
                tone: None,
                action: Action::NewSession,
            },
            Entry {
                key: "new-group".into(),
                group: t("Actions", "动作"),
                label: t("New group chat…", "新建群聊…").into(),
                detail: t("Work with several agents", "与多个智能体协作").into(),
                glyph: "users",
                provider: None,
                tone: None,
                action: Action::NewGroup,
            },
            Entry {
                key: "all".into(),
                group: t("Actions", "动作"),
                label: t("All sessions", "全部会话").into(),
                detail: t("Browse sessions", "查找会话与记录").into(),
                glyph: "square-terminal",
                provider: None,
                tone: None,
                action: Action::Terminals,
            },
            Entry {
                key: "inbox".into(),
                group: t("Actions", "动作"),
                label: t("Needs me", "需要我").into(),
                detail: if zh {
                    format!("{pending} 项")
                } else {
                    format!("{pending} pending")
                },
                glyph: "inbox",
                provider: None,
                tone: None,
                action: Action::Inbox,
            },
            Entry {
                key: "settings".into(),
                group: t("Actions", "动作"),
                label: t("Settings", "设置").into(),
                detail: t("Local preferences", "本地偏好").into(),
                glyph: "settings",
                provider: None,
                tone: None,
                action: Action::Settings,
            },
        ];
        for (key, label, glyph, mode) in [
            (
                "worktree",
                t("Worktree view", "工作树视图"),
                "git-branch",
                SidebarMode::Worktree,
            ),
            (
                "sessions",
                t("Sessions view", "会话视图"),
                "messages-square",
                SidebarMode::Sessions,
            ),
        ] {
            out.push(Entry {
                key: format!("sidebar:{key}"),
                group: t("Sidebar", "侧栏"),
                label: label.into(),
                detail: String::new(),
                glyph,
                provider: None,
                tone: None,
                action: Action::Sidebar(mode),
            });
        }
        if self.active.is_some() {
            for (key, label, shortcut, glyph, action) in [
                (
                    "browser",
                    t("Open browser…", "打开浏览器…"),
                    "Ctrl+Alt+/",
                    "globe",
                    Action::Surface(Surface::Browser { service: None }),
                ),
                (
                    "workbench:files",
                    t("Files", "文件"),
                    "Ctrl+Shift+E",
                    "folder",
                    Action::Surface(Surface::Files),
                ),
                (
                    "workbench:search",
                    t("Search files", "搜索文件"),
                    "Ctrl+Shift+F",
                    "search",
                    Action::Surface(Surface::Search),
                ),
                (
                    "workbench:git",
                    t("Review worktree", "审查工作区"),
                    "Ctrl+Shift+G",
                    "file-diff",
                    Action::Surface(Surface::Review {
                        scope: ReviewScope::WorkingTree,
                    }),
                ),
                (
                    "session-overview",
                    t("Toggle session overview", "切换会话概览"),
                    "Ctrl+Shift+B",
                    "square-menu",
                    Action::Overview,
                ),
                (
                    "terminal-drawer",
                    t("Toggle terminal drawer", "切换终端抽屉"),
                    "Ctrl+J",
                    "square-terminal",
                    Action::TerminalDrawer,
                ),
                (
                    "right-panel",
                    t("Toggle right panel", "切换右侧面板"),
                    "Ctrl+Alt+B",
                    "panel-right",
                    Action::RightPanel,
                ),
            ] {
                out.push(Entry {
                    key: key.into(),
                    group: t("Session tools", "会话工具"),
                    label: label.into(),
                    detail: shortcut.into(),
                    glyph,
                    provider: None,
                    tone: None,
                    action,
                });
            }
        }
        for project in &self.projects {
            out.push(Entry {
                key: format!("project:{}", project.id),
                group: t("Projects", "项目"),
                label: project.name.clone(),
                detail: crate::shell::menus::display_path(&project.path),
                glyph: "folder",
                provider: None,
                tone: None,
                action: Action::Project(project.id.clone()),
            });
        }
        let store = self.store.read(cx);
        for group in store
            .groups
            .iter()
            .filter(|group| store.group_page_visibility(group) != "removed")
        {
            out.push(Entry {
                key: format!("group:{}", group.id),
                group: t("Sessions", "会话"),
                label: group.title.clone(),
                detail: t("Group chat", "群聊").into(),
                glyph: "users",
                provider: None,
                tone: None,
                action: Action::Group(group.id.clone()),
            });
        }
        let Some(command) = self.command.as_ref() else {
            return out;
        };
        let sessions = self.sessions.iter().filter(|s| {
            s.code_review.is_none()
                && s.group.is_none()
                && self.store.read(cx).page_visibility(s) != "removed"
        });
        let providers = &self.store.read(cx).providers;
        let (needs, failed) = (Hsla::from(rgb(0xff9f0a)), Hsla::from(rgb(0xff453a)));
        for session in sessions {
            let provider_name = providers
                .iter()
                .find(|p| p.id == session.provider)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| session.provider.clone());
            let attention = sidebar::attention(session);
            let state = match attention {
                "needs" => t("Needs you", "等待你处理"),
                "running" => t("Working", "工作中"),
                "failed" => t("Failed", "失败"),
                _ if sidebar::ended(session) => t("Ended", "已结束"),
                _ => t("Idle", "空闲"),
            };
            let project = self
                .projects
                .iter()
                .find(|p| Some(&p.id) == session.project_id.as_ref())
                .map(|p| p.name.clone());
            let detail = [Some(provider_name), Some(state.to_owned()), project]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            let tone = match attention {
                "needs" => Some(needs),
                "running" => Some(self.p.running),
                "failed" => Some(failed),
                _ => None,
            };
            let provider = if session.mode == "terminal" {
                session
                    .terminal_agent
                    .clone()
                    .unwrap_or_else(|| "shell".into())
            } else {
                session.provider.clone()
            };
            out.push(Entry {
                key: format!("session:{}", session.id),
                group: t("Sessions", "会话"),
                label: session.title.clone(),
                detail,
                glyph: "square-terminal",
                provider: Some(provider),
                tone,
                action: Action::Session(session.id.clone()),
            });
        }
        out.sort_by_key(|entry| match &entry.action {
            Action::Session(id) => (0, command.order.get(id).copied().unwrap_or(usize::MAX)),
            Action::Group(id) => (
                0,
                command
                    .order
                    .get(&crate::group::tab_key(id))
                    .copied()
                    .unwrap_or(usize::MAX),
            ),
            Action::NewSession
            | Action::Inbox
            | Action::Terminals
            | Action::NewGroup
            | Action::Settings => (1, 0),
            Action::Sidebar(_)
            | Action::Surface(_)
            | Action::Overview
            | Action::TerminalDrawer
            | Action::RightPanel => (2, 0),
            Action::Project(_) => (3, 0),
            Action::DesignMode | Action::SearchMessages(_) | Action::SessionLink { .. } => (4, 0),
        });
        out
    }

    /// The rows the query keeps; with no query only the first five sessions show (`CommandPalette.tsx`).
    fn visible(&self, cx: &App) -> Vec<Entry> {
        let Some(command) = self.command.as_ref() else {
            return Vec::new();
        };
        let raw_query = command.input.read(cx).value();
        let raw_query = raw_query.trim();
        if let Ok(session) = parse_session_link(raw_query) {
            return vec![self.session_link_entry(session, cx)];
        }
        let query = raw_query.to_lowercase();
        let mut recent_count = 0;
        let mut rows: Vec<_> = self
            .entries(cx)
            .into_iter()
            .filter_map(|mut entry| {
                if raw_query.is_empty() {
                    if matches!(&entry.action, Action::Group(_) | Action::Session(_)) {
                        let store = self.store.read(cx);
                        let eligible = match &entry.action {
                            Action::Session(id) => store.catalogue_session(store.session(id)?),
                            Action::Group(id) => store
                                .groups
                                .iter()
                                .find(|group| &group.id == id)
                                .is_some_and(|group| store.catalogue_group(group)),
                            _ => unreachable!(),
                        };
                        if !eligible {
                            return None;
                        }
                        if recent_count >= 5 {
                            return None;
                        }
                        recent_count += 1;
                        entry.group = if self.zh {
                            "最近会话"
                        } else {
                            "Recent sessions"
                        };
                    }
                } else if !format!("{} {} {}", entry.label, entry.detail, entry.group)
                    .to_lowercase()
                    .contains(&query)
                {
                    return None;
                }
                Some(entry)
            })
            .collect();
        if !raw_query.is_empty() {
            rows.push(Entry {
                key: "search-messages".into(),
                group: if self.zh { "正文" } else { "Messages" },
                label: if self.zh {
                    format!("在全部会话中搜索正文「{raw_query}」")
                } else {
                    format!("Search all session messages for “{raw_query}”")
                },
                detail: String::new(),
                glyph: "search",
                provider: None,
                tone: None,
                action: Action::SearchMessages(raw_query.to_owned()),
            });
        }
        rows
    }

    fn run_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if action_disabled(&action) {
            // Design Mode requires an annotation host. An embedded WebView2 page
            // has no annotation host, just as an empty desktop browser has none.
            return;
        }
        self.command = None;
        // These commands navigate to a new surface. Escape still returns to the
        // opener, while a completed command leaves focus at its destination.
        if !matches!(action, Action::Settings | Action::NewGroup) {
            self.previous_focus = None;
            self.overlay_visible = false;
            self.focus.focus(window, cx);
        }
        match action {
            Action::DesignMode => unreachable!(),
            Action::NewSession => self.open_new_draft(DraftScope::default(), window, cx),
            Action::NewGroup => self.start_group(None, None, window, cx),
            Action::Group(id) => self.open_group(&id, window, cx),
            Action::Terminals => self.show_page(Page::Terminals, window, cx),
            Action::Inbox => self.show_page(Page::Inbox, window, cx),
            Action::Settings => self.open_settings("appearance", window, cx),
            Action::Sidebar(mode) => self.set_sidebar_mode(mode, window, cx),
            Action::Surface(surface) => self.open_surface(surface, window, cx),
            Action::Overview => self.toggle_overview(window, cx),
            Action::TerminalDrawer => self.toggle_terminal_drawer(window, cx),
            Action::RightPanel => self.toggle_right_panel(window, cx),
            Action::SearchMessages(query) => {
                self.show_page(Page::Terminals, window, cx);
                if let Some(page) = &self.terminals_page {
                    page.update(cx, |page, cx| page.search_all_sessions(query, window, cx));
                }
            }
            // A project: show it in the sidebar and open its most recent session.
            Action::Project(id) => {
                self.closed_projects.remove(&id);
                let latest = self
                    .sessions
                    .iter()
                    .filter(|s| s.project_id.as_deref() == Some(id.as_str()) && !s.archived)
                    .max_by_key(|s| time(&s.updated_at))
                    .map(|s| s.id.clone());
                if let Some(session) = latest {
                    self.open_session(session, window, cx);
                }
            }
            Action::Session(id) => self.open_session(id, window, cx),
            Action::SessionLink {
                session,
                target: LinkTarget::Current,
            } => self.open_linked_session(session.id, session.title, None, None, window, cx),
            Action::SessionLink {
                session,
                target: LinkTarget::Machine(machine),
            } => {
                let Some(hub) = self.computers.clone() else {
                    return;
                };
                let result = hub.update(cx, |hub, cx| {
                    hub.open(
                        &machine,
                        crate::machines::Action::LinkedSession {
                            id: session.id,
                            title: session.title,
                            request_id: None,
                            machine_id: None,
                        },
                        cx,
                    )
                });
                if let Err(error) = result {
                    self.show_issue(error.to_string(), cx);
                }
            }
            Action::SessionLink {
                target: LinkTarget::Unpaired,
                ..
            } => unreachable!(),
        }
        cx.notify();
    }

    /// The common final step for a pasted locator and an incoming handoff. The
    /// title is display-only but makes a missing session actionable to the user.
    pub(crate) fn open_linked_session(
        &mut self,
        id: String,
        title: String,
        request_id: Option<String>,
        machine_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.sessions.iter().any(|session| session.id == id) {
            let title = if title.is_empty() { id } else { title };
            self.show_issue(
                if self.zh {
                    format!("找不到会话「{title}」")
                } else {
                    format!("Session \"{title}\" was not found")
                },
                cx,
            );
            return;
        }
        self.open_session(id, window, cx);
        if let Some((machine_id, request_id)) = machine_id.zip(request_id)
            && let Some(hub) = self.computers.clone()
        {
            let _ = hub.update(cx, |hub, cx| hub.ack_opened(machine_id, request_id, cx));
        }
    }

    fn run_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.command.as_ref().map(|c| c.active).unwrap_or(0);
        if let Some(entry) = self.visible(cx).into_iter().nth(active) {
            self.run_action(entry.action, window, cx);
        }
    }

    fn move_active(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.visible(cx);
        let count = rows.len();
        if let Some(command) = self.command.as_mut() {
            command.active = (command.active as isize + delta)
                .clamp(0, count.saturating_sub(1) as isize) as usize;
            // The scroll handle addresses direct children, which also include each
            // group heading. Reveal the selected row rather than letting arrows
            // walk past the visible results.
            let heading_count = rows
                .iter()
                .take(command.active + 1)
                .scan("", |previous, entry| {
                    let changed = *previous != entry.group;
                    *previous = entry.group;
                    Some(usize::from(changed))
                })
                .sum::<usize>();
            command
                .results_scroll
                .scroll_to_item(command.active + heading_count);
        }
        cx.notify();
    }

    pub(super) fn render_command(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let command = self.command.as_ref()?;
        let p = self.p;
        let zh = self.zh;
        let rows = self.visible(cx);
        let active = command.active.min(rows.len().saturating_sub(1));
        let selection_bg: Hsla = rgb(if p.dark { 0x243b55 } else { 0xe8f1ff }).into();
        let selection_fg: Hsla = rgb(if p.dark { 0xd9e9ff } else { 0x173b64 }).into();
        let mut list = div()
            .id("command-results")
            .accessibility_id("command-results")
            .role(Role::ListBox)
            .max_h(px(380.))
            .overflow_y_scroll()
            .track_scroll(&command.results_scroll)
            .flex()
            .flex_col()
            .pt(px(4.))
            .pl(px(8.))
            // Reserve the desktop scrollbar gutter. GPUI's overlay scrollbar
            // otherwise lets active rows extend 11px too far right.
            .pr(px(19.))
            .pb(px(8.));
        let mut last_group = "";
        let empty = rows.is_empty();
        for (at, entry) in rows.into_iter().enumerate() {
            if entry.group != last_group {
                last_group = entry.group;
                list = list.child(
                    div()
                        .flex_none()
                        .px(px(10.))
                        .h(px(22.))
                        .flex()
                        .items_center()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.faint)
                        .child(entry.group),
                );
            }
            let action = entry.action.clone();
            let selected = at == active;
            let disabled = action_disabled(&action);
            // `cmd-<key>` for UI Automation (the group probe and screen readers find rows by it).
            let name = SharedString::from(format!("{} · {}", entry.label, entry.detail));
            list = list.child(
                gpui_kit::base::Button::new(SharedString::from(format!("command-{}", entry.key)))
                    .accessibility_id(SharedString::from(format!("cmd-{}", entry.key)))
                    .role(Role::ListBoxOption)
                    .focusable(false)
                    .disabled(disabled)
                    .when(disabled, |row| {
                        row.aria_description(match &action {
                            Action::SessionLink { .. } if zh => "这台电脑还没有配对。",
                            Action::SessionLink { .. } => "This computer is not paired.",
                            _ if zh => "此浏览器不支持设计模式。",
                            _ => "Design Mode is unavailable in this browser.",
                        })
                    })
                    .aria_selected(selected)
                    .when(selected, |row| row.aria_active_descendant())
                    .aria_label(name)
                    .flex_none()
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(!disabled, |b| b.cursor_pointer())
                    .when(disabled, |b| b.opacity(0.5))
                    .border_l_2()
                    .border_color(transparent_black())
                    .when(selected, |row| {
                        row.bg(selection_bg)
                            .border_color(p.primary)
                            .text_color(selection_fg)
                    })
                    .active(move |style| style.bg(p.fill_selected))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered
                            && let Some(command) = this.command.as_mut()
                            && command.active != at
                        {
                            command.active = at;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_action(action.clone(), window, cx)
                    }))
                    .map(|this| match &entry.provider {
                        Some(provider) => this.child(crate::settings::terminal_icons::mark(
                            provider,
                            16.,
                            p,
                            &self.store.read(cx).settings,
                        )),
                        None => this.child({
                            let color = if selected { selection_fg } else { p.muted };
                            let glyph = tool_icon(entry.glyph, 16., color);
                            // In these 13 px Chinese tool labels, the ink centre sits
                            // one pixel above the midpoint of the 34 px menu row.
                            if zh
                                && matches!(
                                    &entry.action,
                                    Action::SessionLink { .. }
                                        | Action::Overview
                                        | Action::RightPanel
                                        | Action::TerminalDrawer
                                        | Action::Surface(
                                            Surface::Files
                                                | Surface::Search
                                                | Surface::Review { .. }
                                        )
                                )
                            {
                                div()
                                    .flex_none()
                                    .relative()
                                    .top(px(-1.))
                                    .child(glyph)
                                    .into_any_element()
                            } else {
                                glyph
                            }
                        }),
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if selected { selection_fg } else { p.text })
                            .child(SharedString::from(entry.label)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(240.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when_some(entry.tone, |this, tone| {
                                this.child(div().flex_none().size(px(6.)).rounded_full().bg(tone))
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(if selected { selection_fg } else { p.muted })
                                    .child(SharedString::from(entry.detail)),
                            ),
                    ),
            );
        }
        if empty {
            list = list.child(
                div()
                    .px(px(10.))
                    .py(px(14.))
                    .text_size(px(12.5))
                    .text_color(p.muted)
                    .child(if zh {
                        "没有匹配命令。试试项目名或会话名。"
                    } else {
                        "No matching commands. Try a project or session name."
                    }),
            );
        }
        let foot = |text: &'static str| div().text_size(px(11.)).text_color(p.faint).child(text);
        Some(
            div()
                .id("command-scrim")
                .absolute()
                .inset_0()
                .bg(hsla(0., 0., 0., 0.12))
                .flex()
                .justify_center()
                .items_start()
                // The desktop CSS anchors at 13% then translates the dialog in
                // its overlay. Its measured 900px capture is y=225, which is
                // the equivalent direct GPUI placement.
                .pt(window.viewport_size().height * 0.25)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_command(cx)),
                )
                .child(
                    div()
                        .id("command")
                        .w(px(620.).min(window.viewport_size().width - px(32.)))
                        .max_h(px(560.))
                        .rounded(px(14.))
                        .bg(super::menus::menu_fill(p))
                        .shadow(super::menus::menu_shadow(p, true))
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            match event.keystroke.key.as_str() {
                                "down" => {
                                    this.move_active(1, cx);
                                    cx.stop_propagation();
                                }
                                "up" => {
                                    this.move_active(-1, cx);
                                    cx.stop_propagation();
                                }
                                "escape" => {
                                    this.close_command(cx);
                                    cx.stop_propagation();
                                }
                                _ => {}
                            }
                        }))
                        .child(
                            div()
                                .h(px(54.))
                                .px(px(18.))
                                .flex()
                                .items_center()
                                .border_b_1()
                                .border_color(p.border)
                                .when(
                                    command.input.read(cx).focus_handle(cx).is_focused(window),
                                    |field| {
                                        field.border_b_2().border_color(p.primary.opacity(0.45))
                                    },
                                )
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Input::new(&command.input)
                                            .appearance(false)
                                            .px(px(0.))
                                            .py(px(0.))
                                            .h(px(36.))
                                            .line_height(px(26.))
                                            .text_size(px(20.))
                                            .accessibility_id("command-input"),
                                    ),
                                ),
                        )
                        .child(list)
                        .child(
                            div()
                                .h(px(32.))
                                .px(px(14.))
                                .border_t_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .gap(px(16.))
                                .child(foot(if zh {
                                    "↑ ↓ 选择"
                                } else {
                                    "↑ ↓ Select"
                                }))
                                .child(foot(if zh { "Enter 打开" } else { "Enter Open" }))
                                .child(foot(if zh { "Esc 关闭" } else { "Esc Close" })),
                        ),
                )
                .with_animation(
                    "command-appear",
                    Animation::new(std::time::Duration::from_millis(120)),
                    |overlay, progress| overlay.opacity(progress),
                )
                .into_any_element(),
        )
    }

    /// The bell: the newest twelve inbox items, mark all read, open the inbox.
    pub(super) fn render_notifications(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.notifications_open {
            return None;
        }
        let p = self.p;
        let zh = self.zh;
        let store = self.store.read(cx);
        let mut items = store.inbox_items.clone();
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let unread: Vec<String> = items
            .iter()
            .filter(|item| !item.read)
            .map(|item| item.id.clone())
            .collect();
        let kind = |kind: &str| -> String {
            match (kind, zh) {
                ("approval", true) => "需要批准".into(),
                ("approval", false) => "Approval".into(),
                ("error", true) => "错误".into(),
                ("error", false) => "Error".into(),
                ("waiting", true) => "等待".into(),
                ("waiting", false) => "Waiting".into(),
                ("reply", true) => "回复".into(),
                ("reply", false) => "Reply".into(),
                (other, _) => crate::pages::inbox_label(other, zh).0.to_owned(),
            }
        };
        let local_time = |value: &str| {
            chrono::DateTime::parse_from_rfc3339(value)
                .map(|time| {
                    time.with_timezone(&chrono::Local)
                        .format("%Y/%m/%d %H:%M")
                        .to_string()
                })
                .unwrap_or_else(|_| value.get(..16).unwrap_or(value).replace('T', " "))
        };
        let foot = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .accessibility_id(id)
                .role(Role::Button)
                .aria_label(text)
                .flex_1()
                .h(px(24.))
                .px(px(10.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .text_size(px(12.5))
                .text_color(p.text)
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
                .child(text)
        };
        let empty = items.is_empty();
        Some(
            div()
                .id("notifications-scrim")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.notifications_open = false;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("notifications")
                        .accessibility_id("notifications")
                        .role(Role::Menu)
                        .aria_label(if zh { "通知" } else { "Notifications" })
                        .absolute()
                        .left(px(8.))
                        .top(px(54.))
                        .w(px(340.))
                        .p(px(5.))
                        .rounded(px(9.))
                        .bg(super::menus::menu_fill(p))
                        .shadow(super::menus::menu_shadow(p, false))
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .id("notifications-header")
                                .accessibility_id("notifications-header")
                                .role(Role::Region)
                                .aria_label(if zh {
                                    "通知标题"
                                } else {
                                    "Notification header"
                                })
                                .h(px(45.))
                                .flex_none()
                                .px(px(10.))
                                .border_b_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .text_size(px(13.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text)
                                .child(if zh {
                                    "通知 · 需要你处理的事项"
                                } else {
                                    "Notifications · needs your attention"
                                })
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .id("notifications-close")
                                        .accessibility_id("notifications-close")
                                        .role(Role::Button)
                                        .aria_label(if zh {
                                            "关闭通知"
                                        } else {
                                            "Close notifications"
                                        })
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(p.fill_hover))
                                        .child(icon("x", 16., p.muted))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.notifications_open = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id("notification-list")
                                .accessibility_id("notification-list")
                                .role(Role::ListBox)
                                .max_h(px(360.))
                                .overflow_y_scroll()
                                .pr(px(11.))
                                .flex()
                                .flex_col()
                                .when(empty, |this| {
                                    this.child(
                                        div()
                                            .px(px(10.))
                                            .py(px(14.))
                                            .text_size(px(12.5))
                                            .text_color(p.muted)
                                            .child(if zh {
                                                "暂时没有需要处理的事项。"
                                            } else {
                                                "No notifications."
                                            }),
                                    )
                                })
                                .children(items.into_iter().take(12).map(|item| {
                                    let (id, session, read) =
                                        (item.id.clone(), item.session_id.clone(), item.read);
                                    div()
                                        .id(SharedString::from(format!("notification-{}", item.id)))
                                        .accessibility_id(SharedString::from(format!(
                                            "notification-{}",
                                            item.id
                                        )))
                                        .role(Role::ListBoxOption)
                                        .aria_label(format!(
                                            "{} · {}",
                                            item.title,
                                            kind(&item.kind)
                                        ))
                                        .h(px(55.))
                                        .flex_none()
                                        .p(px(10.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_start()
                                        .gap(px(10.))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(p.fill_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.notifications_open = false;
                                            if !read {
                                                this.store.update(cx, |store, cx| {
                                                    store.read_inbox(vec![id.clone()], cx)
                                                });
                                            }
                                            if !session.is_empty() {
                                                this.open_session(session.clone(), window, cx);
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .mt(px(6.))
                                                .flex_none()
                                                .size(px(7.))
                                                .rounded_full()
                                                .bg(if read {
                                                    p.faint.opacity(0.4)
                                                } else {
                                                    Hsla::from(rgb(0xff9500))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(13.))
                                                        .line_height(px(17.))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(p.text)
                                                        .child(SharedString::from(
                                                            item.title.clone(),
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .text_color(p.muted)
                                                        .child(SharedString::from(format!(
                                                            "{} · {}",
                                                            kind(&item.kind),
                                                            local_time(&item.created_at)
                                                        ))),
                                                ),
                                        )
                                })),
                        )
                        .child(
                            div()
                                .id("notifications-footer")
                                .accessibility_id("notifications-footer")
                                .role(Role::Region)
                                .aria_label(if zh {
                                    "通知操作"
                                } else {
                                    "Notification actions"
                                })
                                .h(px(37.))
                                .flex_none()
                                .p(px(6.))
                                .gap(px(4.))
                                .border_t_1()
                                .border_color(p.border)
                                .flex()
                                .child(
                                    foot(
                                        "notifications-read",
                                        if zh {
                                            "全部标为已读"
                                        } else {
                                            "Mark all read"
                                        },
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let ids = unread.clone();
                                            this.store
                                                .update(cx, |store, cx| store.read_inbox(ids, cx));
                                            this.notifications_open = false;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    foot(
                                        "notifications-inbox",
                                        if zh {
                                            "查看全部待处理"
                                        } else {
                                            "Open inbox"
                                        },
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.notifications_open = false;
                                            this.show_page(Page::Inbox, window, cx);
                                        },
                                    )),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, LinkTarget, action_disabled, recent_session_ids};
    use crate::session_link::SessionLink;
    use serde_json::json;
    use threadterm_client::protocol::{Session, group::GroupSummary};

    #[test]
    fn recent_sessions_and_rooms_precede_latest_activity_with_stable_ties() {
        let mut fixture = json!([
            {"id":"b","updatedAt":"2026-11-27T12:00:00Z"},
            {"id":"a","updatedAt":"2026-11-27T12:00:00Z"},
            {"id":"c","updatedAt":"2026-11-27T14:00:00.050+02:00"},
            {"id":"visited","updatedAt":"2026-11-25T12:00:00Z"},
            {"id":"member","group":{"id":"room","handle":"bot"}},
            {"id":"review-worker","codeReview":{}}
        ]);
        for item in fixture.as_array_mut().unwrap() {
            item["title"] = json!("Session");
            item["provider"] = json!("codex");
            item["mode"] = json!("chat");
            item["status"] = json!("idle");
        }
        let sessions: Vec<Session> = serde_json::from_value(fixture).unwrap();
        let groups: Vec<GroupSummary> = serde_json::from_value(json!([
            {"id":"room","title":"Room","members":[],"updatedAt":"2026-11-28T12:00:00Z"}
        ]))
        .unwrap();
        assert_eq!(
            recent_session_ids(&sessions, &groups, &["visited".into(), "gone".into()]),
            ["visited", "group:room", "c", "a", "b"]
        );
    }

    #[test]
    fn unpaired_session_link_palette_item_is_disabled() {
        let session = SessionLink {
            host: "AB".repeat(32),
            id: "missing-session".into(),
            title: "Cards".into(),
        };
        assert!(action_disabled(&Action::SessionLink {
            session: session.clone(),
            target: LinkTarget::Unpaired,
        }));
        assert!(!action_disabled(&Action::SessionLink {
            session,
            target: LinkTarget::Current,
        }));
    }
}

//! The command palette (`CommandPalette.tsx`, Ctrl K or the sidebar's 搜索) and the bell's notifications popover
//! (`ShellMenus.tsx::NotificationMenu`).
//!
//! The palette lists actions, the workbench views (with a session open), projects and sessions; it filters on label,
//! detail and group as you type; ↑ ↓ select, Enter runs, Esc closes. The session order is captured when it opens, so
//! rows never move under the pointer. Design Mode follows the availability of a browser annotation host.

use std::collections::HashMap;
use std::time::SystemTime;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use threadterm_client::protocol::Session;
use threadterm_workbench::View as WbView;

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
    Panel(WbView),
    Browser,
    Project(String),
    Session(String),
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
    /// Session order captured on open (`paletteOrder`): live sessions by activity, then the rest newest first.
    order: HashMap<String, usize>,
    _sub: Subscription,
}

fn time(text: &str) -> u64 {
    crate::island::parse_utc(text)
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `paletteOrder`: live sessions first (needing you, then working, then the rest, newest first), then ended ones.
fn order(sessions: &[Session]) -> HashMap<String, usize> {
    let rank = |s: &Session| match sidebar::attention(s) {
        "needs" => 0,
        "running" => 1,
        _ => 2,
    };
    let (mut live, mut rest): (Vec<&Session>, Vec<&Session>) = sessions
        .iter()
        .filter(|s| s.code_review.is_none())
        .partition(|s| !s.archived && !sidebar::ended(s));
    live.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then(time(&b.updated_at).cmp(&time(&a.updated_at)))
    });
    rest.sort_by(|a, b| {
        time(&b.updated_at)
            .cmp(&time(&a.updated_at))
            .then(a.id.cmp(&b.id))
    });
    live.into_iter()
        .chain(rest)
        .enumerate()
        .map(|(at, s)| (s.id.clone(), at))
        .collect()
}

impl Shell {
    pub(super) fn open_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command.is_some() {
            return;
        }
        let zh = self.zh;
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if zh {
                "搜索命令、项目、会话，或切换终端…"
            } else {
                "Search commands, projects, sessions, or switch terminals…"
            })
        });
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
        self.command = Some(Command {
            input,
            active: 0,
            results_scroll: ScrollHandle::new(),
            order: order(&self.sessions),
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
        let unread = self.inbox;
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
                label: t("New terminal", "新建终端").into(),
                detail: t("Create a session", "创建后直达会话").into(),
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
                label: t("All terminals", "打开所有终端").into(),
                detail: t("Browse sessions", "查找会话与记录").into(),
                glyph: "square-terminal",
                provider: None,
                tone: None,
                action: Action::Terminals,
            },
            Entry {
                key: "inbox".into(),
                group: t("Actions", "动作"),
                label: t("Open inbox", "打开待处理队列").into(),
                detail: if zh {
                    format!("{unread} 项")
                } else {
                    format!("{unread} unread")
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
        if self.active.is_some() {
            for (key, label, detail, glyph, view) in [
                (
                    "files",
                    t("Files", "文件"),
                    t("Browse the workspace", "浏览工作区文件"),
                    "folder",
                    WbView::Files,
                ),
                (
                    "search",
                    t("Search in files", "在文件中搜索"),
                    "",
                    "search",
                    WbView::Search,
                ),
                (
                    "scm",
                    t("Source Control", "源代码管理"),
                    "",
                    "git-branch",
                    WbView::SourceControl,
                ),
                (
                    "changes",
                    t("Agent changes", "Agent 改动"),
                    t("Review changes since checkpoints", "审查检查点以来的改动"),
                    "file-diff",
                    WbView::AgentChanges,
                ),
            ] {
                out.push(Entry {
                    key: format!("workbench:{key}"),
                    group: t("Workspace", "工作区"),
                    label: label.into(),
                    detail: detail.into(),
                    glyph,
                    provider: None,
                    tone: None,
                    action: Action::Panel(view),
                });
            }
        }
        // ux-w2 · browser actions always act on a particular conversation.
        if self.page == Page::Session && self.catalogue_scope.is_none() && self.active.is_some() {
            out.push(Entry {
                key: "browser".into(),
                group: t("Workspace", "工作区"),
                label: t("Open browser", "打开浏览器").into(),
                detail: t("Current session · Ctrl+Alt+/", "当前会话 · Ctrl+Alt+/").into(),
                glyph: "globe",
                provider: None,
                tone: None,
                action: Action::Browser,
            });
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
        for group in &self.store.read(cx).groups {
            out.push(Entry {
                key: format!("group:{}", group.id),
                group: t("Group chats", "群聊"),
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
        let mut sessions: Vec<&Session> = self
            .sessions
            .iter()
            .filter(|s| s.code_review.is_none())
            .collect();
        let at = |s: &Session| command.order.get(&s.id).copied().unwrap_or(usize::MAX);
        sessions.sort_by(|a, b| {
            at(a)
                .cmp(&at(b))
                .then(time(&b.created_at).cmp(&time(&a.created_at)))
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
        // The desktop puts the contextual workspace commands before global
        // navigation. It keeps keyboard selection stable because the command
        // order is captured before filtering.
        out.sort_by_key(|entry| match entry.group {
            "浏览器" | "Browser" => 0,
            "工作区" | "Workspace" => 1,
            "动作" | "Actions" => 2,
            "项目" | "Projects" => 3,
            "群聊" | "Group chats" => 4,
            "会话" | "Sessions" => 5,
            _ => 6,
        });
        out
    }

    /// The rows the query keeps; with no query only the first five sessions show (`CommandPalette.tsx`).
    fn visible(&self, cx: &App) -> Vec<Entry> {
        let Some(command) = self.command.as_ref() else {
            return Vec::new();
        };
        let query = command.input.read(cx).value().trim().to_lowercase();
        let mut sessions = 0;
        self.entries(cx)
            .into_iter()
            .filter(|e| {
                format!("{} {} {}", e.label, e.detail, e.group)
                    .to_lowercase()
                    .contains(&query)
            })
            .filter(|e| {
                if !query.is_empty() || !e.key.starts_with("session:") {
                    return true;
                }
                sessions += 1;
                sessions <= 5
            })
            .collect()
    }

    fn run_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(action, Action::DesignMode) {
            // Design Mode requires an annotation host. An embedded WebView2 page
            // has no annotation host, just as an empty desktop browser has none.
            return;
        }
        self.command = None;
        match action {
            Action::DesignMode => unreachable!(),
            Action::NewSession => self.new_chat(window, cx),
            Action::NewGroup => self.start_group(None, None, window, cx),
            Action::Group(id) => self.open_group(&id, window, cx),
            Action::Terminals => self.show_page(Page::Terminals, window, cx),
            Action::Inbox => self.show_page(Page::Inbox, window, cx),
            Action::Settings => self.open_settings("appearance", window, cx),
            // ux-stub (W4): palette entries use the same routes as the sidebar controls.
            Action::Panel(view) => {
                let view = match view {
                    WbView::Files => super::SidebarView::Files,
                    WbView::Search => super::SidebarView::Search,
                    WbView::SourceControl | WbView::AgentChanges => super::SidebarView::Git,
                };
                self.show_sidebar_view(view, window, cx);
            }
            Action::Browser => self.open_session_browser(window, cx),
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
        }
        cx.notify();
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
            let disabled = matches!(action, Action::DesignMode);
            // `cmd-<key>` for UI Automation (the group probe and screen readers find rows by it).
            let name = SharedString::from(format!("{} · {}", entry.label, entry.detail));
            list = list.child(
                gpui_kit::base::Button::new(SharedString::from(format!("command-{}", entry.key)))
                    .accessibility_id(SharedString::from(format!("cmd-{}", entry.key)))
                    .role(Role::ListBoxOption)
                    .focusable(false)
                    .disabled(disabled)
                    .when(disabled, |row| row.aria_description(if zh { "此浏览器不支持设计模式。" } else { "Design Mode is unavailable in this browser." }))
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
                    .when(selected, |this| {
                        this.bg(p.primary).text_color(rgb(0xffffff))
                    })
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
                            18.,
                            p,
                            &self.store.read(cx).settings,
                        )),
                        None => this.child(
                            div()
                                .size(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(
                                    entry.glyph,
                                    14.,
                                    if selected {
                                        rgb(0xffffff).into()
                                    } else {
                                        p.muted
                                    },
                                )),
                        ),
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if selected {
                                rgb(0xffffff).into()
                            } else {
                                p.text
                            })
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
                                    .text_color(if selected {
                                        hsla(0., 0., 1., 0.82)
                                    } else {
                                        p.muted
                                    })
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
                                .when(command.input.read(cx).focus_handle(cx).is_focused(window), |field| field.border_b_2().border_color(p.primary.opacity(0.45)))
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
                                            div().mt(px(6.)).flex_none().size(px(7.)).rounded_full().bg(
                                                if read {
                                                    p.faint.opacity(0.4)
                                                } else {
                                                    Hsla::from(rgb(0xff9500))
                                                },
                                            ),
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

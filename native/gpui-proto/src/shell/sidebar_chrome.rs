//! Sidebar chrome shared by the full catalogue and its compact rail.
//!
//! A compact rail represents either an automatic width response or a manual
//! sidebar collapse. A content pane closing restores only the former.

use super::sidebar_views::pending_badge_label;
use super::*;

#[derive(Default)]
pub(super) struct SidebarRailState {
    automatic: bool,
    user_expanded: bool,
}

impl SidebarRailState {
    pub(super) fn update(&mut self, manually_hidden: bool, content_open: bool, session_width: f32) {
        if !content_open {
            self.automatic = false;
            self.user_expanded = false;
        } else if manually_hidden || self.user_expanded {
            self.automatic = false;
        } else {
            self.automatic = session_width < 420.;
        }
    }

    pub(super) fn expand_by_user(&mut self) {
        self.automatic = false;
        self.user_expanded = true;
    }

    pub(super) fn collapsed_automatically(&self) -> bool {
        self.automatic
    }
}

impl Shell {
    pub(super) fn handle_machine_switcher_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.machine_switcher_open {
            return false;
        }
        let machine_count = self
            .computers
            .as_ref()
            .map(|hub| hub.read(cx).sidebar_machines(cx).len())
            .unwrap_or(1);
        match key {
            "escape" => {
                self.machine_switcher_open = false;
                self.machine_switcher_focus.focus(window, cx);
            }
            "up" => {
                self.machine_switcher_selection =
                    (self.machine_switcher_selection + machine_count - 1) % machine_count;
            }
            "down" => {
                self.machine_switcher_selection =
                    (self.machine_switcher_selection + 1) % machine_count;
            }
            "enter" | "space" => {
                let selected = self.computers.as_ref().and_then(|hub| {
                    hub.read(cx)
                        .sidebar_machines(cx)
                        .get(self.machine_switcher_selection)
                        .map(|machine| machine.id.clone())
                });
                if let (Some(hub), Some(id)) = (&self.computers, selected) {
                    hub.update(cx, |computers, cx| computers.open_from_sidebar(&id, cx));
                }
                self.machine_switcher_open = false;
                self.machine_switcher_focus.focus(window, cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// D01 chrome. The draft action carries the active session's exact scope.
    pub(super) fn render_sidebar_top(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        div()
            .h(px(46.))
            .px(px(14.))
            .flex_none()
            .flex()
            .items_center()
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .id("brand-home")
                    .accessibility_id("brand-home")
                    .role(Role::Button)
                    .aria_label("ThreadTerm")
                    .flex_1()
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .rounded(px(5.))
                    .hover(move |b| b.bg(p.fill_hover))
                    .active(move |b| b.bg(p.fill_selected))
                    .focus_visible(move |b| b.border_2().border_color(p.primary))
                    .tooltip(move |window, cx| crate::tooltip("ThreadTerm", window, cx))
                    .on_click(cx.listener(|shell, _, window, cx| shell.go_home(window, cx)))
                    .child({
                        static MARK: std::sync::OnceLock<std::sync::Arc<Image>> =
                            std::sync::OnceLock::new();
                        let mark = MARK.get_or_init(|| {
                            std::sync::Arc::new(Image::from_bytes(
                                ImageFormat::Png,
                                include_bytes!("../../../../renderer/public/brand-mark.png")
                                    .to_vec(),
                            ))
                        });
                        img(mark.clone()).size(px(18.))
                    }),
            )
            .child(
                crate::tip(
                    icon_button("toggle-sidebar", "panel-left-close", &p),
                    if zh {
                        "收起侧栏 · Ctrl+Alt+B"
                    } else {
                        "Collapse sidebar · Ctrl+Alt+B"
                    },
                )
                .accessibility_id("toggle-sidebar")
                .role(Role::Button)
                .focusable()
                .tab_stop(true)
                .active(move |button| button.bg(p.fill_selected))
                .focus_visible(move |button| button.border_2().border_color(p.primary))
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.hide_sidebar_by_user();
                    cx.notify();
                })),
            )
            .child(div().w(px(4.)))
            .child(
                crate::tip(
                    icon_button("new-chat", "square-pen", &p),
                    if zh { "新建会话" } else { "New session" },
                )
                .accessibility_id("new-chat")
                .role(Role::Button)
                .focusable()
                .tab_stop(true)
                .active(move |button| button.bg(p.fill_selected))
                .focus_visible(move |button| button.border_2().border_color(p.primary))
                .on_click(cx.listener(|shell, _, window, cx| {
                    let scope = shell.active_draft_scope(cx);
                    shell.open_new_draft(scope, window, cx);
                })),
            )
    }

    /// D19. The footer always offers the computer selector and settings. A
    /// disconnected runtime replaces the normal status with a retry action.
    pub(super) fn render_sidebar_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let disconnected = matches!(self.link, crate::store::Link::Failed { .. });
        let machine_name = self
            .machine
            .as_ref()
            .map(|machine| machine.name.clone())
            .unwrap_or_else(|| if zh { "本机" } else { "This computer" }.into());
        let machines = self
            .computers
            .as_ref()
            .map(|hub| hub.read(cx).sidebar_machines(cx))
            .unwrap_or_else(|| {
                vec![crate::machines::SidebarMachine {
                    id: "local".into(),
                    name: machine_name.clone(),
                    online: !disconnected,
                }]
            });
        let hub = self.computers.clone();

        div()
            .h(px(46.))
            .flex_none()
            .px(px(10.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(12.5))
            .relative()
            .child(
                div()
                    .id("machine-switcher")
                    .accessibility_id("machine-switcher")
                    .track_focus(&self.machine_switcher_focus)
                    .tab_stop(true)
                    .role(Role::Button)
                    .aria_label(match (disconnected, zh) {
                        (true, true) => "运行时已断开 · 重新连接",
                        (true, false) => "Runtime disconnected · Reconnect",
                        (false, true) => "切换电脑",
                        (false, false) => "Switch computer",
                    })
                    .flex_1()
                    .min_w_0()
                    .h(px(26.))
                    .px(px(7.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .hover(move |row| row.bg(p.fill_hover))
                    .active(move |row| row.bg(p.fill_selected))
                    .focus_visible(move |row| row.border_2().border_color(p.primary))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if disconnected {
                            shell
                                .store
                                .update(cx, |store, cx| store.retry_connection(cx));
                        } else {
                            shell.machine_switcher_open = !shell.machine_switcher_open;
                            shell.machine_switcher_selection = 0;
                            if shell.machine_switcher_open {
                                shell.machine_switcher_focus.focus(window, cx);
                            }
                        }
                        cx.notify();
                    }))
                    .child(if disconnected {
                        icon("circle-alert", 13., rgb(0xff6961).into()).into_any_element()
                    } else {
                        icon("monitor", 14., p.muted).into_any_element()
                    })
                    .child(div().flex_1().min_w_0().truncate().child(if disconnected {
                        if zh {
                            "运行时已断开 · 重新连接"
                        } else {
                            "Runtime disconnected · Reconnect"
                        }
                        .into()
                    } else {
                        machine_name.clone()
                    }))
                    .child(icon(
                        if disconnected {
                            "rotate-cw"
                        } else {
                            "chevron-down"
                        },
                        13.,
                        p.muted,
                    )),
            )
            .child(
                crate::tip(
                    icon_button("open-settings", "settings", &p),
                    if zh { "设置" } else { "Settings" },
                )
                .accessibility_id("open-settings")
                .focusable()
                .tab_stop(true)
                .active(move |b| b.bg(p.fill_selected))
                .focus_visible(move |b| b.border_2().border_color(p.primary))
                .role(Role::Button)
                .on_click(
                    cx.listener(|shell, _, window, cx| {
                        shell.open_settings("appearance", window, cx)
                    }),
                ),
            )
            .when(self.machine_switcher_open, |footer| {
                footer.child(
                    div()
                        .id("machine-switcher-menu")
                        .absolute()
                        .bottom(px(42.))
                        .left(px(8.))
                        .w(px(210.))
                        .p(px(5.))
                        .rounded(px(8.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                            shell.machine_switcher_open = false;
                            cx.notify();
                        }))
                        .children(machines.into_iter().enumerate().map(|(index, machine)| {
                            let id = machine.id.clone();
                            let name = machine.name.clone();
                            let target = hub.clone();
                            div()
                                .id(SharedString::from(format!("machine-choice-{id}")))
                                .role(Role::Button)
                                .aria_label(name.clone())
                                .h(px(28.))
                                .px(px(7.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .cursor_pointer()
                                .when(index == self.machine_switcher_selection, |row| {
                                    row.bg(p.fill_selected)
                                })
                                .hover(move |row| row.bg(p.fill_hover))
                                .active(move |row| row.bg(p.fill_selected))
                                .focus_visible(move |row| row.border_2().border_color(p.primary))
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    shell.machine_switcher_open = false;
                                    if let Some(hub) = target.as_ref() {
                                        hub.update(cx, |computers, cx| {
                                            computers.open_from_sidebar(&id, cx)
                                        });
                                    }
                                    cx.notify();
                                }))
                                .child(div().size(px(7.)).rounded_full().bg(if machine.online {
                                    p.running
                                } else {
                                    p.muted
                                }))
                                .child(div().flex_1().truncate().child(name))
                                .child(if machine.online {
                                    ""
                                } else if zh {
                                    "离线"
                                } else {
                                    "Offline"
                                })
                        })),
                )
            })
    }

    /// D16. The full sidebar is 244 px and either kind of collapse is a 52 px
    /// rail. `content_open` is the workbench/browser pane.
    pub(super) fn update_sidebar_rail(
        &mut self,
        content_open: bool,
        prospective_session_width: f32,
    ) {
        self.sidebar_rail.update(
            self.sidebar_collapsed,
            content_open,
            prospective_session_width,
        );
    }

    pub(super) fn sidebar_is_rail(&self) -> bool {
        self.sidebar_collapsed || self.sidebar_rail.collapsed_automatically()
    }

    pub(super) fn hide_sidebar_by_user(&mut self) {
        self.sidebar_collapsed = true;
    }

    pub(super) fn show_sidebar_by_user(&mut self) {
        self.sidebar_collapsed = false;
        self.sidebar_rail.expand_by_user();
    }

    /// The explicit handle and Ctrl+Alt+B share one user-owned toggle. A rail
    /// always expands here, whether it came from a manual or automatic rule.
    pub(super) fn toggle_sidebar_by_user(&mut self) {
        if self.sidebar_is_rail() {
            self.show_sidebar_by_user();
        } else {
            self.hide_sidebar_by_user();
        }
    }

    pub(super) fn render_sidebar_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let projects: Vec<(String, String, String)> = self
            .projects
            .iter()
            .filter(|project| {
                self.visibility
                    .get(&("project".into(), project.id.clone()))
                    .is_none()
            })
            .map(|project| {
                let initial = project
                    .name
                    .chars()
                    .next()
                    .map(|character| character.to_string())
                    .unwrap_or_else(|| "·".into());
                (project.id.clone(), project.name.clone(), initial)
            })
            .collect();
        let pending = self.store.read(cx).pending_count();

        let rail_button = |id: SharedString, label: SharedString, glyph: &'static str| {
            div()
                .id(id.clone())
                .accessibility_id(id)
                .role(Role::Button)
                .aria_label(label.clone())
                .focusable()
                .tab_stop(true)
                .size(px(32.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |button| button.bg(p.fill_hover))
                .active(move |button| button.bg(p.fill_selected))
                .focus_visible(move |button| button.border_2().border_color(p.primary))
                .tooltip(move |window, cx| crate::tooltip(label.clone(), window, cx))
                .child(icon(glyph, 18., p.muted))
        };

        div()
            .id("sidebar-rail")
            .w(px(52.))
            .h_full()
            .flex_none()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .items_center()
            .pt(px(8.))
            .gap(px(6.))
            .children(
                [
                    (SidebarView::Sessions, "rail-view-sessions", "messages-square"),
                    (SidebarView::Files, "rail-view-files", "folder-tree"),
                    (SidebarView::Search, "rail-view-search", "search"),
                    (SidebarView::Git, "rail-view-git", "git-branch"),
                ]
                .into_iter()
                .map(|(view, id, glyph)| {
                    rail_button(id.into(), self.sidebar_entry_description(view, pending, cx).into(), glyph)
                        .relative()
                        .when(view == SidebarView::Sessions && self.sidebar_views.selected != SidebarView::Sessions && pending > 0, |button| {
                            button.child(
                                div()
                                    .absolute()
                                    .right(px(-3.))
                                    .top(px(-3.))
                                    .min_w(px(14.))
                                    .h(px(14.))
                                    .rounded_full()
                                    .bg(rgb(0xff9f0a))
                                    .text_size(px(9.))
                                    .text_color(p.bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(pending_badge_label(pending)),
                            )
                        })
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.show_sidebar_view(view, window, cx);
                        }))
                }),
            )
            .child(
                rail_button(
                    "rail-needs-action".into(),
                    if zh { "需要我" } else { "Needs attention" }.into(),
                    "inbox",
                )
                .relative()
                .on_click(
                    cx.listener(|shell, _, window, cx| shell.show_page(Page::Inbox, window, cx)),
                )
                .when(pending > 0, |button| {
                    button.child(
                        div()
                            .absolute()
                            .right(px(-3.))
                            .top(px(-3.))
                            .min_w(px(14.))
                            .h(px(14.))
                            .rounded_full()
                            .bg(rgb(0xff9f0a))
                            .text_size(px(9.))
                            .text_color(p.bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(pending_badge_label(pending)),
                    )
                }),
            )
            .child(
                rail_button(
                    "rail-all-sessions".into(),
                    if zh { "全部会话" } else { "All sessions" }.into(),
                    "layers",
                )
                .on_click(
                    cx.listener(|shell, _, window, cx| {
                        shell.show_page(Page::Terminals, window, cx)
                    }),
                ),
            )
            .child(
                div()
                    .id("rail-projects")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .children(projects.into_iter().map(|(id, name, initial)| {
                        let active = self
                            .active
                            .as_ref()
                            .and_then(|session_id| {
                                self.sessions
                                    .iter()
                                    .find(|session| &session.id == session_id)
                            })
                            .and_then(|session| session.project_id.as_deref())
                            == Some(id.as_str());
                        let needs_attention = self.sessions.iter().any(|session| {
                            session.project_id.as_deref() == Some(id.as_str())
                                && self.store.read(cx).page_visibility(session) == "active"
                                && crate::widgets_status::StatusWord::for_session(
                                    session,
                                    self.store.read(cx),
                                )
                                .is_some()
                        });
                        div()
                            .id(SharedString::from(format!("rail-project-{id}")))
                            .accessibility_id(format!("rail-project-{id}"))
                            .role(Role::Button)
                            .aria_label(name.clone())
                            .focusable()
                            .tab_stop(true)
                            .tooltip(move |w, cx| crate::tooltip(name.clone(), w, cx))
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.open_catalogue(
                                    WbScope {
                                        project_id: id.clone(),
                                        worktree_path: None,
                                    },
                                    cx,
                                );
                            }))
                            .size(px(28.))
                            .rounded(px(7.))
                            .bg(if active { p.fill_selected } else { p.soft })
                            .text_size(px(11.))
                            .text_color(p.text)
                            .flex()
                            .items_center()
                            .justify_center()
                            .relative()
                            .cursor_pointer()
                            .hover(move |button| button.bg(p.fill_hover))
                            .active(move |b| b.bg(p.fill_selected))
                            .focus_visible(move |b| b.border_2().border_color(p.primary))
                            .flex_none()
                            .child(initial)
                            .when(needs_attention, |project| {
                                project.child(
                                    div()
                                        .absolute()
                                        .right(px(-2.))
                                        .bottom(px(-2.))
                                        .size(px(7.))
                                        .rounded_full()
                                        .bg(rgb(0xff9f0a)),
                                )
                            })
                    })),
            )
            .child(
                rail_button(
                    "expand-sidebar-rail".into(),
                    if zh {
                        "展开侧栏 · Ctrl+Alt+B"
                    } else {
                        "Expand sidebar · Ctrl+Alt+B"
                    }
                    .into(),
                    "panel-left-open",
                )
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.show_sidebar_by_user();
                    cx.notify();
                })),
            )
            .child(
                div()
                    .size(px(8.))
                    .rounded_full()
                    .bg(if matches!(self.link, crate::store::Link::Connected) {
                        p.running
                    } else {
                        rgb(0xff6961).into()
                    })
                    .mb(px(12.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::SidebarRailState;

    #[test]
    fn automatic_rail_restores_when_content_closes() {
        let mut rail = SidebarRailState::default();
        rail.update(false, true, 419.);
        assert!(rail.collapsed_automatically());
        rail.update(false, false, 419.);
        assert!(!rail.collapsed_automatically());
    }

    #[test]
    fn user_expansion_wins_until_the_content_closes() {
        let mut rail = SidebarRailState::default();
        rail.update(false, true, 300.);
        rail.expand_by_user();
        rail.update(false, true, 300.);
        assert!(!rail.collapsed_automatically());
        rail.update(false, false, 600.);
        rail.update(false, true, 300.);
        assert!(rail.collapsed_automatically());
    }

    #[test]
    fn manual_collapse_keeps_the_rail_when_the_content_closes() {
        let mut rail = SidebarRailState::default();
        rail.update(true, true, 300.);
        assert!(!rail.collapsed_automatically());
        rail.update(true, false, 700.);
        assert!(!rail.collapsed_automatically());
    }
}

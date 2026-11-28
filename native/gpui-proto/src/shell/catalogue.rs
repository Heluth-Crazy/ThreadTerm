use super::*;

pub struct CatalogueState {
    recent: bool,
    /// `ProjectCatalog` keeps this view-local: changing it must never change the
    /// session/workbench scope.
    scope_project: Option<String>,
    pub(super) scope_open: bool,
    tree_scroll: ScrollHandle,
    /// Stable row id requested by a disclosure click.  `ScrollHandle` resolves
    /// the child bounds in prepaint, after the newly-expanded rows exist.
    scroll_target: Option<String>,
}

impl Default for CatalogueState {
    fn default() -> Self {
        Self {
            recent: false,
            scope_project: None,
            scope_open: false,
            tree_scroll: ScrollHandle::new(),
            scroll_target: None,
        }
    }
}

impl Shell {
    fn session_row(&self, session: &Session, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let active = self.active.as_deref() == Some(session.id.as_str());
        let id = session.id.clone();
        let attention = sidebar::attention(session);
        let ended = sidebar::ended(session);
        let provider = if session.mode == "terminal" {
            session
                .terminal_agent
                .clone()
                .unwrap_or_else(|| "shell".into())
        } else {
            session.provider.clone()
        };
        let dot = match attention {
            "needs" => Some(Hsla::from(rgb(if p.dark { 0xff9f0a } else { 0xff9500 }))),
            "failed" => Some(Hsla::from(rgb(if p.dark { 0xff453a } else { 0xff3b30 }))),
            _ => None,
        };
        let settleable = !settle::working(session);
        div()
            .id(SharedString::from(format!("session-{}", session.id)))
            .accessibility_id(format!("session-{}", session.id))
            .role(Role::Button)
            .aria_label(session.title.clone())
            .group("session-row")
            .flex_none()
            .h(px(28.))
            .mt(px(1.))
            .ml(px(10.))
            .mr(px(22.))
            .pl(px(34. + 16. * depth as f32))
            .pr(px(10.))
            .rounded(px(6.))
            .relative()
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .when(active, |this| this.bg(p.fill_selected))
            .when(!active, |this| this.hover(move |s| s.bg(p.fill_hover)))
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_session(id.clone(), window, cx)),
            )
            .on_mouse_down(MouseButton::Right, {
                let id = session.id.clone();
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.menu = Some((MenuTarget::Session(id.clone()), event.position));
                    cx.notify();
                })
            })
            .child(
                // A running session keeps a green ring around its agent icon.
                div()
                    .flex_none()
                    .size(px(20.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(attention == "running", |this| {
                        this.border_1().border_color(p.running)
                    })
                    .when(ended, |this| this.opacity(0.55))
                    .child(crate::settings::terminal_icons::mark(
                        &provider,
                        16.,
                        p,
                        &self.store.read(cx).settings,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if ended { p.muted } else { p.text })
                    .child(SharedString::from(if depth > 0 {
                        session
                            .group
                            .as_ref()
                            .map(|g| format!("@{}", g.handle))
                            .unwrap_or_else(|| session.title.clone())
                    } else {
                        session.title.clone()
                    })),
            )
            // Selected and hovered rows retain both desktop actions.
            .child({
                let id = session.id.clone();
                let tip = if self.zh {
                    "收尾：停止它，移到「已收尾」"
                } else {
                    "Settle: stop it and move it to Settled"
                };
                div()
                    .flex_none()
                    .absolute()
                    .right(px(22.))
                    .size(px(20.))
                    .when_some(dot, |this, color| {
                        this.child(
                            div()
                                .absolute()
                                .right(px(-16.))
                                .top(px(6.5))
                                .size(px(7.))
                                .rounded_full()
                                .bg(color)
                                .when(settleable || active, |dot| dot.invisible()),
                        )
                    })
                    .when(settleable, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("settle-{}", session.id)))
                                .absolute()
                                .inset_0()
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(!active, |button| {
                                    button
                                        .invisible()
                                        .group_hover("session-row", |s| s.visible())
                                })
                                .bg(p.raised)
                                .border_1()
                                .border_color(p.border)
                                .hover(move |s| s.bg(p.fill_hover))
                                .tooltip(move |window, cx| crate::tooltip(tip, window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.settle(&id, cx);
                                }))
                                .child(icon("check", 12., p.muted)),
                        )
                    })
            })
            .child({
                let menu_id = session.id.clone();
                div()
                    .flex_none()
                    .absolute()
                    .right_0()
                    .id(SharedString::from(format!(
                        "session-actions-{}",
                        session.id
                    )))
                    .size(px(22.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!active, |button| {
                        button
                            .invisible()
                            .group_hover("session-row", |s| s.visible())
                    })
                    .hover(move |s| s.bg(p.raised))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.menu =
                                Some((MenuTarget::Session(menu_id.clone()), event.position));
                            cx.notify();
                        }),
                    )
                    .child(icon("ellipsis", 14., p.muted))
            })
            .into_any_element()
    }

    fn tree(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = self.p;
        let zh = self.zh;
        let projects: Vec<_> = self
            .projects
            .iter()
            .filter(|project| {
                self.catalogue_state
                    .scope_project
                    .as_deref()
                    .is_none_or(|id| id == project.id.as_str())
            })
            .cloned()
            .collect();
        let tree = sidebar::Tree {
            groups: &self.groups,
            projects: &projects,
            sessions: &self.sessions,
            trees: &self.trees,
            visibility: &self.visibility,
            closed_projects: &self.closed_projects,
            closed_branches: &self.closed_branches,
            open_folds: &self.open_folds,
            active: self.active.as_deref(),
            zh,
        };
        let row = move |id: SharedString, pad: f32| {
            div()
                .id(id)
                .flex_none()
                .h(px(28.))
                .mt(px(1.))
                .ml(px(10.))
                .mr(px(22.))
                .pl(px(pad))
                .pr(px(10.))
                .rounded(px(6.))
                .relative()
                .group("catalog-row")
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
        };
        let mut out = Vec::new();
        for entry in tree.rows() {
            let row_index = out.len();
            let row_id = match &entry {
                Row::Project { id, .. } => format!("project-{id}"),
                Row::Branch { key, .. } => format!("branch-{key}"),
                Row::OtherBranches { project_id, .. } => format!("other-{project_id}"),
                Row::OlderSessions { key, .. } => format!("older-{key}"),
                Row::DelegateFold { key, .. } => format!("delegate-{key}"),
                Row::Group(group) => format!("group-row-{}", group.id),
                Row::Session { session, .. } => format!("session-{}", session.id),
            };
            out.push(match entry {
                Row::Project {
                    id,
                    name,
                    open,
                    count,
                } => {
                    let fold_id = id.clone();
                    row(SharedString::from(format!("project-{id}")), 8.)
                        .accessibility_id(format!("project-{id}"))
                        .role(Role::Button)
                        .aria_label(name.clone())
                        .on_mouse_down(MouseButton::Right, {
                            let id = id.clone();
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.menu = Some((MenuTarget::Project(id.clone()), event.position));
                                cx.notify();
                            })
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.closed_projects.remove(&fold_id) {
                                this.closed_projects.insert(fold_id.clone());
                            }
                            cx.notify();
                        }))
                        .child(icon(
                            if open { "folder-open" } else { "folder" },
                            15.,
                            p.primary,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(SharedString::from(name)),
                        )
                        .child({
                            let project_id = id.clone();
                            div()
                                .id(SharedString::from(format!("project-terminal-{project_id}")))
                                .accessibility_id(format!("project-terminal-{project_id}"))
                                .role(Role::Button)
                                .aria_label(if zh { "新建终端" } else { "New terminal" })
                                .size(px(22.))
                                .absolute()
                                .right(px(10.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .invisible()
                                .group_hover("catalog-row", |button| button.visible())
                                .hover(move |button| button.bg(p.raised))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.new_terminal(project_id.clone(), None, cx)
                                }))
                                .child(icon("plus", 13., p.muted))
                        })
                        .when(!open && count > 0, |this| {
                            this.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.faint)
                                    .child(SharedString::from(count.to_string())),
                            )
                        })
                        .into_any_element()
                }
                Row::Branch {
                    key,
                    name,
                    attention,
                } => {
                    let fold_key = key.clone();
                    row(SharedString::from(format!("branch-{key}")), 22.)
                        .accessibility_id(format!("branch-{key}"))
                        .role(Role::Button)
                        .aria_label(name.clone())
                        .on_mouse_down(MouseButton::Right, {
                            let key = key.clone();
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                // The branch key is the worktree's canonical path.
                                let found = this.trees.iter().find_map(|(project, trees)| {
                                    trees
                                        .iter()
                                        .find(|t| crate::sidebar::canonical(&t.path) == key)
                                        .map(|t| (project.clone(), t.clone()))
                                });
                                if let Some((project_id, tree)) = found {
                                    let name = tree.branch.clone().unwrap_or_else(|| {
                                        crate::shell::menus::display_path(&tree.path)
                                    });
                                    this.menu = Some((
                                        MenuTarget::Branch {
                                            project_id,
                                            path: tree.path,
                                            name,
                                        },
                                        event.position,
                                    ));
                                    cx.notify();
                                }
                            })
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.closed_branches.remove(&fold_key) {
                                this.closed_branches.insert(fold_key.clone());
                            }
                            cx.notify();
                        }))
                        .child(icon("git-branch", 14., p.muted))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text)
                                .child(SharedString::from(name)),
                        )
                        .child({
                            let project_id = self.trees.iter().find_map(|(project, trees)| {
                                trees
                                    .iter()
                                    .any(|tree| crate::sidebar::canonical(&tree.path) == key)
                                    .then(|| project.clone())
                            });
                            let path = key.clone();
                            div()
                                .id(SharedString::from(format!("branch-terminal-{key}")))
                                .accessibility_id(format!("branch-terminal-{key}"))
                                .role(Role::Button)
                                .aria_label(if zh { "新建终端" } else { "New terminal" })
                                .size(px(22.))
                                .absolute()
                                .right(px(14.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .invisible()
                                .group_hover("catalog-row", |button| button.visible())
                                .hover(move |button| button.bg(p.raised))
                                .when_some(project_id, |button, project_id| {
                                    button.on_click(cx.listener(move |this, _, _, cx| {
                                        this.new_terminal(
                                            project_id.clone(),
                                            Some(path.clone()),
                                            cx,
                                        )
                                    }))
                                })
                                .child(icon("plus", 13., p.muted))
                        })
                        .when(attention == "needs", |this| {
                            this.child(div().size(px(7.)).rounded_full().bg(rgb(0xff9f0a)))
                        })
                        .when(attention == "running", |this| {
                            this.child(div().size(px(7.)).rounded_full().bg(p.running))
                        })
                        .into_any_element()
                }
                Row::OtherBranches {
                    project_id,
                    count,
                    open,
                } => row(SharedString::from(format!("other-{project_id}")), 44.)
                    .accessibility_id(format!("other-{project_id}"))
                    .role(Role::Button)
                    .aria_label(if open {
                        "Hide other branches"
                    } else {
                        "Show other branches"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open_folds.remove(&project_id) {
                            this.open_folds.insert(project_id.clone());
                            this.catalogue_state.scroll_target =
                                Some(format!("other-{project_id}:reveal"));
                        } else {
                            this.catalogue_state.scroll_target =
                                Some(format!("other-{project_id}"));
                        }
                        cx.notify();
                    }))
                    .child(div().flex_1().text_size(px(12.)).text_color(p.muted).child(
                        SharedString::from(match (open, zh) {
                            (true, true) => "收起其他分支".to_owned(),
                            (true, false) => "Hide other branches".to_owned(),
                            (false, true) => format!("其他 {count} 个分支"),
                            (false, false) => format!("{count} other branches"),
                        }),
                    ))
                    .into_any_element(),
                Row::OlderSessions { key, count, open } => {
                    row(SharedString::from(format!("older-{key}")), 60.)
                        .accessibility_id(format!("older-{key}"))
                        .role(Role::Button)
                        .aria_label(if open {
                            "Hide older sessions"
                        } else {
                            "Show older sessions"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.open_folds.remove(&key) {
                                this.open_folds.insert(key.clone());
                            }
                            this.catalogue_state.scroll_target = Some(format!("older-{key}"));
                            cx.notify();
                        }))
                        .child(div().flex_1().text_size(px(12.)).text_color(p.muted).child(
                            SharedString::from(match (open, zh) {
                                (true, true) => "收起较早的会话".to_owned(),
                                (true, false) => "Hide older sessions".to_owned(),
                                (false, true) => format!("更早的 {count} 个会话"),
                                (false, false) => format!("{count} older sessions"),
                            }),
                        ))
                        .into_any_element()
                }
                Row::DelegateFold { key, count, open } => {
                    row(SharedString::from(format!("delegate-{key}")), 52.)
                        .accessibility_id(format!("delegate-{key}"))
                        .role(Role::Button)
                        .aria_label(if open {
                            "Hide finished agents"
                        } else {
                            "Show finished agents"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.open_folds.remove(&key) {
                                this.open_folds.insert(key.clone());
                            }
                            this.catalogue_state.scroll_target = Some(format!("delegate-{key}"));
                            cx.notify();
                        }))
                        .child(icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            12.,
                            p.faint,
                        ))
                        .child(div().flex_1().text_size(px(12.)).text_color(p.muted).child(
                            SharedString::from(if zh {
                                if open {
                                    "收起已结束的代理".to_owned()
                                } else {
                                    format!("{count} 个已结束")
                                }
                            } else if open {
                                "Hide finished agents".to_owned()
                            } else {
                                format!("{count} finished")
                            }),
                        ))
                        .into_any_element()
                }
                Row::Group(g) => {
                    let id = g.id.clone();
                    let key = crate::group::tab_key(&id);
                    row(SharedString::from(format!("group-row-{id}")), 34.)
                        .accessibility_id(format!("group-row-{id}"))
                        .role(Role::Button)
                        .aria_label(g.title.clone())
                        .when(self.active.as_ref() == Some(&key), |b| {
                            b.bg(p.fill_selected)
                        })
                        .on_click(cx.listener(move |s, _, w, cx| s.open_group(&id, w, cx)))
                        .child(icon("users", 16., p.muted))
                        .child(div().flex_1().truncate().child(g.title.clone()))
                        .into_any_element()
                }
                Row::Session { session, depth } => self.session_row(session, depth, cx),
            });
            if self.catalogue_state.scroll_target.as_deref() == Some(row_id.as_str()) {
                self.catalogue_state.tree_scroll.scroll_to_item(row_index);
            } else if self.catalogue_state.scroll_target.as_deref()
                == Some(format!("{row_id}:reveal").as_str())
            {
                // The first expanded branch immediately follows this fold.
                self.catalogue_state
                    .tree_scroll
                    .scroll_to_item(row_index + 1);
            }
        }
        out
    }

    pub(super) fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let current = self.page;
        let nav_row = |id: &'static str,
                       glyph: &'static str,
                       label: String,
                       count: Option<String>| {
            let page = if id == "inbox" {
                Page::Inbox
            } else {
                Page::Terminals
            };
            div()
                .id(id)
                .accessibility_id(id)
                .role(Role::Button)
                .aria_label(label.clone())
                .h(px(28.))
                .ml(px(10.))
                .mr(px(22.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .when(current == page, |this| this.bg(p.fill_selected))
                .hover(move |s| s.bg(p.fill_hover))
                .on_click(cx.listener(move |this, _, window, cx| this.show_page(page, window, cx)))
                .child(icon(glyph, 15., p.primary))
                .child(div().flex_1().text_color(p.text).child(label))
                .when_some(count, |this, count| {
                    this.child(div().text_size(px(12.)).text_color(p.muted).child(count))
                })
        };
        let tree = sidebar::Tree {
            groups: &self.groups,
            projects: &self.projects,
            sessions: &self.sessions,
            trees: &self.trees,
            visibility: &self.visibility,
            closed_projects: &self.closed_projects,
            closed_branches: &self.closed_branches,
            open_folds: &self.open_folds,
            active: self.active.as_deref(),
            zh,
        };
        let terminals = tree.terminal_count();
        let inbox = self
            .store
            .read(cx)
            .inbox_items
            .iter()
            // The desktop badge counts decisions/acceptance, not provider errors or
            // informational replies. In the audit fixture this is six failed exits
            // plus one completed exit (7), while the raw unread feed contains 10.
            .filter(|item| {
                !item.read && !matches!(item.kind.as_str(), "error" | "reply" | "quiet" | "stalled")
            })
            .count();
        let (link_label, _) = match &self.link {
            _ if self.fixture => (
                if zh { "示例数据" } else { "Sample data" }.to_owned(),
                p.muted,
            ),
            Link::Connecting => (
                if zh {
                    "正在连接运行时…"
                } else {
                    "Connecting…"
                }
                .to_owned(),
                p.muted,
            ),
            Link::Starting => (
                if zh {
                    "正在启动运行时…"
                } else {
                    "Starting the runtime…"
                }
                .to_owned(),
                p.muted,
            ),
            Link::Connected => (
                if zh {
                    "已连接运行时"
                } else {
                    "Connected"
                }
                .to_owned(),
                p.running,
            ),
            Link::Failed { reason, retrying } => (
                format!(
                    "{}{reason}{}",
                    if zh {
                        "未连接："
                    } else {
                        "Not connected: "
                    },
                    if *retrying {
                        if zh {
                            "（正在重试）"
                        } else {
                            " (retrying)"
                        }
                    } else {
                        ""
                    }
                ),
                rgb(0xff6961).into(),
            ),
        };
        div()
            .w(px(244.))
            .h_full()
            .flex_none()
            .bg(p.sidebar)
            .flex()
            .flex_col()
            .text_size(px(13.))
            .child(
                div()
                    .h(px(46.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .id("brand-home")
                            .accessibility_id("brand-home")
                            .role(Role::Button)
                            .aria_label("ThreadTerm")
                            .size(px(18.))
                            .rounded(px(5.))
                            .bg(linear_gradient(
                                180.,
                                linear_color_stop(rgb(0x8f7dff), 0.),
                                linear_color_stop(rgb(0x5a46e6), 1.),
                            ))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .tooltip(move |window, cx| crate::tooltip("ThreadTerm", window, cx))
                            .on_click(cx.listener(|this, _, window, cx| this.go_home(window, cx)))
                            .child(icon("square-terminal", 12., hsla(0., 0., 1., 1.))),
                    )
                    .child(div().flex_1())
                    .when_some(self.machine.as_ref(), |bar, m| {
                        bar.child(
                            div()
                                .max_w(px(110.))
                                .mr(px(8.))
                                .text_color(m.tint())
                                .truncate()
                                .child(m.name.clone()),
                        )
                    })
                    .child(
                        tip(
                            icon_button("toggle-sidebar", "panel-left", &p),
                            if self.zh {
                                "隐藏侧栏"
                            } else {
                                "Hide sidebar"
                            },
                        )
                        .accessibility_id("toggle-sidebar")
                        .role(Role::Button)
                        .bg(p.fill_selected)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar_collapsed = true;
                            cx.notify();
                        })),
                    )
                    .child(div().w(px(4.)))
                    .child(
                        {
                            // No tip over its own popover.
                            let bell = icon_button("bell", "bell", &p);
                            if self.notifications_open {
                                bell
                            } else {
                                tip(bell, if self.zh { "通知" } else { "Notifications" })
                            }
                        }
                        .relative()
                        .accessibility_id("bell")
                        .role(Role::Button)
                        .aria_label(if zh { "通知" } else { "Notifications" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notifications_open = !this.notifications_open;
                            cx.notify();
                        }))
                        .when(inbox > 0, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .top(px(2.))
                                    .right(px(1.))
                                    .min_w(px(14.))
                                    .h(px(14.))
                                    .px(px(3.))
                                    .rounded(px(7.))
                                    .bg(rgb(0xff9f0a))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(9.5))
                                    .text_color(rgb(0x1b1b1b))
                                    .child(SharedString::from(if inbox > 99 {
                                        "99+".to_owned()
                                    } else {
                                        inbox.to_string()
                                    })),
                            )
                        }),
                    )
                    .child(div().w(px(4.)))
                    .child(
                        tip(
                            icon_button("new-chat", "square-pen", &p),
                            if self.zh { "新建" } else { "New session" },
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("search")
                    .accessibility_id("command-search")
                    .role(Role::Button)
                    .aria_label(if zh { "搜索" } else { "Search" })
                    .mx(px(10.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .bg(p.fill_selected)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.settings_dialog.is_none() {
                            this.open_command(window, cx);
                        }
                    }))
                    .child(icon("search", 14., p.faint))
                    .child(div().flex_1().text_color(p.faint).child(if zh {
                        "搜索"
                    } else {
                        "Search"
                    }))
                    .child(div().text_size(px(11.)).text_color(p.faint).child("Ctrl K")),
            )
            .child(div().h(px(9.)))
            .child(nav_row(
                "inbox",
                "inbox",
                if zh { "待处理" } else { "Inbox" }.into(),
                (inbox > 0).then(|| inbox.to_string()),
            ))
            .child(nav_row(
                "terminals",
                "square-terminal",
                if zh { "所有终端" } else { "Terminals" }.into(),
                (terminals > 0).then(|| terminals.to_string()),
            ))
            .child(
                div()
                    .mt(px(14.))
                    .mb(px(4.))
                    .mx(px(10.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(if self.catalogue_state.recent {
                                if zh { "最近" } else { "Recent" }
                            } else {
                                if zh { "项目" } else { "Projects" }
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(1.))
                            .rounded(px(5.))
                            .bg(p.soft)
                            .child(
                                div()
                                    .id("catalog-projects")
                                    .h(px(20.))
                                    .px(px(7.))
                                    .rounded(px(4.))
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.))
                                    .cursor_pointer()
                                    .when(!self.catalogue_state.recent, |tab| {
                                        tab.bg(p.raised).text_color(p.text)
                                    })
                                    .when(self.catalogue_state.recent, |tab| {
                                        tab.text_color(p.muted)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.catalogue_state.recent = false;
                                        cx.notify();
                                    }))
                                    .child(if zh { "项目" } else { "Projects" }),
                            )
                            .child(
                                div()
                                    .id("catalog-recent")
                                    .h(px(20.))
                                    .px(px(7.))
                                    .rounded(px(4.))
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.))
                                    .cursor_pointer()
                                    .when(self.catalogue_state.recent, |tab| {
                                        tab.bg(p.raised).text_color(p.text)
                                    })
                                    .when(!self.catalogue_state.recent, |tab| {
                                        tab.text_color(p.muted)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.catalogue_state.recent = true;
                                        cx.notify();
                                    }))
                                    .child(if zh { "最近" } else { "Recent" }),
                            ),
                    )
                    .child(
                        div()
                            .id("add-project")
                            .size(px(20.))
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .tooltip(move |window, cx| {
                                crate::tooltip(
                                    if zh { "添加项目" } else { "Add project" },
                                    window,
                                    cx,
                                )
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_project(window, cx)),
                            )
                            .child(icon("plus", 13., p.muted)),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .id("catalog-scope")
                                    .accessibility_id("catalog-scope")
                                    .role(Role::Button)
                                    .aria_label(if zh { "项目范围" } else { "Project scope" })
                                    .size(px(20.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |button| button.bg(p.fill_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.catalogue_state.scope_open =
                                            !this.catalogue_state.scope_open;
                                        cx.notify();
                                    }))
                                    .child(icon("ellipsis", 14., p.muted)),
                            )
                            .when(self.catalogue_state.scope_open, |this| {
                                let projects: Vec<_> = self
                                    .projects
                                    .iter()
                                    .filter(|project| {
                                        self.visibility
                                            .get(&(String::from("project"), project.id.clone()))
                                            .is_none_or(|state| state == "active")
                                    })
                                    .cloned()
                                    .collect();
                                this.child(deferred(
                                    div()
                                        .id("catalog-scope-menu")
                                        .accessibility_id("catalog-scope-menu")
                                        .role(Role::Menu)
                                        .on_mouse_down_out(cx.listener(|s,_,_,cx| {
                                            s.catalogue_state.scope_open=false;
                                            cx.notify();
                                        }))
                                        .absolute()
                                        .top(px(24.))
                                        .right_0()
                                        .w(px(210.))
                                        .max_h(px(300.))
                                        .overflow_y_scroll()
                                        .p(px(4.))
                                        .rounded(px(7.))
                                        .border_1()
                                        .border_color(p.border)
                                        .bg(p.control)
                                        .shadow_md()
                                        .child(
                                            div()
                                                .id("catalog-scope-all")
                                                .accessibility_id("catalog-scope-all")
                                                .role(Role::MenuItem)
                                                .aria_label(if zh {
                                                    "全部项目"
                                                } else {
                                                    "All projects"
                                                })
                                                .h(px(28.))
                                                .px(px(8.))
                                                .rounded(px(5.))
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .cursor_pointer()
                                                .hover(move |row| row.bg(p.fill_hover))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.catalogue_state.scope_project = None;
                                                    this.catalogue_state.scope_open = false;
                                                    cx.notify();
                                                }))
                                                .child(icon("folder", 14., p.muted))
                                                .child(if zh {
                                                    "全部项目"
                                                } else {
                                                    "All projects"
                                                }),
                                        )
                                        .children(projects.into_iter().map(|project| {
                                            let id = project.id.clone();
                                            let name = project.name.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "catalog-scope-{id}"
                                                )))
                                                .accessibility_id(format!("catalog-scope-{id}"))
                                                .role(Role::MenuItem)
                                                .aria_label(name.clone())
                                                .h(px(28.))
                                                .px(px(8.))
                                                .rounded(px(5.))
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .cursor_pointer()
                                                .when(
                                                    self.catalogue_state.scope_project.as_deref()
                                                        == Some(id.as_str()),
                                                    |row| row.bg(p.fill_selected),
                                                )
                                                .hover(move |row| row.bg(p.fill_hover))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.catalogue_state.scope_project =
                                                        Some(id.clone());
                                                    this.catalogue_state.scope_open = false;
                                                    cx.notify();
                                                }))
                                                .child(icon("folder", 14., p.muted))
                                                .child(name)
                                        })),
                                ))
                            }),
                    ),
            )
            .child(
                div()
                    .id("tree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.catalogue_state.tree_scroll)
                    .flex()
                    .flex_col()
                    .pb(px(8.))
                    .children({
                        let rows = if self.catalogue_state.recent {
                            let mut sessions: Vec<_> = self
                                .sessions
                                .iter()
                                .filter(|session| {
                                    !session.archived
                                        && session.code_review.is_none()
                                        && self.catalogue_state.scope_project.as_deref().is_none_or(
                                            |id| session.project_id.as_deref() == Some(id),
                                        )
                                })
                                .collect();
                            sessions.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
                            sessions
                                .into_iter()
                                .take(12)
                                .map(|session| self.session_row(session, 0, cx))
                                .collect()
                        } else {
                            self.tree(cx)
                        };
                        match &self.computers {
                            Some(hub) => crate::machines::rows(
                                hub,
                                self.machine.as_ref().map_or("local", |m| &m.id),
                                rows,
                                cx,
                            ),
                            None => rows,
                        }
                    }),
            )
            .child(self.render_settled(cx))
            .child(
                div()
                    .min_h(px(40.))
                    .px(px(16.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(11.5))
                    .child(
                        div()
                            .flex_none()
                            .id("footer-avatar").size(px(22.))
                            .rounded_full()
                            .bg(p.soft)
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(move |window, cx| {
                                crate::tooltip(link_label.clone(), window, cx)
                            })
                            .child(icon("user", 13., p.muted)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .text_color(p.muted)
                            .child(if zh { "本地用户" } else { "Local user" })
                            .child(div().text_size(px(10.)).text_color(p.faint).child(if zh {
                                "本地配置"
                            } else {
                                "Local configuration"
                            })),
                    )
                    .child(
                        div()
                            .id("open-settings")
                            .accessibility_id("open-settings")
                            .role(Role::Button)
                            .aria_label(if self.zh { "设置" } else { "Settings" })
                            .tooltip({
                                let text = if self.zh { "设置" } else { "Settings" };
                                move |window, cx| crate::tooltip(text, window, cx)
                            })
                            .size(px(26.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(self.settings_dialog.is_some(), |this| {
                                this.bg(p.fill_selected)
                            })
                            .hover(move |s| s.bg(p.fill_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings("appearance", window, cx)
                            }))
                            .child(icon("settings", 15., p.muted)),
                    ),
            )
    }
}

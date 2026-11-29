use super::catalogue_preferences::FoldKind;
use super::*;

pub struct CatalogueState {
    pub(super) recent: bool,
    selected_row: Option<String>,
    /// `ProjectCatalog` keeps this view-local: changing it must never change the
    /// session/workbench scope.
    pub(super) scope_project: Option<String>,
    pub(super) scope_open: bool,
    pub(super) scope_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    pub(super) tree_scroll: ScrollHandle,
    /// Stable row id requested by a disclosure click.  `ScrollHandle` resolves
    /// the child bounds in prepaint, after the newly-expanded rows exist.
    scroll_target: std::cell::Cell<Option<String>>,
}

impl Default for CatalogueState {
    fn default() -> Self {
        Self {
            recent: false,
            selected_row: None,
            scope_project: None,
            scope_open: false,
            scope_anchor: Default::default(),
            tree_scroll: ScrollHandle::new(),
            scroll_target: Default::default(),
        }
    }
}

impl CatalogueState {
    pub(super) fn with_recent(recent: bool) -> Self {
        Self {
            recent,
            ..Self::default()
        }
    }
}

impl Shell {
    fn session_row(&self, session: &Session, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let active = self.active.as_deref() == Some(session.id.as_str());
        let show_actions =
            active && self.catalogue_state.selected_row.as_deref() == Some(session.id.as_str());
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
        // Desktop puts a parent's delegated-agent affordance at the row end,
        // rather than overloading the provider tile.  Count only direct,
        // visible children; nested delegates render below their own parent.
        let delegates: Vec<_> = self
            .sessions
            .iter()
            .filter(|child| {
                !child.archived
                    && self
                        .visibility
                        .get(&(String::from("session"), child.id.clone()))
                        .is_none_or(|state| state == "active")
                    && child
                        .delegation
                        .as_ref()
                        .is_some_and(|delegate| delegate.parent_session_id == session.id)
            })
            .collect();
        let delegate_count = delegates.len();
        let delegate_key = format!("delegate:{}", session.id);
        let delegate_open = self.open_folds.contains(&delegate_key);
        let delegate_needs = delegates.iter().any(|child| {
            matches!(
                sidebar::activity_state(child),
                "awaiting_approval" | "awaiting_input"
            )
        });
        let delegate_running = delegates
            .iter()
            .any(|child| sidebar::activity_state(child) == "running");
        div()
            .id(SharedString::from(format!("session-{}", session.id)))
            .accessibility_id(format!("session-{}", session.id))
            .role(Role::Button)
            .aria_label(session.title.clone())
            // ux-w2 · the inspector belongs to the row that has keyboard focus.
            .focusable()
            .tab_stop(true)
            .focus_visible(move |s| s.border_2().border_color(p.primary))
            .on_key_down({
                let session_id = session.id.clone();
                cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "enter" && event.keystroke.modifiers == Modifiers::alt() {
                        let opener = window.focused(cx);
                        if s.active.as_deref() != Some(&session_id) {
                            s.open_session(session_id.clone(), window, cx);
                        }
                        s.open_session_details(opener, window, cx);
                        cx.stop_propagation();
                    }
                })
            })
            .group("session-row")
            .flex_none()
            .h(px(28.))
            .when(session.group.is_none(), |row| row.mt(px(1.)))
            .ml(px(10.))
            .mr(px(22.))
            .pl(px(36. + 16. * depth as f32))
            .pr(px(10.))
            .rounded(px(6.))
            .relative()
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .when(active, |this| this.bg(p.fill_selected))
            .when(!active, |this| this.hover(move |s| s.bg(p.fill_hover)))
            // Decide where typing goes on activation. The focusable shell would
            // otherwise take focus on the press, hiding the previous editor.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.catalogue_state.selected_row = Some(id.clone());
                this.open_session(id.clone(), window, cx);
            }))
            .on_mouse_down(MouseButton::Right, {
                let id = session.id.clone();
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_catalogue_menu(MenuTarget::Session(id.clone()), event.position, cx);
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
            .when(delegate_count > 0, |row| {
                let key = delegate_key.clone();
                row.child(
                    div()
                        .id(SharedString::from(format!(
                            "delegate-toggle-{}",
                            session.id
                        )))
                        .accessibility_id(format!("delegate-toggle-{}", session.id))
                        .role(Role::Button)
                        .aria_label(if self.zh {
                            format!("{} 个子智能体", delegate_count)
                        } else {
                            format!("{} delegated agents", delegate_count)
                        })
                        .flex_none()
                        .h(px(20.))
                        .min_w(px(20.))
                        .px(px(5.))
                        .rounded(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(3.))
                        .cursor_pointer()
                        .bg(if delegate_open {
                            p.fill_selected
                        } else {
                            p.soft
                        })
                        .text_size(px(10.))
                        .text_color(if delegate_needs {
                            rgb(0xff9f0a).into()
                        } else {
                            p.muted
                        })
                        .hover(move |pill| pill.bg(p.fill_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let open = if this.open_folds.remove(&key) {
                                false
                            } else {
                                this.open_folds.insert(key.clone());
                                true
                            };
                            this.persist_catalogue_fold(FoldKind::Disclosure, &key, open);
                            this.catalogue_state
                                .scroll_target
                                .set(Some(format!("delegate-{key}")));
                            cx.notify();
                        }))
                        .child(icon(
                            if delegate_open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            11.,
                            if delegate_running { p.running } else { p.faint },
                        ))
                        .child(SharedString::from(delegate_count.to_string())),
                )
            })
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
                    .right(px(15.))
                    .size(px(22.))
                    .when_some(dot, |this, color| {
                        this.child(
                            div()
                                .absolute()
                                .right(px(-16.))
                                .top(px(7.5))
                                .size(px(5.))
                                .rounded_full()
                                .bg(color)
                                // The resting attention marker remains visible;
                                // a hovered/selected row draws its action tile over
                                // this end of the row instead of permanently
                                // suppressing the state.
                                .when(show_actions, |dot| dot.invisible()),
                        )
                    })
                    .when(settleable, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("settle-{}", session.id)))
                                .absolute()
                                .inset_0()
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(!show_actions, |button| {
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
                    .right(px(-8.))
                    .id(SharedString::from(format!(
                        "session-actions-{}",
                        session.id
                    )))
                    .accessibility_id(format!("session-actions-{}", session.id))
                    .role(Role::Button)
                    .aria_label(if self.zh {
                        "管理会话"
                    } else {
                        "Manage session"
                    })
                    .size(px(22.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!show_actions, |button| {
                        button
                            .invisible()
                            .group_hover("session-row", |s| s.visible())
                    })
                    .hover(move |s| s.bg(p.raised))
                    .map(|button| {
                        self.catalogue_menu_anchor(button, MenuTarget::Session(menu_id), cx)
                    })
                    .child(icon("ellipsis", 14., p.muted))
            })
            .into_any_element()
    }

    fn catalogue_menu_anchor(
        &self,
        button: Stateful<Div>,
        target: MenuTarget,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let bounds = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
        let measured = bounds.clone();
        button
            .child(
                canvas(move |at, _, _| measured.set(Some(at)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |shell, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let at = bounds
                        .get()
                        .map_or(event.position, |b| point(b.right() + px(6.), b.top()));
                    shell.open_catalogue_menu(target.clone(), at, cx);
                }),
            )
            .on_click(|_, _, cx| cx.stop_propagation())
    }

    fn catalogue_row_actions(&self, target: MenuTarget, cx: &Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let (key, project, path) = match &target {
            MenuTarget::Project(id) => (format!("project-{id}"), id.clone(), None),
            MenuTarget::Branch {
                project_id, path, ..
            } => (
                format!("branch-{}", sidebar::canonical(path)),
                project_id.clone(),
                Some(path.clone()),
            ),
            MenuTarget::Session(_) => unreachable!("sessions have settle and manage actions"),
        };
        let button = |action: &str, title: &'static str| {
            let id = SharedString::from(format!("{key}-{action}"));
            div()
                .id(id.clone())
                .accessibility_id(id)
                .role(Role::Button)
                .aria_label(title)
                .size(px(22.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(p.raised))
        };
        div()
            .absolute()
            .right(px(-8.))
            .flex()
            .gap(px(1.))
            .invisible()
            .group_hover("catalog-row", |s| s.visible())
            .child(
                button("terminal", if zh { "新建终端" } else { "New terminal" })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        s.new_terminal(project.clone(), path.clone(), cx);
                    }))
                    .child(icon("plus", 13., p.muted)),
            )
            .child(
                button("manage", if zh { "管理" } else { "Manage" })
                    .relative()
                    .map(|button| self.catalogue_menu_anchor(button, target, cx))
                    .child(icon("ellipsis", 14., p.muted)),
            )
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
        let scroll_target = self.catalogue_state.scroll_target.take();
        for entry in tree.rows() {
            // The spacer, two navigation links and catalogue heading precede the tree.
            let row_index = 4 + out.len();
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
                        .mt(px(0.))
                        .accessibility_id(format!("project-{id}"))
                        .role(Role::Button)
                        .aria_label(name.clone())
                        .on_mouse_down(MouseButton::Right, {
                            let id = id.clone();
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.open_catalogue_menu(
                                    MenuTarget::Project(id.clone()),
                                    event.position,
                                    cx,
                                );
                            })
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let open = if this.closed_projects.remove(&fold_id) {
                                true
                            } else {
                                this.closed_projects.insert(fold_id.clone());
                                false
                            };
                            this.persist_catalogue_fold(FoldKind::Project, &fold_id, open);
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
                        .child(self.catalogue_row_actions(MenuTarget::Project(id.clone()), cx))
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
                    project_id,
                    path,
                    missing,
                    empty,
                } => {
                    let fold_key = key.clone();
                    let target = MenuTarget::Branch {
                        project_id: project_id.clone(),
                        path: path.clone(),
                        name: name.clone(),
                    };
                    let right_click = target.clone();
                    row(SharedString::from(format!("branch-{key}")), 22.)
                        .mt(px(0.))
                        .accessibility_id(format!("branch-{key}"))
                        .role(Role::Button)
                        .aria_label(name.clone())
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                                s.open_catalogue_menu(right_click.clone(), event.position, cx);
                            }),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if empty {
                                s.open_catalogue(
                                    WbScope {
                                        project_id: project_id.clone(),
                                        worktree_path: Some(path.clone()),
                                    },
                                    cx,
                                );
                            } else {
                                let open = if s.closed_branches.remove(&fold_key) {
                                    true
                                } else {
                                    s.closed_branches.insert(fold_key.clone());
                                    false
                                };
                                s.persist_catalogue_fold(FoldKind::Branch, &fold_key, open);
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .size(px(15.))
                                .relative()
                                .flex_none()
                                .child(icon("git-branch", 14., p.muted))
                                .when(attention == "needs", |slot| {
                                    slot.child(
                                        div()
                                            .absolute()
                                            .bottom(px(-1.))
                                            .right(px(-1.))
                                            .size(px(5.))
                                            .rounded_full()
                                            .bg(p.warning),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(crate::MONO_FONT)
                                .text_size(px(12.))
                                .line_height(px(12.))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(if missing { p.faint } else { p.text })
                                .when(missing, |label| label.line_through())
                                .child(SharedString::from(name)),
                        )
                        .when(missing, |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(p.faint)
                                    .child(if zh { "已删除" } else { "Deleted" }),
                            )
                        })
                        .child(self.catalogue_row_actions(target, cx))
                        .into_any_element()
                }
                Row::OtherBranches {
                    project_id,
                    count,
                    open,
                } => row(SharedString::from(format!("other-{project_id}")), 45.)
                    .mt(px(0.))
                    .accessibility_id(format!("other-{project_id}"))
                    .role(Role::Button)
                    .aria_label(if open {
                        "Hide other branches"
                    } else {
                        "Show other branches"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let open = if this.open_folds.remove(&project_id) {
                            false
                        } else {
                            this.open_folds.insert(project_id.clone());
                            this.catalogue_state
                                .scroll_target
                                .set(Some(format!("other-{project_id}:reveal")));
                            true
                        };
                        if !open {
                            this.catalogue_state
                                .scroll_target
                                .set(Some(format!("other-{project_id}")));
                        }
                        this.persist_catalogue_fold(FoldKind::Disclosure, &project_id, open);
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
                    row(SharedString::from(format!("older-{key}")), 63.)
                        .accessibility_id(format!("older-{key}"))
                        .role(Role::Button)
                        .aria_label(if open {
                            "Hide older sessions"
                        } else {
                            "Show older sessions"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let open = if this.open_folds.remove(&key) {
                                false
                            } else {
                                this.open_folds.insert(key.clone());
                                true
                            };
                            this.persist_catalogue_fold(FoldKind::Disclosure, &key, open);
                            this.catalogue_state
                                .scroll_target
                                .set(Some(format!("older-{key}")));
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
                            let open = if this.open_folds.remove(&key) {
                                false
                            } else {
                                this.open_folds.insert(key.clone());
                                true
                            };
                            this.persist_catalogue_fold(FoldKind::Disclosure, &key, open);
                            this.catalogue_state
                                .scroll_target
                                .set(Some(format!("delegate-{key}")));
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
            if scroll_target.as_deref() == Some(row_id.as_str()) {
                self.catalogue_state.tree_scroll.scroll_to_item(row_index);
            } else if scroll_target.as_deref() == Some(format!("{row_id}:reveal").as_str()) {
                // The first expanded branch immediately follows this fold.
                self.catalogue_state
                    .tree_scroll
                    .scroll_to_top_of_item(row_index);
            }
        }
        out
    }

    pub(super) fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                .flex_none()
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
        let store = self.store.read(cx);
        let terminals = store.sessions.iter().filter(|s| store.current_terminal(s)).count();
        let unread = store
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
                            .flex_1()
                            .h(px(18.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .tooltip(move |window, cx| crate::tooltip("ThreadTerm", window, cx))
                            .on_click(cx.listener(|this, _, window, cx| this.go_home(window, cx)))
                            .child({
                                static MARK: std::sync::OnceLock<std::sync::Arc<Image>> =
                                    std::sync::OnceLock::new();
                                let mark = MARK.get_or_init(|| {
                                    std::sync::Arc::new(Image::from_bytes(
                                        ImageFormat::Png,
                                        include_bytes!(
                                            "../../../../renderer/public/brand-mark.png"
                                        )
                                        .to_vec(),
                                    ))
                                });
                                img(mark.clone()).size(px(18.))
                            }),
                    )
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
                        .when(unread > 0, |this| {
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
                                    .child(SharedString::from(if unread > 99 {
                                        "99+".to_owned()
                                    } else {
                                        unread.to_string()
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
                        if this.settings_dialog.is_none() && this.picker.is_none() && this.session_picker.is_none() {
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
            .child(
                div()
                    .id("tree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.catalogue_state.tree_scroll)
                    .flex()
                    .flex_col()
                    .pb(px(23.))
                    .child(div().h(px(9.)).flex_none())
                    .child(nav_row(
                        "inbox",
                        "inbox",
                        if zh { "待处理" } else { "Inbox" }.into(),
                        (self.inbox > 0).then(|| self.inbox.to_string()),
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
                            .flex_none()
                            .mb(px(3.))
                            .mx(px(10.))
                            .h(px(22.))
                            .pr(px(12.))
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
                                    .w(px(74.))
                                    .gap(px(1.))
                                    .rounded(px(5.))
                                    .bg(p.soft)
                                    .child(
                                        div()
                                            .id("catalog-projects")
                                            .accessibility_id("catalog-projects")
                                            .role(Role::Tab)
                                            .aria_label(if zh { "项目" } else { "Projects" })
                                            .aria_selected(!self.catalogue_state.recent)
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(20.))
                                            .rounded(px(4.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.))
                                            .cursor_pointer()
                                            .when(!self.catalogue_state.recent, |tab| {
                                                tab.bg(p.raised).text_color(p.text)
                                            })
                                            .when(self.catalogue_state.recent, |tab| {
                                                tab.text_color(p.muted)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if this.catalogue_state.recent {
                                                    this.catalogue_state.recent = false;
                                                    this.persist_catalogue_view();
                                                }
                                                cx.notify();
                                            }))
                                            .child(if zh { "项目" } else { "Projects" }),
                                    )
                                    .child(
                                        div()
                                            .id("catalog-recent")
                                            .accessibility_id("catalog-recent")
                                            .role(Role::Tab)
                                            .aria_label(if zh { "最近" } else { "Recent" })
                                            .aria_selected(self.catalogue_state.recent)
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(20.))
                                            .rounded(px(4.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(11.))
                                            .cursor_pointer()
                                            .when(self.catalogue_state.recent, |tab| {
                                                tab.bg(p.raised).text_color(p.text)
                                            })
                                            .when(!self.catalogue_state.recent, |tab| {
                                                tab.text_color(p.muted)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if !this.catalogue_state.recent {
                                                    this.catalogue_state.recent = true;
                                                    this.persist_catalogue_view();
                                                }
                                                cx.notify();
                                            }))
                                            .child(if zh { "最近" } else { "Recent" }),
                                    ),
                            )
                            .child(div().w(px(6.)).flex_none())
                            .child(
                                div()
                                    .relative()
                                    .child(
                                        div()
                                            .id("catalog-scope")
                                            .accessibility_id("catalog-scope")
                                            .role(Role::Button)
                                            .aria_label(if zh {
                                                "项目范围"
                                            } else {
                                                "Project scope"
                                            })
                                            .aria_expanded(self.catalogue_state.scope_open)
                                            .w(px(20.))
                                            .h(px(28.))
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
                                            .relative()
                                            .child({
                                                let anchor =
                                                    self.catalogue_state.scope_anchor.clone();
                                                canvas(
                                                    move |bounds, _, _| anchor.set(Some(bounds)),
                                                    |_, _, _, _| {},
                                                )
                                                .absolute()
                                                .inset_0()
                                            })
                                            .child(icon("ellipsis", 14., p.muted)),
                                    )
                                    .when(self.catalogue_state.scope_open, |el| {
                                        el.child(
                                            self.catalogue_scope_menu(window.viewport_size(), cx),
                                        )
                                    }),
                            ),
                    )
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
                    })
                    // Desktop keeps the settled shelf in the catalogue's scroll
                    // flow; a long expanded shelf must not pin over tree rows.
                    .child(self.render_settled(cx)),
            )
            .child(
                div()
                    .h(px(46.))
                    .flex_none()
                    .px(px(16.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(11.5))
                    .child(
                        div()
                            .flex_none()
                            .id("footer-avatar")
                            .size(px(22.))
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

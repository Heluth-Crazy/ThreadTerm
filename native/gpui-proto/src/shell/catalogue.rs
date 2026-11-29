use super::catalogue_preferences::FoldKind;
use super::*;
use crate::new_session::DraftScope;
use crate::widgets_status::{StatusWord, quiet_spinner, status_word};

pub struct CatalogueState {
    pub(super) recent: bool,
    selected_row: Option<String>,
    visible_rows: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    /// `ProjectCatalog` keeps this view-local: changing it must never change the
    /// session/workbench scope.
    pub(super) scope_project: Option<String>,
    pub(super) scope_open: bool,
    pub(super) scope_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    pub(super) tree_scroll: ScrollHandle,
    pub(super) tree_focus: FocusHandle,
    /// Stable row id requested by a disclosure click.  `ScrollHandle` resolves
    /// the child bounds in prepaint, after the newly-expanded rows exist.
    scroll_target: std::cell::Cell<Option<String>>,
}

impl CatalogueState {
    pub(super) fn focused_session(&self) -> Option<&str> {
        let row = self.selected_row.as_deref()?;
        row.strip_prefix("session-").or_else(|| {
            row.strip_prefix("session-alias/")
                .and_then(|alias| alias.split_once('/').map(|(_, session_id)| session_id))
        })
    }

    pub(super) fn with_recent(recent: bool, cx: &mut Context<Shell>) -> Self {
        Self {
            recent,
            selected_row: None,
            visible_rows: Default::default(),
            scope_project: None,
            scope_open: false,
            scope_anchor: Default::default(),
            tree_scroll: ScrollHandle::new(),
            tree_focus: cx.focus_handle(),
            scroll_target: Default::default(),
        }
    }
}

impl Shell {
    fn move_tree_selection(&mut self, direction: i32, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.catalogue_state.visible_rows.borrow().clone();
        if rows.is_empty() {
            return;
        }
        let current = self
            .catalogue_state
            .selected_row
            .as_deref()
            .and_then(|id| rows.iter().position(|row| row == id))
            .map(|index| index as i32);
        let next = current.map_or(0, |index| {
            (index + direction).clamp(0, rows.len() as i32 - 1)
        }) as usize;
        self.catalogue_state.selected_row = Some(rows[next].clone());
        self.catalogue_state.tree_scroll.scroll_to_item(3 + next);
        let _ = window;
        cx.notify();
    }
    fn activate_tree_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.catalogue_state.selected_row.clone() else {
            return;
        };
        if let Some(id) = self.catalogue_state.focused_session().map(str::to_owned) {
            self.open_session(id, window, cx);
            return;
        }
        if let Some(id) = row.strip_prefix("project-") {
            let open = if self.closed_projects.remove(id) {
                true
            } else {
                self.closed_projects.insert(id.to_owned());
                false
            };
            self.persist_catalogue_fold(FoldKind::Project, id, open);
        } else if let Some(key) = row.strip_prefix("branch-") {
            let open = if self.closed_branches.remove(key) {
                true
            } else {
                self.closed_branches.insert(key.to_owned());
                false
            };
            self.persist_catalogue_fold(FoldKind::Branch, key, open);
        } else if let Some(key) = row
            .strip_prefix("older-")
            .or_else(|| row.strip_prefix("delegate-"))
            .or_else(|| row.strip_prefix("other-"))
        {
            let open = if self.open_folds.remove(key) {
                false
            } else {
                self.open_folds.insert(key.to_owned());
                true
            };
            self.persist_catalogue_fold(FoldKind::Disclosure, key, open);
        } else if let Some(id) = row.strip_prefix("group-row-") {
            self.open_group(id, window, cx);
        }
        cx.notify();
    }
    fn session_status_word(&self, session: &Session, cx: &App) -> Option<StatusWord> {
        StatusWord::for_session(session, self.store.read(cx))
    }
    fn session_row(&self, session: &Session, depth: usize, row_id: String, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let active = self.active.as_deref() == Some(session.id.as_str());
        let show_actions = self.catalogue_state.selected_row.as_deref() == Some(row_id.as_str());
        let id = session.id.clone();
        let attention = sidebar::attention(session);
        let ended = sidebar::ended(session);
        let status = self.session_status_word(session, cx);
        let provider = if session.mode == "terminal" {
            session
                .terminal_agent
                .clone()
                .unwrap_or_else(|| "shell".into())
        } else {
            session.provider.clone()
        };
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
        let delegate_statuses: Vec<_> = delegates
            .iter()
            .filter_map(|child| self.session_status_word(child, cx))
            .collect();
        let delegate_needs = delegate_statuses.len();
        let delegate_labels = delegate_statuses
            .iter()
            .map(|status| status.label(self.zh))
            .fold(Vec::<&str>::new(), |mut labels, label| {
                if !labels.contains(&label) {
                    labels.push(label);
                }
                labels
            });
        let delegate_running = delegates
            .iter()
            .any(|child| sidebar::activity_state(child) == "running");
        div()
            .id(SharedString::from(row_id.clone()))
            .accessibility_id(row_id.clone())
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
            .active(move |b| b.bg(p.fill_selected))
            .when(active || show_actions, |this| this.bg(p.fill_selected))
            .when(!active, |this| this.hover(move |s| s.bg(p.fill_hover)))
            // Decide where typing goes on activation. The focusable shell would
            // otherwise take focus on the press, hiding the previous editor.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener({
                let row_id = row_id.clone();
                move |this, _, window, cx| {
                    this.catalogue_state.selected_row = Some(row_id.clone());
                    this.open_session(id.clone(), window, cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, {
                let id = session.id.clone();
                let row_id = row_id.clone();
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.catalogue_state.selected_row = Some(row_id.clone());
                    this.catalogue_state.tree_focus.focus(window, cx);
                    this.previous_focus = Some(this.catalogue_state.tree_focus.downgrade());
                    this.open_session_menu(&id, event.position, cx);
                })
            })
            .child(
                div()
                    .flex_none()
                    .size(px(20.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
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
            .when_some(status, |row, status| {
                row.child(status_word(status, self.zh, p))
            })
            .when(status.is_none() && attention == "running", |row| {
                row.child(quiet_spinner(format!("running-{}", session.id), p))
            })
            .when(delegate_count > 0, |row| {
                let key = delegate_key.clone();
                let summary = delegate_labels.join(if self.zh { "、" } else { ", " });
                let prefix = if self.zh { "子任务" } else { "Child" };
                let label = match delegate_labels.as_slice() {
                    [] => delegate_count.to_string(),
                    [status] => format!("{prefix} · {delegate_needs} {status}"),
                    _ => format!("{prefix} · {delegate_needs}"),
                };
                let mut description = if self.zh {
                    format!("{delegate_count} 个子智能体")
                } else {
                    format!("{delegate_count} delegated agents")
                };
                if delegate_needs > 0 {
                    description.push_str(&format!(" · {delegate_needs} {summary}"));
                }
                row.child(
                    div()
                        .id(SharedString::from(format!(
                            "delegate-toggle-{}",
                            session.id
                        )))
                        .accessibility_id(format!("delegate-toggle-{}", session.id))
                        .role(Role::Button)
                        .aria_label(description.clone())
                        .tooltip(move |window, cx| crate::tooltip(description.clone(), window, cx))
                        .flex_none()
                        .h(px(20.))
                        .min_w(px(20.))
                        .max_w(px(88.))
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
                        .text_color(p.muted)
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
                        .child(div().min_w_0().truncate().child(label)),
                )
            })
            // Selected and hovered rows retain both desktop actions.
            .child({
                let id = session.id.clone();
                let archive_id = id.clone();
                let tip = if self.zh {
                    "归档：移到「已归档」，进程继续运行"
                } else {
                    "Archive: move it to Archived and keep its process running"
                };
                div()
                    .flex_none()
                    .absolute()
                    .right(px(15.))
                    .size(px(22.))
                    .when(true, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("settle-{}", session.id)))
                                .absolute()
                                .inset_0()
                                .role(Role::Button)
                                .focusable()
                                .tab_stop(true)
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
                                .on_key_down(cx.listener(
                                    move |this, event: &KeyDownEvent, _, cx| {
                                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                                        {
                                            this.settle(&archive_id, cx);
                                            cx.stop_propagation();
                                        }
                                    },
                                ))
                                .child(icon("archive", 12., p.muted)),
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
        let p = self.p;
        button
            .focusable()
            .tab_stop(true)
            .active(move |s| s.bg(p.fill_selected))
            .focus_visible(move |s| s.border_2().border_color(p.primary))
            .child(
                canvas(move |at, _, _| measured.set(Some(at)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |shell, _, _, cx| {
                cx.stop_propagation();
                if let Some(bounds) = bounds.get() {
                    shell.open_catalogue_menu(
                        target.clone(),
                        point(bounds.right() + px(6.), bounds.top()),
                        cx,
                    );
                }
            }))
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
        let focused = self.catalogue_state.selected_row.as_deref() == Some(key.as_str());
        let button = |action: &str, title: &'static str| {
            let id = SharedString::from(format!("{key}-{action}"));
            div()
                .id(id.clone())
                .accessibility_id(id)
                .role(Role::Button)
                .aria_label(title)
                .focusable()
                .tab_stop(true)
                .size(px(22.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(p.raised))
                .active(move |b| b.bg(p.fill_selected))
                .focus_visible(move |b| b.border_2().border_color(p.primary))
        };
        div()
            .absolute()
            .right(px(-8.))
            .flex()
            .gap(px(1.))
            .when(!focused, |actions| {
                actions
                    .invisible()
                    .group_hover("catalog-row", |s| s.visible())
            })
            .child(
                button("new-draft", if zh { "新会话" } else { "New session" })
                    .on_click(cx.listener(move |s, _, window, cx| {
                        cx.stop_propagation();
                        s.open_new_draft(
                            DraftScope {
                                machine: Some(
                                    s.machine.as_ref().map_or("local", |m| &m.id).to_owned(),
                                ),
                                project_id: Some(project.clone()),
                                worktree_path: path.clone(),
                                agent: None,
                            },
                            window,
                            cx,
                        );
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
        let mut pending_requests = HashMap::new();
        let mut seen_requests = HashSet::new();
        let store = self.store.read(cx);
        for session in &self.sessions {
            pending_requests.entry(session.id.clone()).or_insert(0);
        }
        for item in store
            .inbox_items
            .iter()
            .filter(|item| store.needs_attention(item))
        {
            if seen_requests.insert(item.id.clone()) {
                *pending_requests.entry(item.session_id.clone()).or_insert(0) += 1;
            }
        }
        let parent_ids: HashSet<_> = self
            .sessions
            .iter()
            .filter(|session| session.mode == "chat" && session.delegation.is_none())
            .map(|session| session.id.as_str())
            .collect();
        for session in &self.sessions {
            if session.delegation.as_ref().is_some_and(|delegate| {
                delegate.state == "completed"
                    && parent_ids.contains(delegate.parent_session_id.as_str())
                    && !store
                        .inbox_receipts
                        .accepted_delegations
                        .contains(&delegate.id)
            }) {
                *pending_requests.entry(session.id.clone()).or_insert(0) += 1;
            }
        }
        let tree = sidebar::Tree {
            groups: &self.groups,
            projects: &projects,
            sessions: &self.sessions,
            trees: &self.trees,
            visibility: &self.visibility,
            closed_projects: &self.closed_projects,
            closed_branches: &self.closed_branches,
            open_folds: &self.open_folds,
            pending_requests: &pending_requests,
            active: self.active.as_deref(),
            zh,
        };
        let row = move |id: SharedString, pad: f32| {
            let selected = self.catalogue_state.selected_row.as_deref() == Some(id.as_ref());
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
                .when(selected, |row| row.bg(p.fill_selected))
                .hover(move |s| s.bg(p.fill_hover))
        };
        let mut out = Vec::new();
        self.catalogue_state.visible_rows.borrow_mut().clear();
        // ux-w3: one delegate can also belong to a group. Both rows open the same
        // session but must have distinct element subtrees in the accessibility tree.
        let mut session_occurrences = HashMap::new();
        let scroll_target = self.catalogue_state.scroll_target.take();
        for entry in tree.rows() {
            // Two navigation links and the catalogue heading precede these rows.
            let row_index = 3 + out.len();
            let row_id = match &entry {
                Row::Project { id, .. } => format!("project-{id}"),
                Row::Branch { key, .. } => format!("branch-{key}"),
                Row::OtherBranches { project_id, .. } => format!("other-{project_id}"),
                Row::OlderSessions { key, .. } => format!("older-{key}"),
                Row::DelegateFold { key, .. } => format!("delegate-{key}"),
                Row::Group(group) => format!("group-row-{}", group.id),
                Row::Session { session, .. } => {
                    let count = session_occurrences.entry(session.id.as_str()).or_insert(0usize);
                    *count += 1;
                    if *count == 1 { format!("session-{}", session.id) }
                    else { format!("session-alias/{count}/{}", session.id) }
                }
            };
            self.catalogue_state
                .visible_rows
                .borrow_mut()
                .push(row_id.clone());
            out.push(match entry {
                Row::Project {
                    id,
                    name,
                    open,
                    count,
                    needs,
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
                            this.child(div().text_size(px(11.)).text_color(p.faint).child(
                                SharedString::from(if needs > 0 {
                                    if zh {
                                        format!("{needs} 待你")
                                    } else {
                                        format!("{needs} for you")
                                    }
                                } else {
                                    count.to_string()
                                }),
                            ))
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
                    needs,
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
                    .when(needs > 0, |row| {
                        row.child(div().text_size(px(11.)).text_color(p.warning).child(
                            SharedString::from(if zh {
                                format!("{needs} 待你")
                            } else {
                                format!("{needs} for you")
                            }),
                        ))
                    })
                    .into_any_element(),
                Row::OlderSessions {
                    key,
                    count,
                    open,
                    needs,
                } => row(SharedString::from(format!("older-{key}")), 63.)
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
                    .when(needs > 0, |row| {
                        row.child(div().text_size(px(11.)).text_color(p.warning).child(
                            SharedString::from(if zh {
                                format!("{needs} 待你")
                            } else {
                                format!("{needs} for you")
                            }),
                        ))
                    })
                    .into_any_element(),
                Row::DelegateFold {
                    key,
                    count,
                    open,
                    needs,
                } => row(SharedString::from(format!("delegate-{key}")), 52.)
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
                    .when(needs > 0, |row| {
                        row.child(div().text_size(px(11.)).text_color(p.warning).child(
                            SharedString::from(if zh {
                                format!("{needs} 待你")
                            } else {
                                format!("{needs} for you")
                            }),
                        ))
                    })
                    .into_any_element(),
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
                Row::Session { session, depth } => self.session_row(session, depth, row_id.clone(), cx),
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
        let store = self.store.read(cx);
        let pending = store.pending_count();
        let sessions = store.catalogue_count();
        let current = self.page;
        let nav_row = |id: &'static str,
                       glyph: &'static str,
                       label: &'static str,
                       count: usize,
                       page: Page| {
            div()
                .id(id)
                .accessibility_id(id)
                .role(Role::Button)
                .aria_label(format!("{label} {count}"))
                .focusable()
                .tab_stop(true)
                .h(px(28.))
                .flex_none()
                .mx(px(10.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .when(current == page, |b| b.bg(p.fill_selected))
                .hover(move |s| s.bg(p.fill_hover))
                .active(move |s| s.bg(p.fill_selected))
                .focus_visible(move |s| s.border_2().border_color(p.primary))
                .on_click(
                    cx.listener(move |shell, _, window, cx| shell.show_page(page, window, cx)),
                )
                .child(icon(glyph, 15., p.muted))
                .child(div().flex_1().text_color(p.text).child(label))
                .child(if page == Page::Inbox {
                    sidebar_views::pending_badge(count, p)
                } else {
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(count.to_string())
                })
        };
        let needs_me_row = nav_row(
            "inbox",
            "inbox",
            if zh { "需要我" } else { "Needs me" },
            pending,
            Page::Inbox,
        );
        let all_sessions_row = nav_row(
            "terminals",
            "layers",
            if zh { "全部会话" } else { "All sessions" },
            sessions,
            Page::Terminals,
        );
        div()
            .w(px(244.))
            .h_full()
            .flex_none()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .text_size(px(13.))
            .child(self.render_sidebar_top(cx))
            .child(self.sidebar_jump(cx))
            .child(self.sidebar_segments(pending, cx))
            .child(if self.sidebar_views.selected == SidebarView::Sessions {
                div()
                    .id("tree")
                    .track_focus(&self.catalogue_state.tree_focus)
                    .focusable()
                    .tab_stop(true)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if !this.catalogue_state.tree_focus.is_focused(window) {
                            return;
                        }
                        let key = &event.keystroke;
                        if (key.key == "contextmenu"
                            || (key.key.eq_ignore_ascii_case("f10") && key.modifiers.shift))
                            && let Some(id) =
                                this.catalogue_state.focused_session().map(str::to_owned)
                        {
                            let scroll = &this.catalogue_state.tree_scroll;
                            let selected_row = this.catalogue_state.selected_row.as_deref();
                            let index = this
                                .catalogue_state
                                .visible_rows
                                .borrow()
                                .iter()
                                .position(|row| selected_row == Some(row));
                            let at = index
                                .and_then(|i| scroll.bounds_for_item(3 + i))
                                .map_or(point(px(200.), px(140.)), |bounds| {
                                    point(bounds.right(), bounds.top())
                                });
                            this.open_session_menu(&id, at, cx);
                            cx.stop_propagation();
                            return;
                        }
                        let direction = match event.keystroke.key.as_str() {
                            "up" => -1,
                            "down" => 1,
                            "enter" | "space" => {
                                this.activate_tree_selection(window, cx);
                                cx.stop_propagation();
                                return;
                            }
                            _ => return,
                        };
                        this.move_tree_selection(direction, window, cx);
                        cx.stop_propagation();
                    }))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.catalogue_state.tree_scroll)
                    .flex()
                    .flex_col()
                    .pb(px(23.))
                    .child(needs_me_row)
                    .child(all_sessions_row)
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
                                    self.store.read(cx).page_visibility(session) == "active"
                                        && session.code_review.is_none()
                                        && self.catalogue_state.scope_project.as_deref().is_none_or(
                                            |id| session.project_id.as_deref() == Some(id),
                                        )
                                })
                                .collect();
                            sessions.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
                            *self.catalogue_state.visible_rows.borrow_mut() = sessions
                                .iter()
                                .take(12)
                                .map(|session| format!("session-{}", session.id))
                                .collect();
                            sessions
                                .into_iter()
                                .take(12)
                                .map(|session| self.session_row(session, 0, format!("session-{}", session.id), cx))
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
                    .child(self.render_settled(cx))
                    .into_any_element()
            } else {
                self.sidebar_list(cx)
            })
            .child(self.render_sidebar_footer(cx))
    }
}

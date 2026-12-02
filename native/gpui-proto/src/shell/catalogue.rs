use super::catalogue_preferences::FoldKind;
use super::*;
use crate::icon;
use super::sidebar_modes::{ModeCursor, SidebarMode};
use crate::new_session::DraftScope;
use crate::widgets_status::{StatusWord, status_word};

pub(super) struct CatalogueState {
    pub(super) mode: SidebarMode,
    cursors: [ModeCursor; 2],
    age_timer: Option<Task<()>>,
    pub(super) room_menu: Option<super::catalogue_room_menu::RoomMenu>,
    pub(super) rooms: super::catalogue_rooms::RoomsState,
    pub(super) cards: super::catalogue_cards::CardsState,
    pub(super) segment_focus: [FocusHandle; 2],
    /// `ProjectCatalog` keeps this view-local: changing it must never change the
    /// session/workbench scope.
    pub(super) scope_project: Option<String>,
    pub(super) scope_open: bool,
    pub(super) scope_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    pub(super) tree_focus: FocusHandle,
    pub(super) activation_ranks: sidebar::ActivationRanks,
}

impl std::ops::Deref for CatalogueState {
    type Target = ModeCursor;
    fn deref(&self) -> &ModeCursor {
        &self.cursors[self.mode.index()]
    }
}

impl std::ops::DerefMut for CatalogueState {
    fn deref_mut(&mut self) -> &mut ModeCursor {
        &mut self.cursors[self.mode.index()]
    }
}

impl CatalogueState {
    pub(super) fn focused_session(&self) -> Option<&str> {
        let row = self.selected_row.as_deref()?;
        row.strip_prefix("session-").or_else(|| {
            row.strip_prefix("session-alias/")
                .and_then(|alias| alias.split_once('/').map(|(_, session_id)| session_id))
        })
    }

    pub(super) fn new(prefs: catalogue_preferences::MachinePreference, cx: &mut Context<Shell>) -> Self {
        Self {
            mode: prefs.mode,
            cursors: Default::default(),
            age_timer: None,
            room_menu: None,
            rooms: Default::default(),
            cards: Default::default(),
            segment_focus: [cx.focus_handle(), cx.focus_handle()],
            scope_project: prefs.project,
            scope_open: false,
            scope_anchor: Default::default(),
            tree_focus: cx.focus_handle().tab_stop(true),
            activation_ranks: Default::default(),
        }
    }
}

impl Shell {
    fn move_tree_selection(&mut self, direction: i32, cx: &mut Context<Self>) {
        let cursor = &mut self.catalogue_state;
        let current = cursor.selected_row.as_ref().and_then(|key| cursor.child_index(key));
        let mut rows = cursor.layout.iter().enumerate().filter_map(|(i, row)| Some((i, row.as_ref()?)));
        let next = if direction > 0 {
            rows.find(|(i, _)| current.is_none_or(|at| *i > at))
        } else {
            rows.rfind(|(i, _)| current.is_none_or(|at| *i < at))
        };
        if let Some((index, key)) = next {
            cursor.selected_row = Some(key.clone());
            cursor.tree_scroll.scroll_to_item(index);
            cx.notify();
        }
    }

    // A direct Tab stop and the list's virtual cursor use the same row commands.
    pub(super) fn sidebar_row_key(&mut self, row: &str, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let key = &event.keystroke;
        let context = key.key == "contextmenu" || (key.key == "f10" && key.modifiers.shift);
        if !context && !matches!(key.key.as_str(), "up" | "down" | "enter" | "space" | "f2") {
            return false;
        }
        self.catalogue_state.selected_row = Some(row.to_owned());
        self.catalogue_state.tree_focus.focus(window, cx);
        if self.catalogue_menu_key(event, window, cx) { return true; }
        if context {
            let state = &self.catalogue_state;
            let at = state.child_index(row).and_then(|i| state.tree_scroll.bounds_for_item(i))
                .map_or(point(px(200.), px(140.)), |bounds| point(bounds.right(), bounds.top() + state.tree_scroll.offset().y));
            self.previous_focus = Some(state.tree_focus.downgrade());
            if let Some(id) = state.focused_session().map(str::to_owned) {
                self.open_session_menu(&id, at, cx);
            } else if let Some(id) = row.strip_prefix("group-row-") {
                self.open_group_menu(id, at, cx);
            } else if let Some(id) = row.strip_prefix("project-") {
                self.open_catalogue_menu(MenuTarget::Project(id.into()), at, cx);
            } else {
                return false;
            }
        } else if key.modifiers == Modifiers::default() {
            match key.key.as_str() {
                "up" => self.move_tree_selection(-1, cx),
                "down" => self.move_tree_selection(1, cx),
                "enter" | "space" => self.activate_tree_selection(window, cx),
                _ => return false,
            }
        } else { return false; }
        cx.stop_propagation();
        true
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
    fn session_row(&self, session: &Session, depth: usize, row_id: String, keyboard: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let active = self.active.as_deref() == Some(session.id.as_str());
        let show_actions = keyboard && self.catalogue_state.selected_row.as_deref() == Some(row_id.as_str());
        let id = session.id.clone();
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
            .focusable()
            .tab_stop(true)
            .focus_visible(move |s| mac::focus_ring(s, p.into()))
            .on_key_down({
                let key = row_id.clone();
                cx.listener(move |shell, e: &KeyDownEvent, window, cx| {
                    // Ordinary Enter/Space activates the focused row or its nested button in GPUI.
                    if !matches!(e.keystroke.key.as_str(), "enter" | "space")
                        || e.keystroke.modifiers.alt {
                        shell.sidebar_row_key(&key, e, window, cx);
                    }
                })
            })
            .group("session-row")
            .flex_none()
            .h(px(28.))
            .when(session.group.is_none(), |row| row.mt(px(1.)))
            .ml(px(10.))
            .mr(px(10.))
            .pl(px(36. + 16. * depth as f32))
            // The trailing actions are absolute overlays. Reserving their width
            // clipped titles before the in-flow status pill, even when actions
            // were hidden. Keep the title flexible up to that pill and let the
            // hover controls cover the pill area without changing row geometry.
            .pr(px(4.))
            .rounded(px(6.))
            .relative()
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .active(move |b| b.bg(p.fill_selected))
            .when(active, |this| this.bg(p.fill_selected))
            .when(show_actions, |this| this.border_2().border_color(p.primary))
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
            // The running ring sits 3 px around the mark inside a 22 px box that keeps the old 20 px slot (margin -1),
            // 2 px clear of the 28 px row's edges.
            .child(
                mac::status_ring(
                    SharedString::from(format!("row-ring-{}", session.id)),
                    crate::settings::terminal_icons::mark(
                        &provider,
                        16.,
                        p,
                        &self.store.read(cx).settings,
                    ),
                    16.,
                    (status.is_none() && crate::sidebar::executing(session))
                        .then(|| mac::ring_ink(p.dark, p.running)),
                )
                .m(px(-1.))
                .relative()
                .top(px(-1.))
                .when(ended, |this| this.opacity(0.55)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    // Without a pill at the end, the two hover actions (archive at 27 + 22, the menu at 4) would sit on
                    // the title itself; it ends before them while they show.
                    .when(status.is_none() && delegate_count == 0, |title| {
                        title
                            .when(show_actions, |title| title.pr(px(46.)))
                            .group_hover("session-row", |s| s.pr(px(46.)))
                    })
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
            // The hover actions take the pill's place; the pill keeps its width so the title does not move.
            .when_some(status, |row, status| {
                row.child(
                    div()
                        .flex_none()
                        .rounded_full()
                        .bg(p.sidebar.alpha(1.))
                        .when(show_actions, |pill| pill.invisible())
                        .group_hover("session-row", |s| s.invisible())
                        .child(status_word(status, self.zh, p)),
                )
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
                    .right(px(27.))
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
                    .right(px(4.))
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
        let trigger = mac::MenuTrigger::default();
        let open = self.menu.as_ref().is_some_and(|(current, _)| current == &target);
        let p = self.p;
        trigger.track(mac::menu_trigger(button, open))
            .focusable()
            .tab_stop(true)
            .active(move |s| s.bg(p.fill_selected))
            .focus_visible(move |s| s.border_2().border_color(p.primary))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |shell, _, window, cx| {
                cx.stop_propagation();
                if matches!(target, MenuTarget::ProjectCreate(_))
                    && shell.menu.as_ref().is_some_and(|(current, _)| current == &target)
                {
                    shell.menu = None;
                    shell.restore_focus(window, cx);
                    cx.notify();
                    return;
                }
                if let Some(bounds) = trigger.bounds() {
                    if matches!(target, MenuTarget::ProjectCreate(_)) {
                        shell.remember_focus(window, cx);
                    }
                    shell.open_catalogue_menu(
                        target.clone(),
                        mac::MenuPosition::Beside(bounds),
                        cx,
                    );
                }
            }))
    }

    fn catalogue_row_actions(&self, target: MenuTarget, keyboard: bool, cx: &Context<Self>) -> AnyElement {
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
            MenuTarget::Tab(_) | MenuTarget::ProjectCreate(_) => unreachable!("only location rows render these actions"),
        };
        let focused = keyboard && self.catalogue_state.selected_row.as_deref() == Some(key.as_str());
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
            .right(px(4.))
            .flex()
            .gap(px(1.))
            .when(!focused, |actions| {
                actions
                    .invisible()
                    .group_hover("catalog-row", |s| s.visible())
            })
            .child(
                if matches!(&target, MenuTarget::Project(_)) {
                    button("new-draft", if zh { "新建会话或群聊" } else { "New session or group chat" })
                        .relative()
                        .map(|button| self.catalogue_menu_anchor(button, MenuTarget::ProjectCreate(project.clone()), cx))
                        .child(icon("plus", 13., p.muted))
                } else {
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
                    .child(icon("plus", 13., p.muted))
                },
            )
            .child(
                button("manage", if zh { "管理" } else { "Manage" })
                    .relative()
                    .map(|button| self.catalogue_menu_anchor(button, target, cx))
                    .child(icon("ellipsis", 14., p.muted)),
            )
            .into_any_element()
    }

    /// The sidebar and scoped project pages use the same pending-request
    /// accounting, including unaccepted completed delegation deliveries.
    pub(super) fn catalogue_pending_requests(&self, cx: &App) -> HashMap<String, usize> {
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
        pending_requests
    }

    fn tree(&self, window: &Window, cx: &mut Context<Self>) -> (Vec<(Option<String>, AnyElement)>, Option<String>) {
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
        let pending_requests = self.catalogue_pending_requests(cx);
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
            activation_ranks: &self.catalogue_state.activation_ranks,
            active: self.active.as_deref(),
            zh,
        };
        let entries = tree.rows();
        let t: mac::Tokens = p.into();
        let keyboard = self.catalogue_state.tree_focus.is_focused(window) && window.last_input_was_keyboard();
        let row = move |id: SharedString, pad: f32, active: bool| {
            let selected = keyboard && self.catalogue_state.selected_row.as_deref() == Some(id.as_ref());
            mac::list_row(id, t, active)
                .mt(px(1.))
                .mx(px(10.))
                .pl(px(pad))
                .pr(px(8.))
                .relative()
                .group("catalog-row")
                .gap(px(8.))
                .when(selected, |row| mac::focus_ring(row, t))
        };
        let current_suffix = if zh { " · 含当前会话" } else { " · Contains current session" };
        let fold_label = |label: String, contains_active: bool| {
            if contains_active { format!("{label}{current_suffix}") } else { label }
        };
        let mut selected_fold = None;
        let mut out = Vec::new();
        // ux-w3: one delegate can also belong to a group. Both rows open the same
        // session but must have distinct element subtrees in the accessibility tree.
        let mut session_occurrences = HashMap::new();
        for entry in entries {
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
            let contains_active = match &entry {
                Row::Project { contains_active, .. }
                | Row::Branch { contains_active, .. }
                | Row::OlderSessions { contains_active, .. }
                | Row::OtherBranches { contains_active, .. }
                | Row::DelegateFold { contains_active, .. } => *contains_active,
                _ => false,
            };
            if contains_active && selected_fold.is_none() {
                selected_fold = Some(row_id.clone());
            }
            let element = match entry {
                Row::Project {
                    id,
                    name,
                    open,
                    count,
                    needs,
                    contains_active,
                } => {
                    let fold_id = id.clone();
                    row(SharedString::from(format!("project-{id}")), 8., contains_active)
                        .mt(px(0.))
                        .pr(px(50.))
                        .accessibility_id(format!("project-{id}"))
                        .role(Role::Button)
                        .aria_label(fold_label(name.clone(), contains_active))
                        .aria_expanded(open)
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
                        ).relative().top(px(1.5)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(fold_label(name, contains_active)),
                        )
                        .child(self.catalogue_row_actions(MenuTarget::Project(id.clone()), keyboard, cx))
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
                    contains_active,
                } => {
                    let fold_key = key.clone();
                    let target = MenuTarget::Branch {
                        project_id: project_id.clone(),
                        path: path.clone(),
                        name: name.clone(),
                    };
                    let right_click = target.clone();
                    row(SharedString::from(format!("branch-{key}")), 22., contains_active)
                        .mt(px(0.))
                        .pr(px(50.))
                        .accessibility_id(format!("branch-{key}"))
                        .role(Role::Button)
                        .aria_label(fold_label(name.clone(), contains_active))
                        .aria_expanded(!self.closed_branches.contains(&key))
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
                                .child(icon("git-branch", 14., p.muted).relative().top(px(-1.)))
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
                                .line_height(px(18.))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(if missing { p.faint } else { p.text })
                                .when(missing, |label| label.line_through())
                                .child(fold_label(name, contains_active)),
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
                        .child(self.catalogue_row_actions(target, keyboard, cx))
                        .into_any_element()
                }
                Row::OtherBranches {
                    project_id,
                    count,
                    open,
                    needs,
                    contains_active,
                } => {
                    let label = fold_label(match (open, zh) {
                        (true, true) => "收起其他分支".to_owned(),
                        (true, false) => "Hide other branches".to_owned(),
                        (false, true) => format!("其他 {count} 个分支"),
                        (false, false) => format!("{count} other branches"),
                    }, contains_active);
                    row(SharedString::from(format!("other-{project_id}")), 42., contains_active)
                        .accessibility_id(format!("other-{project_id}"))
                        .aria_label(label.clone())
                        .aria_expanded(open)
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
                    .child(div().flex_1().min_w_0().truncate().line_height(px(18.))
                        .text_size(px(12.)).text_color(if contains_active { p.text } else { p.muted }).child(label))
                    .when(needs > 0, |row| {
                        row.child(div().text_size(px(11.)).text_color(p.warning).child(
                            SharedString::from(if zh {
                                format!("{needs} 待你")
                            } else {
                                format!("{needs} for you")
                            }),
                        ))
                    })
                    .into_any_element()
                }
                Row::OlderSessions {
                    key,
                    count,
                    open,
                    needs,
                    contains_active,
                } => {
                    let label = fold_label(match (open, zh) {
                        (true, true) => "收起较早的会话".to_owned(),
                        (true, false) => "Hide older sessions".to_owned(),
                        (false, true) => format!("更早的 {count} 个会话"),
                        (false, false) => format!("{count} older sessions"),
                    }, contains_active);
                    row(SharedString::from(format!("older-{key}")), 47., contains_active)
                        .accessibility_id(format!("older-{key}"))
                        .aria_label(label.clone())
                        .aria_expanded(open)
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
                    .child(div().flex_1().min_w_0().truncate().line_height(px(18.))
                        .text_size(px(12.)).text_color(if contains_active { p.text } else { p.muted }).child(label))
                    .when(needs > 0, |row| {
                        row.child(div().text_size(px(11.)).text_color(p.warning).child(
                            SharedString::from(if zh {
                                format!("{needs} 待你")
                            } else {
                                format!("{needs} for you")
                            }),
                        ))
                    })
                    .into_any_element()
                }
                Row::DelegateFold {
                    key,
                    count,
                    open,
                    needs,
                    contains_active,
                } => row(SharedString::from(format!("delegate-{key}")), 52., contains_active)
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
                    let menu_id = id.clone();
                    row(SharedString::from(format!("group-row-{id}")), 34., self.active.as_ref() == Some(&key))
                        .accessibility_id(format!("group-row-{id}"))
                        .role(Role::Button)
                        .aria_label(g.title.clone())
                        .on_mouse_down(MouseButton::Right, cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                            s.open_group_menu(&menu_id, event.position, cx);
                        }))
                        .on_click(cx.listener(move |s, _, w, cx| s.open_group(&id, w, cx)))
                        .child(icon("users", 16., p.muted))
                        .child(div().flex_1().truncate().child(g.title.clone()))
                        .into_any_element()
                }
                Row::Session { session, depth } => self.session_row(session, depth, row_id.clone(), keyboard, cx),
            };
            out.push((Some(row_id), element));
        }
        (out, selected_fold)
    }

    pub(super) fn sidebar(
        &mut self, window: &mut Window, cx: &mut Context<Self>, picture: Option<&background::Picture>,
    ) -> AnyElement {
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
                .when(page == Page::Inbox && count > 0, |row| {
                    row.child(sidebar_views::pending_badge(count, p))
                })
                .when(page != Page::Inbox, |row| {
                    row.child(div().text_size(px(12.)).text_color(p.muted).child(count.to_string()))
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
        // Refresh the age of idle cards even when the runtime has no events.
        if self.catalogue_state.mode == SidebarMode::Sessions {
            self.catalogue_state.age_timer.get_or_insert_with(|| cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(60)).await;
                let _ = shell.update(cx, |shell, cx| {
                    shell.catalogue_state.age_timer = None;
                    cx.notify();
                });
            }));
        } else {
            self.catalogue_state.age_timer = None;
        }
        let mode = self.catalogue_state.mode;
        let (rows, selected_fold) = match mode {
            SidebarMode::Worktree => self.tree(window, cx),
            SidebarMode::Sessions => (self.session_cards(window, cx), None),
        };
        // The first section label must scroll off with its cards. Its direct
        // child slot also participates in scroll offsets, but not arrow navigation.
        let (layout, elements): (Vec<_>, Vec<_>) =
            std::iter::once((None, self.catalogue_heading(window, cx)))
                .chain(rows)
                .unzip();
        self.reconcile_sidebar_layout(layout, window, cx);
        let active_row = self.active.as_ref().map(|id| match id.strip_prefix("group:") {
            Some(group) => format!("group-row-{group}"),
            None => format!("session-{id}"),
        });
        let state = &self.catalogue_state;
        let locator_index = active_row.as_deref().and_then(|id| state.child_index(id))
            .or_else(|| selected_fold.as_deref().and_then(|id| state.child_index(id)));
        let locator = state.locator.filter(|_| locator_index.is_some());
        let scroll = state.tree_scroll.clone();
        let shell = cx.weak_entity();
        let t = p.into();
        let measure_locator = canvas(move |_, window, cx| {
            let edge = locator_index.and_then(|index| scroll.bounds_for_item(index))
                .and_then(|row| sidebar_modes::locator_edge(scroll.bounds(), row, scroll.offset().y));
            if edge != locator {
                let shell = shell.clone();
                window.defer(cx, move |_, cx| {
                    shell.update(cx, |shell, cx| {
                        if shell.catalogue_state.mode == mode && shell.catalogue_state.locator != edge {
                            shell.catalogue_state.locator = edge;
                            cx.notify();
                        }
                    }).ok();
                });
            }
        }, |_, _, _, _| {}).absolute().inset_0();
        let locator_button = locator.zip(locator_index).map(|(edge, index)| {
            use sidebar_modes::LocatorEdge::{Above, Below};
            let label = match (edge, zh) {
                (Above, true) => "↑ 当前会话",
                (Below, true) => "↓ 当前会话",
                (Above, false) => "↑ Current session",
                (Below, false) => "↓ Current session",
            };
            div().absolute().left_0().right_0().flex().justify_center()
                .when(edge == Above, |pill| pill.top(px(4.)))
                .when(edge == Below, |pill| pill.bottom(px(4.)))
                .child(mac::locator("sidebar-current-session", label, t)
                    .accessibility_id("sidebar-current-session")
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.catalogue_state.tree_scroll.scroll_to_item(index);
                        cx.stop_propagation();
                        cx.notify();
                    })))
        });
        div()
            .w(px(244.))
            .h_full()
            .flex_none()
            .relative()
            .when(picture.is_none(), |sidebar| sidebar.bg(p.sidebar))
            .when_some(picture, |sidebar, picture| sidebar.child(picture.frost(Pixels::ZERO)))
            // Over a picture the frost meets the top band's frost seamlessly and the clear picture by its material.
            .when(picture.is_none(), |sidebar| {
                sidebar.border_r_1().border_color(p.border)
            })
            .flex()
            .flex_col()
            .text_size(px(13.))
            .child(self.render_sidebar_top(cx))
            .child(self.sidebar_jump(picture.is_some(), cx))
            .child(self.sidebar_segments(cx))
            .child(needs_me_row)
            .child(all_sessions_row)
            .child(
                div().relative().flex_1().min_h_0().flex().flex_col()
                    .child(div()
                    .id("tree")
                    .on_hover(cx.listener(|this, over: &bool, _, cx| {
                        if this.catalogue_state.mode == SidebarMode::Sessions && this.catalogue_state.cards.pointer_over.replace(*over) != *over {
                            cx.notify();
                        }
                    }))
                    .track_focus(&self.catalogue_state.tree_focus)
                    .focusable()
                    .tab_stop(true)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if !this.catalogue_state.tree_focus.is_focused(window) {
                            return;
                        }
                        if let Some(row) = this.catalogue_state.selected_row.clone() {
                            this.sidebar_row_key(&row, event, window, cx);
                        }
                    }))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.catalogue_state.tree_scroll)
                    .flex()
                    .flex_col()
                    .pb(px(23.))
                    .children(elements)
                    .child(self.render_settled(cx)))
                    .child(measure_locator)
                    .children(locator_button),
            )
            .child(self.render_sidebar_footer(cx))
            .into_any_element()
    }
}

//! The left navigation shares the selected session's folder with the content pane.
//! Each list owns its inputs and scrolling, including while another segment is visible.
use super::content::Content;
use super::*;
use crate::new_session::DraftScope;
use threadterm_client::protocol::{ChatTurnReview, RuntimeEvent, Session};
use threadterm_workbench::{
    review::{ReviewEvent, ReviewView},
    sidebar::{FileSelection, RevealInFiles},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarView {
    #[default]
    Sessions,
    Files,
    Search,
    Git,
}

impl SidebarView {
    fn shortcut(key: &str) -> Option<Self> {
        match key.to_ascii_lowercase().as_str() {
            "1" | "!" => Some(Self::Sessions),
            "e" => Some(Self::Files),
            "f" => Some(Self::Search),
            "g" => Some(Self::Git),
            _ => None,
        }
    }
}

#[derive(PartialEq)]
struct ListScope {
    folder: WbScope,
    session: Option<String>,
    epoch: String,
    principal: String,
    connection_generation: u64,
    chinese: bool,
}

#[derive(Default)]
pub(super) struct SidebarViews {
    pub(super) selected: SidebarView,
    owner: Option<ListScope>,
    files: Option<Entity<Workbench>>,
    search: Option<Entity<Workbench>>,
    pub(super) review: Option<Entity<ReviewView>>,
    git_aux: Option<(String, Entity<Workbench>)>,
}

impl SidebarViews {
    pub(super) fn runtime_event(&self, event: &RuntimeEvent, sessions: &[Session], cx: &mut App) {
        for list in [&self.files, &self.search].into_iter().flatten() {
            list.update(cx, |list, cx| list.on_runtime_event(event, cx));
        }
        if let Some(review) = &self.review
            && (event.event.starts_with("git.")
                || event.event.starts_with("review.")
                || (matches!(event.event.as_str(), "state.changed" | "session.status")
                    && self.owner.as_ref().is_some_and(|owner| {
                        // A quick-launch session reports its lifecycle through
                        // session.status. Its project match is enough to
                        // refresh verification for this scoped review.
                        event.data["projectId"].as_str() == Some(&owner.folder.project_id)
                            || (event.data["sessionId"].is_string()
                                && (event.data["sessionId"].as_str() == owner.session.as_deref()
                                    || (event.event == "session.status"
                                        && sessions.iter().any(|session| {
                                            Some(session.id.as_str())
                                                == event.data["sessionId"].as_str()
                                                && session.project_id.as_deref()
                                                    == Some(owner.folder.project_id.as_str())
                                                && session.worktree_path
                                                    == owner.folder.worktree_path
                                        }))))
                    })))
        {
            review.update(cx, |review, cx| review.refresh(cx));
        }
    }

    pub(super) fn set_palette(&self, palette: Palette, cx: &mut App) {
        for list in [&self.files, &self.search].into_iter().flatten() {
            list.update(cx, |list, cx| {
                list.set_theme(Shell::panel_theme(&palette), cx)
            });
        }
        if let Some(review) = &self.review {
            review.update(cx, |review, cx| {
                review.set_theme(Shell::panel_theme(&palette), cx)
            });
        }
    }

    pub(super) fn element(&self) -> Option<AnyElement> {
        match self.selected {
            SidebarView::Sessions => None,
            SidebarView::Files => self.files.clone().map(IntoElement::into_any_element),
            SidebarView::Search => self.search.clone().map(IntoElement::into_any_element),
            SidebarView::Git => self
                .git_aux
                .as_ref()
                .map(|(_, view)| view.clone().into_any_element())
                .or_else(|| self.review.clone().map(IntoElement::into_any_element)),
        }
    }
}

impl Shell {
    pub fn show_sidebar_view(
        &mut self,
        view: SidebarView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use super::right_panel::{ReviewScope, Surface};
        match view {
            SidebarView::Sessions => {
                self.show_sidebar_by_user();
                self.sidebar_views.selected = SidebarView::Sessions;
                self.catalogue_state.tree_focus.focus(window, cx);
                cx.notify();
            }
            SidebarView::Files => self.open_surface(Surface::Files, window, cx),
            SidebarView::Search => self.open_surface(Surface::Search, window, cx),
            SidebarView::Git => self.open_surface(
                Surface::Review {
                    scope: ReviewScope::WorkingTree,
                },
                window,
                cx,
            ),
        }
    }

    pub(super) fn show_file_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_right_panel_legacy(SidebarView::Files, window, cx);
        if let Some(list) = &self.sidebar_views.files {
            list.update(cx, |list, cx| list.focus_file_finder(window, cx));
        }
    }

    /// Prepares an existing workbench entity for the temporary right-panel
    /// fallback. Unlike the old left-sidebar view it never expands the rail.
    pub(super) fn open_right_panel_legacy(
        &mut self,
        view: SidebarView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        debug_assert_ne!(view, SidebarView::Sessions);
        self.sidebar_views.selected = view;
        self.choosing_folder = false;
        self.prepare_sidebar_view(window, cx);
        match view {
            SidebarView::Files => {
                if let Some(list) = &self.sidebar_views.files {
                    list.update(cx, |list, cx| list.focus_sidebar(window, cx));
                }
            }
            SidebarView::Search => {
                if let Some(list) = &self.sidebar_views.search {
                    list.update(cx, |list, cx| list.focus_search(window, cx));
                }
            }
            SidebarView::Git => {
                self.sidebar_views.git_aux = None;
                if let Some(review) = &self.sidebar_views.review {
                    review.update(cx, |review, cx| review.focus_sidebar(window, cx));
                }
            }
            SidebarView::Sessions => unreachable!(),
        }
        cx.notify();
    }

    pub(super) fn sidebar_shortcut(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = e.keystroke.modifiers;
        if !m.control || !m.shift || m.alt || m.platform || self.covered() {
            return false;
        }
        let Some(view) = SidebarView::shortcut(&e.keystroke.key) else {
            return false;
        };
        self.show_sidebar_view(view, window, cx);
        cx.stop_propagation();
        true
    }

    pub(super) fn active_draft_scope(&self, cx: &App) -> DraftScope {
        let folder = self.panel_scope(cx);
        let scoped_project = self.catalogue_state.scope_project.as_deref();
        let scope_matches_open_session = scoped_project.is_none_or(|project_id| {
            folder
                .as_ref()
                .is_some_and(|folder| folder.project_id == project_id)
        });
        DraftScope {
            machine: Some(self.machine.as_ref().map_or("local", |m| &m.id).to_owned()),
            project_id: scoped_project
                .map(str::to_owned)
                .or_else(|| folder.as_ref().map(|folder| folder.project_id.clone())),
            // A named list scope has priority over a chat in another project.
            // Retain the current worktree only when it belongs to that scope.
            worktree_path: scope_matches_open_session
                .then(|| folder.and_then(|folder| folder.worktree_path))
                .flatten(),
            agent: self
                .active
                .as_ref()
                .and_then(|id| self.sessions.iter().find(|s| &s.id == id))
                .map(|s| s.provider.clone()),
        }
    }

    pub(super) fn prepare_sidebar_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.sidebar_views.selected;
        if view == SidebarView::Sessions {
            return;
        }
        let store = self.store.read(cx);
        let client = store.client();
        let connection_generation = store.connection_generation();
        let owner = self
            .panel_scope(cx)
            .zip(client.as_ref())
            .map(|(folder, client)| ListScope {
                folder,
                session: self.active.clone(),
                epoch: client.epoch.clone(),
                principal: client.principal.clone(),
                connection_generation,
                chinese: self.zh,
            });
        if owner != self.sidebar_views.owner {
            self.sidebar_views = SidebarViews {
                selected: view,
                owner,
                ..Default::default()
            };
        }
        let Some(owner) = &self.sidebar_views.owner else {
            return;
        };
        let scope = owner.folder.clone();
        let session = owner.session.clone();
        let Some(client) = client else { return };
        let lang = if self.zh {
            WbLanguage::Chinese
        } else {
            WbLanguage::English
        };
        if view == SidebarView::Git {
            let Some(session_id) = session else { return };
            if self.sidebar_views.review.is_none() {
                let review = cx.new(|cx| {
                    ReviewView::new(
                        client,
                        scope,
                        session_id,
                        lang,
                        Self::panel_theme(&self.p),
                        window,
                        cx,
                    )
                });
                cx.subscribe_in(
                    &review,
                    window,
                    |shell, sender, event: &ReviewEvent, window, cx| {
                        if shell.sidebar_views.selected == SidebarView::Git
                            && shell.sidebar_views.review.as_ref() == Some(&sender)
                            && shell.sidebar_target_is_current(cx)
                        {
                            match event {
                                ReviewEvent::OpenDiff { path, scope } => shell.open_content(
                                    Content::Diff {
                                        path: path.clone(),
                                        scope: scope.clone(),
                                    },
                                    window,
                                    cx,
                                ),
                                ReviewEvent::Rerun { entry_id } => {
                                    shell.rerun_review(entry_id, cx);
                                }
                                ReviewEvent::ShowHistory | ReviewEvent::Sync => {
                                    shell.open_sidebar_scm(
                                        matches!(event, ReviewEvent::ShowHistory),
                                        window,
                                        cx,
                                    );
                                }
                            }
                        }
                    },
                )
                .detach();
                self.sidebar_views.review = Some(review);
            }
            return;
        }

        let (slot, workbench_view) = if view == SidebarView::Files {
            (&mut self.sidebar_views.files, WbView::Files)
        } else {
            (&mut self.sidebar_views.search, WbView::Search)
        };
        if slot.is_some() {
            return;
        }
        let root = self
            .projects
            .iter()
            .find(|p| p.id == scope.project_id)
            .map(|p| p.path.clone().into());
        let list = cx.new(|cx| {
            let mut list = Workbench::new_sidebar(
                client,
                scope,
                workbench_view,
                lang,
                Self::panel_theme(&self.p),
                window,
                cx,
            );
            list.set_project_root(root);
            list.set_sessions(session.clone(), session, cx);
            list
        });
        cx.subscribe_in(
            &list,
            window,
            |shell, sender, file: &FileSelection, window, cx| {
                let active = match shell.sidebar_views.selected {
                    SidebarView::Files => &shell.sidebar_views.files,
                    SidebarView::Search => &shell.sidebar_views.search,
                    _ => return,
                };
                if active.as_ref() != Some(&sender) || !shell.sidebar_target_is_current(cx) {
                    return;
                }
                if let Some(id) = shell.active.clone()
                    && (shell.page != Page::Session || shell.catalogue_scope.is_some())
                {
                    shell.open_session(id, window, cx);
                }
                shell.open_document_at(file.path.clone(), file.location, window, cx);
                if file.pin {
                    shell.pin_content_document(file.path.clone(), cx);
                }
            },
        )
        .detach();
        if view == SidebarView::Search {
            cx.subscribe_in(
                &list,
                window,
                |shell, sender, event: &RevealInFiles, window, cx| {
                    if shell.sidebar_views.selected == SidebarView::Search
                        && shell.sidebar_views.search.as_ref() == Some(&sender)
                        && shell.sidebar_target_is_current(cx)
                    {
                        shell.show_sidebar_view(SidebarView::Files, window, cx);
                        if let Some(files) = &shell.sidebar_views.files {
                            files.update(cx, |files, cx| files.reveal_tree_path(&event.path, cx));
                        }
                    }
                },
            )
            .detach();
        }
        *slot = Some(list);
    }

    /// History and sync deliberately stay in the sidebar. They use the same
    /// scoped workbench surface as the review list and are only created after
    /// the corresponding Review action, so revisiting a content tab cannot
    /// start a second network mutation.
    fn open_sidebar_scm(&mut self, history: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = self.panel_scope(cx) else {
            return;
        };
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        let language = if self.zh {
            WbLanguage::Chinese
        } else {
            WbLanguage::English
        };
        let title = if history {
            if self.zh {
                "提交历史"
            } else {
                "Commit history"
            }
        } else if self.zh {
            "同步"
        } else {
            "Sync"
        }
        .to_owned();
        let root = self
            .projects
            .iter()
            .find(|project| project.id == scope.project_id)
            .map(|project| project.path.clone().into());
        let members = self
            .sessions
            .iter()
            .filter(|session| {
                session.project_id.as_deref() == Some(scope.project_id.as_str())
                    && session.worktree_path == scope.worktree_path
            })
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        let active = self.active.clone();
        let theme = Self::panel_theme(&self.p);
        let view = cx.new(|cx| {
            let mut view = Workbench::new_sidebar(
                client,
                scope,
                WbView::SourceControl,
                language,
                theme,
                window,
                cx,
            );
            view.set_project_root(root);
            view.set_sessions(members, active, cx);
            if history {
                view.open_review_history(cx);
            } else {
                view.open_review_sync(cx);
            }
            view
        });
        self.sidebar_views.git_aux = Some((title, view));
        cx.notify();
    }

    /// Retain the immutable checkpoint pair attached to a chat turn after the
    /// generic Git entry has selected its usual working-tree scope.
    pub(super) fn show_sidebar_turn_range(
        &mut self,
        session: &str,
        range: &ChatTurnReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active.as_deref() != Some(session) {
            return;
        }
        if self.sidebar_views.selected != SidebarView::Git {
            self.show_sidebar_view(SidebarView::Git, window, cx);
        }
        if self.sidebar_target_is_current(cx)
            && let Some(review) = &self.sidebar_views.review
        {
            review.update(cx, |review, cx| {
                review.select_turn_range(&range.from, &range.to, cx)
            });
        }
        cx.notify();
    }

    /// Session snapshots retain the command that produced current work. This
    /// appears immediately, then the review entity refreshes it from the
    /// authoritative run history for the selected worktree.
    fn sidebar_target_is_current(&self, cx: &App) -> bool {
        self.sidebar_views.owner.as_ref().is_some_and(|o| {
            o.session == self.active
                && Some(o.folder.clone()) == self.panel_scope(cx)
                && self.store.read(cx).client().is_some_and(|client| {
                    client.epoch == o.epoch
                        && client.principal == o.principal
                        && self.store.read(cx).connection_generation() == o.connection_generation
                })
        })
    }

    pub(super) fn sidebar_jump(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let label = if self.zh {
            "搜索会话和命令"
        } else {
            "Search sessions and commands"
        };
        div()
            .id("sidebar-jump")
            .accessibility_id("command-search")
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .flex_none()
            .h(px(28.))
            .mx(px(10.))
            .mt(px(6.))
            .mb(px(8.))
            .px(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(p.border)
            .bg(p.control)
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_pointer()
            .hover(move |s| s.bg(p.fill_hover))
            .active(move |s| s.bg(p.fill_selected))
            .focus_visible(move |s| s.border_2().border_color(p.primary))
            .on_click(cx.listener(|shell, _, window, cx| shell.open_command(window, cx)))
            // ux2-icons: matched 14 px icon for the 12.5 px search label.
            .child(super::sidebar_modes::sidebar_icon("search", 14., p.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(p.text)
                    .child(label),
            )
            .child(div().text_size(px(11.)).text_color(p.faint).child("Ctrl K"))
    }

    /// The two equal 24 px segments replace the legacy left-side surface
    /// switch and the tree's old 项目 / 最近 toggle. Mode persistence, list
    /// selection, and scroll restoration belong to `set_sidebar_mode`.
    pub(super) fn sidebar_segments(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let selected_mode = self.catalogue_state.mode;
        div()
            .id("sidebar-mode")
            .accessibility_id("sidebar-mode")
            .role(Role::Group)
            .aria_label(if zh { "侧栏模式" } else { "Sidebar mode" })
            .flex()
            .flex_none()
            .mx(px(10.))
            .mb(px(6.))
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(8.))
            .bg(p.fill_selected)
            .children(
                [
                    (
                        super::sidebar_modes::SidebarMode::Worktree,
                        "sidebar-mode-worktree",
                        "工作树",
                        "Worktree",
                    ),
                    (
                        super::sidebar_modes::SidebarMode::Sessions,
                        "sidebar-mode-sessions",
                        "会话",
                        "Sessions",
                    ),
                ]
                .into_iter()
                .map(|(mode, id, cn, en)| {
                    let selected = mode == selected_mode;
                    let label = if zh { cn } else { en };
                    div()
                        .id(id)
                        .accessibility_id(id)
                        .role(Role::Tab)
                        .aria_label(label)
                        .aria_selected(selected)
                        .track_focus(&self.catalogue_state.segment_focus[mode.index()].clone().tab_stop(selected))
                        .focusable()
                        .tab_stop(selected)
                        .flex_1()
                        .min_w_0()
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(3.))
                        .rounded(px(6.))
                        .text_size(px(13.))
                        .text_color(p.muted)
                        .cursor_pointer()
                        .when(selected, |b| {
                            b.bg(p.control)
                                .text_color(p.text)
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .hover(move |s| s.bg(p.fill_hover))
                        .active(move |s| s.bg(p.fill_selected))
                        .focus_visible(move |s| s.border_2().border_color(p.primary))
                        .on_key_down(cx.listener(move |shell, event: &KeyDownEvent, window, cx| {
                            let key = event.keystroke.key.to_ascii_lowercase();
                            match key.as_str() {
                                "left" => shell.catalogue_state.segment_focus
                                    [super::sidebar_modes::SidebarMode::Worktree.index()]
                                .focus(window, cx),
                                "right" => shell.catalogue_state.segment_focus
                                    [super::sidebar_modes::SidebarMode::Sessions.index()]
                                .focus(window, cx),
                                "space" | "enter" => shell.set_sidebar_mode(mode, window, cx),
                                _ => return,
                            }
                            cx.stop_propagation();
                        }))
                        .on_click(cx.listener(move |shell, _, window, cx| {
                            shell.set_sidebar_mode(mode, window, cx)
                        }))
                        .child(label)
                }),
            )
    }

    pub(super) fn sidebar_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(scope) = self.panel_scope(cx) else {
            return self.folder_prompt(cx);
        };
        let p = self.p;
        let project = self
            .projects
            .iter()
            .find(|p| p.id == scope.project_id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("sidebar-folder")
                    .accessibility_id("sidebar-folder")
                    .role(Role::Region)
                    .h(px(26.))
                    .flex_none()
                    .mx(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_color(p.muted)
                    .text_size(px(12.))
                    .child(div().min_w_0().truncate().child(project))
                    .child(super::sidebar_modes::sidebar_icon(
                        "chevron-right",
                        11.,
                        p.muted,
                    ))
                    .child(super::sidebar_modes::sidebar_icon(
                        "git-branch",
                        12.,
                        p.muted,
                    ))
                    .child(div().min_w_0().truncate().child(self.branch_name(&scope))),
            )
            .when_some(
                self.sidebar_views
                    .git_aux
                    .as_ref()
                    .map(|(title, _)| title.clone()),
                |column, title| {
                    column.child(
                        div()
                            .id("sidebar-git-back")
                            .accessibility_id("sidebar-git-back")
                            .role(Role::Button)
                            .focusable()
                            .tab_stop(true)
                            .h(px(28.))
                            .mx(px(10.))
                            .px(px(6.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .cursor_pointer()
                            .hover(move |row| row.bg(p.fill_hover))
                            .active(move |row| row.bg(p.fill_selected))
                            .focus_visible(move |row| row.border_2().border_color(p.primary))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.sidebar_views.git_aux = None;
                                if let Some(review) = &shell.sidebar_views.review {
                                    review
                                        .update(cx, |review, cx| review.focus_sidebar(window, cx));
                                }
                                cx.notify();
                            }))
                            .child(super::sidebar_modes::sidebar_icon(
                                "chevron-left",
                                13.,
                                p.muted,
                            ))
                            .child(div().text_size(px(12.)).child(title)),
                    )
                },
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar_views.element().unwrap_or_else(|| {
                        div()
                            .p(px(12.))
                            .text_color(p.muted)
                            .child(if self.zh {
                                "等待运行时连接…"
                            } else {
                                "Waiting for the runtime…"
                            })
                            .into_any_element()
                    })),
            )
            .with_animation(
                ("sidebar-view-slide", self.sidebar_views.selected as usize),
                Animation::new(std::time::Duration::from_millis(150)),
                |view, t| view.relative().left(px(-6. * (1. - t))).opacity(t),
            )
            .into_any_element()
    }
}

pub(super) fn pending_badge(n: usize, p: Palette) -> Div {
    div()
        .flex_none()
        .h(px(16.))
        .px(px(5.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .bg(rgba(0xff9f0a29))
        .text_color(rgb(if p.dark { 0xffcb7d } else { 0x8a5300 }))
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(pending_badge_label(n))
}

pub(super) fn pending_badge_label(n: usize) -> String {
    match n {
        0 => String::new(),
        100.. => "99+".into(),
        _ => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{SidebarView, pending_badge_label};
    #[test]
    fn shortcuts_route_the_catalogue_and_workbench_tools() {
        for (key, view) in [
            ("!", SidebarView::Sessions),
            ("1", SidebarView::Sessions),
            ("E", SidebarView::Files),
            ("f", SidebarView::Search),
            ("g", SidebarView::Git),
        ] {
            assert_eq!(SidebarView::shortcut(key), Some(view));
        }
        assert_eq!(SidebarView::shortcut("k"), None);
    }

    #[test]
    fn attention_badges_hide_zero_and_cap_large_counts() {
        assert_eq!(pending_badge_label(0), "");
        assert_eq!(pending_badge_label(7), "7");
        assert_eq!(pending_badge_label(99), "99");
        assert_eq!(pending_badge_label(100), "99+");
    }
}

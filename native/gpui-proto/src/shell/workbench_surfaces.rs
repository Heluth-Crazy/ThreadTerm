//! Retained workbench entities for the right-panel surfaces.
//!
//! The tab strip selects a surface, while the entities below retain editor
//! drafts, search results and the immutable review range belonging to the
//! active session. They are deliberately kept out of the panel layout code.

use super::*;
use threadterm_client::protocol::ChatTurnReview;
use threadterm_workbench::review::{ReviewEvent, ReviewView};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReviewAux {
    History,
    Sync,
}

#[derive(Default)]
pub(super) struct SurfaceHost {
    /// Review keeps independent checkpoint reads and a commit message draft.
    /// A worktree switch replaces it because its client scope is immutable.
    pub(super) review: Option<(WbScope, Entity<ReviewView>, Subscription)>,
    review_aux: Option<(WbScope, ReviewAux, Entity<Workbench>, Subscription)>,
}

impl SurfaceHost {
    pub(super) fn review_entity(&self) -> Option<Entity<ReviewView>> {
        self.review.as_ref().map(|(_, review, _)| review.clone())
    }

    pub(super) fn review_aux_entity(&self) -> Option<(ReviewAux, Entity<Workbench>)> {
        self.review_aux
            .as_ref()
            .map(|(_, mode, workbench, _)| (*mode, workbench.clone()))
    }
}

impl Shell {
    fn review_surface(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ReviewView>> {
        let session = self.active.clone()?;
        let scope = self.panel_scope(cx)?;
        let client = self.store.read(cx).client()?;
        let language = if self.zh {
            WbLanguage::Chinese
        } else {
            WbLanguage::English
        };
        let theme = Self::panel_theme(&self.p);
        let replace = self
            .content
            .sessions
            .get(&session)
            .and_then(|state| state.host.review.as_ref())
            .is_none_or(|(current_scope, _, _)| current_scope != &scope);
        if replace {
            let review = cx.new(|cx| {
                ReviewView::new(
                    client,
                    scope.clone(),
                    session.clone(),
                    language,
                    theme,
                    window,
                    cx,
                )
            });
            let owner = session.clone();
            let subscription = cx.subscribe_in(
                &review,
                window,
                move |shell, _, event: &ReviewEvent, window, cx| match event {
                    ReviewEvent::OpenDiff { path, scope } => shell.open_content(
                        Content::Diff {
                            path: path.clone(),
                            scope: scope.clone(),
                        },
                        window,
                        cx,
                    ),
                    ReviewEvent::IndexChanged { path, staged, open_diff } => {
                        if let Some(state) = shell.content.sessions.get_mut(&owner) {
                            state.index_changed(path, *staged);
                            if shell.active.as_ref() == Some(&owner) && state.open {
                                if *open_diff && state.selected() == Some(&Content::Review) {
                                    shell.open_content(Content::Diff {
                                        path: path.clone(),
                                        scope: if *staged { "staged".into() } else { "unstaged".into() },
                                    }, window, cx);
                                } else if matches!(state.selected(), Some(Content::Diff { path: selected, .. }) if selected == path) {
                                    shell.activate_content(None, window, cx);
                                }
                            }
                            shell.persist_panel();
                            cx.notify();
                        }
                    }
                    ReviewEvent::Rerun { entry_id } => shell.rerun_review(entry_id, cx),
                    ReviewEvent::ShowHistory => {
                        shell.open_review_aux(ReviewAux::History, window, cx)
                    }
                    ReviewEvent::Sync => shell.open_review_aux(ReviewAux::Sync, window, cx),
                },
            );
            self.content
                .sessions
                .entry(session.clone())
                .or_default()
                .host
                .review = Some((scope, review.clone(), subscription));
            self.content
                .sessions
                .entry(session.clone())
                .or_default()
                .host
                .review_aux = None;
        }
        self.content
            .sessions
            .get(&session)
            .and_then(|state| state.host.review.as_ref())
            .map(|(_, review, _)| review.clone())
    }

    fn open_review_aux(&mut self, mode: ReviewAux, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.active.clone() else {
            return;
        };
        let Some(scope) = self.panel_scope(cx) else {
            return;
        };
        let existing = self
            .content
            .sessions
            .get(&session)
            .and_then(|state| state.host.review_aux.as_ref())
            .filter(|(existing_scope, existing_mode, _, _)| {
                existing_scope == &scope && *existing_mode == mode
            })
            .map(|(_, _, workbench, _)| workbench.clone());
        let workbench = if let Some(workbench) = existing {
            workbench
        } else {
            let Some((workbench, subscription)) = self.create_workbench(scope.clone(), window, cx)
            else {
                return;
            };
            let root = self
                .projects
                .iter()
                .find(|project| project.id == scope.project_id)
                .map(|project| project.path.clone().into());
            let members = self
                .sessions
                .iter()
                .filter(|entry| {
                    entry.project_id.as_ref() == Some(&scope.project_id)
                        && entry.worktree_path == scope.worktree_path
                })
                .map(|entry| entry.id.clone())
                .collect::<Vec<_>>();
            workbench.update(cx, |workbench, cx| {
                workbench.set_panel_host(true);
                workbench.set_navigation_host();
                workbench.set_project_root(root);
                workbench.set_sessions(members, Some(session.clone()), cx);
            });
            self.content
                .sessions
                .entry(session)
                .or_default()
                .host
                .review_aux = Some((scope, mode, workbench.clone(), subscription));
            workbench
        };
        workbench.update(cx, |workbench, cx| match mode {
            ReviewAux::History => workbench.open_review_history(cx),
            ReviewAux::Sync => workbench.open_review_sync(cx),
        });
        cx.notify();
    }

    /// Opens a retained panel surface. File and diff selection is delegated to
    /// the content workbench so its buffers survive a Files/Search tab switch.
    pub(super) fn activate_workbench_surface(
        &mut self,
        item: &Content,
        location: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            Content::Files | Content::Search => {
                if let Some(workbench) = self.content_workbench(window, cx) {
                    let view = if matches!(item, Content::Files) {
                        WbView::Files
                    } else {
                        WbView::Search
                    };
                    workbench.update(cx, |workbench, cx| {
                        workbench.select_view(view, cx);
                        workbench.set_panel_document_projection(false);
                        if view == WbView::Search {
                            workbench.focus_search(window, cx);
                        }
                    });
                }
            }
            Content::File { .. } | Content::Diff { .. } => {
                self.load_content_document(item.clone(), location, window, cx);
            }
            Content::Review => {
                // Construction starts at WorkingTree. Re-selecting a retained
                // tab keeps an explicit session/turn choice intact.
                let _ = self.review_surface(window, cx);
            }
            _ => {}
        }
    }

    /// Selects a document in the retained workbench. The `document` guard is
    /// what prevents a mirror event from re-opening its own file and losing
    /// the current selection or an unsaved draft.
    fn load_content_document(
        &mut self,
        document: Content,
        location: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.active.clone() else {
            return;
        };
        let external_id = match &document {
            Content::File { path } => self
                .content
                .sessions
                .get(&session)
                .and_then(|state| state.external_files.get(path))
                .cloned(),
            _ => None,
        };
        let Some(workbench) = self.content_workbench(window, cx) else {
            return;
        };
        workbench.update(cx, |workbench, _| {
            workbench.set_panel_document_projection(true)
        });
        let already_loaded =
            self.content.sessions.get(&session).is_some_and(|state| {
                state.document.as_ref() == Some(&document) && location.is_none()
            });
        if already_loaded {
            return;
        }
        // Mark this before the entity emits its preview mirror event. The
        // shell may receive that event synchronously during `open_file`.
        if let Some(state) = self.content.sessions.get_mut(&session) {
            state.document = Some(document.clone());
        }
        workbench.update(cx, |workbench, cx| match &document {
            Content::File { path } => match &external_id {
                Some(id) => workbench.open_external_id(id.clone(), path.clone(), cx),
                None => workbench.open_file(path.clone(), location, cx),
            },
            Content::Diff { path, scope } => workbench.open_content_diff(path.clone(), scope, cx),
            _ => {}
        });
    }

    /// Renders only the active workbench surface. Switching the panel's tab
    /// strip never reconstructs its entity or reloads a draft.
    pub(super) fn render_workbench_surface(
        &mut self,
        item: &Content,
        panel_width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match item {
            Content::Files | Content::Search => {
                let wanted = if matches!(item, Content::Files) {
                    WbView::Files
                } else {
                    WbView::Search
                };
                self.content_workbench(window, cx).map(|workbench| {
                    workbench.update(cx, |workbench, cx| {
                        if workbench.open_view() != Some(wanted) {
                            workbench.select_view(wanted, cx);
                        }
                        workbench.set_panel_document_projection(false);
                        workbench.panel_body(window, cx)
                    })
                })
            }
            Content::File { .. } | Content::Diff { .. } => {
                // Restored panel tabs reach this path before a click handler
                // can activate them, so initialize their retained document.
                self.load_content_document(item.clone(), None, window, cx);
                self.content_workbench(window, cx).map(|workbench| {
                    workbench.update(cx, |workbench, cx| {
                        workbench.set_panel_available_width(panel_width);
                        workbench.panel_body(window, cx)
                    })
                })
            }
            Content::Review => {
                // Replace a scope-bound review before consulting auxiliary
                // history/sync state retained from an earlier worktree.
                let review = self.review_surface(window, cx);
                let auxiliary = self
                    .active
                    .as_ref()
                    .and_then(|session| self.content.sessions.get(session))
                    .and_then(|state| state.host.review_aux_entity());
                if let Some((mode, workbench)) = auxiliary {
                    let p = self.p;
                    let label = match (self.zh, mode) {
                        (true, ReviewAux::History) => "返回审查 · 提交历史",
                        (true, ReviewAux::Sync) => "返回审查 · 同步",
                        (false, ReviewAux::History) => "Back to review · History",
                        (false, ReviewAux::Sync) => "Back to review · Sync",
                    };
                    return Some(
                        div()
                            .size_full()
                            .flex()
                            .flex_col()
                            .child(
                                threadterm_mac::button("review-aux-back", label, p.into(), threadterm_mac::ButtonKind::Ghost)
                                    .accessibility_id("review-aux-back")
                                    .text_color(p.muted)
                                    .hover(move |button| button.text_color(p.text).underline())
                                    .on_click(cx.listener(|shell, _, _, cx| {
                                        if let Some(session) = shell.active.as_ref()
                                            && let Some(state) =
                                                shell.content.sessions.get_mut(session)
                                        {
                                            state.host.review_aux = None;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div().flex_1().min_h_0().overflow_hidden().child(
                                    workbench.update(cx, |workbench, cx| {
                                        workbench.panel_body(window, cx)
                                    }),
                                ),
                            )
                            .into_any_element(),
                    );
                }
                review.map(IntoElement::into_any_element)
            }
            _ => None,
        }
    }

    pub(super) fn choose_review_scope(
        &mut self,
        scope: ReviewScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // `open_surface` selects the Review tab before reaching this method.
        // Reopening here would reset focus and activate a second time.
        if let Some(review) = self.review_surface(window, cx) {
            review.update(cx, |review, cx| match scope {
                ReviewScope::ThisTurn => review.select_this_turn(cx),
                ReviewScope::ThisSession => review.select_this_session(cx),
                ReviewScope::WorkingTree => review.select_working_tree(cx),
            });
        }
    }

    pub(super) fn choose_turn_range(
        &mut self,
        range: &ChatTurnReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(review) = self.review_surface(window, cx) {
            review.update(cx, |review, cx| {
                review.select_turn_range(&range.from, &range.to, cx)
            });
        }
    }
}

//! App-side wiring for the workbench review entity. Each session/worktree pair
//! owns its input and scroll state for as long as its sidebar can be revisited.
use super::*;
use threadterm_workbench::review::{ReviewEvent, ReviewView};

#[derive(Default)]
pub(super) struct ReviewHost {
    views: HashMap<(String, WbScope), MountedReview>,
}

struct MountedReview {
    view: Entity<ReviewView>,
    _events: Subscription,
    zh: bool,
    palette: Palette,
}

impl Shell {
    pub(super) fn enter_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_mounted = self
            .active
            .as_ref()
            .zip(self.panel_scope(cx))
            .is_some_and(|(id, scope)| self.review_host.views.contains_key(&(id.clone(), scope)));
        if let Some(view) = self.mount_review(window, cx) {
            view.update(cx, |v, cx| {
                v.select_working_tree(cx);
                if was_mounted {
                    v.refresh(cx);
                }
                v.focus_sidebar(window, cx);
            });
        }
    }

    // ux-w4: W3's turn footer supplies the immutable pair from that specific turn.
    #[allow(dead_code)] // Called by the footer when the worktrees are combined.
    pub(crate) fn show_sidebar_turn_range(
        &mut self,
        session: &str,
        range: &threadterm_client::protocol::ChatTurnReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.active.as_deref() != Some(session) {
            return false;
        }
        self.show_sidebar_view(sidebar_views::SidebarView::Git, window, cx);
        if let Some(view) = self.mount_review(window, cx) {
            view.update(cx, |v, cx| v.select_turn_range(&range.from, &range.to, cx));
        }
        true
    }

    pub(super) fn reconnect_reviews(&mut self, cx: &mut Context<Self>) {
        if let Some(client) = self.store.read(cx).client() {
            for mounted in self.review_host.views.values() {
                mounted
                    .view
                    .update(cx, |v, cx| v.set_client(client.clone(), cx));
            }
        }
    }

    pub(super) fn refresh_reviews(
        &mut self,
        event: &threadterm_client::protocol::RuntimeEvent,
        cx: &mut Context<Self>,
    ) {
        let data = &event.data;
        let git = event.event == "state.changed" && data["kind"] == "git";
        let session_event = matches!(event.event.as_str(), "session.status" | "state.changed")
            && data["sessionId"].is_string();
        if !git && !session_event {
            return;
        }
        for ((session, scope), mounted) in &self.review_host.views {
            let relevant = if git {
                data["projectId"].as_str() == Some(&scope.project_id)
                    && data["worktreePath"].as_str().is_none_or(|path| {
                        let dir = scope.worktree_path.as_deref().or_else(|| {
                            self.projects
                                .iter()
                                .find(|p| p.id == scope.project_id)
                                .map(|p| p.path.as_str())
                        });
                        dir.is_some_and(|dir| sidebar::canonical(dir) == sidebar::canonical(path))
                    })
            } else {
                data["sessionId"].as_str() == Some(session)
                    || self.sessions.iter().any(|s| {
                        s.run.is_some()
                            && Some(s.id.as_str()) == data["sessionId"].as_str()
                            && s.project_id.as_ref() == Some(&scope.project_id)
                    })
            };
            if relevant {
                mounted.view.update(cx, |v, cx| v.refresh(cx));
            }
        }
    }

    fn mount_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<ReviewView>> {
        let scope = self.panel_scope(cx)?;
        let session = self.active.clone()?;
        let key = (session.clone(), scope.clone());
        let theme = Self::panel_theme(&self.p);
        if let Some(mounted) = self.review_host.views.get_mut(&key)
            && mounted.zh == self.zh
        {
            if mounted.palette != self.p {
                mounted.palette = self.p;
                mounted.view.update(cx, |v, cx| v.set_theme(theme, cx));
            }
            return Some(mounted.view.clone());
        }
        let client = self.store.read(cx).client()?;
        let lang = if self.zh {
            WbLanguage::Chinese
        } else {
            WbLanguage::English
        };
        let view = cx.new(|cx| ReviewView::new(client, scope, session, lang, theme, window, cx));
        let source = key.clone();
        let events = cx.subscribe_in(
            &view,
            window,
            move |shell, _, event: &ReviewEvent, window, cx| {
                if shell.active.as_ref() != Some(&source.0)
                    || shell.panel_scope(cx).as_ref() != Some(&source.1)
                {
                    return;
                }
                match event {
                    ReviewEvent::OpenDiff { path, scope } => shell.open_content(
                        content::Content::Diff {
                            path: path.clone(),
                            scope: scope.clone(),
                        },
                        window,
                        cx,
                    ),
                    ReviewEvent::Rerun { entry_id } => shell.rerun_review(entry_id, cx),
                    ReviewEvent::ShowHistory | ReviewEvent::Sync => {
                        if shell.panel_view(cx) != Some(WbView::SourceControl) {
                            shell.toggle_panel(WbView::SourceControl, window, cx);
                        }
                        if let Some(panel) = shell.workspace_workbench(cx) {
                            panel.update(cx, |v, cx| match event {
                                ReviewEvent::ShowHistory => v.open_review_history(cx),
                                _ => v.open_review_sync(cx),
                            });
                        }
                    }
                }
            },
        );
        self.review_host.views.insert(
            key,
            MountedReview {
                view: view.clone(),
                _events: events,
                zh: self.zh,
                palette: self.p,
            },
        );
        Some(view)
    }

    // ux-stub: W1 embeds the entity from mount_review in its sidebar view switch.
    pub(super) fn review_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let child = if self.panel_scope(cx).is_none() {
            self.folder_prompt(cx)
        } else if let Some(view) = self.mount_review(window, cx) {
            view.into_any_element()
        } else {
            div()
                .p(px(12.))
                .text_color(p.muted)
                .child(if self.zh {
                    "正在连接…"
                } else {
                    "Connecting…"
                })
                .into_any_element()
        };
        div()
            .w(px(244.))
            .h_full()
            .flex_none()
            .min_h_0()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .child(
                gpui_kit::base::Button::new("review-back-sessions")
                    .accessibility_id("review-back-sessions")
                    .h(px(36.))
                    .flex_none()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .active(move |s| s.bg(p.fill_selected))
                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                    .child(icon("chevron-left", 14., p.muted))
                    .child(if self.zh { "会话" } else { "Sessions" })
                    .on_click(cx.listener(|shell, _, w, cx| {
                        shell.show_sidebar_view(sidebar_views::SidebarView::Sessions, w, cx)
                    })),
            )
            .child(div().flex_1().min_h_0().child(child))
            .with_animation(
                "review-sidebar-open",
                Animation::new(std::time::Duration::from_millis(150)),
                |pane, progress| pane.relative().left(px(-16. * (1. - progress))),
            )
            .into_any_element()
    }
}

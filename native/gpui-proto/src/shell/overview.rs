use super::*;

impl Shell {
    pub(super) fn open_catalogue(&mut self, scope: WbScope, cx: &mut Context<Self>) {
        if self.projects.iter().any(|p| p.id == scope.project_id) {
            self.visible_room(None, cx);
            self.page = Page::Session;
            self.menu = None;
            self.more_menu = None;
            self.runs.scope_changed();
            self.catalogue_scope = Some(scope);
            cx.notify();
        }
    }

    pub(super) fn go_home(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Home, w, cx);
    }

    pub(super) fn go_back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Session || self.catalogue_scope.take().is_some() {
            if let Some(id) = self.active.clone() {
                self.open_session(id, w, cx);
            } else {
                self.go_home(w, cx);
            }
        } else if let Some(mut scope) = self.panel_scope(cx) {
            if scope.worktree_path.is_none() {
                scope.worktree_path = self.projects.iter().find(|p| p.id == scope.project_id).map(|p| p.path.clone());
            }
            self.open_catalogue(scope, cx);
        } else {
            self.show_page(Page::Terminals, w, cx);
        }
    }

    pub(super) fn render_catalogue_scope(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let home = self.page == Page::Home;
        let scope = self.catalogue_scope.as_ref();
        if !home && scope.is_none() {
            return None;
        }
        let project = scope.and_then(|s| self.projects.iter().find(|p| p.id == s.project_id));
        let root = scope.and_then(|s| s.worktree_path.as_deref());
        let title = match (project, scope, root) {
            (Some(_), Some(scope), Some(_)) => self.branch_name(scope),
            (Some(project), _, _) => project.name.clone(),
            _ if self.zh => "工作台".into(),
            _ => "Workbench".into(),
        };
        let p = self.p;
        let mut sessions: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| {
                !s.archived
                    && s.group.is_none()
                    && s.code_review.is_none()
                    && project.is_none_or(|p| {
                        s.project_id.as_ref() == Some(&p.id)
                            && root.is_none_or(|path| {
                                sidebar::canonical(path) == sidebar::canonical(s.worktree_path.as_deref().unwrap_or(&p.path))
                            })
                    })
            })
            .collect();
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        if home {
            sessions.truncate(6);
        }
        let row = |id: SharedString| {
            div()
                .id(id)
                .h(px(36.))
                .px(px(8.))
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
        };
        Some(
            div()
                .id("scope-overview")
                .size_full()
                .overflow_y_scroll()
                .flex()
                .justify_center()
                .bg(p.bg)
                .child(
                    div()
                        .w_full()
                        .max_w(px(760.))
                        .px(px(28.))
                        .pt(px(60.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).child(title))
                        .when_some(project, |el, pj| {
                            el.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.muted)
                                    .child(menus::display_path(root.unwrap_or(&pj.path))),
                            )
                        })
                        .when(home, |el| {
                            el.child(
                                row("home-new".into())
                                    .on_click(cx.listener(|s, _, w, cx| s.new_chat(w, cx)))
                                    .child(icon("plus", 16., p.muted))
                                    .child(if self.zh { "新建会话" } else { "New session" }),
                            )
                        })
                        .when(project.is_some() && root.is_none(), |el| {
                            let Some(pj) = project else { return el };
                            el.children(self.trees.get(&pj.id).into_iter().flatten().map(|tree| {
                                let dest = WbScope {
                                    project_id: pj.id.clone(),
                                    worktree_path: Some(tree.path.clone()),
                                };
                                row(format!("overview-tree-{}", tree.id).into())
                                    .on_click(cx.listener(move |s, _, _, cx| s.open_catalogue(dest.clone(), cx)))
                                    .child(icon("git-branch", 14., p.muted))
                                    .child(tree.branch.clone().unwrap_or_else(|| "detached HEAD".into()))
                            }))
                        })
                        .child(div().mt(px(12.)).text_size(px(12.)).text_color(p.muted).child(if home && self.zh {
                            "最近会话"
                        } else if home {
                            "Recent sessions"
                        } else if self.zh {
                            "会话"
                        } else {
                            "Sessions"
                        }))
                        .children(sessions.into_iter().map(|session| {
                            let id = session.id.clone();
                            row(format!("overview-session-{id}").into())
                                .on_click(cx.listener(move |s, _, w, cx| s.open_session(id.clone(), w, cx)))
                                .child(crate::tiles::tile(&session.provider, 16., &p))
                                .child(div().min_w_0().truncate().child(session.title.clone()))
                        }))
                        .when(home, |el| {
                            el.child(
                                row("home-inbox".into())
                                    .on_click(cx.listener(|s, _, w, cx| s.show_page(Page::Inbox, w, cx)))
                                    .child(icon("inbox", 16., p.muted))
                                    .child(if self.zh { "待处理" } else { "Inbox" })
                                    .child(self.inbox.to_string()),
                            )
                            .child(
                                row("home-all".into())
                                    .on_click(cx.listener(|s, _, w, cx| s.show_page(Page::Terminals, w, cx)))
                                    .child(icon("square-terminal", 16., p.muted))
                                    .child(if self.zh { "所有终端" } else { "All terminals" }),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

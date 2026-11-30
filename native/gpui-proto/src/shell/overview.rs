use super::*;

impl Shell {
    pub(super) fn open_catalogue(&mut self, scope: WbScope, cx: &mut Context<Self>) {
        if self.projects.iter().any(|p| p.id == scope.project_id) {
            self.draft_visit += 1; // ux-w3
            self.picker = None;
            self.visible_room(None, cx);
            self.page = Page::Session;
            self.menu = None;
            self.runs.scope_changed();
            self.catalogue_scope = Some(scope);
            cx.notify();
        }
    }

    pub(super) fn go_home(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Landing, w, cx);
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
        let scope = self.catalogue_scope.as_ref()?;
        let project = self.projects.iter().find(|p| p.id == scope.project_id)?;
        let root = scope.worktree_path.as_deref();
        let title = if root.is_some() { self.branch_name(scope) } else { project.name.clone() };
        let p = self.p;
        let mut sessions: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| {
                self.store.read(cx).current_terminal(s)
                    && s.group.is_none()
                    && s.project_id.as_ref() == Some(&project.id)
                    && root.is_none_or(|path| {
                        sidebar::canonical(path) == sidebar::canonical(s.worktree_path.as_deref().unwrap_or(&project.path))
                    })
            })
            .collect();
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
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
                        .child(div().text_size(px(12.)).text_color(p.muted).child(menus::display_path(root.unwrap_or(&project.path))))
                        .child(mac::button("overview-usage", if self.zh { "查看用量统计" } else { "View usage statistics" }, p.into(), mac::ButtonKind::Default)
                            .on_click(cx.listener({ let project_id = project.id.clone(); move |shell, _, window, cx| shell.show_usage_for_project(project_id.clone(), window, cx) })))
                        .when(root.is_none(), |el| {
                            el.children(self.trees.get(&project.id).into_iter().flatten().map(|tree| {
                                let dest = WbScope {
                                    project_id: project.id.clone(),
                                    worktree_path: Some(tree.path.clone()),
                                };
                                row(format!("overview-tree-{}", tree.id).into())
                                    .on_click(cx.listener(move |s, _, _, cx| s.open_catalogue(dest.clone(), cx)))
                                    .child(icon("git-branch", 14., p.muted))
                                    .child(tree.branch.clone().unwrap_or_else(|| "detached HEAD".into()))
                            }))
                        })
                        .child(div().mt(px(12.)).text_size(px(12.)).text_color(p.muted).child(if self.zh { "会话" } else { "Sessions" }))
                        .children(sessions.into_iter().map(|session| {
                            let id = session.id.clone();
                            row(format!("overview-session-{id}").into())
                                .on_click(cx.listener(move |s, _, w, cx| s.open_session(id.clone(), w, cx)))
                                .child(crate::tiles::tile(&session.provider, 16., &p))
                                .child(div().min_w_0().truncate().child(session.title.clone()))
                        }))
                )
                .into_any_element(),
        )
    }
}

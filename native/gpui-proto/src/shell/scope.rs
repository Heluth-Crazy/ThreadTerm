//! Resolve every workspace operation against the selected session or its explicit folder choice.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum BrowserScope {
    Folder(String, String),
    Unassigned(Option<String>),
}

fn branch_label(project: &ProjectRow, path: Option<&str>, trees: &[Worktree], zh: bool) -> String {
    if !project.git {
        return (if zh {
            "非 Git 目录"
        } else {
            "No Git repository"
        })
        .into();
    }
    let path = sidebar::canonical(path.unwrap_or(&project.path));
    match trees
        .iter()
        .find(|row| sidebar::canonical(&row.path) == path)
    {
        Some(row) => row.branch.clone().unwrap_or_else(|| "detached HEAD".into()),
        None => (if zh { "分支未知" } else { "Unknown branch" }).into(),
    }
}

fn resolve_scope(
    projects: &[ProjectRow],
    assigned: Option<WbScope>,
    choice: Option<&WbScope>,
) -> Option<WbScope> {
    let known = |scope: &WbScope| {
        projects
            .iter()
            .any(|project| project.id == scope.project_id)
    };
    assigned
        .filter(known)
        .or_else(|| choice.filter(|scope| known(scope)).cloned())
}

impl Shell {
    /// Clears only the header Git result belonging to a runtime Git event's
    /// actual folder. Runtime paths may be verbatim/case-varied on Windows, so
    /// compare canonical paths rather than raw JSON strings.
    pub(super) fn invalidate_header_git(
        &mut self,
        project_id: Option<&str>,
        path: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = project_id else { return };
        let stale = self.header_git.as_ref().is_some_and(|(scope, _, _)| {
            if scope.project_id != project_id {
                return false;
            }
            let Some(project) = self
                .projects
                .iter()
                .find(|project| project.id == scope.project_id)
            else {
                return false;
            };
            let scope_path = scope.worktree_path.as_deref().unwrap_or(&project.path);
            match path {
                Some(path) => sidebar::canonical(path) == sidebar::canonical(scope_path),
                None => scope.worktree_path.is_none(),
            }
        });
        if stale {
            self.header_git = None;
            cx.notify();
        }
    }

    pub(super) fn sync_header_git(&mut self, cx: &mut Context<Self>) {
        let scope = self.panel_scope(cx).filter(|s| {
            self.page == Page::Session
                && self.catalogue_scope.is_none()
                && self.projects.iter().any(|p| p.id == s.project_id && p.git)
        });
        if self.header_git.as_ref().map(|(scope, _, _)| scope) == scope.as_ref() {
            return;
        }
        self.header_git = None;
        let Some(scope) = scope.filter(|_| self.store.read(cx).client().is_some()) else {
            return;
        };
        self.header_git = Some((scope.clone(), None, Vec::new()));
        let req = self
            .store
            .read(cx)
            .request("git.status", serde_json::json!(scope));
        cx.spawn(async move |this, cx| {
            let result = req.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(result) => {
                        if let Some((target, branch, paths)) = &mut s.header_git
                            && target == &scope
                        {
                            let mut seen = std::collections::HashSet::new();
                            *paths = result["changes"].as_array().into_iter().flatten()
                                .filter_map(|change| change["path"].as_str())
                                .filter(|path| seen.insert(*path)).map(str::to_owned).collect();
                            *branch = result["branch"].as_str().map(str::to_owned);
                            cx.notify();
                        }
                    }
                    Err(_) => {
                        // Do not notify here: a failing status command must not
                        // create a render→request retry loop. A later Store
                        // update or matching Git runtime event will render again
                        // and retry this scope.
                        if s.header_git
                            .as_ref()
                            .is_some_and(|(target, _, _)| target == &scope)
                        {
                            s.header_git = None;
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn panel_scope(&self, cx: &App) -> Option<WbScope> {
        let id = self.active.as_ref()?;
        let actual = if id.starts_with("group:") {
            self.group_scope(cx)
        } else {
            self.sessions.iter().find(|s| &s.id == id).and_then(|s| {
                Some(WbScope {
                    project_id: s.project_id.clone()?,
                    worktree_path: s.worktree_path.clone(),
                })
            })
        };
        resolve_scope(&self.projects, actual, self.chosen_folders.get(id))
    }

    pub(super) fn branch_name(&self, scope: &WbScope) -> String {
        if let Some((current, Some(branch), _)) = &self.header_git
            && current == scope
        {
            return branch.clone();
        }
        let Some(project) = self.projects.iter().find(|p| p.id == scope.project_id) else {
            return String::new();
        };
        branch_label(
            project,
            scope.worktree_path.as_deref(),
            self.trees
                .get(&project.id)
                .map(Vec::as_slice)
                .unwrap_or_default(),
            self.zh,
        )
    }

    pub(super) fn browser_scope(&self, cx: &App) -> BrowserScope {
        let Some(scope) = self.panel_scope(cx) else {
            return BrowserScope::Unassigned(self.active.clone());
        };
        let root = scope
            .worktree_path
            .or_else(|| {
                self.projects
                    .iter()
                    .find(|p| p.id == scope.project_id)
                    .map(|p| p.path.clone())
            })
            .unwrap_or_default();
        BrowserScope::Folder(scope.project_id, sidebar::canonical(&root))
    }

    pub(super) fn sync_browser_scope(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.is_none() && !self.browser_open {
            return;
        }
        let next = self.browser_scope(cx);
        if self.browser_key.as_ref() == Some(&next) {
            return;
        }
        if let Some((old, subscription)) = self.browser.take() {
            old.update(cx, |browser, cx| browser.show(false, false, cx));
            if let Some(previous) = self.browser_key.take() {
                self.parked_browsers.insert(previous, (old, subscription));
            }
        }
        if let Some((browser, subscription)) = self.parked_browsers.remove(&next) {
            browser.update(cx, |b, cx| {
                b.set_theme(self.p, cx);
                b.set_language(self.zh, cx);
            });
            self.browser = Some((browser, subscription));
            self.browser_key = Some(next);
        } else if self.browser_open {
            self.ensure_browser(w, cx);
        }
    }

    pub(super) fn sync_panel_if_needed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let scope = self.panel_scope(cx);
        if let Some(view) = self
            .unscoped_panel
            .filter(|_| scope.is_some() && self.store.read(cx).client().is_some())
        {
            self.unscoped_panel = None;
            self.toggle_panel(view, w, cx);
        } else if self.wb().is_some_and(|p| {
            p.read(cx).open_view().is_some() && Some(p.read(cx).scope()) != scope.as_ref()
        }) {
            self.sync_panel(cx);
        }
    }

    pub(super) fn scoped_workbench(&self, panel: Entity<Workbench>, cx: &App) -> AnyElement {
        let scope = panel.read(cx).scope();
        let project = self.projects.iter().find(|p| p.id == scope.project_id);
        let project_name = project.map(|p| p.name.clone()).unwrap_or_default();
        let branch = self.branch_name(scope);
        let scope_label = if branch.is_empty() {
            project_name.clone()
        } else {
            format!("{project_name} · {branch}")
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("workbench-scope")
                    .accessibility_id("workbench-scope")
                    .role(Role::Region)
                    .aria_label(scope_label)
                    .flex_none()
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .border_b_1()
                    .border_color(self.p.border)
                    .bg(self.p.soft)
                    .text_size(px(11.))
                    .text_color(self.p.muted)
                    .child(div().min_w_0().truncate().child(project_name))
                    .child(icon("git-branch", 11., self.p.muted))
                    .child(div().min_w_0().truncate().child(branch)),
            )
            .child(div().flex_1().min_h_0().child(panel))
            .into_any_element()
    }

    pub(super) fn folder_prompt(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let choices = self.projects.iter().flat_map(|project| {
            let root = WbScope {
                project_id: project.id.clone(),
                worktree_path: None,
            };
            let mut rows = vec![(root, project.name.clone(), project.path.clone())];
            for tree in self
                .trees
                .get(&project.id)
                .into_iter()
                .flatten()
                .filter(|t| {
                    !t.missing && sidebar::canonical(&t.path) != sidebar::canonical(&project.path)
                })
            {
                rows.push((
                    WbScope {
                        project_id: project.id.clone(),
                        worktree_path: Some(tree.path.clone()),
                    },
                    format!(
                        "{} · {}",
                        project.name,
                        tree.branch.as_deref().unwrap_or("detached HEAD")
                    ),
                    tree.path.clone(),
                ));
            }
            rows
        });
        let button = |id: SharedString| {
            div()
                .id(id.clone())
                .accessibility_id(id)
                .role(Role::Button)
                .focusable().tab_stop(true) // ux-w1
                .active(move |b| b.bg(p.fill_selected)).focus_visible(move |b| b.border_2().border_color(p.primary))
                .flex()
                .items_center()
                .min_h(px(28.))
                .px(px(8.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
        };
        div()
            .id("panel-folder-prompt")
            .accessibility_id("panel-folder-prompt")
            .role(Role::Region)
            .size_full()
            .bg(p.bg)
            .flex()
            .flex_col()
            .p(px(12.))
            .gap(px(4.))
            .text_size(px(12.))
            .text_color(p.muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .child(if zh {
                        "此会话没有关联项目 · "
                    } else {
                        "This session has no project · "
                    })
                    .child(
                        button("panel-choose-folder".into())
                            .text_color(p.primary)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.choosing_folder = !s.choosing_folder;
                                cx.notify();
                            }))
                            .child(if zh {
                                "选择文件夹"
                            } else {
                                "Choose folder"
                            }),
                    ),
            )
            .when(self.choosing_folder, |el| {
                el.child(
                    div()
                        .id("folder-choices")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .children(choices.enumerate().map(|(i, (scope, name, path))| {
                            let session = self.active.clone();
                            let accessible = format!("{} · {}", name, menus::display_path(&path));
                            button(format!("folder-choice-{i}").into())
                                .w_full()
                                .gap(px(6.))
                                .aria_label(accessible)
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    if session.is_none() && s.active.is_none() { // ux-w1: no session to attach a folder to yet
                                        s.choosing_folder = false;
                                        let mut draft = s.active_draft_scope(cx);
                                        draft.project_id = Some(scope.project_id.clone());
                                        draft.worktree_path = scope.worktree_path.clone();
                                        s.open_new_draft(draft, w, cx);
                                    } else if let Some(id) = &session
                                        && s.active.as_ref() == Some(id)
                                    {
                                        s.chosen_folders.insert(id.clone(), scope.clone());
                                        // This can turn an unassigned session into a run
                                        // scope. Invalidate an A→B→A lookup before it can
                                        // paint or launch under the newly chosen folder.
                                        s.runs.scope_changed();
                                        s.choosing_folder = false;
                                        cx.notify();
                                    }
                                }))
                                .child(icon("folder", 14., p.muted))
                                .child(div().flex_none().child(name))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(p.faint)
                                        .child(menus::display_path(&path)),
                                )
                        }))
                        .when(!self.store.read(cx).is_peer(), |el| {
                            el.child(
                                button("panel-add-folder".into())
                                    .on_click(cx.listener(|s, _, w, cx| s.add_project(w, cx)))
                                    .child(if zh {
                                        "添加文件夹…"
                                    } else {
                                        "Add folder…"
                                    }),
                            )
                        }),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{ProjectRow, WbScope, Worktree, branch_label, resolve_scope};

    #[test]
    fn workbench_never_implicitly_chooses_the_first_catalogue_project() {
        let projects = vec![ProjectRow {
            id: "first".into(),
            name: "First".into(),
            path: "C:/one".into(),
            git: true,
            pinned: false,
        }];
        let assigned = WbScope {
            project_id: "removed".into(),
            worktree_path: None,
        };
        let choice = WbScope {
            project_id: "first".into(),
            worktree_path: Some("C:/chosen-worktree".into()),
        };
        assert_eq!(resolve_scope(&projects, None, None), None);
        assert_eq!(resolve_scope(&projects, Some(assigned.clone()), None), None);
        assert_eq!(
            resolve_scope(&projects, Some(assigned), Some(&choice)),
            Some(choice)
        );
    }

    #[test]
    fn branch_is_selected_by_worktree_identity() {
        let p = ProjectRow {
            id: "p".into(),
            name: "demo".into(),
            path: "C:/demo".into(),
            git: true,
            pinned: false,
        };
        let w = Worktree {
            id: "t".into(),
            path: r"\\?\C:\demo".into(),
            branch: Some("main".into()),
            is_main: true,
            missing: false,
        };
        assert_eq!(branch_label(&p, None, &[w.clone()], false), "main");
        assert_eq!(
            branch_label(&p, Some("C:/other"), &[w], false),
            "Unknown branch"
        );
    }
}

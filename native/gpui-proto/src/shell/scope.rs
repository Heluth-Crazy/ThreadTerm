//! Resolve every workspace operation against the selected session or its explicit folder choice.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum BrowserScope {
    /// Browser navigation belongs to a session as well as its project folder.
    /// Two sessions on the same worktree must never silently share a page.
    SessionFolder(String, String, String),
    Unassigned(Option<String>),
}

impl BrowserScope {
    pub(super) fn session_id(&self) -> Option<&str> {
        match self {
            Self::SessionFolder(id, _, _) => Some(id),
            Self::Unassigned(id) => id.as_deref(),
        }
    }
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

// git.status gives one porcelain record per destination, even for a rename or
// a file with changes in both the index and the working tree.
fn workspace_paths(status: &serde_json::Value) -> Vec<String> {
    let mut paths = std::collections::BTreeSet::new();
    for change in status["changes"].as_array().into_iter().flatten() {
        if let Some(path) = change["path"].as_str() {
            paths.insert(path.to_owned());
        }
    }
    paths.into_iter().collect()
}

/// Produces the single HEAD-to-worktree number the overview needs.  The
/// runtime's status endpoint deliberately has no totals, while combining its
/// staged and unstaged diffs would count a file twice.  Keep this local,
/// read-only fallback conservative: an unparseable, binary, symlinked,
/// submodule, or otherwise unusual entry makes the whole total unknown.
fn local_worktree_line_stats(root: &std::path::Path) -> Option<(u32, u32)> {
    fn git(root: &std::path::Path, args: &[&str]) -> Option<std::process::Output> {
        let mut command = std::process::Command::new("git");
        command.arg("-C").arg(root).args(args);
        // The command is strictly read-only, but a background refresh must
        // not flash a console window on Windows.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        command
            .output()
            .ok()
            .filter(|output| output.status.success())
    }
    fn add(total: &mut u32, count: usize) -> Option<()> {
        *total = total.checked_add(u32::try_from(count).ok()?)?;
        Some(())
    }
    fn untracked_line_count(path: &std::path::Path) -> Option<usize> {
        use std::io::Read as _;

        let mut file = std::io::BufReader::with_capacity(64 * 1024, std::fs::File::open(path).ok()?);
        let mut buffer = [0u8; 64 * 1024];
        let mut lines = 0usize;
        let mut saw_byte = false;
        let mut last = 0u8;
        loop {
            let read = file.read(&mut buffer).ok()?;
            if read == 0 {
                break;
            }
            let chunk = &buffer[..read];
            if chunk.contains(&0) {
                return None;
            }
            lines = lines.checked_add(chunk.iter().filter(|byte| **byte == b'\n').count())?;
            saw_byte = true;
            last = *chunk.last()?;
        }
        lines.checked_add(usize::from(saw_byte && last != b'\n'))
    }

    if !root.is_dir() {
        return None;
    }
    let head = if git(root, &["rev-parse", "--verify", "HEAD"]).is_some() {
        "HEAD"
    } else {
        // The canonical empty-tree object lets newly initialized repositories
        // retain an exact total without creating any repository state.
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    };
    let diff = git(
        root,
        &[
            "diff",
            "--numstat",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            head,
            "--",
        ],
    )?;
    let mut added = 0u32;
    let mut removed = 0u32;
    for line in std::str::from_utf8(&diff.stdout).ok()?.lines() {
        let mut fields = line.splitn(3, '\t');
        let (Some(additions), Some(deletions), Some(_path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            return None;
        };
        // Git represents binary deltas as '-'.
        add(&mut added, additions.parse::<usize>().ok()?)?;
        add(&mut removed, deletions.parse::<usize>().ok()?)?;
    }

    let untracked = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for relative in untracked.stdout.split(|byte| *byte == 0).filter(|path| !path.is_empty()) {
        let relative = std::str::from_utf8(relative).ok()?;
        let relative = std::path::Path::new(relative);
        if relative.is_absolute()
            || relative.components().any(|component| {
                matches!(component, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_))
            })
        {
            return None;
        }
        let path = root.join(relative);
        let metadata = std::fs::symlink_metadata(&path).ok()?;
        if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
            return None;
        }
        add(&mut added, untracked_line_count(&path)?)?;
    }
    Some((added, removed))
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
        let stale = self.header_git.as_ref().is_some_and(|header| {
            if header.scope.project_id != project_id {
                return false;
            }
            let Some(project) = self
                .projects
                .iter()
                .find(|project| project.id == header.scope.project_id)
            else {
                return false;
            };
            let scope_path = header
                .scope
                .worktree_path
                .as_deref()
                .unwrap_or(&project.path);
            match path {
                Some(path) => sidebar::canonical(path) == sidebar::canonical(scope_path),
                None => header.scope.worktree_path.is_none(),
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
        if self.header_git.as_ref().map(|header| &header.scope) == scope.as_ref() {
            return;
        }
        self.header_git = None;
        let Some(scope) = scope.filter(|_| self.store.read(cx).client().is_some()) else {
            return;
        };
        self.header_git = Some(HeaderGit {
            // `git.status` has no line totals. Do not synthesize a number by
            // adding staged and unstaged deltas: a path changed in both areas
            // would double count. The card omits the suffix until a scoped,
            // end-to-end comparison is available.
            line_stats: None,
            head: None,
            scope: scope.clone(),
            branch: None,
            paths: Vec::new(),
        });
        // A runtime event can invalidate and restart this exact scope while
        // its prior status/numstat task is still running.  Scope equality is
        // not enough to distinguish those replies.
        self.overview.git_refresh_token = self.overview.git_refresh_token.wrapping_add(1);
        let refresh_token = self.overview.git_refresh_token;
        let status = self
            .store
            .read(cx)
            .request("git.status", serde_json::json!(scope));
        let local_root = scope.worktree_path.clone().or_else(|| {
            self.projects
                .iter()
                .find(|project| project.id == scope.project_id)
                .map(|project| project.path.clone())
        });
        let local_stats_allowed = !self.store.read(cx).is_peer();
        cx.spawn(async move |this, cx| {
            let result = status.await;
            let line_stats = match &result {
                Ok(status) if local_stats_allowed && !workspace_paths(status).is_empty() => {
                    match local_root.clone() {
                        Some(root) => {
                            let stats = cx.background_spawn(async move {
                                local_worktree_line_stats(std::path::Path::new(&root))
                            });
                            stats.await
                        }
                        None => None,
                    }
                }
                Ok(status) if workspace_paths(status).is_empty() => Some((0, 0)),
                _ => None,
            };
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(status) => {
                        if let Some(header) = &mut s.header_git
                            && header.scope == scope
                            && s.overview.git_refresh_token == refresh_token
                        {
                            header.branch = status["branch"].as_str().map(str::to_owned);
                            header.head = status["selectedCommit"]["head"]["oid"]
                                .as_str()
                                .map(str::to_owned);
                            header.paths = workspace_paths(&status);
                            header.line_stats = line_stats;
                            cx.notify();
                        }
                    }
                    _ => {
                        // Do not notify here: a failing status command must not
                        // create a render→request retry loop. A later Store
                        // update or matching Git runtime event will render again
                        // and retry this scope.
                        if s.header_git
                            .as_ref()
                            .is_some_and(|header| {
                                header.scope == scope
                                    && s.overview.git_refresh_token == refresh_token
                            })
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
        if let Some(header) = &self.header_git
            && header.scope == *scope
            && let Some(branch) = &header.branch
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

    /// Copy shown below the embedded preview. It is computed at render time so
    /// a browser restored for another session cannot retain its former owner.
    pub(super) fn browser_source_line(&self, cx: &App) -> String {
        let session = self
            .active
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|session| &session.id == id));
        let session_title = session
            .map(|session| session.title.as_str())
            .unwrap_or(if self.zh { "此会话" } else { "this session" });
        let Some(scope) = self.panel_scope(cx) else {
            return if self.zh {
                format!("反馈发给「{session_title}」")
            } else {
                format!("Feedback goes to {session_title}")
            };
        };
        let project = self
            .projects
            .iter()
            .find(|project| project.id == scope.project_id)
            .map(|project| project.name.as_str())
            .unwrap_or_default();
        let branch = self.branch_name(&scope);
        if self.zh {
            format!("来自 {project} / {branch} · 反馈发给「{session_title}」")
        } else {
            format!("From {project} / {branch} · Feedback goes to {session_title}")
        }
    }

    pub(super) fn browser_scope(&self, cx: &App) -> BrowserScope {
        let session_id = self.active.clone();
        let Some(scope) = self.panel_scope(cx) else {
            return BrowserScope::Unassigned(session_id);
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
        BrowserScope::SessionFolder(
            session_id.unwrap_or_else(|| "catalogue".into()),
            scope.project_id,
            sidebar::canonical(&root),
        )
    }

    pub(super) fn sync_browser_scope(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.is_none() && !self.browser_open {
            return;
        }
        let next = (self.browser_scope(cx), self.selected_browser_service()); // ux2-a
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
            let source = self.browser_source_line(cx);
            browser.update(cx, |b, cx| {
                b.set_theme(self.p, cx);
                b.set_language(self.zh, cx);
                b.set_source(source, cx);
            });
            self.browser = Some((browser, subscription));
            self.browser_key = Some(next);
        } else if self.browser_open {
            self.ensure_browser(w, cx);
        }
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

#[cfg(test)]
mod workspace_count_tests {
    use super::workspace_paths;
    #[test]
    fn counts_unique_destinations_across_index_and_working_tree() {
        let status = serde_json::json!({"changes":[
            {"path":"a", "index":"M", "worktree":"M"},
            {"path":"new", "originalPath":"old", "index":"R"},
            {"path":"fresh", "worktree":"?"}, {"path":"conflict", "index":"U", "worktree":"U"},
            {"path":"a", "index":"M"}
        ]});
        assert_eq!(workspace_paths(&status), ["a", "conflict", "fresh", "new"]);
    }
}

#[cfg(test)]
mod local_worktree_line_stats_tests {
    use super::local_worktree_line_stats;
    use std::process::Command;

    fn git(root: &std::path::Path, args: &[&str]) {
        let output = Command::new("git").arg("-C").arg(root).args(args).output().unwrap();
        assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }

    #[test]
    fn counts_head_to_worktree_once_and_preserves_renames() {
        let checkout = tempfile::tempdir().unwrap();
        let root = checkout.path();
        git(root, &["init"]);
        git(root, &["config", "user.email", "overview@example.test"]);
        git(root, &["config", "user.name", "Overview test"]);
        std::fs::write(root.join("tracked.txt"), "one\ntwo\n").unwrap();
        git(root, &["add", "tracked.txt"]);
        git(root, &["commit", "-m", "initial"]);

        assert_eq!(local_worktree_line_stats(root), Some((0, 0)));
        std::fs::write(root.join("tracked.txt"), "one\nthree\nfour\n").unwrap();
        assert_eq!(local_worktree_line_stats(root), Some((2, 1)));

        // An index update followed by a worktree edit must still compare only
        // HEAD to the final worktree rather than summing two overlapping diffs.
        git(root, &["add", "tracked.txt"]);
        std::fs::write(root.join("tracked.txt"), "one\nthree\nfive\n").unwrap();
        assert_eq!(local_worktree_line_stats(root), Some((2, 1)));

        std::fs::write(root.join("untracked.txt"), "alpha\nbeta").unwrap();
        assert_eq!(local_worktree_line_stats(root), Some((4, 1)));

        git(root, &["reset", "--hard"]);
        std::fs::remove_file(root.join("untracked.txt")).unwrap();
        std::fs::rename(root.join("tracked.txt"), root.join("renamed.txt")).unwrap();
        git(root, &["add", "-A"]);
        assert_eq!(local_worktree_line_stats(root), Some((0, 0)));
    }
}

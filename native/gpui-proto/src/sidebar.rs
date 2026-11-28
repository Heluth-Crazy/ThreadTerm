//! The project tree's rows, following the renderer's `ProjectCatalog.tsx`, `catalogTidy.ts`, `sessionActivity.ts` and
//! `sessionSettle.ts`: project → branch (Git worktree) → session → delegate. Branches nobody works on fold into
//! "其他 N 个分支"; past the five newest quiet sessions a branch folds the rest into "更早的 N 个会话"; settled
//! (archived) sessions leave the tree for the 已收尾 shelf. Sessions sort waiting-for-approval first, then newest first.
//!
//! Fold membership is projected here, while the shell persists the native installation's open/closed choices like
//! the desktop `useCatalogFolds` hook. Recent and the settled shelf are rendered and restored by the shell around
//! this projection; fixtures remain isolated from those saved preferences.

use std::collections::{HashMap, HashSet};

use threadterm_client::protocol::{Session, Worktree};

#[derive(Clone, Debug)]
pub struct ProjectRow {
    pub id: String,
    pub name: String,
    pub path: String,
    pub git: bool,
    pub pinned: bool,
}

/// `sessionActivity.ts::isTerminalAttentionSession`: the row reads as ended (muted).
pub fn ended(session: &Session) -> bool {
    session.read_only || matches!(session.status.as_str(), "exited" | "interrupted" | "error")
}

/// `sessionActivity.ts::sessionActivity`.
pub fn activity_state(session: &Session) -> &str {
    if ended(session) {
        return "unknown";
    }
    if let Some(activity) = &session.activity {
        return activity.state.as_str();
    }
    if session.mode != "chat" {
        return "unknown";
    }
    match session.status.as_str() {
        "waiting" => "awaiting_approval",
        "running" => "running",
        "idle" => "idle",
        _ => "unknown",
    }
}

/// `ProjectCatalog.tsx::attentionStateClass`: `needs`, `running`, `failed`, `stalled` or `ended`.
pub fn attention(session: &Session) -> &'static str {
    if session.read_only {
        return "ended";
    }
    match session.status.as_str() {
        "error" => return "failed",
        "interrupted" => return "stalled",
        "exited" => return "ended",
        _ => {}
    }
    match activity_state(session) {
        "awaiting_approval" | "awaiting_input" => "needs",
        "running" | "awaiting_parent" => "running",
        _ => "ended",
    }
}

fn needs_you(session: &Session) -> bool {
    activity_state(session) == "awaiting_approval"
}

/// `catalogTidy.ts::isTidyLive`.
fn live(session: &Session) -> bool {
    matches!(
        activity_state(session),
        "awaiting_approval" | "awaiting_input" | "running" | "awaiting_parent"
    )
}

/// `orderBranchSessions`: waiting for approval first, then newest first.
pub fn order_sessions(sessions: &mut [&Session]) {
    sessions.sort_by(|a, b| {
        needs_you(b)
            .cmp(&needs_you(a))
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Paths compare the way `sameCanonicalScope` does on Windows: slashes, case and a verbatim `\\?\` prefix do not
/// matter (Git reports some worktrees with it and some without).
pub(crate) fn canonical(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    path.trim_end_matches('/').to_lowercase()
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::{ProjectRow, Row, Tree, canonical};
    use threadterm_client::protocol::{Session, SessionActivity};

    fn session(id: &str, mode: &str, parent: Option<(&str, &str)>) -> Session {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "projectId": "p",
            "worktreePath": "D:/p",
            "title": id,
            "provider": "codex",
            "mode": mode,
            "status": "idle",
            "exitCode": null,
            "createdAt": "2026-01-01T00:00:00Z",
            "updatedAt": "2026-01-01T00:00:00Z",
            "nativeId": null,
            "intent": null,
            "sortOrder": null,
            "activity": null,
            "delegation": parent.map(|(parent_session_id, state)| serde_json::json!({
                "parentSessionId": parent_session_id,
                "state": state,
                "branch": null,
                "authority": null,
                "outcome": null,
                "lastActivityAt": null
            })),
            "group": null,
            "run": null,
            "codeReview": null,
            "terminalAgent": null
        }))
        .expect("test session is valid")
    }

    fn tree<'a>(sessions: &'a [Session], open_folds: &'a HashSet<String>) -> Tree<'a> {
        // Keep this fixture deliberately tiny: it verifies the catalogue's
        // projection rather than the runtime transport.
        let projects = Box::leak(Box::new(vec![ProjectRow {
            id: "p".into(),
            name: "Project".into(),
            path: "D:/p".into(),
            git: false,
            pinned: false,
        }]));
        let groups = Box::leak(Box::new(Vec::new()));
        let trees = Box::leak(Box::new(HashMap::new()));
        let visibility = Box::leak(Box::new(HashMap::new()));
        let closed_projects = Box::leak(Box::new(HashSet::new()));
        let closed_branches = Box::leak(Box::new(HashSet::new()));
        Tree {
            groups,
            projects,
            sessions,
            trees,
            visibility,
            closed_projects,
            closed_branches,
            open_folds,
            active: None,
            zh: false,
        }
    }

    #[test]
    fn verbatim_and_plain_paths_are_one_worktree() {
        assert_eq!(
            canonical(r"\\?\D:\tt-browser-markup"),
            canonical("D:/tt-browser-markup/")
        );
        assert_ne!(canonical("D:/a"), canonical("D:/b"));
    }

    #[test]
    fn finished_delegates_fold_under_their_parent_then_expand() {
        let sessions = vec![
            session("parent", "chat", None),
            session("finished", "chat", Some(("parent", "completed"))),
        ];
        let closed = HashSet::new();
        let compact = tree(&sessions, &closed).rows();
        assert!(matches!(compact[1], Row::Session { session, depth: 0 } if session.id == "parent"));
        assert!(matches!(
            compact[2],
            Row::DelegateFold {
                count: 1,
                open: false,
                ..
            }
        ));

        let open = HashSet::from(["delegate:parent".to_owned()]);
        let expanded = tree(&sessions, &open).rows();
        assert!(
            matches!(expanded[2], Row::Session { session, depth: 1 } if session.id == "finished")
        );
        assert!(matches!(
            expanded[3],
            Row::DelegateFold {
                count: 1,
                open: true,
                ..
            }
        ));
    }

    #[test]
    fn finished_delegate_awaiting_input_stays_visible() {
        let mut child = session("child", "chat", Some(("parent", "completed")));
        child.activity = Some(SessionActivity {
            state: "awaiting_input".into(),
            revision: 1,
            turn_id: None,
        });
        let sessions = vec![session("parent", "chat", None), child];
        let folds = HashSet::new();

        let rows = tree(&sessions, &folds).rows();

        assert!(matches!(rows[1], Row::Session { session, depth: 0 } if session.id == "parent"));
        assert!(matches!(rows[2], Row::Session { session, depth: 1 } if session.id == "child"));
        assert!(
            !rows
                .iter()
                .any(|row| matches!(row, Row::DelegateFold { .. }))
        );
    }

    #[test]
    fn terminal_badge_excludes_archived_and_hidden_sessions() {
        let mut archived = session("archived", "terminal", None);
        archived.archived = true;
        let sessions = vec![session("visible", "terminal", None), archived];
        let mut visibility = HashMap::new();
        visibility.insert(
            ("session".to_owned(), "hidden".to_owned()),
            "archived".to_owned(),
        );
        let folds = HashSet::new();
        let mut value = tree(&sessions, &folds);
        value.visibility = Box::leak(Box::new(visibility));
        assert_eq!(value.terminal_count(), 1);
    }

    #[test]
    fn quiet_sessions_keep_three_then_fold_the_remainder() {
        let sessions = vec![
            session("one", "chat", None),
            session("two", "chat", None),
            session("three", "chat", None),
            session("four", "chat", None),
            session("five", "chat", None),
        ];
        let folds = HashSet::new();
        let rows = tree(&sessions, &folds).rows();
        let visible = rows
            .iter()
            .filter(|row| matches!(row, Row::Session { depth: 0, .. }))
            .count();
        assert_eq!(visible, 3);
        assert!(matches!(
            rows.last(),
            Some(Row::OlderSessions {
                count: 2,
                open: false,
                ..
            })
        ));
    }
}

pub enum Row<'a> {
    Group(&'a threadterm_client::protocol::group::GroupSummary),
    Project {
        id: String,
        name: String,
        open: bool,
        count: usize,
    },
    Branch {
        project_id: String,
        path: String,
        missing: bool,
        empty: bool,
        key: String,
        name: String,
        attention: &'static str,
    },
    OtherBranches {
        project_id: String,
        count: usize,
        open: bool,
    },
    OlderSessions {
        key: String,
        count: usize,
        open: bool,
    },
    DelegateFold {
        key: String,
        count: usize,
        open: bool,
    },
    Session {
        session: &'a Session,
        depth: usize,
    },
}

pub struct Tree<'a> {
    pub groups: &'a [threadterm_client::protocol::group::GroupSummary],
    pub projects: &'a [ProjectRow],
    pub sessions: &'a [Session],
    pub trees: &'a HashMap<String, Vec<Worktree>>,
    /// `(kind, id)` → `archived` or `removed`, for catalog entries that are not active.
    pub visibility: &'a HashMap<(String, String), String>,
    pub closed_projects: &'a HashSet<String>,
    pub closed_branches: &'a HashSet<String>,
    /// Open "other branches" and "older sessions" folds, by project id or branch key.
    pub open_folds: &'a HashSet<String>,
    pub active: Option<&'a str>,
    pub zh: bool,
}

impl<'a> Tree<'a> {
    fn visibility(&self, kind: &str, id: &str) -> &str {
        self.visibility
            .get(&(kind.to_owned(), id.to_owned()))
            .map_or("active", String::as_str)
    }

    /// The 所有终端 badge (`App.tsx`): every session the snapshot lists as not archived, settled ones excluded.
    pub fn terminal_count(&self) -> usize {
        self.sessions
            .iter()
            .filter(|s| !s.archived && self.visibility("session", &s.id) == "active")
            .count()
    }

    pub fn rows(&self) -> Vec<Row<'a>> {
        let ids: HashSet<&str> = self.sessions.iter().map(|s| s.id.as_str()).collect();
        let visible: Vec<&'a Session> = self
            .sessions
            .iter()
            .filter(|s| {
                !s.archived
                    && s.code_review.is_none()
                    && self.visibility("session", &s.id) == "active"
            })
            .collect();
        let mut children: HashMap<&str, Vec<&'a Session>> = HashMap::new();
        for session in &visible {
            if let Some(parent) = session
                .delegation
                .as_ref()
                .map(|d| d.parent_session_id.as_str())
                && ids.contains(parent)
            {
                children.entry(parent).or_default().push(session);
            }
        }
        let is_top = |s: &&Session| {
            s.delegation
                .as_ref()
                .is_none_or(|d| !ids.contains(d.parent_session_id.as_str()))
        };
        // `activeDelegateParents`: a parent whose delegate still works stays shown.
        let mut working_parents: HashSet<&str> = visible
            .iter()
            .filter_map(|s| s.delegation.as_ref())
            .filter(|d| {
                matches!(
                    d.state.as_str(),
                    "starting"
                        | "running"
                        | "awaiting_parent"
                        | "awaiting_user"
                        | "cancelling"
                        | "cancel_failed"
                )
            })
            .map(|d| d.parent_session_id.as_str())
            .collect();
        let mut selected = self.active;
        let mut ancestors = HashSet::new();
        while let Some(parent) = selected
            .and_then(|id| visible.iter().find(|s| s.id == id))
            .and_then(|s| s.delegation.as_ref())
            .map(|d| d.parent_session_id.as_str())
        {
            if !ancestors.insert(parent) {
                break;
            }
            working_parents.insert(parent);
            selected = Some(parent);
        }
        let pinned = |s: &Session| {
            live(s)
                || Some(s.id.as_str()) == self.active
                || s.followed
                || working_parents.contains(s.id.as_str())
        };

        let mut rows = Vec::new();
        // `splitBranchSessions`: retain the three newest quiet top-level rows.
        // Live/followed/current rows and parents with live delegates stay pinned
        // and do not consume that three-row allowance.
        let push_sessions = |rows: &mut Vec<Row<'a>>, key: String, sessions: Vec<&'a Session>| {
            let mut sessions: Vec<&'a Session> = sessions.into_iter().filter(is_top).collect();
            order_sessions(&mut sessions);
            let open = self.open_folds.contains(&key);
            let mut others = 0;
            let mut older = 0;
            for session in sessions {
                let shown = pinned(session) || others < 3;
                if !pinned(session) && others < 3 {
                    others += 1;
                }
                if !shown {
                    older += 1;
                    if !open {
                        continue;
                    }
                }
                rows.push(Row::Session { session, depth: 0 });
                if let Some(kids) = children.get(session.id.as_str()) {
                    let mut kids = kids.clone();
                    order_sessions(&mut kids);
                    let key = format!("delegate:{}", session.id);
                    let open = self.open_folds.contains(&key);
                    let (finished, active): (Vec<_>, Vec<_>) =
                        kids.into_iter().partition(|child| {
                            child.id.as_str() != self.active.unwrap_or_default()
                                && !matches!(
                                    activity_state(child),
                                    "awaiting_approval" | "awaiting_input"
                                )
                                && child.delegation.as_ref().is_some_and(|delegate| {
                                    matches!(
                                        delegate.state.as_str(),
                                        "completed" | "failed" | "cancelled" | "interrupted"
                                    )
                                })
                        });
                    rows.extend(
                        active
                            .into_iter()
                            .map(|session| Row::Session { session, depth: 1 }),
                    );
                    if !finished.is_empty() {
                        let count = finished.len();
                        if open {
                            rows.extend(
                                finished
                                    .into_iter()
                                    .map(|session| Row::Session { session, depth: 1 }),
                            );
                        }
                        rows.push(Row::DelegateFold { key, count, open });
                    }
                }
            }
            if older > 0 {
                rows.push(Row::OlderSessions {
                    key,
                    count: older,
                    open,
                });
            }
        };

        for project in self
            .projects
            .iter()
            .filter(|p| self.visibility("project", &p.id) == "active")
        {
            let project_sessions: Vec<&'a Session> = visible
                .iter()
                .copied()
                .filter(|s| s.project_id.as_deref() == Some(project.id.as_str()))
                .collect();
            let groups = crate::group::model::ordered_groups(self.groups, &project.id);
            let member_ids: HashSet<_> = groups
                .iter()
                .flat_map(|g| g.members.iter().map(|m| m.session_id.as_str()))
                .collect();
            let scope_rows = |rows: &mut Vec<Row<'a>>,
                              key: String,
                              sessions: Vec<&'a Session>,
                              path: Option<&str>| {
                let path = path.map(canonical);
                for g in groups.iter().filter(|g| {
                    path.as_ref().is_none_or(|p| {
                        *p == canonical(g.worktree_path.as_deref().unwrap_or(&project.path))
                    })
                }) {
                    rows.push(Row::Group(g));
                    for m in &g.members {
                        if let Some(session) = visible.iter().find(|s| s.id == m.session_id) {
                            rows.push(Row::Session { session, depth: 1 });
                        }
                    }
                }
                push_sessions(
                    rows,
                    key,
                    sessions
                        .into_iter()
                        .filter(|s| !member_ids.contains(s.id.as_str()))
                        .collect(),
                );
            };
            let open = !self.closed_projects.contains(&project.id);
            rows.push(Row::Project {
                id: project.id.clone(),
                name: project.name.clone(),
                open,
                count: project_sessions.len(),
            });
            if !open {
                continue;
            }
            // `uniqueWorktrees`: one row per path, preferring an entry that still exists.
            let mut trees: Vec<&Worktree> = Vec::new();
            for tree in self
                .trees
                .get(&project.id)
                .into_iter()
                .flatten()
                .filter(|t| self.visibility("worktree", &t.id) == "active")
            {
                match trees
                    .iter()
                    .position(|kept| canonical(&kept.path) == canonical(&tree.path))
                {
                    Some(at) if trees[at].missing && !tree.missing => trees[at] = tree,
                    Some(_) => {}
                    None => trees.push(tree),
                }
            }
            if !project.git || trees.is_empty() {
                scope_rows(
                    &mut rows,
                    format!("older:{}", project.id),
                    project_sessions,
                    None,
                );
                continue;
            }
            let sessions_of = |tree: &Worktree| -> Vec<&'a Session> {
                let path = canonical(&tree.path);
                project_sessions
                    .iter()
                    .copied()
                    .filter(|s| {
                        canonical(s.worktree_path.as_deref().unwrap_or(&project.path)) == path
                    })
                    .collect()
            };
            // `orderBranches`: main first, then the branch with the newest session, then the name.
            let mut ordered: Vec<(&Worktree, Vec<&'a Session>)> =
                trees.into_iter().map(|t| (t, sessions_of(t))).collect();
            let newest = |sessions: &[&Session]| {
                sessions
                    .iter()
                    .map(|s| s.created_at.clone())
                    .max()
                    .unwrap_or_default()
            };
            ordered.sort_by(|(a, sa), (b, sb)| {
                b.is_main
                    .cmp(&a.is_main)
                    .then_with(|| newest(sb).cmp(&newest(sa)))
                    .then_with(|| label(a, self.zh).cmp(&label(b, self.zh)))
            });
            // `foldableBranches`: a branch with no session, or a deleted one nobody works in, goes under "other".
            let (listed, other): (Vec<_>, Vec<_>) =
                ordered.into_iter().partition(|(tree, sessions)| {
                    let current = self
                        .active
                        .is_some_and(|id| sessions.iter().any(|s| s.id == id));
                    let working = sessions.iter().any(|s| live(s));
                    current || working || !(sessions.is_empty() || tree.missing)
                });
            let branch = |rows: &mut Vec<Row<'a>>, tree: &Worktree, sessions: Vec<&'a Session>| {
                let key = canonical(&tree.path);
                let rank = |state: &str| match state {
                    "needs" => 4,
                    "failed" => 3,
                    "running" => 2,
                    _ => 0,
                };
                let attention = sessions
                    .iter()
                    .map(|s| attention(s))
                    .max_by_key(|state| rank(state))
                    .unwrap_or("ended");
                rows.push(Row::Branch {
                    project_id: project.id.clone(),
                    path: tree.path.clone(),
                    missing: tree.missing,
                    empty: sessions.is_empty(),
                    key: key.clone(),
                    name: label(tree, self.zh),
                    attention,
                });
                if !self.closed_branches.contains(&key) {
                    scope_rows(rows, format!("older:{key}"), sessions, Some(&tree.path));
                }
            };
            for (tree, sessions) in listed {
                branch(&mut rows, tree, sessions);
            }
            if !other.is_empty() {
                let key = format!("other:{}", project.id);
                let open = self.open_folds.contains(&key);
                rows.push(Row::OtherBranches {
                    project_id: key,
                    count: other.len(),
                    open,
                });
                if open {
                    for (tree, sessions) in other {
                        branch(&mut rows, tree, sessions);
                    }
                }
            }
        }
        rows
    }
}

fn label(tree: &Worktree, zh: bool) -> String {
    match &tree.branch {
        Some(branch) => branch.clone(),
        None => tree
            .path
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if zh {
                    "本地目录".into()
                } else {
                    "Local directory".into()
                }
            }),
    }
}

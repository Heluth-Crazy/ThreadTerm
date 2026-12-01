//! The project tree's rows, following the renderer's `ProjectCatalog.tsx`, `catalogTidy.ts`, `sessionActivity.ts` and
//! `sessionSettle.ts`: project → branch (Git worktree) → session → delegate. Branches nobody works on fold into
//! "其他 N 个分支"; past the three newest quiet sessions a branch folds the rest into "更早的 N 个会话"; settled
//! (archived) sessions leave the tree for the 已归档 shelf. Sessions sort waiting-for-approval first, then newest first.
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

/// QA, debug builds only: `THREADTERM_GPUI_QA_RUNNING=<id>[,<id>…]` shows those sessions as running, so captures can
/// show the running ring without a live agent turn (the runtime marks a stopped turn interrupted at start).
#[cfg(debug_assertions)]
pub fn qa_running(id: &str) -> bool {
    static IDS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    IDS.get_or_init(|| {
        std::env::var("THREADTERM_GPUI_QA_RUNNING")
            .map(|ids| ids.split(',').map(|id| id.trim().to_owned()).collect())
            .unwrap_or_default()
    })
    .iter()
    .any(|qa| qa == id)
}

#[cfg(not(debug_assertions))]
pub fn qa_running(_: &str) -> bool {
    false
}

/// The agent is executing a turn now: the running ring's condition. Waiting on a delegate (`awaiting_parent`) counts
/// as running for the attention dot, not here.
pub fn executing(session: &Session) -> bool {
    activity_state(session) == "running"
}

/// `sessionActivity.ts::sessionActivity`.
pub fn activity_state(session: &Session) -> &str {
    if qa_running(&session.id) {
        return "running";
    }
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
    matches!(
        activity_state(session),
        "awaiting_approval" | "awaiting_input"
    ) || matches!(session.status.as_str(), "error" | "interrupted")
        || session
            .delegation
            .as_ref()
            .is_some_and(|delegation| delegation.state == "completed")
}

/// `catalogTidy.ts::isTidyLive`.
fn live(session: &Session) -> bool {
    matches!(
        activity_state(session),
        "awaiting_approval" | "awaiting_input" | "running" | "awaiting_parent"
    )
}

/// Opening a chat connects its provider. Connectivity updates change status and
/// updatedAt independently of conversation activity. Keep the prior ordering
/// inputs until an actual turn or an explicit catalogue change supersedes them.
#[derive(Default)]
pub(crate) struct ActivationRanks(HashMap<String, ActivationRank>);

struct ActivationRank {
    opened_at: chrono::DateTime<chrono::Utc>,
    updated_at: String,
    attention: bool,
    live: bool,
    delegate_state: Option<String>,
    activity_revision: Option<i64>,
    organization_revision: i64,
    title: String,
}

impl ActivationRanks {
    pub(crate) fn preserve(&mut self, session: &Session) {
        self.0
            .entry(session.id.clone())
            .or_insert_with(|| ActivationRank {
                opened_at: chrono::Utc::now(),
                updated_at: session.updated_at.clone(),
                attention: needs_you(session),
                live: live(session),
                delegate_state: session.delegation.as_ref().map(|d| d.state.clone()),
                activity_revision: session.activity.as_ref().map(|activity| activity.revision),
                organization_revision: session.organization_revision,
                title: session.title.clone(),
            });
    }

    pub(crate) fn refresh(&mut self, sessions: &[Session]) {
        if self.0.is_empty() {
            return;
        }
        let current: HashMap<_, _> = sessions.iter().map(|s| (s.id.as_str(), s)).collect();
        self.0.retain(|id, rank| {
            current.get(id.as_str()).is_some_and(|s| {
                (rank.live || !live(s))
                    && rank.activity_revision == s.activity.as_ref().map(|a| a.revision)
                    && rank.organization_revision == s.organization_revision
                    && rank.title == s.title
                    && rank.delegate_state.as_deref()
                        == s.delegation.as_ref().map(|d| d.state.as_str())
                    && !s.archived
            })
        });
    }

    pub(crate) fn observe_item(&mut self, id: &str, created_at: &str) {
        // Connecting expires stale approvals and may import history. Both emit
        // chat.item with the original creation time, even without a new turn.
        if let Some(rank) = self.0.get(id)
            && chrono::DateTime::parse_from_rfc3339(created_at)
                .is_ok_and(|created| created >= rank.opened_at)
        {
            self.0.remove(id);
        }
    }

    pub(crate) fn updated_at<'a>(&'a self, session: &'a Session) -> &'a str {
        self.0
            .get(&session.id)
            .map_or(&session.updated_at, |rank| &rank.updated_at)
    }

    pub(crate) fn needs_attention(&self, session: &Session) -> bool {
        self.0
            .get(&session.id)
            .map_or_else(|| needs_you(session), |rank| rank.attention)
    }

    pub(crate) fn live(&self, session: &Session) -> bool {
        self.0
            .get(&session.id)
            .map_or_else(|| live(session), |rank| rank.live)
    }
}

fn pending_with_descendants(
    session: &Session,
    pending: &HashMap<String, usize>,
    children: &HashMap<&str, Vec<&Session>>,
) -> usize {
    pending
        .get(&session.id)
        .copied()
        .unwrap_or_else(|| usize::from(needs_you(session)))
        + children
            .get(session.id.as_str())
            .into_iter()
            .flatten()
            .map(|child| pending_with_descendants(child, pending, children))
            .sum::<usize>()
}

/// `orderBranchSessions`: waiting for approval first, then newest first.
pub fn order_sessions(sessions: &mut [&Session]) {
    order_by_attention(sessions, needs_you);
}

fn order_by_attention(sessions: &mut [&Session], priority: impl Fn(&Session) -> bool) {
    sessions.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| priority(b).cmp(&priority(a)))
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

    use super::{ActivationRanks, ProjectRecent, ProjectRow, Row, Tree, canonical};
    use threadterm_client::protocol::{Session, SessionActivity, Worktree};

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
            pending_requests: Box::leak(Box::new(HashMap::new())),
            activation_ranks: Box::leak(Box::new(Default::default())),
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
        let sessions = vec![
            session("visible", "terminal", None),
            session("hidden", "chat", None),
            archived,
        ];
        let mut store = crate::store::Store::fixture(Vec::new(), sessions);
        store
            .visibility
            .insert(("session".into(), "hidden".into()), "removed".into());
        assert_eq!(
            store
                .sessions
                .iter()
                .filter(|s| store.current_terminal(s))
                .count(),
            1
        );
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

    #[test]
    fn switching_quiet_sessions_does_not_change_tree_rows_or_fold_count() {
        let sessions = vec![
            session("one", "chat", None),
            session("two", "chat", None),
            session("three", "chat", None),
            session("four", "chat", None),
            session("five", "chat", None),
        ];
        let folds = HashSet::new();
        let row_keys = |rows: Vec<Row<'_>>| {
            rows.into_iter()
                .map(|row| match row {
                    Row::Project { id, .. } => format!("project:{id}"),
                    Row::OlderSessions { key, count, .. } => format!("older:{key}:{count}"),
                    Row::Session { session, depth } => format!("session:{depth}:{}", session.id),
                    Row::Group(_)
                    | Row::Branch { .. }
                    | Row::OtherBranches { .. }
                    | Row::DelegateFold { .. } => {
                        unreachable!("flat fixture only emits project and session rows")
                    }
                })
                .collect::<Vec<_>>()
        };

        let mut first = tree(&sessions, &folds);
        first.active = Some("two");
        let mut second = tree(&sessions, &folds);
        second.active = Some("five");

        assert_eq!(row_keys(first.rows()), row_keys(second.rows()));
    }

    #[test]
    fn reconnect_replaying_an_old_approval_keeps_rank_until_new_activity() {
        let mut chat = session("replay", "chat", None);
        chat.status = "waiting".into();
        let mut ranks = ActivationRanks::default();
        ranks.preserve(&chat);
        chat.status = "starting".into();
        ranks.refresh(std::slice::from_ref(&chat));
        ranks.observe_item("replay", "2000-01-01T00:00:00Z");
        chat.status = "idle".into();
        ranks.refresh(std::slice::from_ref(&chat));
        assert!(ranks.live(&chat));
        assert!(ranks.needs_attention(&chat));

        ranks.observe_item("replay", &chrono::Utc::now().to_rfc3339());
        assert!(!ranks.live(&chat));
        assert!(!ranks.needs_attention(&chat));
    }

    #[test]
    fn preserved_interrupted_rank_keeps_worktree_rows_stable_after_connect() {
        let mut selected = session("selected", "chat", None);
        selected.status = "interrupted".into();
        let before = vec![
            selected.clone(),
            session("one", "chat", None),
            session("two", "chat", None),
            session("three", "chat", None),
            session("four", "chat", None),
        ];
        let folds = HashSet::new();
        let before_rows = tree(&before, &folds).rows();

        let mut after = before.clone();
        after[0].status = "idle".into();
        let mut ranks = ActivationRanks::default();
        ranks.preserve(&before[0]);
        let mut after_tree = tree(&after, &folds);
        after_tree.activation_ranks = &ranks;
        let after_rows = after_tree.rows();
        let identities = |rows: Vec<Row<'_>>| {
            rows.into_iter()
                .map(|row| match row {
                    Row::Project { id, .. } => format!("project:{id}"),
                    Row::OlderSessions { key, count, .. } => format!("older:{key}:{count}"),
                    Row::Session { session, .. } => format!("session:{}", session.id),
                    _ => String::from("other"),
                })
                .collect::<Vec<_>>()
        };

        assert!(after_rows.iter().any(|row| matches!(row, Row::Session {session, ..} if session.id=="selected" && session.status=="idle")));
        assert_eq!(identities(before_rows), identities(after_rows));
    }

    #[test]
    fn hidden_session_selects_its_existing_older_fold() {
        let sessions = vec![
            session("one", "chat", None),
            session("two", "chat", None),
            session("three", "chat", None),
            session("four", "chat", None),
            session("five", "chat", None),
        ];
        let folds = HashSet::new();
        let mut projection = tree(&sessions, &folds);
        let rows = projection.rows();

        let hidden = sessions
            .iter()
            .find(|session| {
                !rows.iter().any(|row| {
                    matches!(row, Row::Session { session: visible, .. } if visible.id == session.id)
                })
            })
            .expect("fixture includes a folded session");
        projection.active = Some(&hidden.id);
        assert!(matches!(
            projection.rows().last(),
            Some(Row::OlderSessions {
                contains_active: true,
                open: false,
                ..
            })
        ));
    }

    #[test]
    fn hidden_session_selects_its_closed_project_row() {
        let sessions = vec![session("one", "chat", None)];
        let folds = HashSet::new();
        let closed = HashSet::from(["p".to_owned()]);
        let mut projection = tree(&sessions, &folds);
        projection.closed_projects = &closed;
        projection.active = Some("one");
        assert!(matches!(
            projection.rows().as_slice(),
            [Row::Project {
                contains_active: true,
                open: false,
                ..
            }]
        ));
    }

    #[test]
    fn missing_worktree_highlights_its_closed_other_or_branch_row() {
        let mut session = session("one", "chat", None);
        session.worktree_path = Some("D:/p/retired".to_owned());
        let sessions = vec![session];
        let projects = vec![ProjectRow {
            id: "p".into(),
            name: "Project".into(),
            path: "D:/p".into(),
            git: true,
            pinned: false,
        }];
        let trees = HashMap::from([(
            "p".to_owned(),
            vec![Worktree {
                id: "retired".into(),
                path: "D:/p/retired".into(),
                branch: Some("retired".into()),
                is_main: false,
                missing: true,
            }],
        )]);
        let folds = HashSet::new();
        let closed_branches = HashSet::from([canonical("D:/p/retired")]);
        let visibility = HashMap::new();
        let closed_projects = HashSet::new();
        let pending_requests = HashMap::new();
        let groups = [threadterm_client::protocol::group::GroupSummary {
            id: "room".into(),
            title: "Room".into(),
            project_id: Some("p".into()),
            worktree_path: Some("D:/p/retired".into()),
            members: vec![],
            updated_at: String::new(),
        }];
        let mut projection = Tree {
            groups: &groups,
            projects: &projects,
            sessions: &sessions,
            trees: &trees,
            visibility: &visibility,
            closed_projects: &closed_projects,
            closed_branches: &closed_branches,
            open_folds: &folds,
            pending_requests: &pending_requests,
            activation_ranks: &Default::default(),
            active: Some("one"),
            zh: false,
        };
        assert!(projection.rows().iter().any(|row| matches!(
            row,
            Row::OtherBranches {
                contains_active: true,
                open: false,
                ..
            }
        )));
        projection.active = Some("group:room");
        assert!(projection.rows().iter().any(|row| matches!(
            row,
            Row::OtherBranches {
                contains_active: true,
                open: false,
                ..
            }
        )));
        let opened = HashSet::from(["other:p".to_owned()]);
        projection.open_folds = &opened;
        assert!(projection.rows().iter().any(|row| matches!(
            row,
            Row::Branch {
                contains_active: true,
                ..
            }
        )));
    }

    #[test]
    fn switching_finished_delegate_does_not_unfold_its_parent() {
        let sessions = vec![
            session("parent", "chat", None),
            session("finished", "chat", Some(("parent", "completed"))),
            session("nested", "chat", Some(("finished", "completed"))),
        ];
        let folds = HashSet::new();
        let mut parent_selected = tree(&sessions, &folds);
        parent_selected.active = Some("parent");
        let mut delegate_selected = tree(&sessions, &folds);
        delegate_selected.active = Some("finished");
        let mut nested_selected = tree(&sessions, &folds);
        nested_selected.active = Some("nested");

        for (rows, hidden_selected) in [
            (parent_selected.rows(), false),
            (delegate_selected.rows(), true),
            (nested_selected.rows(), true),
        ] {
            assert!(matches!(
                rows.last(),
                Some(Row::DelegateFold {
                    key,
                    count: 1,
                    open: false,
                    contains_active,
                    ..
                }) if key == "delegate:parent" && *contains_active == hidden_selected
            ));
        }
    }

    #[test]
    fn older_fold_counts_only_hidden_requests_and_their_descendants() {
        let mut sessions = (1..=5)
            .map(|n| session(&format!("s{n}"), "chat", None))
            .collect::<Vec<_>>();
        sessions.push(session("child", "chat", Some(("s5", "completed"))));
        let requests = HashMap::from([
            ("s1".into(), 3),
            ("s4".into(), 1),
            ("s5".into(), 2),
            ("child".into(), 1),
        ]);
        let folds = HashSet::new();
        let mut projection = tree(&sessions, &folds);
        projection.pending_requests = &requests;
        let rows = projection.rows();
        assert!(matches!(
            rows.last(),
            Some(Row::OlderSessions {
                count: 2,
                needs: 4,
                ..
            })
        ));
    }

    #[test]
    fn pinned_sessions_stay_first_within_their_branch() {
        let mut pinned = session("pinned", "chat", None);
        pinned.pinned = true;
        pinned.created_at = "2026-01-01T00:00:00Z".into();
        let mut recent = session("recent", "chat", None);
        recent.created_at = "2026-02-01T00:00:00Z".into();
        let sessions = [recent, pinned];
        let folds = HashSet::new();
        let rows = tree(&sessions, &folds).rows();
        assert!(matches!(rows[1], Row::Session { session, .. } if session.id == "pinned"));
    }

    #[test]
    fn collapsed_project_aggregates_distinct_pending_sessions() {
        let mut approval = session("approval", "chat", None);
        approval.activity = Some(SessionActivity {
            state: "awaiting_approval".into(),
            revision: 1,
            turn_id: None,
        });
        let mut answer = session("answer", "chat", None);
        answer.activity = Some(SessionActivity {
            state: "awaiting_input".into(),
            revision: 1,
            turn_id: None,
        });
        let closed = HashSet::from(["p".to_owned()]);
        let sessions = vec![approval, answer];
        let folds = HashSet::new();
        let mut projection = tree(&sessions, &folds);
        projection.closed_projects = &closed;
        let rows = projection.rows();
        assert!(matches!(
            rows.first(),
            Some(Row::Project {
                open: false,
                needs: 2,
                ..
            })
        ));
    }

    #[test]
    fn collapsed_project_counts_each_pending_request_once() {
        let session = session("same-session", "chat", None);
        let sessions = vec![session];
        let folds = HashSet::new();
        let closed = HashSet::from(["p".to_owned()]);
        let requests = HashMap::from([("same-session".to_owned(), 2)]);
        let mut projection = tree(&sessions, &folds);
        projection.closed_projects = &closed;
        projection.pending_requests = &requests;
        assert!(matches!(
            projection.rows().first(),
            Some(Row::Project {
                open: false,
                needs: 2,
                ..
            })
        ));
    }

    #[test]
    fn resolved_delegate_acceptance_does_not_fall_back_to_session_state() {
        let parent = session("parent", "chat", None);
        let child = session("child", "chat", Some(("parent", "completed")));
        let sessions = vec![parent, child];
        let folds = HashSet::new();
        let closed = HashSet::from(["p".to_owned()]);
        // The catalogue supplies a zero for every known session. A missing map
        // entry remains the fixture-only state fallback.
        let requests = HashMap::from([("parent".to_owned(), 0), ("child".to_owned(), 0)]);
        let mut projection = tree(&sessions, &folds);
        projection.closed_projects = &closed;
        projection.pending_requests = &requests;
        assert!(matches!(
            projection.rows().first(),
            Some(Row::Project {
                open: false,
                needs: 0,
                ..
            })
        ));
    }

    #[test]
    fn parent_and_child_keep_their_own_pending_states() {
        let mut parent = session("parent", "chat", None);
        parent.activity = Some(SessionActivity {
            state: "awaiting_approval".into(),
            revision: 1,
            turn_id: None,
        });
        let mut child = session("child", "chat", Some(("parent", "running")));
        child.activity = Some(SessionActivity {
            state: "awaiting_input".into(),
            revision: 1,
            turn_id: None,
        });
        let sessions = [parent, child];
        let folds = HashSet::new();
        let rows = tree(&sessions, &folds).rows();
        assert!(matches!(rows[1], Row::Session { session, depth: 0 } if session.id == "parent"));
        assert!(matches!(rows[2], Row::Session { session, depth: 1 } if session.id == "child"));
    }

    #[test]
    fn project_projection_matches_the_sidebar_fixture_and_keeps_same_named_folders() {
        let mut root = session("root", "chat", None);
        root.worktree_path = None;
        let mut duplicate = session("duplicate", "chat", None);
        duplicate.worktree_path = Some("D:/p/feature-a".into());
        duplicate.created_at = "2026-02-02T00:00:00Z".into();
        let mut other_folder = session("other-folder", "chat", None);
        other_folder.worktree_path = Some("D:/p/feature-b".into());
        other_folder.created_at = "2026-02-03T00:00:00Z".into();
        let sessions = vec![root, duplicate, other_folder];
        let projects = vec![ProjectRow {
            id: "p".into(),
            name: "Project".into(),
            path: "D:/p".into(),
            git: true,
            pinned: false,
        }];
        let trees = HashMap::from([(
            "p".to_owned(),
            vec![
                Worktree {
                    id: "main".into(),
                    path: "D:/p".into(),
                    branch: Some("main".into()),
                    is_main: true,
                    missing: false,
                },
                Worktree {
                    id: "stale-feature-a".into(),
                    path: r"\\?\D:\p\feature-a".into(),
                    branch: Some("feature".into()),
                    is_main: false,
                    missing: true,
                },
                Worktree {
                    id: "feature-a".into(),
                    path: "D:/p/feature-a".into(),
                    branch: Some("feature".into()),
                    is_main: false,
                    missing: false,
                },
                Worktree {
                    id: "feature-b".into(),
                    path: "D:/p/feature-b".into(),
                    branch: Some("feature".into()),
                    is_main: false,
                    missing: false,
                },
            ],
        )]);
        let folds = HashSet::new();
        let visibility = HashMap::new();
        let closed = HashSet::new();
        let pending = HashMap::new();
        let groups = Vec::new();
        let ranks = ActivationRanks::default();
        let projection = Tree {
            groups: &groups,
            projects: &projects,
            sessions: &sessions,
            trees: &trees,
            visibility: &visibility,
            closed_projects: &closed,
            closed_branches: &closed,
            open_folds: &folds,
            pending_requests: &pending,
            activation_ranks: &ranks,
            active: None,
            zh: false,
        };
        let sidebar_branch_paths: Vec<_> = projection
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Branch { path, .. } => Some(path),
                _ => None,
            })
            .collect();
        let page = projection
            .project_projection("p", None)
            .expect("active project");
        let page_branch_paths: Vec<_> = page
            .branches
            .iter()
            .map(|branch| branch.worktree.path.clone())
            .collect();
        assert_eq!(sidebar_branch_paths, page_branch_paths);
        assert_eq!(page_branch_paths.len(), 3);
        assert_eq!(page.branches[1].worktree.id, "feature-b");
        assert_eq!(page.branches[2].worktree.id, "feature-a");
        assert_eq!(
            page.recent
                .iter()
                .filter_map(|row| match row {
                    ProjectRecent::Session(session) => Some(session.id.as_str()),
                    ProjectRecent::Group(_) => None,
                })
                .collect::<Vec<_>>(),
            vec!["other-folder", "duplicate", "root"]
        );
    }

    #[test]
    fn archived_parent_keeps_its_delegate_out_of_project_top_level_rows() {
        let mut parent = session("parent", "chat", None);
        parent.archived = true;
        let child = session("child", "chat", Some(("parent", "running")));
        let sessions = vec![parent, child];
        let folds = HashSet::new();
        let projection = tree(&sessions, &folds);

        let project = projection
            .project_projection("p", None)
            .expect("active project");
        assert!(project.recent.is_empty());
        assert!(project.older_sessions.is_empty());
        assert_eq!(
            project.delegates["parent"]
                .iter()
                .map(|session| session.id.as_str())
                .collect::<Vec<_>>(),
            vec!["child"]
        );
    }

    #[test]
    fn pages_keep_missing_live_and_detached_folders_and_hide_archived_scope() {
        let mut live = session("working", "chat", None);
        live.worktree_path = Some("D:/p/moved".into());
        live.activity = Some(threadterm_client::protocol::SessionActivity {
            state: "running".into(),
            revision: 1,
            turn_id: None,
        });
        let mut hidden = session("hidden", "chat", None);
        hidden.worktree_path = Some(r"\\?\D:\p\hidden".into());
        let mut archived = session("archived", "chat", None);
        archived.archived = true;
        let mut member = session("member", "chat", None);
        member.worktree_path = live.worktree_path.clone();
        let sessions = [live, hidden, archived, member];
        let folds = HashSet::new();
        let mut catalogue = tree(&sessions, &folds);
        let worktree = |id: &str, missing| Worktree {
            id: id.into(),
            path: format!("D:/p/{id}"),
            branch: None,
            is_main: false,
            missing,
        };
        let trees = HashMap::from([(
            "p".into(),
            vec![
                worktree("moved", true),
                worktree("detached-one", false),
                worktree("detached-two", false),
                worktree("hidden", false),
            ],
        )]);
        let visibility = HashMap::from([(("worktree".into(), "hidden".into()), "archived".into())]);
        let group = serde_json::from_value(serde_json::json!({
            "id":"room","title":"Room","projectId":"p","worktreePath":"D:/p/moved",
            "updatedAt":"2026-03-01T00:00:00Z","members":[
                {"sessionId":"member","provider":"codex","handle":"member","state":"idle"}
            ]
        }))
        .unwrap();
        let groups = [group];
        catalogue.trees = &trees;
        catalogue.visibility = &visibility;
        catalogue.groups = &groups;

        let project = catalogue.project_projection("p", None).unwrap();
        assert_eq!(project.branches.len(), 1);
        let moved = &project.branches[0];
        assert!(moved.worktree.missing);
        assert_eq!(moved.attention, "running");
        assert_eq!(moved.active_session_count, 1);
        assert_eq!(
            project
                .other_branches
                .iter()
                .map(|branch| branch.worktree.id.as_str())
                .collect::<Vec<_>>(),
            ["detached-one", "detached-two"]
        );
        assert_eq!(project.recent.len(), 2);
        assert!(
            project
                .recent
                .iter()
                .any(|item| matches!(item, ProjectRecent::Group(group) if group.id == "room"))
        );
        let branch = catalogue
            .project_projection("p", Some(r"\\?\D:\P\moved\"))
            .unwrap();
        assert_eq!(branch.recent.len(), 2);
        let hidden = catalogue
            .project_projection("p", Some("D:/p/hidden"))
            .unwrap();
        assert!(hidden.recent.is_empty());
    }

    #[test]
    fn an_empty_project_has_no_session_or_worktree_sections() {
        let folds = HashSet::new();
        let projection = tree(&[], &folds).project_projection("p", None).unwrap();
        assert!(projection.recent.is_empty());
        assert!(projection.older_sessions.is_empty());
        assert!(projection.branches.is_empty());
        assert!(projection.other_branches.is_empty());
    }

    #[test]
    fn the_page_fold_keeps_three_quiet_rows_and_pinned_or_pending_items() {
        let mut quiet: Vec<_> = (1..=4)
            .map(|day| {
                let mut row = session(&format!("quiet-{day}"), "chat", None);
                row.created_at = format!("2026-01-0{day}T00:00:00Z");
                row
            })
            .collect();
        let mut pinned = session("pinned", "chat", None);
        pinned.pinned = true;
        quiet.push(pinned);
        quiet.push(session("pending", "chat", None));
        let pending = HashMap::from([("pending".into(), 1)]);
        let groups = [serde_json::from_value(serde_json::json!({
            "id":"room","title":"Room","projectId":"p","updatedAt":"2026-01-05T00:00:00Z","members":[]
        })).unwrap()];
        let folds = HashSet::new();
        let mut catalogue = tree(&quiet, &folds);
        catalogue.groups = &groups;
        catalogue.pending_requests = &pending;
        let page = catalogue.project_projection("p", None).unwrap();
        let ids = |rows: &[ProjectRecent<'_>]| {
            rows.iter()
                .map(|row| match row {
                    ProjectRecent::Group(group) => group.id.clone(),
                    ProjectRecent::Session(session) => session.id.clone(),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(&page.recent),
            ["pinned", "room", "quiet-4", "quiet-3", "pending"]
        );
        assert_eq!(ids(&page.older_sessions), ["quiet-2", "quiet-1"]);
    }
}

pub enum Row<'a> {
    Group(&'a threadterm_client::protocol::group::GroupSummary),
    Project {
        id: String,
        name: String,
        open: bool,
        count: usize,
        needs: usize,
        contains_active: bool,
    },
    Branch {
        project_id: String,
        path: String,
        missing: bool,
        empty: bool,
        key: String,
        name: String,
        attention: &'static str,
        contains_active: bool,
    },
    OtherBranches {
        project_id: String,
        count: usize,
        open: bool,
        needs: usize,
        contains_active: bool,
    },
    OlderSessions {
        key: String,
        count: usize,
        open: bool,
        needs: usize,
        contains_active: bool,
    },
    DelegateFold {
        key: String,
        count: usize,
        open: bool,
        needs: usize,
        contains_active: bool,
    },
    Session {
        session: &'a Session,
        depth: usize,
    },
}

/// View-free data for the project and worktree pages.  This deliberately keeps
/// the protocol records alongside the derived values so page actions always use
/// the stored path and id, rather than a display label.
pub struct ProjectProjection<'a> {
    pub recent: Vec<ProjectRecent<'a>>,
    pub older_sessions: Vec<ProjectRecent<'a>>,
    pub branches: Vec<WorktreeProjection<'a>>,
    pub other_branches: Vec<WorktreeProjection<'a>>,
    pub delegates: HashMap<&'a str, Vec<&'a Session>>,
}

pub enum ProjectRecent<'a> {
    Group(&'a threadterm_client::protocol::group::GroupSummary),
    Session(&'a Session),
}

/// One deduplicated worktree with scoped counts and the aggregate status.
pub struct WorktreeProjection<'a> {
    pub worktree: &'a Worktree,
    pub session_count: usize,
    pub attention: &'static str,
    pub pending_count: usize,
    pub active_session_count: usize,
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
    /// Unresolved inbox requests, grouped by session. One session can have
    /// several distinct actionable requests, so this is intentionally a count.
    pub pending_requests: &'a HashMap<String, usize>,
    pub activation_ranks: &'a ActivationRanks,
    pub active: Option<&'a str>,
    pub zh: bool,
}

impl<'a> Tree<'a> {
    fn pending_requests(&self, session: &Session) -> usize {
        self.pending_requests
            .get(&session.id)
            .copied()
            .unwrap_or_else(|| usize::from(needs_you(session)))
    }
    fn visibility(&self, kind: &str, id: &str) -> &str {
        self.visibility
            .get(&(kind.to_owned(), id.to_owned()))
            .map_or("active", String::as_str)
    }

    /// The canonical catalogue projection consumed by the sidebar.  Pages use
    /// `project_projection` below, which shares the same path, visibility,
    /// activity and ordering rules without inheriting sidebar disclosure UI.
    pub fn projection(&self) -> Vec<Row<'a>> {
        let ids: HashSet<&str> = self.sessions.iter().map(|s| s.id.as_str()).collect();
        let visible = self.visible_sessions();
        let active_session = visible
            .iter()
            .copied()
            .find(|s| self.active == Some(s.id.as_str()));
        let active_group = self.active.and_then(|id| id.strip_prefix("group:"));
        let mut selection_path = HashSet::new();
        let mut ancestor = active_session;
        while let Some(session) = ancestor {
            if !selection_path.insert(session.id.as_str()) {
                break;
            }
            ancestor = session.delegation.as_ref().and_then(|d| {
                visible
                    .iter()
                    .copied()
                    .find(|s| s.id == d.parent_session_id)
            });
        }
        let contains_session = |s: &Session| selection_path.contains(s.id.as_str());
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
        let working_parents = working_parents(&visible);
        // The selected session is presentation state. It must never alter the
        // catalogue projection because switching sessions would otherwise move
        // quiet rows into view and change the disclosure counts beneath a
        // stationary pointer. Only durable pins and actual activity affect
        // membership in the compact tree.
        let pinned = |s: &Session| {
            s.pinned || self.activation_ranks.live(s) || working_parents.contains(s.id.as_str())
        };

        let mut rows = Vec::new();
        // `splitBranchSessions`: retain the three newest quiet top-level rows.
        // Live and pinned rows, plus parents with live delegates, stay pinned
        // and do not consume that three-row allowance.
        let push_sessions = |rows: &mut Vec<Row<'a>>, key: String, sessions: Vec<&'a Session>| {
            let mut sessions: Vec<&'a Session> = sessions.into_iter().filter(is_top).collect();
            order_by_attention(&mut sessions, |s| self.activation_ranks.needs_attention(s));
            let open = self.open_folds.contains(&key);
            let mut others = 0;
            let mut older = 0;
            let mut folded_needs = 0;
            let mut older_contains_active = false;
            for session in sessions {
                let shown = fits_compact(pinned(session), &mut others);
                if !shown {
                    older += 1;
                    older_contains_active |= !open && contains_session(session);
                    folded_needs +=
                        pending_with_descendants(session, self.pending_requests, &children);
                    if !open {
                        continue;
                    }
                }
                rows.push(Row::Session { session, depth: 0 });
                if let Some(kids) = children.get(session.id.as_str()) {
                    let mut kids = kids.clone();
                    order_by_attention(&mut kids, |s| self.activation_ranks.needs_attention(s));
                    let key = format!("delegate:{}", session.id);
                    let open = self.open_folds.contains(&key);
                    let (finished, active): (Vec<_>, Vec<_>) =
                        kids.into_iter().partition(|child| finished_delegate(child));
                    rows.extend(
                        active
                            .into_iter()
                            .map(|session| Row::Session { session, depth: 1 }),
                    );
                    if !finished.is_empty() {
                        let count = finished.len();
                        let contains_active =
                            !open && finished.iter().any(|session| contains_session(session));
                        let needs = finished
                            .iter()
                            .map(|session| self.pending_requests(session))
                            .sum();
                        if open {
                            rows.extend(
                                finished
                                    .into_iter()
                                    .map(|session| Row::Session { session, depth: 1 }),
                            );
                        }
                        rows.push(Row::DelegateFold {
                            key,
                            count,
                            open,
                            needs,
                            contains_active,
                        });
                    }
                }
            }
            if older > 0 {
                rows.push(Row::OlderSessions {
                    key,
                    count: older,
                    open,
                    needs: folded_needs,
                    contains_active: older_contains_active,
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
            let group_selected = |g: &threadterm_client::protocol::group::GroupSummary| {
                active_group == Some(g.id.as_str())
                    || active_session
                        .is_some_and(|s| g.members.iter().any(|member| member.session_id == s.id))
            };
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
                needs: project_sessions
                    .iter()
                    .map(|session| self.pending_requests(session))
                    .sum(),
                contains_active: !open
                    && (project_sessions.iter().any(|s| contains_session(s))
                        || groups.iter().any(|g| group_selected(g))),
            });
            if !open {
                continue;
            }
            // `uniqueWorktrees`: one row per path, preferring an entry that still exists.
            let trees = self.visible_worktrees(project);
            if !project.git || trees.is_empty() {
                scope_rows(
                    &mut rows,
                    format!("older:{}", project.id),
                    project_sessions,
                    None,
                );
                continue;
            }
            let ordered = ordered_worktrees(project, trees, &project_sessions, self.zh);
            let (listed, other): (Vec<_>, Vec<_>) =
                ordered.into_iter().partition(|(tree, sessions)| {
                    let working = sessions.iter().any(|s| self.activation_ranks.live(s));
                    listed_worktree(tree, sessions, working)
                });
            let branch_contains_active = |path: &str, sessions: &[&Session]| {
                sessions.iter().any(|s| contains_session(s))
                    || groups.iter().any(|g| {
                        group_selected(g)
                            && canonical(g.worktree_path.as_deref().unwrap_or(&project.path))
                                == path
                    })
            };
            let branch = |rows: &mut Vec<Row<'a>>, tree: &Worktree, sessions: Vec<&'a Session>| {
                let key = canonical(&tree.path);
                let attention = aggregate_attention(&sessions);
                rows.push(Row::Branch {
                    project_id: project.id.clone(),
                    path: tree.path.clone(),
                    missing: tree.missing,
                    empty: sessions.is_empty(),
                    key: key.clone(),
                    name: label(tree, self.zh),
                    attention,
                    contains_active: self.closed_branches.contains(&key)
                        && branch_contains_active(&key, &sessions),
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
                    needs: other
                        .iter()
                        .flat_map(|(_, sessions)| sessions.iter())
                        .map(|session| self.pending_requests(session))
                        .sum(),
                    contains_active: !open
                        && other.iter().any(|(tree, sessions)| {
                            branch_contains_active(&canonical(&tree.path), sessions)
                        }),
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

    pub fn rows(&self) -> Vec<Row<'a>> {
        self.projection()
    }

    fn visible_sessions(&self) -> Vec<&'a Session> {
        self.sessions
            .iter()
            .filter(|session| {
                !session.archived
                    && session.code_review.is_none()
                    && self.visibility("session", &session.id) == "active"
            })
            .collect()
    }

    fn visible_worktrees(&self, project: &ProjectRow) -> Vec<&'a Worktree> {
        let mut indices = HashMap::new();
        let mut trees: Vec<&Worktree> = Vec::new();
        for tree in self
            .trees
            .get(&project.id)
            .into_iter()
            .flatten()
            .filter(|tree| self.visibility("worktree", &tree.id) == "active")
        {
            let key = canonical(&tree.path);
            if let Some(&index) = indices.get(&key) {
                let kept: &mut &Worktree = &mut trees[index];
                if kept.missing && !tree.missing {
                    *kept = tree;
                }
            } else {
                indices.insert(key, trees.len());
                trees.push(tree);
            }
        }
        trees
    }

    /// Projects a single page's sessions independently of the sidebar's folds.
    /// Both surfaces use the same canonical worktrees, ordering and compact rules.
    pub fn project_projection(
        &self,
        project_id: &str,
        folder: Option<&str>,
    ) -> Option<ProjectProjection<'a>> {
        let project = self
            .projects
            .iter()
            .find(|project| project.id == project_id)?;
        if self.visibility("project", &project.id) != "active" {
            return None;
        }
        let trees = self.visible_worktrees(project);
        let shown_paths: HashSet<_> = trees.iter().map(|tree| canonical(&tree.path)).collect();
        let hidden_paths: HashSet<_> = self
            .trees
            .get(&project.id)
            .into_iter()
            .flatten()
            .map(|tree| canonical(&tree.path))
            .filter(|path| !shown_paths.contains(path))
            .collect();
        let visible = self.visible_sessions();
        let project_sessions: Vec<_> = visible
            .iter()
            .copied()
            .filter(|session| {
                session.project_id.as_deref() == Some(project_id)
                    && !hidden_paths.contains(&canonical(
                        session.worktree_path.as_deref().unwrap_or(&project.path),
                    ))
            })
            .collect();
        let ordered = ordered_worktrees(project, trees, &project_sessions, self.zh);
        let (mut branches, mut other_branches) = (Vec::new(), Vec::new());
        for (worktree, sessions) in ordered {
            let active_session_count = sessions
                .iter()
                .filter(|s| self.activation_ranks.live(s))
                .count();
            let destination = if listed_worktree(worktree, &sessions, active_session_count > 0) {
                &mut branches
            } else {
                &mut other_branches
            };
            destination.push(WorktreeProjection {
                worktree,
                session_count: sessions.len(),
                pending_count: sessions
                    .iter()
                    .map(|session| self.pending_requests(session))
                    .sum(),
                attention: aggregate_attention(&sessions),
                active_session_count,
            });
        }

        let folder = folder.map(canonical);
        let matches_folder = |path: Option<&str>| {
            let path = canonical(path.unwrap_or(&project.path));
            folder.as_ref().is_none_or(|folder| folder == &path) && !hidden_paths.contains(&path)
        };
        let groups = crate::group::model::ordered_groups(self.groups, project_id);
        let members: HashSet<_> = groups
            .iter()
            .flat_map(|group| {
                group
                    .members
                    .iter()
                    .map(|member| member.session_id.as_str())
            })
            .collect();
        let ids: HashSet<_> = self
            .sessions
            .iter()
            .map(|session| session.id.as_str())
            .collect();
        let parents = working_parents(&visible);
        let mut candidates: Vec<_> = groups
            .iter()
            .copied()
            .filter(|group| matches_folder(group.worktree_path.as_deref()))
            .map(ProjectRecent::Group)
            .collect();
        candidates.extend(
            project_sessions
                .iter()
                .copied()
                .filter(|session| {
                    matches_folder(session.worktree_path.as_deref())
                        && !members.contains(session.id.as_str())
                        && session.group.is_none()
                        && session
                            .delegation
                            .as_ref()
                            .is_none_or(|d| !ids.contains(d.parent_session_id.as_str()))
                })
                .map(ProjectRecent::Session),
        );
        candidates.sort_by(|left, right| project_recent_order(left, right, self.activation_ranks));

        let active_members: HashSet<_> = project_sessions
            .iter()
            .filter(|session| {
                self.activation_ranks.live(session) || self.pending_requests(session) > 0
            })
            .map(|session| session.id.as_str())
            .collect();
        let (mut quiet, mut recent, mut older_sessions) = (0, Vec::new(), Vec::new());
        for item in candidates {
            let pinned = match &item {
                ProjectRecent::Session(session) => {
                    session.pinned
                        || self.activation_ranks.live(session)
                        || self.pending_requests(session) > 0
                        || parents.contains(session.id.as_str())
                }
                ProjectRecent::Group(group) => group
                    .members
                    .iter()
                    .any(|member| active_members.contains(member.session_id.as_str())),
            };
            if fits_compact(pinned, &mut quiet) {
                recent.push(item);
            } else {
                older_sessions.push(item);
            }
        }

        let mut delegates: HashMap<&str, Vec<&Session>> = HashMap::new();
        for session in visible {
            if let Some(delegate) = &session.delegation
                && !members.contains(session.id.as_str())
                && session.group.is_none()
                && (session.project_id.as_deref() != Some(project_id)
                    || !hidden_paths.contains(&canonical(
                        session.worktree_path.as_deref().unwrap_or(&project.path),
                    )))
            {
                delegates
                    .entry(&delegate.parent_session_id)
                    .or_default()
                    .push(session);
            }
        }
        for children in delegates.values_mut() {
            order_by_attention(children, |session| {
                self.activation_ranks.needs_attention(session)
            });
        }
        Some(ProjectProjection {
            recent,
            older_sessions,
            branches,
            other_branches,
            delegates,
        })
    }
}

fn ordered_worktrees<'a>(
    project: &ProjectRow,
    trees: Vec<&'a Worktree>,
    sessions: &[&'a Session],
    zh: bool,
) -> Vec<(&'a Worktree, Vec<&'a Session>)> {
    let mut by_path: HashMap<String, Vec<&Session>> = HashMap::new();
    for &session in sessions {
        let path = canonical(session.worktree_path.as_deref().unwrap_or(&project.path));
        by_path.entry(path).or_default().push(session);
    }
    let mut branches: Vec<_> = trees
        .into_iter()
        .map(|tree| {
            let rows = by_path.remove(&canonical(&tree.path)).unwrap_or_default();
            (tree, rows)
        })
        .collect();
    branches.sort_by(|(a, sa), (b, sb)| {
        b.is_main
            .cmp(&a.is_main)
            .then_with(|| newest_created(sb).cmp(&newest_created(sa)))
            .then_with(|| label(a, zh).cmp(&label(b, zh)))
    });
    branches
}

fn listed_worktree(worktree: &Worktree, sessions: &[&Session], working: bool) -> bool {
    working || !(sessions.is_empty() || worktree.missing)
}

pub(crate) fn aggregate_attention(sessions: &[&Session]) -> &'static str {
    sessions
        .iter()
        .map(|session| attention(session))
        .max_by_key(|state| match *state {
            "needs" => 4,
            "failed" => 3,
            "running" => 2,
            _ => 0,
        })
        .unwrap_or("ended")
}

fn fits_compact(pinned: bool, quiet: &mut usize) -> bool {
    if pinned {
        true
    } else if *quiet < 3 {
        *quiet += 1;
        true
    } else {
        false
    }
}

fn working_parents<'a>(visible: &[&'a Session]) -> HashSet<&'a str> {
    visible
        .iter()
        .filter_map(|session| session.delegation.as_ref())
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
        .collect()
}

pub(crate) fn finished_delegate(session: &Session) -> bool {
    !matches!(
        activity_state(session),
        "awaiting_approval" | "awaiting_input"
    ) && session.delegation.as_ref().is_some_and(|delegate| {
        matches!(
            delegate.state.as_str(),
            "completed" | "failed" | "cancelled" | "interrupted"
        )
    })
}

fn project_recent_order(
    left: &ProjectRecent<'_>,
    right: &ProjectRecent<'_>,
    ranks: &ActivationRanks,
) -> std::cmp::Ordering {
    let pinned = |item: &ProjectRecent<'_>| matches!(item, ProjectRecent::Session(session) if session.pinned);
    let priority = |item: &ProjectRecent<'_>| match item {
        ProjectRecent::Session(session) => usize::from(ranks.needs_attention(session)),
        ProjectRecent::Group(_) => 0,
    };
    fn timestamp<'a>(item: &ProjectRecent<'a>) -> &'a str {
        match item {
            ProjectRecent::Session(session) => session.created_at.as_str(),
            ProjectRecent::Group(group) => group.updated_at.as_str(),
        }
    }
    pinned(right)
        .cmp(&pinned(left))
        .then_with(|| priority(right).cmp(&priority(left)))
        .then_with(|| timestamp(right).cmp(timestamp(left)))
        .then_with(|| match (left, right) {
            (ProjectRecent::Group(left), ProjectRecent::Group(right)) => left.id.cmp(&right.id),
            (ProjectRecent::Session(left), ProjectRecent::Session(right)) => left.id.cmp(&right.id),
            (ProjectRecent::Group(_), ProjectRecent::Session(_)) => std::cmp::Ordering::Less,
            (ProjectRecent::Session(_), ProjectRecent::Group(_)) => std::cmp::Ordering::Greater,
        })
}

fn newest_created<'a>(sessions: &[&'a Session]) -> &'a str {
    sessions
        .iter()
        .map(|session| session.created_at.as_str())
        .max()
        .unwrap_or_default()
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

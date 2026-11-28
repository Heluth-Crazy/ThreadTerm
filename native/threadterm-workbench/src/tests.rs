use super::files::{development_preview_url, new_workspace_path, supports_preview};
use super::model::*;
use super::review::{ReviewScope, compact_git_error};
use super::scm_ui::{ScmState, ScmSurface};
use serde_json::{from_value, json};
use similar::ChangeTag;
use std::collections::HashSet;

#[test]
fn source_control_starts_on_the_changes_surface_without_cached_data() {
    let state = ScmState::default();
    assert_eq!(state.surface, ScmSurface::Changes);
    assert!(state.history.is_none());
    assert!(state.stashes.is_none());
    assert!(state.actions.amend_subject.is_none());
    assert!(!state.actions.recent_actions);
}

#[test]
fn source_control_keeps_selected_staged_paths_separate_from_the_default_commit() {
    let mut state = ScmState::default();
    state.selected_staged.insert("src/lib.rs".into());
    state.selected_staged.insert("src/main.rs".into());
    assert_eq!(state.selected_staged.len(), 2);
    state.selected_staged.remove("src/lib.rs");
    assert_eq!(
        state.selected_staged.into_iter().collect::<Vec<_>>(),
        ["src/main.rs"]
    );
}

#[test]
fn porcelain_groups_both_sides_and_all_conflict_pairs() {
    for (xy, want) in [
        ("MM", vec![Group::Staged, Group::Changes]),
        ("R ", vec![Group::Staged]),
        (" D", vec![Group::Changes]),
        ("??", vec![Group::Untracked]),
        ("  ", vec![]),
    ] {
        let c:Change=from_value(json!({"path":"x","indexStatus":&xy[..1],"worktreeStatus":&xy[1..],"untracked":xy=="??"})).unwrap();
        assert_eq!(c.groups(), want)
    }
    for xy in ["DD", "AU", "UD", "UA", "DU", "AA", "UU"] {
        let c: Change = from_value(
            json!({"path":"x","indexStatus":&xy[..1],"worktreeStatus":&xy[1..],"untracked":false}),
        )
        .unwrap();
        assert_eq!(c.groups(), [Group::Conflicts]);
    }
}
#[test]
fn tree_expands_sorted_children_and_hides_git() {
    let entry = |name: &str, path: &str, kind: &str| Entry {
        name: name.into(),
        path: path.into(),
        kind: kind.into(),
    };
    let mut tree = Tree::default();
    tree.insert(
        "".into(),
        vec![
            entry("a", "a", "file"),
            entry(".git", ".git", "directory"),
            entry("src", "src", "directory"),
        ],
    );
    tree.insert("src".into(), vec![entry("lib.rs", "src/lib.rs", "file")]);
    assert_eq!(tree.rows().len(), 2);
    tree.expanded.insert("src".into());
    let rows = tree.rows();
    assert_eq!(
        (rows[0].1.name.as_str(), rows[1].0, rows[1].1.path.as_str()),
        ("src", 1, "src/lib.rs")
    );
    tree.expanded.clear();
    assert_eq!(tree.rows().len(), 2);
}
#[test]
fn preview_control_is_limited_to_desktop_preview_formats() {
    assert!(supports_preview("README.md"));
    assert!(supports_preview("docs/Guide.MDX"));
    assert!(supports_preview("index.html"));
    assert!(!supports_preview("src/lib.rs"));
    assert!(!supports_preview("README"));
}

#[test]
fn preview_addresses_accept_absolute_http_urls() {
    for url in [
        "http://localhost:3000/",
        "http://[::1]:3000/",
        "https://example.com/page",
    ] {
        assert_eq!(development_preview_url(url).as_deref(), Some(url));
    }
    for value in [
        "localhost:3000",
        "file:///C:/test",
        "mailto:user@example.com",
        "",
    ] {
        assert!(development_preview_url(value).is_none());
    }
}
#[test]
fn new_tree_paths_stay_within_the_workspace() {
    assert_eq!(
        new_workspace_path("src", "main.rs"),
        Some("src/main.rs".into())
    );
    assert_eq!(
        new_workspace_path("", "docs/guide.md"),
        Some("docs/guide.md".into())
    );
    assert_eq!(
        new_workspace_path("src", "nested\\file.rs"),
        Some("src/nested/file.rs".into())
    );
    for value in [
        "",
        " / ",
        ".",
        "..",
        "../escape",
        "a/../../escape",
        "/rooted",
        "\\rooted",
        "D:\\rooted",
        "\\\\server\\file",
    ] {
        assert_eq!(new_workspace_path("src", value), None, "{value}");
    }
}
#[test]
fn grouped_matches_keep_utf16_preview_offsets() {
    let hit = json!({"line":2,"column":7,"preview":"  🦀 needle!","previewColumn":5,"length":6});
    let r:SearchResult=from_value(json!({"files":[{"path":"a","matches":[hit,hit]},{"path":"b","matches":[hit]}],"truncated":true})).unwrap();
    assert_eq!((r.files.len(), r.count()), (2, 3));
    assert_eq!(r.files[1].matches[0].fragments(), ("🦀 ", "needle", "!"));
}
#[test]
fn diff_preserves_blank_lines_and_both_line_numbers() {
    let rows = Pair {
        old_text: "one\r\n\r\nold".into(),
        new_text: "one\r\n\r\nnew".into(),
        binary: false,
    }
    .rows();
    assert_eq!(rows.len(), 5);
    assert!(rows[0].text.starts_with("@@"));
    let rows = &rows[1..];
    assert_eq!(
        (rows[1].old, rows[1].new, &*rows[1].text),
        (Some(2), Some(2), "")
    );
    assert_eq!(
        (rows[2].tag, rows[2].old, rows[2].new),
        (ChangeTag::Delete, Some(3), None)
    );
    assert_eq!(
        (rows[3].tag, rows[3].old, rows[3].new),
        (ChangeTag::Insert, None, Some(3))
    );
}
#[test]
fn older_checkpoint_ends_at_next_ready_checkpoint() {
    let review: Review = from_value(json!({"available":true,"checkpoints":[
        {"id":"new","kind":"turn","status":"ready"},
        {"id":"broken","kind":"turn","status":"failed"},
        {"id":"old","kind":"baseline","status":"ready"}
    ]}))
    .unwrap();
    assert_eq!(review.end_of("new"), None);
    assert_eq!(review.end_of("old"), Some("new"));
}

#[test]
fn invalidation_is_scoped_to_worktree_and_sessions() {
    let scope = Scope {
        project_id: "p".into(),
        worktree_path: None,
    };
    let ids = HashSet::from(["s".into()]);
    for (name, data, want) in [
        ("state.changed", json!({"kind":"git","projectId":"p"}), true),
        (
            "state.changed",
            json!({"kind":"git","projectId":"p","worktreePath":"other"}),
            false,
        ),
        (
            "session.status",
            json!({"sessionId":"s","status":"idle"}),
            true,
        ),
        (
            "state.changed",
            json!({"kind":"chat.error","sessionId":"other"}),
            false,
        ),
    ] {
        assert_eq!(
            scope.touched(
                &from_value(json!({"event":name,"data":data})).unwrap(),
                &ids
            ),
            want
        );
    }
}

#[test]
fn warning_heavy_git_errors_keep_the_actionable_line() {
    let error = "git_failed: warning: LF will be replaced by CRLF\nwarning: another warning\nfatal: could not read from remote";
    assert_eq!(
        compact_git_error(error).as_deref(),
        Some("fatal: could not read from remote")
    );
    assert_eq!(
        compact_git_error("git_failed: warning: only a warning"),
        Some("Git operation failed.".into())
    );
}

#[test]
fn review_scope_defaults_to_the_working_tree_without_a_checkpoint() {
    assert_eq!(ReviewScope::default(), ReviewScope::WorkingTree);
}

#[test]
fn review_scope_preserves_checkpoint_boundaries() {
    let from = "checkpoint:before:after"
        .strip_prefix("checkpoint:")
        .unwrap();
    let mut ids = from.splitn(2, ':');
    assert_eq!(ids.next(), Some("before"));
    assert_eq!(ids.next(), Some("after"));
}

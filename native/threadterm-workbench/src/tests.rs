use super::model::*;
use serde_json::{from_value, json};
use similar::ChangeTag;
use std::collections::HashSet;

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

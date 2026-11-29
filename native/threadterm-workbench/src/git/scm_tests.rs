use super::{
    PlainCommitDecision, StagedSnapshot, commit_diff_params, compare_diff_params,
    compare_files_params, plain_commit_decision, selected_commit_guidance, selected_commit_payload,
    staged_snapshot, status_selection_paths,
};
use crate::{
    model::{Pair, Status},
    scm_compare::CompareState,
    scm_ui::BranchCompare,
};
use serde_json::json;
use std::collections::HashSet;

fn status(changes: serde_json::Value) -> Status {
    serde_json::from_value(json!({
        "branch": "main",
        "changes": changes,
        "selectedCommit": {
            "supported": true,
            "head": {"kind":"branch","oid":"a".repeat(40),"target":"refs/heads/main"},
            "indexFingerprint": "b".repeat(64)
        }
    }))
    .unwrap()
}

#[test]
fn stale_index_and_branch_rejections_require_a_new_snapshot() {
    use crate::Language;
    for code in [
        "git_selected_commit_stale",
        "git_selected_commit_ref_conflict",
    ] {
        let error = format!("{code}: {code}");
        assert!(super::stale_commit_notice(&error, Language::English).is_some());
        assert!(super::stale_commit_notice(&error, Language::Chinese).is_some());
    }
    assert!(
        super::stale_commit_notice("git_failed: other diagnostic", Language::English).is_none()
    );
}

#[test]
fn selected_commit_payload_includes_only_selected_staged_paths_and_renames() {
    let status = status(json!([
        {"path":"old.rs","originalPath":"older.rs","indexStatus":"R","worktreeStatus":" ","untracked":false},
        {"path":"work.rs","indexStatus":" ","worktreeStatus":"M","untracked":false},
        {"path":"both.rs","indexStatus":"M","worktreeStatus":"M","untracked":false}
    ]));
    let selected = HashSet::from(["old.rs".into(), "work.rs".into(), "missing.rs".into()]);
    let payload = selected_commit_payload(&status, Some(&selected), "rename").unwrap();
    assert_eq!(payload["message"], "rename");
    assert_eq!(
        payload["selected"],
        json!([{"path":"old.rs","indexStatus":"R","originalPath":"older.rs"}])
    );
    assert_eq!(payload["expectedIndexFingerprint"], "b".repeat(64));
}

#[test]
fn selected_commit_payload_requires_a_supported_snapshot_and_staged_selection() {
    let mut status = status(
        json!([{"path":"working.rs","indexStatus":" ","worktreeStatus":"M","untracked":false}]),
    );
    assert!(
        selected_commit_payload(&status, Some(&HashSet::from(["working.rs".into()])), "x")
            .is_none()
    );
    status.selected_commit.as_mut().unwrap()["supported"] = json!(false);
    assert!(
        selected_commit_payload(&status, Some(&HashSet::from(["working.rs".into()])), "x")
            .is_none()
    );
}

#[test]
fn old_git_keeps_an_index_fingerprint_for_plain_commit_preflight() {
    let mut status = status(
        json!([{"path":"staged.rs","indexStatus":"M","worktreeStatus":" ","untracked":false}]),
    );
    let snapshot = status.selected_commit.as_mut().unwrap();
    snapshot["supported"] = json!(false);
    snapshot["gitVersion"] = json!("2.33.0");
    snapshot["unsupportedReason"] = json!("git_hook_run_unavailable");
    assert_eq!(
        staged_snapshot(&status),
        StagedSnapshot::Fingerprint("b".repeat(64))
    );
    assert!(
        selected_commit_guidance(&status, crate::Language::English)
            .unwrap()
            .contains("2.36")
    );
    assert!(
        selected_commit_guidance(&status, crate::Language::Chinese)
            .unwrap()
            .contains("2.36")
    );
}

#[test]
fn plain_commit_decision_refuses_same_status_letter_with_new_index_content() {
    let before = status(
        json!([{"path":"staged.rs","indexStatus":"M","worktreeStatus":" ","untracked":false}]),
    );
    let mut after = status(
        json!([{"path":"staged.rs","indexStatus":"M","worktreeStatus":" ","untracked":false}]),
    );
    after.selected_commit.as_mut().unwrap()["indexFingerprint"] = json!("c".repeat(64));
    let displayed = staged_snapshot(&before);
    assert_eq!(
        plain_commit_decision(&displayed, &before),
        PlainCommitDecision::Commit
    );
    assert_eq!(
        plain_commit_decision(&displayed, &after),
        PlainCommitDecision::Refresh
    );
}

#[test]
fn selected_commit_payload_deduplicates_duplicate_status_paths() {
    let status = status(json!([
        {"path":"same.rs","indexStatus":"M","worktreeStatus":" ","untracked":false},
        {"path":"same.rs","indexStatus":"M","worktreeStatus":"M","untracked":false}
    ]));
    let payload =
        selected_commit_payload(&status, Some(&HashSet::from(["same.rs".into()])), "same").unwrap();
    assert_eq!(payload["selected"].as_array().unwrap().len(), 1);
}

#[test]
fn all_staged_payload_uses_the_same_verified_snapshot() {
    let status = status(json!([
        {"path":"staged.rs","indexStatus":"M","worktreeStatus":" ","untracked":false},
        {"path":"both.rs","indexStatus":"M","worktreeStatus":"M","untracked":false},
        {"path":"working.rs","indexStatus":" ","worktreeStatus":"M","untracked":false}
    ]));
    let payload = selected_commit_payload(&status, None, "all").unwrap();
    assert_eq!(payload["message"], "all");
    assert_eq!(payload["expectedIndexFingerprint"], "b".repeat(64));
    assert_eq!(payload["selected"].as_array().unwrap().len(), 2);
    assert!(
        payload["selected"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["path"] != "working.rs")
    );
}

#[test]
fn history_and_compare_wire_dtos_use_runtime_camel_case_fields() {
    let pair: Pair =
        serde_json::from_value(json!({"oldText":"before","newText":"after","binary":false}))
            .unwrap();
    assert_eq!((&*pair.old_text, &*pair.new_text), ("before", "after"));
}

#[test]
fn comparison_fixture_preserves_merge_base_and_optional_rename() {
    let comparison: BranchCompare = serde_json::from_value(json!({
        "base": {"ref": "origin/main", "oid": "a".repeat(40)},
        "mergeBase": "b".repeat(40),
        "head": "c".repeat(40),
        "truncated": false,
        "files": [
            {"path":"renamed.rs","originalPath":"old.rs","status":"renamed","additions":3,"deletions":1,"binary":false},
            {"path":"added.rs","status":"added","additions":4,"deletions":0,"binary":false}
        ]
    }))
    .unwrap();
    assert_eq!(comparison.base.r#ref, "origin/main");
    assert_eq!(comparison.merge_base, "b".repeat(40));
    assert_eq!(comparison.head, "c".repeat(40));
    assert!(!comparison.truncated);
    assert_eq!(comparison.files[0].original_path.as_deref(), Some("old.rs"));
    assert_eq!(comparison.files[1].original_path, None);
    assert!(!comparison.files[1].counts_unknown);
}

#[test]
fn compare_params_follow_optional_runtime_contract() {
    let default = compare_files_params(&CompareState::default());
    assert_eq!(default, json!({}));
    let selected = compare_files_params(&CompareState {
        base: Some("origin/main".into()),
        committed_only: true,
    });
    assert_eq!(selected, json!({"base":"origin/main","committedOnly":true}));

    let compare = compare_diff_params(
        "new.rs".into(),
        None,
        json!({"ref":"origin/main","oid":"a".repeat(40)}),
        "b".repeat(40),
        true,
    );
    assert!(compare.get("originalPath").is_none());
    assert_eq!(compare["committedOnly"], true);
    let commit = commit_diff_params("new.rs".into(), None, "abcd".into());
    assert!(commit.get("originalPath").is_none());
}

#[test]
fn status_refresh_prunes_paths_that_changed_group() {
    let current = status(json!([
        {"path":"staged.rs","indexStatus":"M","worktreeStatus":" ","untracked":false},
        {"path":"changed.rs","indexStatus":" ","worktreeStatus":"M","untracked":false},
        {"path":"new.rs","indexStatus":"?","worktreeStatus":"?","untracked":true}
    ]));
    let (staged, changes, untracked) = status_selection_paths(&current);
    assert_eq!(staged, HashSet::from(["staged.rs".into()]));
    assert_eq!(changes, HashSet::from(["changed.rs".into()]));
    assert_eq!(untracked, HashSet::from(["new.rs".into()]));

    let mut selected_staged: HashSet<String> =
        HashSet::from(["staged.rs".into(), "changed.rs".into()]);
    let mut selected_changes: HashSet<String> =
        HashSet::from(["staged.rs".into(), "changed.rs".into()]);
    let mut selected_untracked: HashSet<String> =
        HashSet::from(["new.rs".into(), "changed.rs".into()]);
    selected_staged.retain(|path| staged.contains(path));
    selected_changes.retain(|path| changes.contains(path));
    selected_untracked.retain(|path| untracked.contains(path));
    assert_eq!(selected_staged, HashSet::from(["staged.rs".into()]));
    assert_eq!(selected_changes, HashSet::from(["changed.rs".into()]));
    assert_eq!(selected_untracked, HashSet::from(["new.rs".into()]));
}

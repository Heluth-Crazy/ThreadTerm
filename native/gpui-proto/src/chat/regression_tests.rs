//! Receipt-state regressions for the chat bugs in the parity brief.
//!
//! These deliberately exercise the small transitions used by the async receipt
//! handlers. Transport timing is incidental: the important contract is that a
//! late receipt cannot replace newer user state.

use super::queue::{RemoveFailure, remove_failure};
use super::{DraftRestoreAction, PendingSend, draft_restore_action, group_delivery_parts, retry_params, transcript_reveal_fraction, unseen_older_items};
use std::collections::HashSet;
use threadterm_client::protocol::ChatItem;

fn item(id: &str) -> ChatItem {
    ChatItem {
        id: id.into(),
        role: "user".into(),
        parts: Vec::new(),
        created_at: String::new(),
        turn_id: None,
        elapsed_ms: None,
        turn_status: None,
        turn_origin: None,
        turn_model: None,
        turn_usage: None,
        turn_review: None,
    }
}

#[test]
fn late_draft_after_user_clears_editor_offers_restore() {
    // The old implementation restored "saved" here because it only checked
    // whether the editor was non-empty, losing the deliberate clear.
    assert_eq!(draft_restore_action(true, "", "saved"), DraftRestoreAction::Offer);
}

#[test]
fn initial_draft_restores_when_editor_has_not_been_edited() {
    assert_eq!(draft_restore_action(false, "", "saved"), DraftRestoreAction::Set);
    assert_eq!(draft_restore_action(false, "saved", "saved"), DraftRestoreAction::None);
}

#[test]
fn older_page_dedupes_overlap_without_reordering_the_page() {
    // A boundary page can repeat the first item of the visible transcript.
    // The retained old turn key is then used by `finish_earlier_page` as the
    // list anchor after its rebuild.
    let existing = vec![item("split-first"), item("newest")];
    let older = unseen_older_items(&existing, vec![item("oldest"), item("middle"), item("split-first")]);
    assert_eq!(older.into_iter().map(|item| item.id).collect::<Vec<_>>(), vec!["oldest".to_owned(), "middle".to_owned()]);
}

#[test]
fn failed_send_merges_the_submitted_and_newer_drafts() {
    // This is the same merge used by `finish_send_receipt` ->
    // `restore_failed_send`: typing while the request is outstanding survives.
    assert_eq!(super::attachments::join_drafts("sent text", "next draft"), "sent text\n\nnext draft");
}

#[test]
fn retry_reuses_the_exact_payload_and_operation_id() {
    let pending = PendingSend {
        display: "original draft".into(),
        text: "serialized original".into(),
        images: Vec::new(),
        mentions: Vec::new(),
        context_ids: HashSet::new(),
        queued: false,
        resume: false,
        operation_id: "same-operation".into(),
        epoch: 7,
        uncertain: true,
        error: "transport closed".into(),
    };
    let body = retry_params("session-a", &pending, 7);
    assert_eq!(body["sessionId"], "session-a");
    assert_eq!(body["text"], "serialized original");
    assert_eq!(body["operationId"], "same-operation");
    assert_eq!(body["leaseEpoch"], 7);
}

#[test]
fn failed_withdrawal_keeps_a_retryable_queue_row() {
    assert_eq!(remove_failure(Some("transport_failed"), "offline"), RemoveFailure::Retry);
}

#[test]
fn withdrawal_races_explain_that_the_prompt_already_left_queue() {
    assert_eq!(remove_failure(Some("queue_item_sending"), "too late"), RemoveFailure::AlreadySending);
    assert_eq!(remove_failure(Some("queue_item_not_found"), "too late"), RemoveFailure::AlreadyGone);
}

#[test]
fn initial_group_delivery_header_is_folded_without_hiding_the_human_message() {
    let source = "[Group chat]\nYou are @build. Members: @build, @review. Shared folder: D:/work\nRules\n\nPlease review the latest change.";
    assert_eq!(
        group_delivery_parts(source),
        Some((
            "[Group chat]\nYou are @build. Members: @build, @review. Shared folder: D:/work\nRules",
            "Please review the latest change."
        ))
    );
    assert!(group_delivery_parts("Follow-up: check the test result.").is_none());
}

#[test]
fn catalogue_jump_targets_a_late_sentence_inside_a_long_multi_item_turn() {
    let parse = |value| serde_json::from_value(value).unwrap();
    let long_first = "first ".repeat(800);
    let long_last = format!("{}needle at the end", "last ".repeat(800));
    let items = vec![
        parse(serde_json::json!({"id":"u","role":"user","parts":[{"type":"text","text":"question"}]})),
        parse(serde_json::json!({"id":"a1","role":"assistant","parts":[{"type":"text","text":long_first}]})),
        parse(serde_json::json!({"id":"a2","role":"assistant","parts":[{"type":"text","text":long_last}]})),
    ];
    let fraction = transcript_reveal_fraction(&items, "a2", "needle", false).unwrap();
    assert!(fraction > 0.9, "late result should reveal near turn end: {fraction}");
}

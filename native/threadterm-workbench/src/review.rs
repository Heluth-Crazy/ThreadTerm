//! The standalone Git review sidebar used by the shell's Git view.
mod verification;

use crate::{
    Language, Scope, WorkbenchTheme,
    git::{
        PlainCommitDecision, branch_pair, commit_snapshot, plain_commit_decision,
        selected_commit_guidance, selected_commit_payload, staged_changes, staged_snapshot,
    },
    icons::optical::file_row_icon,
    model::{Change, Group, Pair, Review, ReviewFiles, Status},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Styled,
    assets::IconName,
    component::{
        Disableable, Icon, Sizable,
        button::{Button, ButtonVariants},
        input::{InputEvent, Textarea, TextareaState},
    },
    *,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use similar::{ChangeTag, TextDiff};
use std::collections::{HashMap, HashSet, VecDeque};
use threadterm_client::{
    Client,
    protocol::{RuntimeEvent, Session},
};
use threadterm_mac as mac;

/// Covers the tallest supported review viewport plus a small scroll cushion.
/// Later rows load when they receive pointer or keyboard focus.
const BRANCH_SUMMARY_PREPAINT: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReviewScope {
    ThisTurn,
    ThisSession,
    #[default]
    WorkingTree,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Verification {
    pub command: Option<String>,
    pub result: Option<String>,
    pub time: Option<String>,
    pub changed_after_run: usize,
    pub freshness_unknown: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewEvent {
    OpenDiff { path: String, scope: String },
    IndexChanged { path: String, staged: bool, open_diff: bool },
    Rerun { entry_id: String },
    ShowHistory,
    Sync,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitError {
    pub(crate) summary: String,
    pub(crate) detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CheckpointRange {
    from: String,
    to: Option<String>,
}

impl CheckpointRange {
    fn params(&self, session_id: &str) -> Value {
        let mut value = json!({"sessionId": session_id, "from": self.from});
        if let Some(to) = self.to.as_ref() {
            value["to"] = json!(to);
        }
        value
    }

    fn diff_scope(&self) -> String {
        self.to.as_ref().map_or_else(
            || format!("checkpoint:{}", self.from),
            |to| format!("checkpoint:{}:{to}", self.from),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BranchSummary {
    added: usize,
    removed: usize,
    binary: bool,
}

struct StageMove {
    previous: Change,
    staged: bool,
    open_diff: bool,
}

impl StageMove {
    fn project(&self, change: &mut Change) {
        if self.staged {
            change.index_status = match (change.index_status.as_str(), change.worktree_status.as_str()) {
                ("A", "D") => " ".into(),
                ("A", _) => "A".into(),
                _ if change.untracked => "A".into(),
                (_, working) => working.into(),
            };
            change.worktree_status = " ".into();
            change.untracked = false;
        } else {
            if change.index_status == "A" && change.worktree_status == "D" {
                change.worktree_status = " ".into();
            } else if change.worktree_status == " " {
                change.worktree_status = change.index_status.clone();
            }
            change.untracked = change.index_status == "A" && change.worktree_status != " ";
            change.index_status = " ".into();
        }
    }

    fn scope(staged: bool) -> &'static str {
        if staged { "staged" } else { "unstaged" }
    }
}

fn working_diff_scope(change: &Change, preferred: &str) -> Option<&'static str> {
    let groups = change.groups();
    let staged = groups.contains(&Group::Staged);
    let working = groups.iter().any(|group| *group != Group::Staged);
    match (staged, working) {
        (true, true) => Some(StageMove::scope(preferred == "staged")),
        (true, false) => Some("staged"),
        (false, true) => Some("unstaged"),
        (false, false) => None,
    }
}

/// A live GPUI entity. It owns all Git reads and mutations for the sidebar;
/// the shell only routes navigation events into the content pane.
pub struct ReviewView {
    client: Client,
    scope: Scope,
    session_id: String,
    lang: Language,
    theme: WorkbenchTheme,
    selected_scope: ReviewScope,
    verification: Verification,
    run_entry_id: Option<String>,
    status: Option<Status>,
    selected_staged: HashSet<String>,
    status_fresh: bool,
    status_refresh_failed: bool,
    review: Option<Review>,
    /// The newest labelled turn returned by `review.list`.
    latest_turn_range: Option<CheckpointRange>,
    /// A historical footer supplies an exact immutable checkpoint pair. Keep
    /// it separate from the latest turn so ordinary Git navigation can reset
    /// back to the live session without losing the user's intent mid-refresh.
    pinned_turn_range: Option<CheckpointRange>,
    turn_range: Option<CheckpointRange>,
    session_range: Option<CheckpointRange>,
    turn_files: Option<ReviewFiles>,
    session_files: Option<ReviewFiles>,
    turn_files_failed: bool,
    session_files_failed: bool,
    branch_summaries: HashMap<String, BranchSummary>,
    branch_summary_queue: VecDeque<Change>,
    branch_summary_pending: HashSet<String>,
    branch_summary_worker: Option<u64>,
    message: Entity<TextareaState>,
    clear_message: Option<(String, u64)>,
    message_revision: u64,
    active_row: usize,
    active_group: Group,
    row_scroll: ScrollHandle,
    focus: FocusHandle,
    busy: bool,
    stage_move: Option<StageMove>,
    sequence: u64,
    tickets: HashMap<String, u64>,
    error: Option<GitError>,
    show_details: bool,
    checkpoint_error: Option<GitError>,
    show_checkpoint_details: bool,
    review_menu_open: bool,
    review_menu_anchor: mac::MenuTrigger,
    review_menu_opener: FocusHandle,
    review_menu_items: [FocusHandle; 2],
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ReviewEvent> for ReviewView {}

impl ReviewView {
    pub fn new(
        client: Client,
        scope: Scope,
        session_id: impl Into<String>,
        lang: Language,
        theme: WorkbenchTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = if lang == Language::Chinese {
            "输入提交说明"
        } else {
            "Enter a commit message"
        };
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(placeholder)
                .rows(2)
        });
        let subscriptions =
            vec![
                cx.subscribe_in(&message, window, |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.message_revision = this.message_revision.wrapping_add(1);
                        cx.notify();
                    }
                }),
            ];
        let mut view = Self {
            client,
            scope,
            session_id: session_id.into(),
            lang,
            theme,
            selected_scope: ReviewScope::WorkingTree,
            verification: Verification::default(),
            run_entry_id: None,
            status: None,
            selected_staged: HashSet::new(),
            status_fresh: false,
            status_refresh_failed: false,
            review: None,
            latest_turn_range: None,
            pinned_turn_range: None,
            turn_range: None,
            session_range: None,
            turn_files: None,
            session_files: None,
            turn_files_failed: false,
            session_files_failed: false,
            branch_summaries: HashMap::new(),
            branch_summary_queue: VecDeque::new(),
            branch_summary_pending: HashSet::new(),
            branch_summary_worker: None,
            message,
            clear_message: None,
            message_revision: 0,
            active_row: 0,
            active_group: Group::Changes,
            row_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            busy: false,
            stage_move: None,
            sequence: 0,
            tickets: HashMap::new(),
            error: None,
            show_details: false,
            checkpoint_error: None,
            show_checkpoint_details: false,
            review_menu_open: false,
            review_menu_anchor: mac::MenuTrigger::default(),
            review_menu_opener: cx.focus_handle(),
            review_menu_items: [cx.focus_handle(), cx.focus_handle()],
            _subscriptions: subscriptions,
        };
        view.refresh(cx);
        view
    }

    pub fn set_session(&mut self, session_id: impl Into<String>, cx: &mut Context<Self>) {
        let next = session_id.into();
        if self.session_id == next {
            return;
        }
        self.session_id = next;
        self.tickets.clear();
        self.status = None;
        self.selected_staged.clear();
        self.status_fresh = false;
        self.status_refresh_failed = false;
        self.review = None;
        self.latest_turn_range = None;
        self.pinned_turn_range = None;
        self.turn_range = None;
        self.session_range = None;
        self.turn_files = None;
        self.session_files = None;
        self.turn_files_failed = false;
        self.session_files_failed = false;
        self.verification = Verification::default();
        self.run_entry_id = None;
        self.busy = false;
        self.selected_scope = ReviewScope::WorkingTree;
        self.checkpoint_error = None;
        self.show_checkpoint_details = false;
        self.refresh(cx);
    }

    pub fn set_verification(&mut self, verification: Verification, cx: &mut Context<Self>) {
        self.verification = verification;
        cx.notify();
    }

    pub fn set_theme(&mut self, theme: WorkbenchTheme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_client(&mut self, client: Client, cx: &mut Context<Self>) {
        self.client = client;
        self.tickets.clear();
        self.busy = false;
        self.status_fresh = false;
        self.status_refresh_failed = false;
        self.selected_staged.clear();
        self.refresh(cx);
    }

    /// Runtime updates are filtered to the review's session or worktree.
    /// Keeping the filter here lets each retained panel review refresh without
    /// forcing its shell host to understand checkpoint state.
    pub fn on_runtime_event(
        &mut self,
        event: &RuntimeEvent,
        run: Option<(&Session, &str)>,
        cx: &mut Context<Self>,
    ) {
        let data = &event.data;
        let session_update = data["sessionId"].as_str() == Some(&self.session_id)
            && matches!(
                event.event.as_str(),
                "state.changed" | "session.status" | "review.changed"
            );
        let git_update = event.event == "state.changed"
            && data["kind"].as_str() == Some("git")
            && data["projectId"].as_str() == Some(&self.scope.project_id)
            && data["worktreePath"].as_str().unwrap_or("")
                == self.scope.worktree_path.as_deref().unwrap_or("");
        // Quick Launch reports its own terminal session ID. Verification belongs to
        // the worktree and can be on screen in a different conversation.
        let verification_update = run.is_some_and(|(session, project_root)| {
            session.project_id.as_deref() == Some(&self.scope.project_id)
                && verification::directory_key(
                    session.worktree_path.as_deref().unwrap_or(project_root),
                ) == verification::directory_key(
                    self.scope.worktree_path.as_deref().unwrap_or(project_root),
                )
        });
        if session_update || git_update || verification_update {
            self.refresh(cx);
        }
    }

    /// Restores keyboard control when the shell switches back to the Git
    /// sidebar and keeps the current file row in view.
    pub fn focus_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.row_scroll
            .scroll_to_item(self.active_row + self.row_offset());
        cx.notify();
    }

    /// Opens the general Git review entry points at the working-tree scope.
    /// This deliberately resets a prior checkpoint selection: header and
    /// sidebar Git both describe the current working tree, not a past turn.
    pub fn select_working_tree(&mut self, cx: &mut Context<Self>) {
        self.pinned_turn_range = None;
        if self.turn_range != self.latest_turn_range {
            self.turn_range = self.latest_turn_range.clone();
            self.refresh_checkpoint_scope(ReviewScope::ThisTurn, cx);
        }
        self.select_scope(ReviewScope::WorkingTree, cx);
    }

    pub fn select_this_session(&mut self, cx: &mut Context<Self>) {
        self.select_scope(ReviewScope::ThisSession, cx);
    }

    /// Selects the turn-specific review link. It is safe to call while the
    /// checkpoint list is still loading: `apply_review_ranges` retains this
    /// selection when a labelled turn arrives, or falls back to 本会话 when it
    /// does not, so a footer can never invent a turn.
    pub fn select_this_turn(&mut self, cx: &mut Context<Self>) {
        self.select_scope(ReviewScope::ThisTurn, cx);
    }

    /// Opens the immutable checkpoint pair attached to a historical turn
    /// footer. Unlike `select_this_turn`, this never follows a newer turn
    /// reported by a later refresh.
    pub fn select_turn_range(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let range = CheckpointRange {
            from: from.to_owned(),
            to: Some(to.to_owned()),
        };
        if self.pinned_turn_range.as_ref() != Some(&range) {
            self.pinned_turn_range = Some(range.clone());
            self.turn_range = Some(range);
            self.refresh_checkpoint_scope(ReviewScope::ThisTurn, cx);
        }
        self.select_scope(ReviewScope::ThisTurn, cx);
    }

    pub fn branch_paths(&self) -> Vec<String> {
        self.status
            .as_ref()
            .map(|status| {
                let mut seen = HashSet::new();
                status
                    .changes
                    .iter()
                    .map(|change| change.path.clone())
                    .filter(|path| seen.insert(path.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn t(&self, en: &'static str, zh: &'static str) -> &'static str {
        if self.lang == Language::Chinese {
            zh
        } else {
            en
        }
    }

    fn params(&self, extra: Value) -> Value {
        self.scope.params(extra)
    }

    fn next_ticket(&mut self, key: &str) -> u64 {
        self.sequence += 1;
        self.tickets.insert(key.to_owned(), self.sequence);
        self.sequence
    }

    fn set_error(&mut self, detail: String) {
        let summary = if detail.contains("file_too_large") {
            self.t(
                "This file is too large to compare here. Open it in the editor to inspect it.",
                "文件过大，无法在此比较。请在编辑器中打开文件查看。",
            )
            .to_owned()
        } else if self.lang == Language::Chinese {
            "Git 操作失败。请查看详情并重试。".to_owned()
        } else {
            compact_git_error(&detail).unwrap_or_else(|| "Git operation failed. See Details and retry.".to_owned())
        };
        self.error = Some(GitError { summary, detail });
        self.show_details = false;
    }

    fn request<T: DeserializeOwned + 'static>(
        &mut self,
        key: impl Into<String>,
        method: &'static str,
        params: Value,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let key = key.into();
        let ticket = self.next_ticket(&key);
        let client = self.client.clone();
        cx.spawn(async move |weak, cx| {
            let result = client.call::<T>(method, params).await;
            let _ = weak.update(cx, |this, cx| {
                if this.tickets.get(&key) != Some(&ticket) {
                    return;
                }
                this.tickets.remove(&key);
                if key == "commit-all" {
                    this.busy = false;
                }
                match result {
                    Ok(value) => apply(this, value, cx),
                    Err(error) => match key.as_str() {
                        "status" => {
                            this.status_fresh = false;
                            this.status_refresh_failed = true;
                            this.error = Some(GitError {
                                summary: this
                                    .t(
                                        "The staged list could not be refreshed.",
                                        "暂存清单未能刷新。",
                                    )
                                    .into(),
                                detail: error.to_string(),
                            });
                            this.show_details = false;
                        }
                        "turn-files" => {
                            this.turn_files = Some(ReviewFiles { files: Vec::new() });
                            this.turn_files_failed = true;
                            this.set_error(error.to_string());
                        }
                        "session-files" => {
                            this.session_files = Some(ReviewFiles { files: Vec::new() });
                            this.session_files_failed = true;
                            this.set_error(error.to_string());
                        }
                        "commit-all" => {
                            this.error = Some(GitError {
                                summary: this
                                    .t(
                                        "The staged list could not be refreshed. Retry before committing.",
                                        "暂存清单未能刷新；请重试后再提交。",
                                    )
                                    .into(),
                                detail: error.to_string(),
                            });
                            this.show_details = false;
                        }
                        _ => this.set_error(error.to_string()),
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn mutation(
        &mut self,
        method: &'static str,
        params: Value,
        apply: impl FnOnce(&mut Self, Value, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let key = "mutation".to_owned();
        let ticket = self.next_ticket(&key);
        let client = self.client.clone();
        cx.spawn(async move |weak, cx| {
            let result = client.request(method, params).await;
            let _ = weak.update(cx, |this, cx| {
                if this.tickets.get(&key) != Some(&ticket) {
                    return;
                }
                this.tickets.remove(&key);
                this.busy = false;
                match result {
                    Ok(value) => apply(this, value, cx),
                    Err(error) => {
                        if let Some(stage_move) = this.stage_move.take()
                            && let Some(change) = this.status.as_mut().and_then(|status| {
                                status.changes.iter_mut().find(|change| change.path == stage_move.previous.path)
                            })
                        {
                            *change = stage_move.previous;
                        }
                        let detail = error.to_string();
                        if let Some(summary) = crate::git::stale_commit_notice(&detail, this.lang) {
                            this.refresh(cx);
                            this.error = Some(GitError {
                                summary: summary.into(),
                                detail: error.message,
                            });
                        } else {
                            this.set_error(detail);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh_verification(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let key = "verification".to_owned();
        let ticket = self.next_ticket(&key);
        let client = self.client.clone();
        let scope = self.scope.clone();
        let lang = self.lang;
        let read = cx
            .background_executor()
            .spawn(async move { verification::read(client, scope, paths, lang).await });
        cx.spawn(async move |weak, cx| {
            let result = read.await;
            let _ = weak.update(cx, |this, cx| {
                if this.tickets.get(&key) != Some(&ticket) {
                    return;
                }
                this.tickets.remove(&key);
                match result {
                    Ok((verification, entry_id)) => {
                        this.verification = verification;
                        this.run_entry_id = entry_id;
                    }
                    Err(error) => this.set_error(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.show_details = false;
        self.status_fresh = false;
        self.status_refresh_failed = false;
        self.invalidate_branch_summaries();
        self.checkpoint_error = None;
        self.show_checkpoint_details = false;
        self.turn_files_failed = false;
        self.session_files_failed = false;
        self.request(
            "status",
            "git.status",
            self.params(json!({})),
            |this, mut status: Status, cx| {
                if let Some(stage_move) = &this.stage_move
                    && let Some(change) = status.changes.iter_mut().find(|change| change.path == stage_move.previous.path)
                    && change.groups().iter().any(|group| match group {
                        Group::Staged => !stage_move.staged,
                        Group::Changes | Group::Untracked => stage_move.staged,
                        Group::Conflicts => false,
                    })
                {
                    stage_move.project(change);
                }
                let paths = status
                    .changes
                    .iter()
                    .flat_map(|change| {
                        std::iter::once(change.path.clone())
                            .chain(change.original_path.iter().cloned())
                    })
                    .collect();
                let staged = staged_changes(&status)
                    .map(|change| change.path.as_str())
                    .collect::<HashSet<_>>();
                this.selected_staged
                    .retain(|path| staged.contains(path.as_str()));
                this.status = Some(status);
                this.status_fresh = true;
                this.status_refresh_failed = false;
                this.refresh_verification(paths, cx);
            },
            cx,
        );
        self.request(
            "review",
            "review.list",
            json!({"sessionId": self.session_id}),
            |this, review: Review, cx| {
                this.checkpoint_error = checkpoint_git_error(&review);
                this.apply_review_ranges(&review, cx);
                this.review = Some(review);
            },
            cx,
        );
    }

    fn apply_review_ranges(&mut self, review: &Review, cx: &mut Context<Self>) {
        let (turn, session) = checkpoint_ranges(review);
        self.latest_turn_range = turn;
        self.turn_range = active_turn_range(
            self.pinned_turn_range.as_ref(),
            self.latest_turn_range.as_ref(),
        );
        self.session_range = session;
        if self.turn_range.is_none() && self.selected_scope == ReviewScope::ThisTurn {
            self.selected_scope = ReviewScope::ThisSession;
        }
        self.refresh_checkpoint_scope(ReviewScope::ThisTurn, cx);
        self.refresh_checkpoint_scope(ReviewScope::ThisSession, cx);
    }

    fn refresh_checkpoint_scope(&mut self, scope: ReviewScope, cx: &mut Context<Self>) {
        let (key, range) = match scope {
            ReviewScope::ThisTurn => ("turn-files", self.turn_range.clone()),
            ReviewScope::ThisSession => ("session-files", self.session_range.clone()),
            ReviewScope::WorkingTree => return,
        };
        self.tickets.remove(key);
        match scope {
            ReviewScope::ThisTurn => {
                self.turn_files = None;
                self.turn_files_failed = false;
            }
            ReviewScope::ThisSession => {
                self.session_files = None;
                self.session_files_failed = false;
            }
            ReviewScope::WorkingTree => {}
        }
        let Some(range) = range else {
            let empty = ReviewFiles { files: Vec::new() };
            match scope {
                ReviewScope::ThisTurn => self.turn_files = Some(empty),
                ReviewScope::ThisSession => self.session_files = Some(empty),
                ReviewScope::WorkingTree => {}
            }
            return;
        };
        self.request(
            key,
            "review.changes",
            range.params(&self.session_id),
            move |this, files: ReviewFiles, _| match scope {
                ReviewScope::ThisTurn => this.turn_files = Some(files),
                ReviewScope::ThisSession => this.session_files = Some(files),
                ReviewScope::WorkingTree => {}
            },
            cx,
        );
    }

    fn invalidate_branch_summaries(&mut self) {
        self.tickets.remove("branch-diffs");
        self.branch_summaries.clear();
        self.branch_summary_queue.clear();
        self.branch_summary_pending.clear();
        self.branch_summary_worker = None;
    }

    fn prepaint_branch_summaries(&mut self, cx: &mut Context<Self>) {
        if self.selected_scope != ReviewScope::WorkingTree
            || !self.status_fresh
            || self.tickets.contains_key("branch-diffs")
        {
            return;
        }
        let Some(status) = &self.status else { return };
        let changes = status
            .changes
            .iter()
            .take(BRANCH_SUMMARY_PREPAINT)
            .cloned()
            .collect::<Vec<_>>();
        let ticket = self.next_ticket("branch-diffs");
        for change in changes {
            self.queue_branch_summary(change, ticket, cx);
        }
    }

    fn queue_branch_summary(&mut self, change: Change, ticket: u64, cx: &mut Context<Self>) {
        if self.selected_scope != ReviewScope::WorkingTree
            || self.tickets.get("branch-diffs") != Some(&ticket)
            || self.branch_summaries.contains_key(&change.path)
            || !self.branch_summary_pending.insert(change.path.clone())
        {
            return;
        }
        self.branch_summary_queue.push_back(change);
        if self.branch_summary_worker == Some(ticket) {
            return;
        }
        self.branch_summary_worker = Some(ticket);
        let client = self.client.clone();
        let scope = self.scope.clone();
        let background = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            loop {
                let change = weak
                    .update(cx, |this, _| {
                        if this.selected_scope != ReviewScope::WorkingTree
                            || this.tickets.get("branch-diffs") != Some(&ticket)
                        {
                            if this.branch_summary_worker == Some(ticket) {
                                this.branch_summary_worker = None;
                            }
                            return None;
                        }
                        let next = this.branch_summary_queue.pop_front();
                        if next.is_none() && this.branch_summary_worker == Some(ticket) {
                            this.branch_summary_worker = None;
                        }
                        next
                    })
                    .ok()
                    .flatten();
                let Some(change) = change else {
                    return;
                };
                let path = change.path.clone();
                let pair = branch_pair(
                    client.clone(),
                    scope.clone(),
                    path.clone(),
                    change.original_path,
                )
                .await;
                let result = match pair {
                    Ok(pair) => Ok(background.spawn(async move { branch_summary(&pair) }).await),
                    Err(error) => Err(error),
                };
                let current = weak
                    .update(cx, |this, cx| {
                        if this.selected_scope != ReviewScope::WorkingTree
                            || this.tickets.get("branch-diffs") != Some(&ticket)
                        {
                            return false;
                        }
                        this.branch_summary_pending.remove(&path);
                        match result {
                            Ok(summary) => {
                                this.branch_summaries.insert(path, summary);
                            }
                            Err(error) => this.set_error(error.to_string()),
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
        })
        .detach();
    }

    fn queue_branch_path(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(ticket) = self.tickets.get("branch-diffs").copied() else {
            return;
        };
        let Some(change) = self.status.as_ref().and_then(|status| {
            status
                .changes
                .iter()
                .find(|change| change.path == path)
                .cloned()
        }) else {
            return;
        };
        self.queue_branch_summary(change, ticket, cx);
    }

    fn select_scope(&mut self, scope: ReviewScope, cx: &mut Context<Self>) {
        self.selected_scope = scope;
        if scope != ReviewScope::WorkingTree {
            self.invalidate_branch_summaries();
        }
        self.active_row = 0;
        self.row_scroll.scroll_to_item(self.row_offset());
        cx.notify();
    }

    fn row_offset(&self) -> usize {
        3 + usize::from(
            self.verification.changed_after_run > 0 || self.verification.freshness_unknown,
        ) + usize::from(self.checkpoint_error.is_some())
    }

    fn visible_row_count(&self) -> usize {
        if self.selected_scope == ReviewScope::WorkingTree {
            return self
                .status
                .as_ref()
                .map_or(0, |status| status.changes.len());
        }
        self.files_for(self.selected_scope)
            .map_or(0, |files| files.files.len())
    }

    fn move_active(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.visible_row_count();
        if count == 0 {
            return;
        }
        self.active_row =
            (self.active_row as isize + delta).clamp(0, count.saturating_sub(1) as isize) as usize;
        if self.selected_scope == ReviewScope::WorkingTree
            && let Some(path) = self
                .status
                .as_ref()
                .and_then(|status| status.changes.get(self.active_row))
                .map(|change| change.path.clone())
        {
            self.queue_branch_path(&path, cx);
        }
        self.row_scroll
            .scroll_to_item(self.active_row + self.row_offset());
        cx.notify();
    }

    fn open_active(&mut self, cx: &mut Context<Self>) {
        let selected = if self.selected_scope == ReviewScope::WorkingTree {
            self.status
                .as_ref()
                .and_then(|status| status.changes.get(self.active_row))
                .map(|change| {
                    (
                        change.path.clone(),
                        if self.active_group == Group::Staged {
                            "staged".into()
                        } else {
                            "unstaged".into()
                        },
                    )
                })
        } else {
            self.range_for(self.selected_scope).and_then(|range| {
                let file = self
                    .files_for(self.selected_scope)?
                    .files
                    .get(self.active_row)?;
                Some((file.path.clone(), range.diff_scope()))
            })
        };
        if let Some((path, scope)) = selected {
            self.open_diff(path, scope, cx);
        }
    }

    fn open_diff(&mut self, path: String, scope: String, cx: &mut Context<Self>) {
        if let Some(stage_move) = self.stage_move.as_mut().filter(|stage_move| {
            stage_move.previous.path == path && matches!(scope.as_str(), "staged" | "unstaged")
        }) {
            stage_move.open_diff = true;
            return;
        }
        if matches!(scope.as_str(), "staged" | "unstaged") {
            let Some(current) = self.status.as_ref()
                .and_then(|status| status.changes.iter().find(|change| change.path == path))
                .and_then(|change| working_diff_scope(change, &scope)) else { return; };
            cx.emit(ReviewEvent::OpenDiff { path, scope: current.into() });
        } else {
            cx.emit(ReviewEvent::OpenDiff { path, scope });
        }
    }

    fn stage(&mut self, path: String, currently_staged: bool, cx: &mut Context<Self>) {
        if self.busy || self.selected_scope != ReviewScope::WorkingTree || !self.status_fresh {
            return;
        }
        let Some((index, change)) = self.status.as_mut().and_then(|status| {
            status.changes.iter_mut().enumerate().find(|(_, change)| change.path == path)
        }) else { return; };
        let stage_move = StageMove { previous: change.clone(), staged: !currently_staged, open_diff: false };
        stage_move.project(change);
        self.active_row = index;
        if let Some(group) = change.groups().first() {
            self.active_group = *group;
        }
        self.stage_move = Some(stage_move);
        let method = if currently_staged {
            "git.unstage"
        } else {
            "git.stage"
        };
        self.mutation(
            method,
            self.params(json!({
                "paths": [path],
                "operationId": uuid::Uuid::new_v4().to_string()
            })),
            |this, _, cx| {
                if let Some(stage_move) = this.stage_move.take() {
                    cx.emit(ReviewEvent::IndexChanged {
                        path: stage_move.previous.path,
                        staged: stage_move.staged,
                        open_diff: stage_move.open_diff,
                    });
                }
                this.refresh(cx);
            },
            cx,
        );
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.selected_scope != ReviewScope::WorkingTree {
            self.error = Some(GitError {
                summary: self
                    .t(
                        "Historical ranges are read-only. Open the working tree to commit.",
                        "历史范围为只读；请到工作区提交。",
                    )
                    .into(),
                detail: String::new(),
            });
            cx.notify();
            return;
        }
        if !self.status_fresh {
            self.error = Some(GitError {
                summary: self
                    .t(
                        "The staged list could not be refreshed. Retry before committing.",
                        "暂存清单未能刷新；请重试后再提交。",
                    )
                    .into(),
                detail: String::new(),
            });
            cx.notify();
            return;
        }
        let draft = self.message.read(cx).value().to_string();
        let message = draft.trim().to_owned();
        if message.is_empty() {
            self.error = Some(GitError {
                summary: self.t("Enter a commit message.", "请输入提交说明。").into(),
                detail: String::new(),
            });
            cx.notify();
            return;
        }
        let Some(status) = self.status.as_ref() else {
            return;
        };
        if self.selected_staged.is_empty() {
            self.commit_all_staged(draft, message, cx);
            return;
        }
        let Some((method, mut payload)) =
            commit_request(status, Some(&self.selected_staged), &message)
        else {
            self.error = Some(GitError {
                summary: selected_commit_guidance(status, self.lang)
                    .unwrap_or_else(|| {
                        self.t(
                            "Selected commits are unavailable for this repository.",
                            "此仓库无法提交所选文件。",
                        )
                    })
                    .into(),
                detail: status
                    .selected_commit
                    .as_ref()
                    .and_then(|snapshot| snapshot["unsupportedReason"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
            });
            cx.notify();
            return;
        };
        let submitted_revision = self.message_revision;
        payload["operationId"] = json!(uuid::Uuid::new_v4().to_string());
        let submitted = draft;
        self.mutation(
            method,
            self.params(payload),
            move |this, _, cx| {
                this.selected_staged.clear();
                this.clear_message = Some((submitted, submitted_revision));
                this.refresh(cx);
            },
            cx,
        );
    }

    fn commit_all_staged(&mut self, draft: String, message: String, cx: &mut Context<Self>) {
        let Some(status) = self.status.as_ref() else {
            return;
        };
        if staged_changes(status).next().is_none() {
            return;
        }
        let displayed = staged_snapshot(status);
        let status_params = self.params(json!({}));
        let commit_params = self.params(json!({
            "message": message,
            "operationId": uuid::Uuid::new_v4().to_string()
        }));
        let submitted_revision = self.message_revision;
        self.busy = true;
        self.error = None;
        self.request(
            "commit-all",
            "git.status",
            status_params,
            move |this, refreshed: Status, cx| {
                if plain_commit_decision(&displayed, &refreshed) == PlainCommitDecision::Refresh {
                    let staged = staged_changes(&refreshed)
                        .map(|change| change.path.as_str())
                        .collect::<HashSet<_>>();
                    this.selected_staged
                        .retain(|path| staged.contains(path.as_str()));
                    this.status = Some(refreshed);
                    this.status_fresh = true;
                    this.error = Some(GitError {
                        summary: this
                            .t(
                                "The staged list changed. Review the refreshed files and retry.",
                                "暂存清单已变更，请核对刷新后的文件并重试。",
                            )
                            .into(),
                        detail: String::new(),
                    });
                    return;
                }
                let submitted = draft;
                this.mutation(
                    "git.commit",
                    commit_params,
                    move |this, _, cx| {
                        this.selected_staged.clear();
                        this.clear_message = Some((submitted, submitted_revision));
                        this.refresh(cx);
                    },
                    cx,
                );
            },
            cx,
        );
    }

    fn files_for(&self, scope: ReviewScope) -> Option<&ReviewFiles> {
        match scope {
            ReviewScope::ThisTurn => self.turn_files.as_ref(),
            ReviewScope::ThisSession => self.session_files.as_ref(),
            ReviewScope::WorkingTree => None,
        }
    }

    fn files_failed(&self, scope: ReviewScope) -> bool {
        match scope {
            ReviewScope::ThisTurn => self.turn_files_failed,
            ReviewScope::ThisSession => self.session_files_failed,
            ReviewScope::WorkingTree => false,
        }
    }

    fn range_for(&self, scope: ReviewScope) -> Option<&CheckpointRange> {
        match scope {
            ReviewScope::ThisTurn => self.turn_range.as_ref(),
            ReviewScope::ThisSession => self.session_range.as_ref(),
            ReviewScope::WorkingTree => None,
        }
    }

    fn jump_to_working_tree(&mut self, path: &str, cx: &mut Context<Self>) {
        self.select_working_tree(cx);
        if let Some(index) = self
            .status
            .as_ref()
            .and_then(|status| status.changes.iter().position(|change| change.path == path))
        {
            self.active_row = index;
            self.row_scroll.scroll_to_item(index + self.row_offset());
        }
        cx.notify();
    }

    fn row(&self, id: String, active: bool) -> Stateful<Div> {
        let id = SharedString::from(id);
        mac::list_row(id.clone(), (&self.theme).into(), active)
            .accessibility_id(id)
            .w_full()
            .h(px(26.))
    }

    fn file_label(&self, path: &str, window: &Window) -> Div {
        // Review's small Button content paints half a raster pixel below its
        // shaped ink centre (measured as half-open pixel bounds). Keep this
        // correction local: Explorer and Search have different row geometry.
        let icon = file_row_icon(path, path, &self.theme, px(-0.5), window);
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(9.))
            .text_size(px(13.))
            .child(icon)
            .child(div().min_w_0().truncate().child(path.to_owned()))
    }

    fn stage_button(
        &self,
        path: String,
        staged: bool,
        partial: bool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::base::Button {
        let id = SharedString::from(format!("review-stage/{path}"));
        let action = if !enabled {
            format!("{} {path}", self.t("Resolve conflict", "解决冲突"))
        } else if staged {
            format!("{} {path}", self.t("Unstage", "取消暂存"))
        } else {
            format!("{} {path}", self.t("Stage", "暂存"))
        };
        let icon = if !enabled {
            IconName::X
        } else if staged {
            IconName::Minus
        } else {
            IconName::Plus
        };
        let tooltip = if partial {
            format!("{} · {action}", self.t("Partially staged", "部分暂存"))
        } else {
            action.clone()
        };
        mac::icon_button(
            id.clone(),
            tooltip,
            (&self.theme).into(),
            Icon::new(icon).with_size(px(14.)),
        )
        .accessibility_id(id)
        .accessibility_label(action)
        .size(px(22.))
        .disabled(self.busy || !self.status_fresh || !enabled)
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.stage(path.clone(), staged, cx);
        }))
    }

    fn staged_selection_button(
        &self,
        path: String,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::base::Button {
        let id = SharedString::from(format!("review-select/{path}"));
        let label = format!("{} {path}", self.t("Select for commit", "选择用于提交"));
        mac::button(
            id.clone(),
            if selected { "☑" } else { "☐" },
            (&self.theme).into(),
            mac::ButtonKind::Ghost,
        )
        .accessibility_id(id)
        .accessibility_label(label)
        .role(Role::CheckBox)
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .size(px(22.))
        .px_0()
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.selected_staged.remove(&path) {
                this.selected_staged.insert(path.clone());
            }
            cx.stop_propagation();
            cx.notify();
        }))
    }

    fn counts(&self, added: Option<usize>, removed: Option<usize>, binary: bool) -> Div {
        let counts = div().flex().items_center().gap(px(4.)).text_size(px(11.));
        if binary {
            return counts
                .text_color(self.theme.muted)
                .child(self.t("Binary", "二进制"));
        }
        match (added, removed) {
            (Some(added), Some(removed)) => counts
                .child(
                    div()
                        .text_color(self.theme.success)
                        .child(format!("+{added}")),
                )
                .child(
                    div()
                        .text_color(self.theme.danger)
                        .child(format!("−{removed}")),
                ),
            _ => counts.text_color(self.theme.muted).child("…"),
        }
    }

    fn checkpoint_rows(
        &self,
        body: Stateful<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.files_failed(self.selected_scope) {
            return body.child(self.note(self.t(
                "Changes for this range are unavailable. The working-tree view still works.",
                "无法读取此范围的改动；工作区视图仍可使用。",
            )));
        }
        let Some(range) = self.range_for(self.selected_scope) else {
            return body.child(self.note(self.t("No checkpoint is available.", "暂无检查点。")));
        };
        let Some(files) = self.files_for(self.selected_scope) else {
            return body.child(self.note(self.t("Loading changes…", "正在读取改动…")));
        };
        if files.files.is_empty() {
            return body.child(self.note(self.t("No file changes.", "没有文件更改。")));
        }
        let diff_scope = range.diff_scope();
        files
            .files
            .iter()
            .enumerate()
            .fold(body, |body, (index, file)| {
                let path = file.path.clone();
                let open_path = path.clone();
                let open_scope = diff_scope.clone();
                let jump_path = path.clone();
                let row = self
                    .row(format!("review-file/{path}"), index == self.active_row)
                    .aria_label(format!("{} {path}", self.t("Open diff", "打开差异")))
                    .child(self.file_label(&path, window))
                    .child(self.counts(file.added, file.removed, file.binary == Some(true)))
                    .child(
                        Button::new(SharedString::from(format!("review-open-working/{path}")))
                            .accessibility_label(format!(
                                "{} {path}",
                                self.t("Open in the working tree to stage", "到工作区中暂存")
                            ))
                            .ghost()
                            .small()
                            .label(self.t("Stage in working tree", "在工作区中暂存"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.jump_to_working_tree(&jump_path, cx);
                            })),
                    );
                body.child(row.on_click(cx.listener(move |this, _, _, cx| {
                    this.active_row = index;
                    cx.emit(ReviewEvent::OpenDiff {
                        path: open_path.clone(),
                        scope: open_scope.clone(),
                    });
                })))
            })
    }

    fn branch_rows(
        &self,
        mut body: Stateful<Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(status) = self.status.as_ref() else {
            return body.child(self.note(self.t("Loading changes…", "正在读取改动…")));
        };
        if status.changes.is_empty() {
            return body
                .child(self.note(self.t("No changes in the working tree.", "工作区没有改动。")));
        }
        for group in [
            Group::Conflicts,
            Group::Staged,
            Group::Changes,
            Group::Untracked,
        ] {
            let members = status
                .changes
                .iter()
                .enumerate()
                .filter(|(_, change)| change.groups().contains(&group))
                .collect::<Vec<_>>();
            if members.is_empty() {
                continue;
            }
            let label = match group {
                Group::Conflicts => self.t("Merge conflicts", "合并冲突"),
                Group::Staged => self.t("Staged changes", "已暂存的更改"),
                Group::Changes => self.t("Changes", "更改"),
                Group::Untracked => self.t("Untracked", "未跟踪"),
            };
            let mut section = div()
                .id(SharedString::from(format!("review-group/{group:?}")))
                .role(Role::Group)
                .aria_label(label)
                .w_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(28.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .px(px(6.))
                        .gap(px(6.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(div().flex_1().child(label))
                        .child(
                            div()
                                .text_color(self.theme.faint)
                                .child(members.len().to_string()),
                        ),
                );
            for (index, change) in members {
                let path = change.path.clone();
                let open_path = path.clone();
                let hover_path = path.clone();
                let groups = change.groups();
                let staged = group == Group::Staged;
                let partial = staged && groups.contains(&Group::Changes);
                let stage_enabled = group != Group::Conflicts;
                let summary = self.branch_summaries.get(&path);
                let tone = match change.letter(group) {
                    "A" | "U" => self.theme.success,
                    "D" | "!" => self.theme.danger,
                    _ => self.theme.warning,
                };
                let selected = staged && self.selected_staged.contains(&path);
                let mut row = self
                    .row(
                        format!("review-branch/{group:?}/{path}"),
                        index == self.active_row,
                    )
                    .aria_label(format!("{} {path}", self.t("Open diff", "打开差异")));
                if staged {
                    row = row.child(self.staged_selection_button(path.clone(), selected, cx));
                }
                row = row
                    .child(self.file_label(&path, window))
                    .child(match summary {
                        Some(summary) => {
                            self.counts(Some(summary.added), Some(summary.removed), summary.binary)
                        }
                        None => self.counts(None, None, false),
                    })
                    .child(self.stage_button(path.clone(), staged, partial, stage_enabled, cx))
                    .child(
                        div()
                            .w(px(14.))
                            .text_center()
                            .text_color(tone)
                            .child(change.letter(group).to_owned()),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.queue_branch_path(&hover_path, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_row = index;
                        this.active_group = group;
                        this.open_diff(open_path.clone(), StageMove::scope(staged).into(), cx);
                    }));
                section = section.child(row);
            }
            body = body.child(section);
        }
        body
    }

    fn note(&self, text: impl Into<SharedString>) -> Div {
        div()
            .py(px(6.))
            .text_size(px(12.))
            .text_color(self.theme.muted)
            .child(text.into())
    }

    fn close_review_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review_menu_open = false;
        window.focus(&self.review_menu_opener, cx);
        cx.notify();
    }

    fn review_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bounds = self.review_menu_anchor.bounds().filter(|_| self.review_menu_open)?;
        let tokens: mac::Tokens = (&self.theme).into();
        let mut menu = mac::menu(tokens)
            .id("review-menu")
            .accessibility_id("review-menu")
            .role(Role::Menu)
            .w(px(150.))
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if !bounds.contains(&event.position) {
                    this.close_review_menu(window, cx);
                }
            }));
        for (index, (id, label, event)) in [
            ("review-menu-history", self.t("History", "历史"), ReviewEvent::ShowHistory),
            ("review-menu-sync", self.t("Sync", "同步"), ReviewEvent::Sync),
        ].into_iter().enumerate() {
            menu = menu.child(mac::menu_item(id, label, tokens, false, false)
                .accessibility_id(id)
                .hover(move |row| row.bg(tokens.selected).text_color(tokens.text))
                .track_focus(&self.review_menu_items[index])
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_review_menu(window, cx);
                    cx.emit(event.clone());
                })));
        }
        Some(deferred(mac::menu_below(bounds, mac::MenuAlignment::Trailing).child(menu)).into_any_element())
    }
}

impl Render for ReviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepaint_branch_summaries(cx);
        if let Some((submitted, revision)) = self.clear_message.take()
            && self.message_revision == revision
            && self.message.read(cx).value() == submitted
        {
            self.message
                .update(cx, |message, cx| message.set_value("", window, cx));
        }
        self.active_row = self
            .active_row
            .min(self.visible_row_count().saturating_sub(1));

        let mut body = div()
            .id("review-body")
            .accessibility_id("review-body")
            .role(Role::List)
            .focusable()
            .tab_stop(true)
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .p(px(10.))
            .gap(px(8.))
            .text_color(self.theme.text)
            .font_family(self.theme.ui_font.clone())
            .text_size(px(13.));

        let tokens: mac::Tokens = (&self.theme).into();
        let branch = self
            .status
            .as_ref()
            .and_then(|status| status.branch.as_ref())
            .cloned();
        body = body.child(
            div()
                .id("review-header")
                .accessibility_id("review-header")
                .h(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.t("Review", "审查")),
                )
                .when_some(branch, |header, branch| {
                    header.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(self.theme.muted)
                            .child(branch),
                    )
                })
                .when(
                    self.status
                        .as_ref()
                        .and_then(|status| status.branch.as_ref())
                        .is_none(),
                    |header| header.child(div().flex_1()),
                )
                .child(
                    self.review_menu_anchor.track(mac::menu_trigger(mac::icon_button(
                        "review-more", self.t("More Git actions", "更多 Git 操作"), tokens,
                        Icon::new(IconName::Ellipsis).with_size(px(15.)),
                    )
                    .relative()
                    .accessibility_id("review-more")
                    .aria_expanded(self.review_menu_open)
                    .track_focus(&self.review_menu_opener)
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.review_menu_open {
                            this.close_review_menu(window, cx);
                        } else {
                            this.review_menu_open = true;
                            if window.last_input_was_keyboard() {
                                window.focus(&this.review_menu_items[0], cx);
                            } else {
                                window.focus(&this.review_menu_opener, cx);
                            }
                            cx.notify();
                        }
                    })), self.review_menu_open)),
                ),
        );

        let tokens: mac::Tokens = (&self.theme).into();
        let mut tabs = mac::segment_track(tokens)
            .id("review-scopes")
            .accessibility_id("review-scopes")
            .w_full()
            .gap(px(2.))
            .role(Role::TabList);
        for scope in [
            ReviewScope::ThisTurn,
            ReviewScope::ThisSession,
            ReviewScope::WorkingTree,
        ] {
            if scope == ReviewScope::ThisTurn && self.turn_range.is_none() {
                continue;
            }
            let count = match scope {
                ReviewScope::ThisTurn => self.turn_files.as_ref().map(|files| files.files.len()),
                ReviewScope::ThisSession => {
                    if self.review.is_none() {
                        None
                    } else if self.session_range.is_none() {
                        Some(0)
                    } else {
                        self.session_files.as_ref().map(|files| files.files.len())
                    }
                }
                ReviewScope::WorkingTree => self.status.as_ref().map(working_tree_file_count),
            };
            let label = match scope {
                ReviewScope::ThisTurn => self.t("This turn", "本轮"),
                ReviewScope::ThisSession => self.t("This session", "本会话"),
                ReviewScope::WorkingTree => self.t("Working tree", "工作区"),
            };
            let failed = self.files_failed(scope);
            let count_label = if failed {
                "×".to_owned()
            } else {
                count.map_or_else(|| "…".into(), |n| n.to_string())
            };
            let selected = scope == self.selected_scope;
            let range_unavailable: SharedString =
                self.t("Range unavailable", "此范围不可用").into();
            tabs = tabs.child(
                mac::segment(
                    ("review-scope", scope_index(scope)),
                    format!("{label} {count_label}"),
                    tokens,
                    selected,
                )
                .accessibility_id(format!("review-scope-{}", scope_name(scope)))
                .role(Role::Tab)
                .flex_1()
                .px_0()
                .when(failed, move |button| {
                    button.tooltip(move |_, cx| mac::tip(range_unavailable.clone(), tokens, cx))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.select_scope(scope, cx))),
            );
        }
        body = body.child(tabs);

        let scope_unavailable =
            checkpoint_scope_unavailable(self.selected_scope, self.review.as_ref());
        if !scope_unavailable {
            let verification = match (
                &self.verification.command,
                &self.verification.result,
                &self.verification.time,
            ) {
                (Some(command), Some(result), Some(time)) => {
                    format!("{command} · {result} · {time}")
                }
                _ => self
                    .t("Verification has not been run.", "尚未运行验证。")
                    .into(),
            };
            body = body.child(
                self.note(verification)
                    .id("review-verification")
                    .accessibility_id("review-verification"),
            );
            if self.verification.changed_after_run > 0 || self.verification.freshness_unknown {
                let entry_id = self.run_entry_id.clone();
                let label = if self.verification.freshness_unknown {
                    self.t(
                        "Could not confirm changes after verification · Rerun",
                        "无法确认验证后是否有改动 · 重跑",
                    )
                    .to_owned()
                } else {
                    format!(
                        "{} {} {}",
                        self.t("Changed after run:", "之后又改了"),
                        self.verification.changed_after_run,
                        self.t("files · Rerun", "个文件 · 重跑")
                    )
                };
                body = body.child(
                    Button::new("review-rerun")
                        .accessibility_id("review-rerun")
                        .ghost()
                        .small()
                        .label(label)
                        .disabled(entry_id.is_none())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            if let Some(entry_id) = entry_id.clone() {
                                cx.emit(ReviewEvent::Rerun { entry_id });
                            }
                        })),
                );
            }
        }

        if let Some(error) = self.checkpoint_error.as_ref() {
            let detail = error.detail.clone();
            body = body.child(
                div()
                    .id("review-checkpoint-error")
                    .accessibility_id("review-checkpoint-error")
                    .role(Role::Group)
                    .aria_label(format!(
                        "{} · {}",
                        self.t("Checkpoint failed", "检查点失败"),
                        error.summary
                    ))
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .rounded(px(6.))
                    .bg(self.theme.background)
                    .text_color(self.theme.danger)
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.t("Checkpoint failed", "检查点失败")),
                    )
                    .child(error.summary.clone())
                    .when(!detail.is_empty(), |banner| {
                        banner.child(
                            Button::new("review-checkpoint-error-details")
                                .accessibility_id("review-checkpoint-error-details")
                                .ghost()
                                .small()
                                .label(self.t("Details", "详情"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_checkpoint_details = !this.show_checkpoint_details;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(
                        self.show_checkpoint_details && !detail.is_empty(),
                        |banner| {
                            banner.child(
                                div()
                                    .id("review-checkpoint-error-detail")
                                    .accessibility_id("review-checkpoint-error-detail")
                                    .role(Role::Group)
                                    .aria_label(detail.clone())
                                    .font_family(self.theme.mono_font.clone())
                                    .text_size(px(11.))
                                    .text_color(self.theme.muted)
                                    .max_h(px(160.))
                                    .overflow_y_scroll()
                                    .child(detail),
                            )
                        },
                    ),
            );
        }

        if scope_unavailable {
            body = body.child(self.note(self.t(
                "Review is unavailable for this session.",
                "此会话无法审查改动。",
            )));
        } else {
            body = if self.selected_scope == ReviewScope::WorkingTree {
                self.branch_rows(body, window, cx)
            } else {
                self.checkpoint_rows(body, window, cx)
            };
        }

        if self.selected_scope != ReviewScope::WorkingTree {
            body = body.child(self.note(self.t(
                "Historical ranges are read-only. Use “Stage in working tree” to review the current version before staging.",
                "历史范围为只读；请先用“在工作区中暂存”检查当前版本。",
            )));
        } else {
            if self.status_refresh_failed {
                body = body.child(
                    Button::new("review-status-retry")
                        .accessibility_id("review-status-retry")
                        .ghost()
                        .small()
                        .label(self.t(
                            "The staged list could not be refreshed · Retry",
                            "暂存清单未能刷新 · 重试",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                );
            }
            let staged_names = staged_names(self.status.as_ref());
            let selected_commit = !self.selected_staged.is_empty();
            let included_names = staged_names
                .iter()
                .filter(|path| !selected_commit || self.selected_staged.contains(*path))
                .cloned()
                .collect::<Vec<_>>();
            let guarded_commit = self.status.as_ref().and_then(commit_snapshot).is_some();
            let commit_label = if staged_names.is_empty() {
                self.t("No staged files", "没有已暂存文件").to_owned()
            } else if selected_commit && !guarded_commit {
                self.t("Selected commit unavailable", "无法提交所选文件")
                    .to_owned()
            } else if selected_commit {
                format!(
                    "{} {} {}",
                    self.t("Commit", "提交所选的"),
                    included_names.len(),
                    self.t("selected files", "个文件")
                )
            } else {
                format!(
                    "{} {} {}",
                    self.t("Commit", "提交已暂存的"),
                    staged_names.len(),
                    self.t("staged files", "个文件")
                )
            };
            let names = if self.lang == Language::Chinese {
                included_names.join("、")
            } else {
                included_names.join(", ")
            };
            let commit_disabled = !commit_action_available(
                self.selected_scope,
                self.status_fresh,
                self.busy,
                self.status.as_ref(),
                &self.selected_staged,
                &self.message.read(cx).value(),
            );
            let selected_guidance = self.status.as_ref().and_then(|status| {
                selected_commit
                    .then(|| selected_commit_guidance(status, self.lang))
                    .flatten()
            });
            let selected_tooltip = selected_guidance.map(|guidance| {
                let diagnostic = self
                    .status
                    .as_ref()
                    .and_then(|status| status.selected_commit.as_ref())
                    .and_then(|snapshot| snapshot["unsupportedReason"].as_str())
                    .unwrap_or_default();
                if diagnostic.is_empty() {
                    guidance.to_owned()
                } else {
                    format!("{guidance} ({diagnostic})")
                }
            });
            let summary: SharedString = if names.is_empty() {
                self.t("Stage files to commit them.", "暂存文件后即可提交。").into()
            } else {
                format!("{} {names}", self.t("Will commit:", "将提交：")).into()
            };
            let summary_tooltip = summary.clone();
            let action = mac::button(
                "review-commit",
                commit_label,
                tokens,
                mac::ButtonKind::Primary,
            )
            .accessibility_id("review-commit")
            .disabled(commit_disabled)
            .when_some(selected_tooltip, |button, tooltip| {
                button.tooltip(move |_, cx| mac::tip(tooltip.clone(), tokens, cx))
            })
            .on_click(cx.listener(|this, _, _, cx| this.commit(cx)));
            body = body.child(
                mac::group(tokens)
                    .id("review-commit-box")
                    .accessibility_id("review-commit-box")
                    .mt(px(6.))
                    .p(px(8.))
                    .gap(px(6.))
                    .child(
                        Textarea::new(&self.message)
                            .appearance(false)
                            .bordered(false)
                            .accessibility_id("review-commit-message")
                            .aria_label(self.t("Commit message", "提交说明")),
                    )
                    .child(
                        div().flex().items_center().gap(px(8.))
                            .child(
                                div()
                                    .id("review-commit-files")
                                    .accessibility_id("review-commit-files")
                                    .role(Role::Label)
                                    .aria_label(summary.clone())
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(self.theme.muted)
                                    .tooltip(move |_, cx| mac::tip(summary_tooltip.clone(), tokens, cx))
                                    .child(summary),
                            )
                            .child(action),
                    )
                    .when_some(selected_guidance, |group, guidance| {
                        group.child(
                            self.note(guidance)
                                .id("review-selected-commit-guidance")
                                .accessibility_id("review-selected-commit-guidance")
                                .role(Role::Label)
                                .aria_label(guidance),
                        )
                    }),
            );
        }

        if let Some(error) = self.error.as_ref()
            && self
                .checkpoint_error
                .as_ref()
                .is_none_or(|checkpoint| checkpoint.summary.as_str() != error.summary.as_str())
        {
            body = body.child(
                div()
                    .id("review-error-summary")
                    .accessibility_id("review-error-summary")
                    .role(Role::Group)
                    .aria_label(error.summary.clone())
                    .text_color(self.theme.danger)
                    .when(self.checkpoint_error.is_some(), |error| {
                        error.child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(self.t("Git request failed", "Git 请求失败")),
                        )
                    })
                    .child(error.summary.clone()),
            );
            if !error.detail.is_empty() {
                let detail = error.detail.clone();
                body = body.child(
                    Button::new("review-error-details")
                        .accessibility_id("review-error-details")
                        .ghost()
                        .small()
                        .label(self.t("Details", "详情"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_details = !this.show_details;
                            cx.notify();
                        })),
                );
                if self.show_details {
                    body = body.child(
                        div()
                            .id("review-error-detail")
                            .accessibility_id("review-error-detail")
                            .role(Role::Group)
                            .aria_label(detail.clone())
                            .p(px(8.))
                            .rounded(px(6.))
                            .bg(self.theme.background)
                            .font_family(self.theme.mono_font.clone())
                            .text_size(px(11.))
                            .text_color(self.theme.muted)
                            .max_h(px(160.))
                            .overflow_y_scroll()
                            .child(detail),
                    );
                }
            }
        }
        let menu = self.review_menu(cx);
        body.children(menu).track_scroll(&self.row_scroll)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.review_menu_open {
                    match event.keystroke.key.as_str() {
                        "escape" => this.close_review_menu(window, cx),
                        "up" | "down" => {
                            let first = this.review_menu_items[0].is_focused(window);
                            window.focus(&this.review_menu_items[usize::from(first)], cx);
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                    return;
                }
                if !this.focus.is_focused(window) {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => this.move_active(-1, cx),
                    "down" => this.move_active(1, cx),
                    "enter" | "space" => this.open_active(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
    }
}

fn scope_index(scope: ReviewScope) -> usize {
    match scope {
        ReviewScope::ThisTurn => 0,
        ReviewScope::ThisSession => 1,
        ReviewScope::WorkingTree => 2,
    }
}

fn scope_name(scope: ReviewScope) -> &'static str {
    match scope {
        ReviewScope::ThisTurn => "turn",
        ReviewScope::ThisSession => "session",
        ReviewScope::WorkingTree => "working-tree",
    }
}

fn checkpoint_scope_unavailable(scope: ReviewScope, review: Option<&Review>) -> bool {
    scope != ReviewScope::WorkingTree && review.is_some_and(|review| !review.available)
}

fn active_turn_range(
    pinned: Option<&CheckpointRange>,
    latest: Option<&CheckpointRange>,
) -> Option<CheckpointRange> {
    pinned.cloned().or_else(|| latest.cloned())
}

/// Git status normally has one row per path. Keep the displayed working-tree
/// count correct even if a provider transiently reports the same path twice;
/// a rename is one status row and therefore one file, regardless of its old
/// path or whether it has both staged and unstaged portions.
fn working_tree_file_count(status: &Status) -> usize {
    status
        .changes
        .iter()
        .map(|change| change.path.as_str())
        .collect::<HashSet<_>>()
        .len()
}

/// Checkpoints are newest first. A real turn starts at a ready, labelled turn
/// checkpoint. Its optional post-turn checkpoint has the same `turnId` and no
/// label. A lone post-turn checkpoint can never manufacture a "This turn" tab.
fn checkpoint_ranges(review: &Review) -> (Option<CheckpointRange>, Option<CheckpointRange>) {
    if !review.available {
        return (None, None);
    }
    let session = review
        .checkpoints
        .iter()
        .filter(|checkpoint| checkpoint.status == "ready")
        .next_back()
        .map(|checkpoint| CheckpointRange {
            from: checkpoint.id.clone(),
            to: None,
        });
    // The first turn checkpoint is the newest turn state. Never skip a failed
    // newest turn to show an older successful one, and never treat a failed
    // post-turn checkpoint as an open-ended comparison to the live worktree.
    let turn = review
        .checkpoints
        .iter()
        .find(|checkpoint| checkpoint.kind == "turn")
        .and_then(|newest| {
            if newest.status != "ready" {
                return None;
            }
            if newest.label.is_some() {
                return Some(CheckpointRange {
                    from: newest.id.clone(),
                    to: None,
                });
            }
            let turn_id = newest.turn_id.as_ref()?;
            let before = review.checkpoints.iter().find(|checkpoint| {
                checkpoint.kind == "turn"
                    && checkpoint.label.is_some()
                    && checkpoint.turn_id.as_ref() == Some(turn_id)
            })?;
            (before.status == "ready").then(|| CheckpointRange {
                from: before.id.clone(),
                to: Some(newest.id.clone()),
            })
        });
    (turn, session)
}

/// Returns the exact next checkpoint for a historical range. `Some(None)` is
/// reserved for the newest ready checkpoint comparing to the live worktree;
/// `None` means a failed boundary makes the requested range unsafe.
pub(crate) fn checkpoint_end<'a>(review: &'a Review, from: &str) -> Option<Option<&'a str>> {
    let index = review
        .checkpoints
        .iter()
        .position(|checkpoint| checkpoint.id == from && checkpoint.status == "ready")?;
    if index == 0 {
        return Some(None);
    }
    let next = &review.checkpoints[index - 1];
    (next.status == "ready").then(|| Some(next.id.as_str()))
}

fn line_counts(pair: &Pair) -> (usize, usize) {
    TextDiff::from_lines(&pair.old_text, &pair.new_text)
        .iter_all_changes()
        .fold((0, 0), |(added, removed), change| match change.tag() {
            ChangeTag::Insert => (added + 1, removed),
            ChangeTag::Delete => (added, removed + 1),
            ChangeTag::Equal => (added, removed),
        })
}

fn branch_summary(pair: &Pair) -> BranchSummary {
    let (added, removed) = if pair.binary {
        (0, 0)
    } else {
        line_counts(pair)
    };
    BranchSummary {
        added,
        removed,
        binary: pair.binary,
    }
}

fn staged_names(status: Option<&Status>) -> Vec<String> {
    status
        .into_iter()
        .flat_map(staged_changes)
        .map(|change| change.path.clone())
        .collect()
}

fn commit_action_available(
    scope: ReviewScope,
    status_fresh: bool,
    busy: bool,
    status: Option<&Status>,
    selected_staged: &HashSet<String>,
    message: &str,
) -> bool {
    scope == ReviewScope::WorkingTree
        && status_fresh
        && !busy
        && !message.trim().is_empty()
        && status.is_some_and(|status| {
            let has_staged = staged_changes(status).next().is_some();
            has_staged
                && (selected_staged.is_empty()
                    || (commit_snapshot(status).is_some()
                        && staged_changes(status)
                            .any(|change| selected_staged.contains(&change.path))))
        })
}

fn commit_request(
    status: &Status,
    selected_staged: Option<&HashSet<String>>,
    message: &str,
) -> Option<(&'static str, Value)> {
    match selected_staged.filter(|selected| !selected.is_empty()) {
        Some(selected) => selected_commit_payload(status, Some(selected), message)
            .map(|payload| ("git.commit.selected", payload)),
        None if staged_changes(status).next().is_some() => {
            Some(("git.commit", json!({"message": message})))
        }
        None => None,
    }
}

/// Extracts one actionable Git line while callers retain the original string
/// for the Details disclosure. A `git_failed` response always gets a visible
/// summary, including fatal-only and empty-stderr failures.
pub fn compact_git_error(error: &str) -> Option<String> {
    let marker = "git_failed:";
    let stderr = error
        .find(marker)
        .map(|offset| &error[offset + marker.len()..])?
        .trim();
    let lines = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    let non_warning = lines
        .iter()
        .copied()
        .filter(|line| !line.starts_with("warning:"))
        .collect::<Vec<_>>();
    let actionable = non_warning
        .iter()
        .rev()
        .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
        .or_else(|| non_warning.last());
    Some(actionable.map_or_else(
        || "Git operation failed.".to_owned(),
        |line| (*line).to_owned(),
    ))
}

pub(crate) fn checkpoint_git_error(review: &Review) -> Option<GitError> {
    review
        .checkpoints
        .iter()
        .find(|checkpoint| checkpoint.status == "failed")
        .map(|checkpoint| {
            let detail = checkpoint.error.clone().unwrap_or_default();
            let summary = compact_git_error(&detail)
                .or_else(|| {
                    detail
                        .lines()
                        .find(|line| !line.trim().is_empty())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "Git operation failed.".to_owned());
            GitError { summary, detail }
        })
}

#[cfg(test)]
mod tests {

    #[test]
    fn stage_then_unstage_routes_a_stale_row_to_the_post_operation_diff() {
        let mut change: super::Change = serde_json::from_value(serde_json::json!({
            "path": "src/demo.txt", "indexStatus": " ", "worktreeStatus": "M", "untracked": false
        })).unwrap();
        super::StageMove { previous: change.clone(), staged: true, open_diff: false }.project(&mut change);
        assert_eq!(change.groups(), [super::Group::Staged]);
        assert_eq!(super::working_diff_scope(&change, "unstaged"), Some("staged"));
        change.worktree_status = "M".into();
        assert_eq!(super::working_diff_scope(&change, "staged"), Some("staged"));
        assert_eq!(super::working_diff_scope(&change, "unstaged"), Some("unstaged"));
        super::StageMove { previous: change.clone(), staged: false, open_diff: true }.project(&mut change);
        assert_eq!(change.groups(), [super::Group::Changes]);
        assert_eq!(super::working_diff_scope(&change, "staged"), Some("unstaged"));
    }
    use super::{
        CheckpointRange, ReviewScope, active_turn_range, checkpoint_end, checkpoint_git_error,
        checkpoint_ranges, checkpoint_scope_unavailable, commit_action_available, commit_request,
        compact_git_error, line_counts, scope_name, staged_names, working_tree_file_count,
    };
    use crate::model::{Pair, Review, Status};
    use serde_json::{Value, json};
    use std::collections::HashSet;

    fn review(checkpoints: Value) -> Review {
        serde_json::from_value(json!({
            "available": true,
            "checkpoints": checkpoints
        }))
        .unwrap()
    }

    #[test]
    fn ranges_keep_turn_and_session_counts_independent() {
        let review = review(json!([
            {"id":"after","kind":"turn","turnId":"t2","label":null,"status":"ready"},
            {"id":"before","kind":"turn","turnId":"t2","label":"fix it","status":"ready"},
            {"id":"old-after","kind":"turn","turnId":"t1","label":null,"status":"ready"},
            {"id":"old-before","kind":"turn","turnId":"t1","label":"first","status":"ready"},
            {"id":"launch","kind":"launch","turnId":null,"label":null,"status":"ready"}
        ]));
        let (turn, session) = checkpoint_ranges(&review);
        assert_eq!(
            turn,
            Some(CheckpointRange {
                from: "before".into(),
                to: Some("after".into())
            })
        );
        assert_eq!(
            session,
            Some(CheckpointRange {
                from: "launch".into(),
                to: None
            })
        );
    }

    #[test]
    fn a_post_turn_checkpoint_never_invents_this_turn() {
        let post_only = review(json!([
            {"id":"after","kind":"turn","turnId":"t","label":null,"status":"ready"}
        ]));
        assert_eq!(checkpoint_ranges(&post_only).0, None);

        let live = review(json!([
            {"id":"before","kind":"turn","turnId":null,"label":"current prompt","status":"ready"}
        ]));
        assert_eq!(
            checkpoint_ranges(&live).0,
            Some(CheckpointRange {
                from: "before".into(),
                to: None
            })
        );
    }

    #[test]
    fn selected_commit_is_fenced_to_the_displayed_staged_names() {
        let status: Status = serde_json::from_value(json!({
            "branch":"main","upstream":null,"ahead":0,"behind":0,
            "selectedCommit":{
                "supported":true,
                "head":{"kind":"branch","oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","target":"refs/heads/main"},
                "indexFingerprint":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            },
            "changes":[
                {"path":"staged.txt","originalPath":null,"indexStatus":"M","worktreeStatus":" ","untracked":false},
                {"path":"partial.txt","originalPath":null,"indexStatus":"M","worktreeStatus":"M","untracked":false},
                {"path":"working.txt","originalPath":null,"indexStatus":" ","worktreeStatus":"M","untracked":false}
            ]
        })).unwrap();
        let selected = HashSet::from(["staged.txt".into(), "partial.txt".into()]);
        let (method, payload) = commit_request(&status, Some(&selected), "message").unwrap();
        assert_eq!(method, "git.commit.selected");
        assert_eq!(payload["selected"].as_array().unwrap().len(), 2);
        assert_eq!(payload["selected"][0]["path"], "staged.txt");
        assert_eq!(payload["selected"][1]["path"], "partial.txt");
        assert!(payload["selected"][1].get("worktreeStatus").is_none());
        assert_eq!(
            payload["expectedIndexFingerprint"],
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        );
        assert_eq!(
            payload["expectedHead"],
            status.selected_commit.as_ref().unwrap()["head"]
        );
        assert!(commit_action_available(
            ReviewScope::WorkingTree,
            true,
            false,
            Some(&status),
            &selected,
            "message"
        ));
        assert!(!commit_action_available(
            ReviewScope::WorkingTree,
            false,
            false,
            Some(&status),
            &selected,
            "message"
        ));
        assert!(!commit_action_available(
            ReviewScope::ThisTurn,
            true,
            false,
            Some(&status),
            &selected,
            "message"
        ));
    }

    #[test]
    fn unsupported_selected_commit_is_blocked_without_an_index_fingerprint() {
        let status: Status = serde_json::from_value(json!({
            "branch":"main","upstream":null,"ahead":0,"behind":0,
            "selectedCommit":{"supported":false,"head":{"kind":"unborn","target":"refs/heads/main"},"indexFingerprint":"x"},
            "changes":[
                {"path":"staged.txt","originalPath":null,"indexStatus":"A","worktreeStatus":" ","untracked":false}
            ]
        })).unwrap();
        let selected = HashSet::from(["staged.txt".into()]);
        assert!(commit_request(&status, Some(&selected), "message").is_none());
    }
    #[test]
    fn unsupported_selected_commit_falls_back_to_all_staged_commit() {
        // The legacy fallback was retired. Unborn HEAD still requires a guarded index.
        let status: Status = serde_json::from_value(json!({
            "branch":"main", "ahead":0, "behind":0,
            "selectedCommit":{"supported":false,"head":{"kind":"unborn","target":"refs/heads/main"}},
            "changes":[{"path":"staged.txt","indexStatus":"A","worktreeStatus":" ","untracked":false}]
        })).unwrap();
        assert_eq!(
            commit_request(&status, None, "message").unwrap().0,
            "git.commit"
        );
        assert!(commit_action_available(
            ReviewScope::WorkingTree,
            true,
            false,
            Some(&status),
            &HashSet::new(),
            "message"
        ));
    }

    #[test]
    fn combined_branch_pair_counts_head_to_worktree() {
        let pair = Pair {
            old_text: "one\ntwo\n".into(),
            new_text: "one\nthree\nfour\n".into(),
            binary: false,
        };
        assert_eq!(line_counts(&pair), (2, 1));
    }

    #[test]
    fn compact_error_handles_fatal_warning_and_empty_stderr() {
        assert_eq!(
            compact_git_error("git_failed: fatal: no remote").as_deref(),
            Some("fatal: no remote")
        );
        assert_eq!(
            compact_git_error(
                "review.changes: invalid_request: git_failed: warning: line endings\nwarning: line endings\nfatal: no remote"
            )
            .as_deref(),
            Some("fatal: no remote")
        );
        assert_eq!(
            compact_git_error("git_failed: warning: line endings").as_deref(),
            Some("Git operation failed.")
        );
        assert_eq!(
            compact_git_error("git_failed:").as_deref(),
            Some("Git operation failed.")
        );
    }
    #[test]
    fn compact_error_requires_warning_chatter_and_keeps_full_failures_elsewhere() {
        assert_eq!(
            compact_git_error("git_failed: fatal: clean filter failed").as_deref(),
            Some("fatal: clean filter failed")
        );
        assert_eq!(compact_git_error("not a git failure"), None);
    }

    #[test]
    fn failed_checkpoint_error_is_compact_without_hiding_branch_data() {
        let review = review(json!([
            {"id":"failed","kind":"turn","turnId":"t","label":"prompt","status":"failed",
             "error":"git_failed: warning: line endings\nwarning: line endings\nfatal: clean filter failed"},
            {"id":"launch","kind":"launch","turnId":null,"label":null,"status":"ready"}
        ]));
        let failure = checkpoint_git_error(&review).unwrap();
        assert_eq!(failure.summary, "fatal: clean filter failed");
        assert!(failure.detail.contains("warning: line endings"));
        assert_eq!(checkpoint_ranges(&review).1.unwrap().from, "launch");
        assert!(checkpoint_ranges(&review).0.is_none());
    }

    #[test]
    fn failed_post_turn_checkpoint_never_uses_the_live_worktree_as_its_endpoint() {
        let review = review(json!([
            {"id":"after","kind":"turn","turnId":"t2","label":null,"status":"failed",
             "error":"git_failed: fatal: snapshot failed"},
            {"id":"before","kind":"turn","turnId":"t2","label":"latest","status":"ready"},
            {"id":"old-after","kind":"turn","turnId":"t1","label":null,"status":"ready"},
            {"id":"old-before","kind":"turn","turnId":"t1","label":"old","status":"ready"},
            {"id":"launch","kind":"launch","turnId":null,"label":null,"status":"ready"}
        ]));
        assert!(checkpoint_ranges(&review).0.is_none());
        assert_eq!(
            checkpoint_git_error(&review).unwrap().summary,
            "fatal: snapshot failed"
        );
        assert_eq!(checkpoint_end(&review, "before"), None);
        assert_eq!(checkpoint_end(&review, "old-after"), Some(Some("before")));
    }

    #[test]
    fn failed_checkpoint_without_stderr_still_has_a_visible_error() {
        let review = review(json!([
            {"id":"failed","kind":"turn","turnId":"t","label":"latest","status":"failed"}
        ]));
        let failure = checkpoint_git_error(&review).unwrap();
        assert_eq!(failure.summary, "Git operation failed.");
        assert!(failure.detail.is_empty());
    }

    #[test]
    fn unavailable_checkpoints_never_block_the_working_tree_scope() {
        let review: Review = serde_json::from_value(json!({
            "available": false,
            "reason": "git_unavailable",
            "checkpoints": []
        }))
        .unwrap();
        assert!(!checkpoint_scope_unavailable(
            ReviewScope::WorkingTree,
            Some(&review)
        ));
        assert!(checkpoint_scope_unavailable(
            ReviewScope::ThisSession,
            Some(&review)
        ));
    }

    #[test]
    fn working_tree_count_is_distinct_across_rename_conflict_and_staged_edits() {
        let status: Status = serde_json::from_value(json!({
            "branch":"main", "upstream":null, "ahead":0, "behind":0,
            "selectedCommit":null,
            "changes":[
                {"path":"renamed.rs","originalPath":"old.rs","indexStatus":"R","worktreeStatus":"M","untracked":false},
                {"path":"conflict.rs","originalPath":null,"indexStatus":"U","worktreeStatus":"U","untracked":false},
                {"path":"staged-and-unstaged.rs","originalPath":null,"indexStatus":"M","worktreeStatus":"M","untracked":false},
                {"path":"new.rs","originalPath":null,"indexStatus":"?","worktreeStatus":"?","untracked":true},
                {"path":"renamed.rs","originalPath":"old.rs","indexStatus":"R","worktreeStatus":"M","untracked":false}
            ]
        }))
        .unwrap();
        assert_eq!(working_tree_file_count(&status), 4);
    }

    #[test]
    fn review_scope_uses_the_working_tree_name_for_diff_routing() {
        assert_eq!(scope_name(ReviewScope::ThisTurn), "turn");
        assert_eq!(scope_name(ReviewScope::ThisSession), "session");
        assert_eq!(scope_name(ReviewScope::WorkingTree), "working-tree");
    }

    #[test]
    fn pinned_historical_turn_survives_refresh_and_keeps_its_exact_diff_pair() {
        let historical = CheckpointRange {
            from: "historical-before".into(),
            to: Some("historical-after".into()),
        };
        let newest = CheckpointRange {
            from: "latest-before".into(),
            to: Some("latest-after".into()),
        };
        let active = active_turn_range(Some(&historical), Some(&newest)).unwrap();
        assert_eq!(active, historical);
        assert_eq!(
            active.diff_scope(),
            "checkpoint:historical-before:historical-after"
        );
        assert_eq!(active_turn_range(None, Some(&newest)), Some(newest));
    }

    #[test]
    fn duplicate_staged_paths_are_listed_and_committed_once() {
        let status: Status = serde_json::from_value(json!({
            "branch":"main","upstream":null,"ahead":0,"behind":0,
            "selectedCommit":{
                "supported":true,
                "head":{"kind":"branch","oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","target":"refs/heads/main"},
                "indexFingerprint":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            },
            "changes":[
                {"path":"same.txt","originalPath":"old.txt","indexStatus":"R","worktreeStatus":" ","untracked":false},
                {"path":"same.txt","originalPath":"old.txt","indexStatus":"R","worktreeStatus":"M","untracked":false}
            ]
        }))
        .unwrap();
        assert_eq!(staged_names(Some(&status)), ["same.txt"]);
        let selected = HashSet::from(["same.txt".into()]);
        let (_, payload) = commit_request(&status, Some(&selected), "message").unwrap();
        assert_eq!(payload["selected"].as_array().unwrap().len(), 1);
        assert_eq!(payload["selected"][0]["originalPath"], "old.txt");
    }
    #[test]
    fn legacy_commit_preflight_fences_the_displayed_index() {
        let status: Status = serde_json::from_value(json!({
            "branch":"main", "ahead":0, "behind":0, "selectedCommit":null,
            "changes":[{"path":"a.txt","indexStatus":"M","worktreeStatus":" ","untracked":false}]
        }))
        .unwrap();
        assert_eq!(
            commit_request(&status, None, "message").unwrap().0,
            "git.commit"
        );
        assert!(commit_action_available(
            ReviewScope::WorkingTree,
            true,
            false,
            Some(&status),
            &HashSet::new(),
            "message"
        ));
    }
}

#[cfg(test)]
mod sidebar_count_tests {
    use super::working_tree_file_count;
    use crate::model::{Change, Status};

    fn change(path: &str, original_path: Option<&str>) -> Change {
        Change {
            path: path.into(),
            original_path: original_path.map(str::to_owned),
            index_status: "M".into(),
            worktree_status: " ".into(),
            untracked: false,
        }
    }

    #[test]
    fn workspace_count_is_distinct_by_current_path() {
        let mut staged = change("src/renamed.rs", Some("src/original.rs"));
        let mut conflicted = change("src/renamed.rs", Some("src/original.rs"));
        conflicted.index_status = "U".into();
        conflicted.worktree_status = "U".into();
        let mut untracked = change("new-file.rs", None);
        untracked.untracked = true;
        let status = Status {
            changes: vec![staged, conflicted, change("README.md", None), untracked],
            ..Default::default()
        };

        assert_eq!(working_tree_file_count(&status), 3);
    }
}

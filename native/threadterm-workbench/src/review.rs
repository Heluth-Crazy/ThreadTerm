//! The standalone Git review sidebar used by the shell's Git view.
mod verification;

use crate::{
    Language, Scope, WorkbenchTheme,
    git::branch_pair,
    model::{Change, Group, Pair, Review, ReviewFiles, Status},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Styled,
    assets::IconName,
    component::{
        Disableable, Icon, Selectable, Sizable,
        button::{Button, ButtonVariants},
        input::{InputEvent, Textarea, TextareaState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    *,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use similar::{ChangeTag, TextDiff};
use std::collections::{HashMap, HashSet};
use threadterm_client::{Client, protocol::RuntimeEvent};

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewEvent {
    OpenDiff { path: String, scope: String },
    Rerun { entry_id: String },
    ShowHistory,
    Sync,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GitError {
    summary: String,
    detail: String,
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct LegacyCommitGuard {
    head: Option<Value>,
    index_fingerprint: Option<String>,
    staged: Vec<(String, Option<String>, String)>,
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
    message: Entity<TextareaState>,
    clear_message: Option<(String, u64)>,
    message_revision: u64,
    active_row: usize,
    row_scroll: ScrollHandle,
    focus: FocusHandle,
    busy: bool,
    sequence: u64,
    tickets: HashMap<String, u64>,
    error: Option<GitError>,
    show_details: bool,
    checkpoint_error: Option<GitError>,
    show_checkpoint_details: bool,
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
            message,
            clear_message: None,
            message_revision: 0,
            active_row: 0,
            row_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            busy: false,
            sequence: 0,
            tickets: HashMap::new(),
            error: None,
            show_details: false,
            checkpoint_error: None,
            show_checkpoint_details: false,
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
        self.review = None;
        self.latest_turn_range = None;
        self.pinned_turn_range = None;
        self.turn_range = None;
        self.session_range = None;
        self.turn_files = None;
        self.session_files = None;
        self.turn_files_failed = false;
        self.session_files_failed = false;
        self.branch_summaries.clear();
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
        self.refresh(cx);
    }

    /// Runtime updates are filtered to the review's session or worktree.
    /// Keeping the filter here lets each retained panel review refresh without
    /// forcing its shell host to understand checkpoint state.
    pub fn on_runtime_event(&mut self, event: &RuntimeEvent, cx: &mut Context<Self>) {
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
        if session_update || git_update {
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
        self.error = Some(match compact_git_error(&detail) {
            Some(summary) => GitError { summary, detail },
            None => GitError {
                summary: detail,
                detail: String::new(),
            },
        });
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
                match result {
                    Ok(value) => apply(this, value, cx),
                    Err(error) => {
                        match key.as_str() {
                            "turn-files" => {
                                this.turn_files = Some(ReviewFiles { files: Vec::new() });
                                this.turn_files_failed = true;
                            }
                            "session-files" => {
                                this.session_files = Some(ReviewFiles { files: Vec::new() });
                                this.session_files_failed = true;
                            }
                            _ => {}
                        }
                        this.set_error(error.to_string());
                    }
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
                    Err(error) => this.set_error(error.to_string()),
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
        self.checkpoint_error = None;
        self.show_checkpoint_details = false;
        self.turn_files_failed = false;
        self.session_files_failed = false;
        self.request(
            "status",
            "git.status",
            self.params(json!({})),
            |this, status: Status, cx| {
                let changes = status.changes.clone();
                let paths = changes.iter().map(|change| change.path.clone()).collect();
                this.status = Some(status);
                this.refresh_branch_summaries(changes, cx);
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

    fn refresh_branch_summaries(&mut self, changes: Vec<Change>, cx: &mut Context<Self>) {
        self.tickets
            .retain(|key, _| !key.starts_with("branch-diff:"));
        self.branch_summaries.clear();
        for change in changes {
            let path = change.path.clone();
            let key = format!("branch-diff:{path}");
            let ticket = self.next_ticket(&key);
            let client = self.client.clone();
            let scope = self.scope.clone();
            let original_path = change.original_path.clone();
            let compute = cx.background_executor().spawn(async move {
                let pair = branch_pair(client, scope, path.clone(), original_path).await?;
                Ok::<_, anyhow::Error>((path, branch_summary(&pair)))
            });
            cx.spawn(async move |weak, cx| {
                let result = compute.await;
                let _ = weak.update(cx, |this, cx| {
                    if this.tickets.get(&key) != Some(&ticket) {
                        return;
                    }
                    this.tickets.remove(&key);
                    match result {
                        Ok((path, summary)) => {
                            this.branch_summaries.insert(path, summary);
                        }
                        Err(error) => this.set_error(error.to_string()),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn select_scope(&mut self, scope: ReviewScope, cx: &mut Context<Self>) {
        self.selected_scope = scope;
        self.active_row = 0;
        self.row_scroll.scroll_to_item(self.row_offset());
        cx.notify();
    }

    fn row_offset(&self) -> usize {
        3 + usize::from(self.verification.changed_after_run > 0)
            + usize::from(self.checkpoint_error.is_some())
    }

    fn visible_rows(&self) -> Vec<(String, String)> {
        if self.selected_scope == ReviewScope::WorkingTree {
            return self
                .status
                .as_ref()
                .into_iter()
                .flat_map(|status| &status.changes)
                .map(|change| (change.path.clone(), "working-tree".into()))
                .collect();
        }
        let Some(range) = self.range_for(self.selected_scope) else {
            return Vec::new();
        };
        let scope = range.diff_scope();
        self.files_for(self.selected_scope)
            .into_iter()
            .flat_map(|files| &files.files)
            .map(|file| (file.path.clone(), scope.clone()))
            .collect()
    }

    fn move_active(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.visible_rows().len();
        if count == 0 {
            return;
        }
        self.active_row =
            (self.active_row as isize + delta).clamp(0, count.saturating_sub(1) as isize) as usize;
        self.row_scroll
            .scroll_to_item(self.active_row + self.row_offset());
        cx.notify();
    }

    fn open_active(&mut self, cx: &mut Context<Self>) {
        let Some((path, scope)) = self.visible_rows().into_iter().nth(self.active_row) else {
            return;
        };
        cx.emit(ReviewEvent::OpenDiff { path, scope });
    }

    fn stage(&mut self, path: String, currently_staged: bool, cx: &mut Context<Self>) {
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
            |this, _, cx| this.refresh(cx),
            cx,
        );
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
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
        let Some((method, mut payload)) = commit_request(status, &message) else {
            return;
        };
        let submitted_revision = self.message_revision;
        payload["operationId"] = json!(uuid::Uuid::new_v4().to_string());
        if method == "git.commit" {
            self.preflight_legacy_commit(
                legacy_commit_guard(status),
                payload,
                draft,
                submitted_revision,
                cx,
            );
            return;
        }
        let submitted = draft;
        self.mutation(
            method,
            self.params(payload),
            move |this, _, cx| {
                this.clear_message = Some((submitted, submitted_revision));
                this.refresh(cx);
            },
            cx,
        );
    }

    fn preflight_legacy_commit(
        &mut self,
        expected: LegacyCommitGuard,
        payload: Value,
        submitted: String,
        submitted_revision: u64,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.error = None;
        let key = "mutation".to_owned();
        let ticket = self.next_ticket(&key);
        let client = self.client.clone();
        let params = self.params(json!({}));
        cx.spawn(async move |weak, cx| {
            let result = client.call::<Status>("git.status", params).await;
            let _ = weak.update(cx, |this, cx| {
                if this.tickets.get(&key) != Some(&ticket) {
                    return;
                }
                this.tickets.remove(&key);
                match result {
                    Ok(current) if legacy_commit_matches(&expected, &current) => {
                        this.finish_legacy_commit(payload, submitted, submitted_revision, cx);
                    }
                    Ok(_) => {
                        this.busy = false;
                        this.refresh(cx);
                        this.error = Some(GitError {
                            summary: this
                                .t(
                                    "Staged changes changed. Review them before committing.",
                                    "已暂存的改动发生变化，请检查后再提交。",
                                )
                                .into(),
                            detail: String::new(),
                        });
                    }
                    Err(error) => {
                        this.busy = false;
                        this.set_error(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_legacy_commit(
        &mut self,
        payload: Value,
        submitted: String,
        submitted_revision: u64,
        cx: &mut Context<Self>,
    ) {
        // Old runtimes do not offer an atomic expected-index argument for
        // git.commit. The status preflight above narrows (but cannot eliminate)
        // the cross-process race between this read and the legacy mutation.
        let key = "mutation".to_owned();
        let ticket = self.next_ticket(&key);
        let client = self.client.clone();
        let params = self.params(payload);
        cx.spawn(async move |weak, cx| {
            let result = client.request("git.commit", params).await;
            let _ = weak.update(cx, |this, cx| {
                if this.tickets.get(&key) != Some(&ticket) {
                    return;
                }
                this.tickets.remove(&key);
                this.busy = false;
                match result {
                    Ok(_) => {
                        this.clear_message = Some((submitted, submitted_revision));
                        this.refresh(cx);
                    }
                    Err(error) => this.set_error(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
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

    fn stage_state(&self, path: &str) -> Option<(bool, bool, bool)> {
        self.status
            .as_ref()?
            .changes
            .iter()
            .find(|change| change.path == path)
            .map(|change| {
                let groups = change.groups();
                (
                    groups.contains(&Group::Staged),
                    groups.contains(&Group::Staged) && groups.contains(&Group::Changes),
                    !groups.contains(&Group::Conflicts),
                )
            })
    }

    fn row(&self, id: String, active: bool) -> Button {
        let selected = self.theme.selected;
        let id = SharedString::from(id);
        Button::new(id.clone())
            .accessibility_id(id)
            .ghost()
            .small()
            .w_full()
            .min_h(px(28.))
            .px(px(6.))
            .rounded(px(6.))
            .cursor_pointer()
            .selected(active)
            .when(active, move |row| row.bg(selected))
    }

    fn stage_button(
        &self,
        path: String,
        staged: bool,
        partial: bool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let id = SharedString::from(format!("review-stage/{path}"));
        let action = if !enabled {
            format!("{} {path}", self.t("Resolve conflict", "解决冲突"))
        } else if staged {
            format!("{} {path}", self.t("Unstage", "取消暂存"))
        } else {
            format!("{} {path}", self.t("Stage", "暂存"))
        };
        Button::new(id.clone())
            .accessibility_id(id)
            .accessibility_label(action)
            .ghost()
            .small()
            .label(if !enabled {
                self.t("Conflict", "冲突")
            } else if partial {
                self.t("Partially staged", "部分暂存")
            } else if staged {
                self.t("Staged", "已暂存")
            } else {
                self.t("Stage", "暂存")
            })
            .disabled(self.busy || !enabled)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.stage(path.clone(), staged, cx);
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

    fn checkpoint_rows(&self, body: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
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
                let mut row = self
                    .row(format!("review-file/{path}"), index == self.active_row)
                    .accessibility_label(format!("{} {path}", self.t("Open diff", "打开差异")))
                    .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                    .child(self.counts(file.added, file.removed, file.binary == Some(true)));
                if let Some((staged, partial, enabled)) = self.stage_state(&path) {
                    row = row.child(self.stage_button(path, staged, partial, enabled, cx));
                }
                body.child(row.on_click(cx.listener(move |this, _, _, cx| {
                    this.active_row = index;
                    cx.emit(ReviewEvent::OpenDiff {
                        path: open_path.clone(),
                        scope: open_scope.clone(),
                    });
                })))
            })
    }

    fn branch_rows(&self, mut body: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(status) = self.status.as_ref() else {
            return body.child(self.note(self.t("Loading changes…", "正在读取改动…")));
        };
        if status.changes.is_empty() {
            return body
                .child(self.note(self.t("No changes in the working tree.", "工作区没有改动。")));
        }
        for (index, change) in status.changes.iter().enumerate() {
            let path = change.path.clone();
            let open_path = path.clone();
            let groups = change.groups();
            let staged = groups.contains(&Group::Staged);
            let partial = staged && groups.contains(&Group::Changes);
            let stage_enabled = !groups.contains(&Group::Conflicts);
            let summary = self.branch_summaries.get(&path);
            body = body.child(
                self.row(format!("review-branch/{path}"), index == self.active_row)
                    .accessibility_label(format!("{} {path}", self.t("Open diff", "打开差异")))
                    .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                    .child(match summary {
                        Some(summary) => {
                            self.counts(Some(summary.added), Some(summary.removed), summary.binary)
                        }
                        None => self.counts(None, None, false),
                    })
                    .child(self.stage_button(path, staged, partial, stage_enabled, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_row = index;
                        cx.emit(ReviewEvent::OpenDiff {
                            path: open_path.clone(),
                            scope: "working-tree".into(),
                        });
                    })),
            );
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
}

impl Render for ReviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((submitted, revision)) = self.clear_message.take()
            && self.message_revision == revision
            && self.message.read(cx).value() == submitted
        {
            self.message
                .update(cx, |message, cx| message.set_value("", window, cx));
        }
        self.active_row = self
            .active_row
            .min(self.visible_rows().len().saturating_sub(1));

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
            .bg(self.theme.panel)
            .text_color(self.theme.text)
            .font_family(self.theme.ui_font.clone())
            .text_size(px(13.));

        let owner = cx.weak_entity();
        let history_label = self.t("History", "历史");
        let sync_label = self.t("Sync", "同步");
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
                    Button::new("review-more")
                        .accessibility_id("review-more")
                        .accessibility_label(self.t("More Git actions", "更多 Git 操作"))
                        .ghost()
                        .small()
                        .child(Icon::new(IconName::Ellipsis).with_size(px(15.)))
                        .tooltip(self.t("More Git actions", "更多 Git 操作"))
                        .dropdown_menu(move |menu, _, _| {
                            let history = owner.clone();
                            let sync = owner.clone();
                            menu.item(PopupMenuItem::new(history_label).on_click(
                                move |_, _, cx| {
                                    let _ = history
                                        .update(cx, |_, cx| cx.emit(ReviewEvent::ShowHistory));
                                },
                            ))
                            .item(
                                PopupMenuItem::new(sync_label).on_click(move |_, _, cx| {
                                    let _ = sync.update(cx, |_, cx| cx.emit(ReviewEvent::Sync));
                                }),
                            )
                        }),
                ),
        );

        let mut tabs = div()
            .id("review-scopes")
            .accessibility_id("review-scopes")
            .w_full()
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(7.))
            .bg(self.theme.hover);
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
            let active_background = self.theme.background;
            let active_text = self.theme.accent;
            tabs = tabs.child(
                Button::new(("review-scope", scope_index(scope)))
                    .accessibility_id(format!("review-scope-{}", scope_name(scope)))
                    .ghost()
                    .small()
                    .flex_1()
                    .px_0()
                    .label(format!("{label} {count_label}"))
                    .when(failed, |button| {
                        button.tooltip(self.t("Range unavailable", "此范围不可用"))
                    })
                    .selected(selected)
                    .when(selected, move |button| {
                        button.bg(active_background).text_color(active_text)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.select_scope(scope, cx))),
            );
        }
        body = body.child(tabs);

        let verification = match (
            &self.verification.command,
            &self.verification.result,
            &self.verification.time,
        ) {
            (Some(command), Some(result), Some(time)) => format!("{command} · {result} · {time}"),
            _ => self
                .t("Verification has not been run.", "尚未运行验证。")
                .into(),
        };
        body = body.child(
            self.note(verification)
                .id("review-verification")
                .accessibility_id("review-verification"),
        );
        if self.verification.changed_after_run > 0 {
            let entry_id = self.run_entry_id.clone();
            body = body.child(
                Button::new("review-rerun")
                    .accessibility_id("review-rerun")
                    .ghost()
                    .small()
                    .label(format!(
                        "{} {} {}",
                        self.t("Changed after run:", "之后又改了"),
                        self.verification.changed_after_run,
                        self.t("files · Rerun", "个文件 · 重跑")
                    ))
                    .disabled(entry_id.is_none())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if let Some(entry_id) = entry_id.clone() {
                            cx.emit(ReviewEvent::Rerun { entry_id });
                        }
                    })),
            );
        }

        if let Some(error) = self.checkpoint_error.as_ref() {
            let detail = error.detail.clone();
            body = body.child(
                div()
                    .id("review-checkpoint-error")
                    .accessibility_id("review-checkpoint-error")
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
                    .child(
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
                    .when(self.show_checkpoint_details, |banner| {
                        banner.child(
                            div()
                                .id("review-checkpoint-error-detail")
                                .accessibility_id("review-checkpoint-error-detail")
                                .font_family(self.theme.mono_font.clone())
                                .text_size(px(11.))
                                .text_color(self.theme.muted)
                                .max_h(px(160.))
                                .overflow_y_scroll()
                                .child(detail),
                        )
                    }),
            );
        }

        if checkpoint_scope_unavailable(self.selected_scope, self.review.as_ref()) {
            body = body.child(self.note(self.t(
                "Review is unavailable for this session.",
                "此会话无法审查改动。",
            )));
        } else {
            body = if self.selected_scope == ReviewScope::WorkingTree {
                self.branch_rows(body, cx)
            } else {
                self.checkpoint_rows(body, cx)
            };
        }

        let staged_names = staged_names(self.status.as_ref());
        let commit_label = if staged_names.is_empty() {
            self.t("No staged files", "没有已暂存文件").to_owned()
        } else {
            format!(
                "{} {} {}",
                self.t("Commit", "提交已暂存的"),
                staged_names.len(),
                self.t("staged files", "个文件")
            )
        };
        let names = if self.lang == Language::Chinese {
            staged_names.join("、")
        } else {
            staged_names.join(", ")
        };
        let commit_disabled =
            self.busy || staged_names.is_empty() || self.message.read(cx).value().trim().is_empty();
        let commit_background = self.theme.accent;
        let disabled_background = self.theme.hover;
        let disabled_text = self.theme.muted;
        body = body.child(
            div()
                .id("review-commit-box")
                .accessibility_id("review-commit-box")
                .mt(px(6.))
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(9.))
                .border_1()
                .border_color(self.theme.border)
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .child(self.t("Commit message", "提交说明")),
                )
                .child(
                    Textarea::new(&self.message)
                        .appearance(false)
                        .bordered(false)
                        .accessibility_id("review-commit-message")
                        .aria_label(self.t("Commit message", "提交说明")),
                )
                .child(
                    self.note(if names.is_empty() {
                        self.t("Stage files to commit them.", "暂存文件后即可提交。")
                            .to_owned()
                    } else {
                        format!("{} {names}", self.t("Will commit:", "将提交："))
                    })
                    .id("review-commit-files")
                    .accessibility_id("review-commit-files"),
                )
                .child(
                    Button::new("review-commit")
                        .accessibility_id("review-commit")
                        .primary()
                        .label(commit_label)
                        .disabled(commit_disabled)
                        .when(!commit_disabled, move |button| {
                            button.bg(commit_background).text_color(rgb(0xffffff))
                        })
                        .when(commit_disabled, move |button| {
                            button.bg(disabled_background).text_color(disabled_text)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.commit(cx))),
                ),
        );

        if let Some(error) = self.error.as_ref()
            && self
                .checkpoint_error
                .as_ref()
                .is_none_or(|checkpoint| checkpoint.summary.as_str() != error.summary.as_str())
        {
            body = body.child(
                div()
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
        body.track_scroll(&self.row_scroll)
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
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
    let turn_before = review.checkpoints.iter().find(|checkpoint| {
        checkpoint.status == "ready" && checkpoint.kind == "turn" && checkpoint.label.is_some()
    });
    let turn = turn_before.map(|before| {
        let to = before.turn_id.as_ref().and_then(|turn_id| {
            review
                .checkpoints
                .iter()
                .take_while(|checkpoint| checkpoint.id != before.id)
                .find(|checkpoint| {
                    checkpoint.status == "ready"
                        && checkpoint.kind == "turn"
                        && checkpoint.label.is_none()
                        && checkpoint.turn_id.as_ref() == Some(turn_id)
                })
                .map(|checkpoint| checkpoint.id.clone())
        });
        CheckpointRange {
            from: before.id.clone(),
            to,
        }
    });
    (turn, session)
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
        .flat_map(|status| &status.changes)
        .filter(|change| change.groups().contains(&Group::Staged))
        .map(|change| change.path.clone())
        .collect()
}

fn legacy_commit_guard(status: &Status) -> LegacyCommitGuard {
    let snapshot = status.selected_commit.as_ref();
    let mut staged = status
        .changes
        .iter()
        .filter(|change| change.groups().contains(&Group::Staged))
        .map(|change| {
            (
                change.path.clone(),
                change.original_path.clone(),
                change.index_status.clone(),
            )
        })
        .collect::<Vec<_>>();
    staged.sort();
    LegacyCommitGuard {
        head: snapshot
            .and_then(|snapshot| snapshot.get("head"))
            .filter(|head| head.is_object())
            .cloned(),
        index_fingerprint: snapshot
            .and_then(|snapshot| snapshot.get("indexFingerprint"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        staged,
    }
}

fn legacy_commit_matches(expected: &LegacyCommitGuard, current: &Status) -> bool {
    let current = legacy_commit_guard(current);
    if expected.head != current.head {
        return false;
    }
    match expected.index_fingerprint.as_ref() {
        Some(expected_fingerprint) => {
            current.index_fingerprint.as_ref() == Some(expected_fingerprint)
        }
        None => expected.staged == current.staged,
    }
}

fn commit_request(status: &Status, message: &str) -> Option<(&'static str, Value)> {
    let selected = status
        .changes
        .iter()
        .filter(|change| change.groups().contains(&Group::Staged))
        .map(|change| {
            let mut entry = json!({"path": change.path, "indexStatus": change.index_status});
            if let Some(original_path) = change.original_path.as_ref() {
                entry["originalPath"] = json!(original_path);
            }
            entry
        })
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return None;
    }
    let guarded = status.selected_commit.as_ref().filter(|snapshot| {
        snapshot["supported"].as_bool() == Some(true)
            && snapshot["head"].is_object()
            && snapshot["indexFingerprint"].as_str().is_some()
    });
    if let Some(snapshot) = guarded {
        Some((
            "git.commit.selected",
            json!({
                "message": message,
                "selected": selected,
                "expectedHead": snapshot["head"],
                "expectedIndexFingerprint": snapshot["indexFingerprint"]
            }),
        ))
    } else {
        Some(("git.commit", json!({"message": message})))
    }
}

/// Extracts one actionable line only when warning chatter dominates Git's
/// stderr. The caller keeps the original string for the Details disclosure.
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
    let warning_count = lines
        .iter()
        .filter(|line| line.starts_with("warning:"))
        .count();
    let non_warning = lines
        .iter()
        .copied()
        .filter(|line| !line.starts_with("warning:"))
        .collect::<Vec<_>>();
    if warning_count == 0 || warning_count < non_warning.len() {
        return None;
    }
    Some(
        non_warning
            .iter()
            .rev()
            .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
            .or_else(|| non_warning.last())
            .map_or_else(
                || "Git operation failed.".to_owned(),
                |line| (*line).to_owned(),
            ),
    )
}

fn checkpoint_git_error(review: &Review) -> Option<GitError> {
    review
        .checkpoints
        .iter()
        .find(|checkpoint| checkpoint.status == "failed" && checkpoint.error.is_some())
        .and_then(|checkpoint| checkpoint.error.as_ref())
        .and_then(|detail| {
            compact_git_error(detail).map(|summary| GitError {
                summary,
                detail: detail.clone(),
            })
        })
}

#[cfg(test)]
mod tests {
    use super::{
        CheckpointRange, ReviewScope, active_turn_range, checkpoint_git_error, checkpoint_ranges,
        checkpoint_scope_unavailable, commit_request, compact_git_error, legacy_commit_guard,
        legacy_commit_matches, line_counts, scope_name, working_tree_file_count,
    };
    use crate::model::{Pair, Review, Status};
    use serde_json::{Value, json};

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
        let (method, payload) = commit_request(&status, "message").unwrap();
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
            status.selected_commit.unwrap()["head"]
        );
    }

    #[test]
    fn unsupported_selected_commit_falls_back_to_all_staged_commit() {
        let status: Status = serde_json::from_value(json!({
            "branch":"main","upstream":null,"ahead":0,"behind":0,
            "selectedCommit":{"supported":false,"head":{"kind":"unborn","target":"refs/heads/main"},"indexFingerprint":"x"},
            "changes":[
                {"path":"staged.txt","originalPath":null,"indexStatus":"A","worktreeStatus":" ","untracked":false}
            ]
        })).unwrap();
        assert_eq!(commit_request(&status, "message").unwrap().0, "git.commit");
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
    fn compact_error_requires_warning_chatter_and_keeps_full_failures_elsewhere() {
        assert_eq!(compact_git_error("git_failed: fatal: no remote"), None);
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
    fn legacy_commit_preflight_fences_the_displayed_index() {
        let status = |fingerprint: Option<&str>, staged: &[&str]| -> Status {
            let selected_commit = fingerprint.map(|fingerprint| {
                json!({
                    "supported": false,
                    "head": {"kind":"branch","oid":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","target":"refs/heads/main"},
                    "indexFingerprint": fingerprint
                })
            });
            serde_json::from_value(json!({
                "branch":"main","upstream":null,"ahead":0,"behind":0,
                "selectedCommit": selected_commit,
                "changes": staged.iter().map(|path| json!({
                    "path": path,"originalPath":null,"indexStatus":"M","worktreeStatus":" ","untracked":false
                })).collect::<Vec<_>>()
            }))
            .unwrap()
        };

        let shown = status(Some("one"), &["a.txt"]);
        let expected = legacy_commit_guard(&shown);
        assert!(legacy_commit_matches(
            &expected,
            &status(Some("one"), &["a.txt"])
        ));
        assert!(!legacy_commit_matches(
            &expected,
            &status(Some("two"), &["a.txt"])
        ));

        let fallback = legacy_commit_guard(&status(None, &["a.txt"]));
        assert!(!legacy_commit_matches(
            &fallback,
            &status(None, &["a.txt", "b.txt"])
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

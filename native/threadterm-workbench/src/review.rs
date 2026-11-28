//! The standalone Git review sidebar used by the shell's Git view.
mod verification;
use crate::{
    Language, Scope, WorkbenchTheme,
    model::{Review, ReviewFiles, Status},
};
use gpui_kit::{
    component::{
        Disableable, Selectable, Sizable,
        button::{Button, ButtonVariants},
        input::{Textarea, TextareaState},
    },
    prelude::FluentBuilder,
    *,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use threadterm_client::Client;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReviewScope {
    ThisTurn,
    ThisSession,
    #[default]
    Branch,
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

/// A live GPUI entity. The shell supplies verification provenance with
/// `set_verification`, while this view owns Git reads and mutations.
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
    files: Option<ReviewFiles>,
    message: Entity<TextareaState>,
    focus: FocusHandle,
    busy: bool,
    sequence: u64,
    error: Option<GitError>,
    show_details: bool,
    scroll: ScrollHandle,
    selected_file: usize,
    refresh_generation: u64,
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
        let message = cx.new(|cx| TextareaState::new(window, cx).rows(2));
        let mut view = Self {
            client,
            scope,
            session_id: session_id.into(),
            lang,
            theme,
            selected_scope: ReviewScope::Branch,
            verification: Verification::default(),
            run_entry_id: None,
            status: None,
            review: None,
            files: None,
            message,
            focus: cx.focus_handle(),
            busy: false,
            sequence: 0,
            error: None,
            show_details: false,
            scroll: ScrollHandle::new(),
            selected_file: 0,
            refresh_generation: 0,
        };
        view.refresh(cx);
        view
    }
    pub fn set_session(&mut self, session_id: impl Into<String>, cx: &mut Context<Self>) {
        let next = session_id.into();
        if self.session_id != next {
            self.session_id = next;
            self.review = None;
            self.files = None;
            self.refresh(cx);
        }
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
        self.refresh(cx);
    }
    /// Shell shortcut target while the retained Git sidebar is visible.
    pub fn focus_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }
    pub fn branch_paths(&self) -> Vec<String> {
        self.status
            .as_ref()
            .map(|status| {
                status
                    .changes
                    .iter()
                    .map(|change| change.path.clone())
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
    fn request<T: DeserializeOwned + 'static>(
        &mut self,
        key: &'static str,
        method: &'static str,
        params: Value,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.sequence += 1;
        let ticket = self.sequence;
        let generation = self.refresh_generation;
        let client = self.client.clone();
        cx.spawn(async move |weak, cx| {
            let result = client.call::<T>(method, params).await;
            let _ = weak.update(cx, |this, cx| {
                if generation != this.refresh_generation
                    || (key == "files" && ticket != this.sequence)
                {
                    return;
                }
                match result {
                    Ok(value) => apply(this, value, cx),
                    Err(error) => {
                        let detail = error.to_string();
                        this.error = Some(GitError {
                            summary: compact_git_error(&detail).unwrap_or_else(|| detail.clone()),
                            detail,
                        });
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
        let session_id = self.session_id.clone();
        let client = self.client.clone();
        cx.spawn(async move |weak, cx| {
            let result = client.request(method, params).await;
            let _ = weak.update(cx, |this, cx| {
                this.busy = false;
                if this.session_id != session_id {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(value) => apply(this, value, cx),
                    Err(error) => {
                        let detail = error.to_string();
                        this.error = Some(GitError {
                            summary: compact_git_error(&detail).unwrap_or_else(|| detail.clone()),
                            detail,
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn refresh_verification(
        &mut self,
        generation: u64,
        paths: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        let scope = self.scope.clone();
        let lang = self.lang;
        cx.spawn(async move |weak, cx| {
            let result = verification::read(client, scope, paths, lang).await;
            let _ = weak.update(cx, |this, cx| {
                if this.refresh_generation != generation {
                    return;
                }
                match result {
                    Ok((verification, entry_id)) => {
                        this.verification = verification;
                        this.run_entry_id = entry_id;
                    }
                    Err(error) => {
                        let detail = error.to_string();
                        this.error = Some(GitError {
                            summary: compact_git_error(&detail).unwrap_or_else(|| detail.clone()),
                            detail,
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_generation += 1;
        let generation = self.refresh_generation;
        self.error = None;
        self.request(
            "status",
            "git.status",
            self.params(json!({})),
            move |this, status: Status, cx| {
                if this.refresh_generation != generation {
                    return;
                }
                let paths = status
                    .changes
                    .iter()
                    .map(|change| change.path.clone())
                    .collect();
                this.status = Some(status);
                this.refresh_verification(generation, paths, cx);
            },
            cx,
        );
        self.request(
            "review",
            "review.list",
            json!({"sessionId": self.session_id}),
            move |this, review: Review, cx| {
                if this.refresh_generation != generation {
                    return;
                }
                this.review = Some(review);
                this.refresh_files(cx);
            },
            cx,
        );
    }
    fn checkpoint_for_scope(&self) -> Option<String> {
        let review = self.review.as_ref()?;
        let ready: Vec<_> = review
            .checkpoints
            .iter()
            .filter(|checkpoint| checkpoint.status == "ready")
            .collect();
        match self.selected_scope {
            ReviewScope::ThisTurn => ready.first().map(|checkpoint| checkpoint.id.clone()),
            ReviewScope::ThisSession => ready.last().map(|checkpoint| checkpoint.id.clone()),
            ReviewScope::Branch => None,
        }
    }
    fn refresh_files(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.checkpoint_for_scope() else {
            self.files = None;
            return;
        };
        self.files = None;
        self.request(
            "files",
            "review.changes",
            json!({"sessionId": self.session_id, "from": from}),
            |this, files, _| this.files = Some(files),
            cx,
        );
    }
    fn select_scope(&mut self, scope: ReviewScope, cx: &mut Context<Self>) {
        self.selected_scope = scope;
        self.selected_file = 0;
        self.refresh_files(cx);
        cx.notify();
    }
    fn stage(&mut self, path: String, staged: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let method = if staged { "git.unstage" } else { "git.stage" };
        self.mutation(
            method,
            self.params(json!({"paths": [path], "operationId": uuid::Uuid::new_v4().to_string()})),
            |this, _: Value, cx| this.refresh(cx),
            cx,
        );
    }
    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let message = self.message.read(cx).value().trim().to_owned();
        if message.is_empty() {
            self.error = Some(GitError {
                summary: self.t("Enter a commit message.", "请输入提交说明。").into(),
                detail: String::new(),
            });
            cx.notify();
            return;
        }
        self.mutation(
            "git.commit",
            self.params(
                json!({"message": message, "operationId": uuid::Uuid::new_v4().to_string()}),
            ),
            |this, _: Value, cx| this.refresh(cx),
            cx,
        );
    }
}

impl Render for ReviewView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let checkpoint_count = self.files.as_ref().map_or(0, |files| files.files.len());
        let branch_count = self
            .status
            .as_ref()
            .map_or(0, |status| status.changes.len());
        let has_checkpoint = self.review.as_ref().is_some_and(|review| {
            review
                .checkpoints
                .iter()
                .any(|checkpoint| checkpoint.status == "ready")
        });
        let keyboard_files: Vec<(String, String)> = if self.selected_scope == ReviewScope::Branch {
            self.status
                .as_ref()
                .map(|status| {
                    status
                        .changes
                        .iter()
                        .map(|change| {
                            let staged = change.groups().contains(&crate::model::Group::Staged);
                            (
                                change.path.clone(),
                                if staged { "staged" } else { "branch" }.into(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else if let (Some(files), Some(from)) = (&self.files, self.checkpoint_for_scope()) {
            files
                .files
                .iter()
                .map(|file| (file.path.clone(), format!("checkpoint:{from}")))
                .collect()
        } else {
            Vec::new()
        };
        let file_offset = 2 + usize::from(self.verification.changed_after_run > 0);
        let mut body = div()
            .id("review-list")
            .track_focus(&self.focus)
            .track_scroll(&self.scroll)
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .p(px(10.))
            .gap(px(8.))
            .bg(self.theme.panel)
            .text_color(self.theme.text)
            .font_family(self.theme.ui_font.clone())
            .text_size(px(13.))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if this.message.read(cx).focus_handle(cx).is_focused(window)
                    || keyboard_files.is_empty()
                {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => this.selected_file = this.selected_file.saturating_sub(1),
                    "down" => {
                        this.selected_file = (this.selected_file + 1).min(keyboard_files.len() - 1)
                    }
                    "enter" | "space" => {
                        let (path, scope) =
                            &keyboard_files[this.selected_file.min(keyboard_files.len() - 1)];
                        cx.emit(ReviewEvent::OpenDiff {
                            path: path.clone(),
                            scope: scope.clone(),
                        });
                    }
                    _ => return,
                }
                this.scroll.scroll_to_item(file_offset + this.selected_file);
                cx.notify();
                cx.stop_propagation();
            }));
        let mut tabs = div()
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(7.))
            .bg(self.theme.hover);
        for scope in [
            ReviewScope::ThisTurn,
            ReviewScope::ThisSession,
            ReviewScope::Branch,
        ] {
            if scope == ReviewScope::ThisTurn && !has_checkpoint {
                continue;
            }
            let count = if scope == ReviewScope::Branch {
                branch_count
            } else {
                checkpoint_count
            };
            let label = match scope {
                ReviewScope::ThisTurn => self.t("This turn", "本轮"),
                ReviewScope::ThisSession => self.t("This session", "本会话"),
                ReviewScope::Branch => self.t("Branch", "分支"),
            };
            tabs = tabs.child(
                Button::new(("review-scope", scope as usize))
                    .ghost()
                    .small()
                    .label(format!("{label} {count}"))
                    .selected(scope == self.selected_scope)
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
            div()
                .text_size(px(12.))
                .text_color(self.theme.muted)
                .child(verification),
        );
        if self.verification.changed_after_run > 0 {
            let entry_id = self.run_entry_id.clone();
            body = body.child(
                Button::new("review-rerun")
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
        let mut staged_names = Vec::new();
        if self.selected_scope == ReviewScope::Branch {
            if let Some(status) = &self.status {
                for (index, change) in status.changes.iter().enumerate() {
                    let staged = change.groups().contains(&crate::model::Group::Staged);
                    if staged {
                        staged_names.push(change.path.clone());
                    }
                    let path = change.path.clone();
                    let toggle = path.clone();
                    body = body.child(
                        div()
                            .id(SharedString::from(format!("review-row-{path}")))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(28.))
                            .when(index == self.selected_file, |row| {
                                row.bg(self.theme.selected)
                            })
                            .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                            .child(
                                Button::new(SharedString::from(format!("review-stage-{path}")))
                                    .ghost()
                                    .small()
                                    .label(if staged {
                                        self.t("Unstage", "取消暂存")
                                    } else {
                                        self.t("Stage", "暂存")
                                    })
                                    .disabled(self.busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.stage(toggle.clone(), staged, cx)
                                    })),
                            )
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ReviewEvent::OpenDiff {
                                    path: path.clone(),
                                    scope: if staged {
                                        "staged".into()
                                    } else {
                                        "branch".into()
                                    },
                                })
                            })),
                    );
                }
            }
        } else if let (Some(files), Some(from)) = (&self.files, self.checkpoint_for_scope()) {
            for (index, file) in files.files.iter().enumerate() {
                let path = file.path.clone();
                let scope = format!("checkpoint:{from}");
                body = body.child(
                    Button::new(SharedString::from(format!("review-file-{path}")))
                        .ghost()
                        .small()
                        .w_full()
                        .selected(index == self.selected_file)
                        .label(format!(
                            "{} +{} −{}",
                            path,
                            file.added.unwrap_or(0),
                            file.removed.unwrap_or(0)
                        ))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ReviewEvent::OpenDiff {
                                path: path.clone(),
                                scope: scope.clone(),
                            })
                        })),
                );
            }
        }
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
        let commit_box = div()
            .mt(px(6.))
            .p(px(8.))
            .rounded(px(7.))
            .bg(self.theme.hover)
            .child(
                Textarea::new(&self.message)
                    .appearance(false)
                    .bordered(false)
                    .aria_label(self.t("Commit message", "提交说明")),
            )
            .child(
                Button::new("review-commit")
                    .primary()
                    .label(commit_label)
                    .disabled(self.busy || staged_names.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.commit(cx))),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(self.theme.muted)
                    .child(staged_names.join(" · ")),
            );
        body = body.child(commit_box);
        let more = div()
            .flex()
            .gap(px(4.))
            .child(
                Button::new("review-history")
                    .ghost()
                    .small()
                    .label(self.t("History", "历史"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ReviewEvent::ShowHistory))),
            )
            .child(
                Button::new("review-sync")
                    .ghost()
                    .small()
                    .label(self.t("Sync", "同步"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ReviewEvent::Sync))),
            );
        body = body.child(more);
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(self.theme.danger)
                    .child(error.summary.clone()),
            );
            if !error.detail.is_empty() {
                let detail = error.detail.clone();
                body = body.child(
                    Button::new("review-error-details")
                        .ghost()
                        .small()
                        .label(self.t("Details", "详情"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.show_details = !this.show_details;
                            cx.notify();
                        })),
                );
                if self.show_details {
                    body = body.child(
                        div()
                            .text_size(px(11.))
                            .text_color(self.theme.muted)
                            .child(detail),
                    );
                }
            }
        }
        body
    }
}

/// Extracts the actionable part of warning-heavy Git stderr.
pub fn compact_git_error(error: &str) -> Option<String> {
    let stderr = error.strip_prefix("git_failed:")?.trim();
    let non_warning: Vec<_> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("warning:"))
        .collect();
    let last = non_warning.last()?;
    Some(
        non_warning
            .iter()
            .rev()
            .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
            .unwrap_or(last)
            .to_string(),
    )
}

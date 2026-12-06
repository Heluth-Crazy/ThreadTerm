use super::*;
use crate::ui::{column, glyph, line};
use gpui_kit::{
    assets::IconName as Glyph,
    component::{Disableable, Selectable, Sizable, button::ButtonVariants, input::Textarea},
    prelude::FluentBuilder,
};
use serde::Deserialize;
use std::collections::HashSet;
use threadterm_mac as mac;

#[derive(Default)]
pub(crate) struct ScmState {
    pub change_list: std::cell::OnceCell<ListState>,
    pub surface: ScmSurface,
    pub history: Option<GitLog>,
    pub history_failed: bool,
    pub history_detail: Option<GitCommitDetail>,
    pub stashes: Option<GitStashes>,
    pub review_agent: Option<String>,
    pub reviewers: Vec<(String, String)>,
    pub review_scope: ReviewScope,
    pub selected_staged: HashSet<String>,
    pub selected_changes: HashSet<String>,
    pub selected_untracked: HashSet<String>,
    pub branch_mode: bool,
    pub branch_menu_open: bool,
    pub branch_compare: Option<BranchCompare>,
    pub compare: crate::scm_compare::CompareState,
    pub push_preview: Option<PushPreview>,
    pub review_start_pending: bool,
    pub actions: crate::scm_actions::ScmActions,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ReviewScope {
    Turn,
    Session,
    #[default]
    Uncommitted,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScmSurface {
    #[default]
    Changes,
    History,
    Stashes,
}

#[derive(Deserialize)]
pub(crate) struct GitLog {
    pub commits: Vec<GitCommit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitCommit {
    pub hash: String,
    pub author_name: String,
    pub subject: String,
}
#[derive(Deserialize)]
pub(crate) struct GitCommitDetail {
    pub commit: GitCommit,
    pub files: Vec<GitCommitFile>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitCommitFile {
    pub path: String,
    pub original_path: Option<String>,
    pub status: String,
}

#[derive(Deserialize)]
pub(crate) struct GitStashes {
    pub entries: Vec<GitStash>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitStash {
    pub oid: String,
    pub message: String,
    pub branch: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BranchCompare {
    pub base: BranchCompareBase,
    pub merge_base: String,
    pub head: String,
    pub files: Vec<BranchCompareFile>,
    pub truncated: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BranchCompareBase {
    pub r#ref: String,
    pub oid: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BranchCompareFile {
    pub path: String,
    pub original_path: Option<String>,
    pub status: String,
    pub additions: usize,
    pub deletions: usize,
    pub binary: bool,
    #[serde(default)]
    pub counts_unknown: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PushPreview {
    pub branch: String,
    pub remote: String,
    pub remote_branch: String,
    pub set_upstream: bool,
    pub ahead: PushRange,
    pub behind: PushRange,
}
#[derive(Deserialize)]
pub(crate) struct PushRange {
    pub count: usize,
}

impl Workbench {
    /// Appends the desktop-equivalent SCM actions to the shared panel header.
    /// The More control expands a real action list within the GPUI panel.
    pub(super) fn scm_header(&self, header: Div, cx: &mut Context<Self>) -> Div {
        self.scm_actions_header(header, cx)
    }

    pub(super) fn review_header(&self, header: Div, cx: &mut Context<Self>) -> Div {
        header.child(
            self.icon(
                "review-with-agent",
                Glyph::Sparkles,
                self.t("Review with agent", "请智能体审查"),
            )
            .disabled(
                self.busy
                    || self.session.is_none()
                    || !self.review.as_ref().is_some_and(|r| r.available),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.scm.review_scope = if this.checkpoint.is_some() {
                    ReviewScope::Turn
                } else if this
                    .review
                    .as_ref()
                    .is_some_and(|r| r.checkpoints.iter().any(|c| c.status == "ready"))
                {
                    ReviewScope::Session
                } else {
                    ReviewScope::Uncommitted
                };
                this.scm.review_start_pending = true;
                cx.notify();
            })),
        )
    }

    pub(super) fn parity_scm_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        let surface = || {
            column()
                .id("source-control")
                .size_full()
                .overflow_y_scroll()
                .p(px(10.))
                .gap(px(6.))
        };
        if let Some(confirm) = &self.confirm {
            return self.scm_discard(surface(), confirm, cx);
        }
        if let Some(actions) = self.render_scm_actions(cx) {
            return actions;
        }
        match self.scm.surface {
            ScmSurface::History => return self.scm_history(surface(), cx),
            ScmSurface::Stashes => return self.scm_stashes(surface(), cx),
            ScmSurface::Changes => {}
        }
        let Some(status) = &self.status else {
            let body = surface().child(self.note(if self.status_refresh_failed {
                self.t(
                    "The staging list could not be refreshed.",
                    "暂存清单未能刷新。",
                )
            } else {
                self.t("Loading…", "正在加载…")
            }));
            return if self.status_refresh_failed {
                body.child(
                    self.text_button(
                        "retry-status",
                        self.t(
                            "Staging list could not refresh · Retry",
                            "暂存清单未能刷新 · 重试",
                        ),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.load_status(cx))),
                )
                .into_any_element()
            } else {
                body.into_any_element()
            };
        };
        let mut body = column()
            .id("source-control")
            .size_full()
            .pr(px(11.))
            .pt(px(8.));
        body = body.child(self.scm_toolbar(status, cx));
        if self.scm.branch_mode || self.scm.branch_menu_open || self.scm.push_preview.is_some() {
            return self.scm_branch(body, cx);
        }
        body = body.child(self.scm_composer(status, cx));
        if status.changes.is_empty() {
            body =
                body.child(self.note(self.t("No changes in this worktree.", "此工作区没有更改。")));
        } else {
            body = body.child(self.change_groups(status, cx));
        }
        if let Some(stashes) = &self.scm.stashes
            && !stashes.entries.is_empty()
        {
            body = body.child(
                self.text_button(
                    "show-stashes",
                    format!("{} ({})", self.t("Stashes", "暂存"), stashes.entries.len()),
                )
                .on_click(cx.listener(|this, _, _, cx| this.show_scm_stashes(cx))),
            );
        }
        body.into_any_element()
    }

    fn scm_discard(
        &self,
        body: Stateful<Div>,
        confirm: &Confirmation,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        body.child(self.note(self.t("Discard changes?", "丢弃更改？")))
            .child(self.note(confirm.path.clone()))
            .child(self.note(if confirm.untracked {
                self.t(
                    "Untracked files go to the Recycle Bin.",
                    "未跟踪文件将移到回收站。",
                )
            } else {
                self.t(
                    "Tracked files return to their staged version.",
                    "已跟踪文件将恢复为暂存区版本。",
                )
            }))
            .child(
                line()
                    .child(
                        self.text_button("cancel", self.t("Cancel", "取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        self.text_button("discard-confirm", self.t("Discard changes", "丢弃更改"))
                            .danger()
                            .on_click(cx.listener(|this, _, _, cx| this.discard(cx))),
                    ),
            )
            .into_any_element()
    }
    fn scm_history(&self, mut body: Stateful<Div>, cx: &mut Context<Self>) -> AnyElement {
        if !self.panel_host {
            body = body.child(
                line().child(
                    self.text_button("history-back", self.t("Back to changes", "返回更改"))
                        .on_click(cx.listener(|this, _, _, cx| this.show_scm_changes(cx))),
                ),
            ).child(self.note(self.t("Commit history", "提交历史")));
        }
        if let Some(detail) = &self.scm.history_detail {
            body = body
                .child(
                    self.text_button("history-list", self.t("Back to history", "返回历史列表"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.scm.history_detail = None;
                            cx.notify();
                        })),
                )
                .child(self.note(detail.commit.subject.clone()))
                .child(self.note(self.t("Changed files", "更改的文件")));
            let commit = detail.commit.hash.clone();
            for file in &detail.files {
                let target = Target::Commit {
                    path: file.path.clone(),
                    original_path: file.original_path.clone(),
                    commit: commit.clone(),
                };
                body = body.child(
                    self.row(format!("commit-file/{}/{}", commit, file.path))
                        .aria_label(file.path.clone())
                        .child(div().flex_1().truncate().child(file.path.clone()))
                        .child(file.status.clone())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.open_diff(target.clone(), cx)),
                        ),
                );
            }
            return body.into_any_element();
        }
        if let Some(history) = &self.scm.history {
            if history.commits.is_empty() {
                body = body.child(self.note(self.t("No commits yet.", "尚无提交。")));
            }
            for commit in &history.commits {
                let hash = commit.hash.clone();
                body = body.child(
                    self.row(format!("history/{}", commit.hash))
                        .aria_label(format!(
                            "{} · {} · {}",
                            commit.subject, commit.author_name, commit.hash
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(commit.subject.clone()),
                        )
                        .child(
                            div()
                                .text_color(self.theme.muted)
                                .child(commit.hash.chars().take(8).collect::<String>()),
                        )
                        .child(
                            div()
                                .text_color(self.theme.muted)
                                .child(commit.author_name.clone()),
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.show_commit(hash.clone(), cx)),
                        ),
                );
            }
        } else if self.scm.history_failed {
            body = body
                .child(self.note(self.t("Could not load history.", "无法读取提交历史。")))
                .child(self.text_button("history-retry", self.t("Retry", "重试"))
                    .on_click(cx.listener(|this, _, _, cx| this.show_scm_history(cx))));
        } else {
            body = body.child(self.note(self.t("Loading history…", "正在加载历史…")));
        }
        body.into_any_element()
    }
    fn scm_stashes(&self, mut body: Stateful<Div>, cx: &mut Context<Self>) -> AnyElement {
        body = body
            .child(
                line()
                    .child(
                        self.text_button("stash-back", self.t("Back to changes", "返回更改"))
                            .on_click(cx.listener(|this, _, _, cx| this.show_scm_changes(cx))),
                    )
                    .child(
                        self.text_button("stash-save", self.t("Stash changes", "暂存更改"))
                            .primary()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.open_stash_dialog(cx))),
                    ),
            )
            .child(self.note(self.t("Stashes", "暂存")));
        if let Some(stashes) = &self.scm.stashes {
            if stashes.entries.is_empty() {
                body = body.child(self.note(self.t("No stashes.", "没有暂存。")));
            }
            for stash in &stashes.entries {
                let oid = stash.oid.clone();
                body = body.child(
                    line()
                        .w_full()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(stash.message.clone()),
                        )
                        .child(stash.branch.clone().unwrap_or_default())
                        .child(
                            self.text_button(
                                SharedString::from(format!("stash-apply/{oid}")),
                                self.t("Apply", "应用"),
                            )
                            .disabled(self.busy)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.mutation(
                                        "git.stash.apply",
                                        json!({"oid": oid, "pop": false}),
                                        cx,
                                    )
                                },
                            )),
                        ),
                );
            }
        } else {
            body = body.child(self.note(self.t("Loading stashes…", "正在读取暂存…")));
        }
        body.into_any_element()
    }
    fn scm_toolbar(&self, status: &Status, cx: &mut Context<Self>) -> AnyElement {
        column()
            .flex_none()
            .child(
                line()
                    .mx(px(10.))
                    .p(px(2.))
                    .gap(px(1.))
                    .bg(self.theme.hover)
                    .rounded(px(7.))
                    .h(px(mac::FIELD_HEIGHT))
                    .flex_none()
                    .child(
                        self.text_button("scope-changes", self.t("Changes", "更改"))
                            .h(px(24.))
                            .selected(!self.scm.branch_mode)
                            .when(!self.scm.branch_mode, |b| b.bg(self.theme.background))
                            .flex_1()
                            .on_click(cx.listener(|this, _, _, cx| this.show_scm_changes(cx))),
                    )
                    .child(
                        self.text_button("scope-branch", self.t("Branch", "分支"))
                            .h(px(24.))
                            .selected(self.scm.branch_mode)
                            .when(self.scm.branch_mode, |b| b.bg(self.theme.background))
                            .flex_1()
                            .on_click(
                                cx.listener(|this, _, _, cx| this.show_branch_comparison(cx)),
                            ),
                    ),
            )
            .child(
                line()
                    .px(px(10.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .h(px(40.))
                    .flex_none()
                    .gap(px(1.))
                    .w_full()
                    .child(
                        self.text_button(
                            "branch",
                            status.branch.as_deref().unwrap_or("HEAD").to_owned(),
                        )
                        .icon(glyph(Glyph::GitBranch))
                        .h(px(mac::BUTTON_HEIGHT))
                        .bg(self.theme.hover)
                        .aria_expanded(self.scm.branch_menu_open)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.scm.branch_menu_open = !this.scm.branch_menu_open;
                            if this.scm.branch_menu_open {
                                this.load_branches(cx);
                                this.branch_menu_focus.focus(window, cx);
                            }
                            cx.notify()
                        })),
                    )
                    .child(div().flex_1())
                    .child(
                        self.icon("fetch", Glyph::CloudDownload, self.t("Fetch", "获取"))
                            .w(px(mac::BUTTON_HEIGHT))
                            .h(px(mac::BUTTON_HEIGHT))
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mutation("git.fetch", json!({}), cx)
                            })),
                    )
                    .child(
                        self.icon("pull", Glyph::ArrowDown, self.t("Pull", "拉取"))
                            .when(status.behind > 0, |b| b.label(status.behind.to_string()))
                            .w_auto()
                            .min_w(px(mac::BUTTON_HEIGHT))
                            .h(px(mac::BUTTON_HEIGHT))
                            .disabled(self.busy || status.upstream.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.mutation("git.pull", json!({}), cx)
                            })),
                    )
                    .child(
                        self.icon(
                            "push",
                            Glyph::ArrowUp,
                            if status.upstream.is_some() {
                                self.t("Push", "推送")
                            } else {
                                self.t("Publish branch", "发布分支")
                            },
                        )
                        .when(status.ahead > 0, |b| b.label(status.ahead.to_string()))
                        .w_auto()
                        .min_w(px(mac::BUTTON_HEIGHT))
                        .h(px(mac::BUTTON_HEIGHT))
                        .disabled(self.busy || status.branch.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.prepare_push(cx))),
                    ),
            )
            .into_any_element()
    }
    fn scm_branch(&self, mut body: Stateful<Div>, cx: &mut Context<Self>) -> AnyElement {
        body = body.overflow_y_scroll();
        if let Some(preview) = &self.scm.push_preview {
            body = body.child(
                line()
                    .child(
                        self.note(format!(
                            "{} {} → {}/{} · +{} / -{}",
                            self.t("Push preview", "推送预览"),
                            preview.branch,
                            preview.remote,
                            preview.remote_branch,
                            preview.ahead.count,
                            preview.behind.count,
                        ))
                        .flex_1(),
                    )
                    .child(
                        self.text_button("cancel-push", self.t("Cancel", "取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.scm.push_preview = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        self.text_button("confirm-push", self.t("Push", "推送"))
                            .primary()
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_push(cx))),
                    ),
            );
        }
        if let Some(branches) = self.branches.as_ref().filter(|_| self.scm.branch_menu_open) {
            let tokens = (&self.theme).into();
            let mut list = threadterm_mac::menu(tokens)
                .id("scm-branch-menu").accessibility_id("scm-branch-menu")
                .role(Role::Menu).aria_label(self.t("Switch branch", "切换分支"))
                .track_focus(&self.branch_menu_focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.scm.branch_menu_open = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }));
            for branch in &branches.branches {
                let name = branch.name.clone();
                let disabled = self.busy || branch.current || branch.worktree_path.is_some();
                let row = threadterm_mac::menu_item(
                    SharedString::from(format!("branch/{name}")), name.clone(), tokens, false, disabled)
                    .role(Role::RadioButton)
                    .aria_toggled(if branch.current { Toggled::True } else { Toggled::False })
                    .child(threadterm_mac::check(branch.current))
                    .child(glyph(if branch.remote { Glyph::Globe } else { Glyph::GitBranch }))
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mutation("git.checkout", json!({"branch": name}), cx)
                    }));
                list = list.child(row);
            }
            return body.child(list).into_any_element();
        }
        if self.scm.branch_mode {
            let committed_only = self.scm.compare.committed_only;
            body = body.child(
                line()
                    .child(
                        self.text_button(
                            "compare-working",
                            if committed_only {
                                self.t("Committed only", "仅已提交")
                            } else {
                                self.t("Working tree", "工作树")
                            },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_compare_committed_only(!committed_only, cx)
                        })),
                    )
                    .child(
                        self.text_button("compare-default", self.t("Default base", "默认基准"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.select_compare_base(None, cx)),
                            ),
                    ),
            );
            if let Some(branches) = &self.branches {
                for branch in branches.branches.iter().filter(|branch| !branch.current) {
                    let base = branch.name.clone();
                    body = body.child(
                        self.text_button(
                            SharedString::from(format!("compare-base/{base}")),
                            base.clone(),
                        )
                        .selected(self.scm.compare.base.as_deref() == Some(&base))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_compare_base(Some(base.clone()), cx)
                        })),
                    );
                }
            } else {
                body = body.child(
                    self.text_button(
                        "compare-load-branches",
                        self.t("Choose base branch", "选择基准分支"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.load_branches(cx))),
                );
            }
            if let Some(comparison) = &self.scm.branch_compare {
                body = body.child(self.note(format!(
                    "{} {} · {}",
                    self.t("Changes since", "自以下基准起的更改"),
                    comparison.base.r#ref,
                    comparison.head.chars().take(8).collect::<String>()
                )));
                if comparison.truncated {
                    body = body.child(
                        self.note(self.t("The file list was truncated.", "文件列表已截断。")),
                    );
                }
                if comparison.files.is_empty() {
                    body = body.child(self.note(self.t("No branch changes.", "没有分支更改。")));
                }
                for file in &comparison.files {
                    let target = Target::Compare {
                        path: file.path.clone(),
                        original_path: file.original_path.clone(),
                        base: json!({"ref": comparison.base.r#ref, "oid": comparison.base.oid}),
                        merge_base: comparison.merge_base.clone(),
                        committed_only: self.scm.compare.committed_only,
                    };
                    body = body.child(
                        self.row(format!("branch-compare/{}", file.path))
                            .child(div().flex_1().truncate().child(file.path.clone()))
                            .child(file.status.clone())
                            .child(if file.binary {
                                self.t("Binary", "二进制").to_owned()
                            } else if file.counts_unknown {
                                "—".to_owned()
                            } else {
                                format!("+{} −{}", file.additions, file.deletions)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_diff(target.clone(), cx)
                            })),
                    );
                }
            } else {
                body = body.child(self.note(self.t("Comparing branch…", "正在比较分支…")));
            }
            return body.into_any_element();
        }
        body.into_any_element()
    }
    fn scm_composer(&self, status: &Status, cx: &mut Context<Self>) -> AnyElement {
        let staged: Vec<_> = git::staged_changes(status).collect();
        let selected_commit = !self.scm.selected_staged.is_empty();
        let disabled = self.busy
            || !self.status_fresh
            || staged.is_empty()
            || (selected_commit && git::commit_snapshot(status).is_none());
        let selected_guidance = selected_commit
            .then(|| git::selected_commit_guidance(status, self.lang))
            .flatten();
        let selected_tooltip = selected_guidance.map(|guidance| {
            let diagnostic = status
                .selected_commit
                .as_ref()
                .and_then(|snapshot| snapshot["unsupportedReason"].as_str())
                .unwrap_or_default();
            if diagnostic.is_empty() {
                guidance.to_owned()
            } else {
                format!("{guidance} ({diagnostic})")
            }
        });
        let commit = mac::button(
            "commit",
            if selected_commit {
                self.t("Commit selected", "提交所选")
            } else {
                self.t("Commit all staged", "提交全部暂存")
            },
            (&self.theme).into(),
            mac::ButtonKind::Primary,
        )
        .disabled(disabled)
        .when_some(selected_tooltip, |button, tooltip| {
            let tokens: mac::Tokens = (&self.theme).into();
            button.tooltip(move |_, cx| mac::tip(tooltip.clone(), tokens, cx))
        })
        .on_click(cx.listener(|this, _, _, cx| this.commit(cx)));
        let more = self.commit_menu(
            !staged.is_empty() && self.status_fresh && !self.busy,
            status.upstream.is_none(),
            self.status_fresh,
            cx,
        );
        let field = column()
            .h(px(85.))
            .rounded(px(8.))
            .bg(self.theme.background)
            .border_1()
            .border_color(self.theme.border)
            .child(
                Textarea::new(&self.message)
                    .appearance(false)
                    .bordered(false)
                    .aria_label(self.t("Commit message", "提交说明"))
                    .accessibility_id("commit-message")
                    .h(px(51.))
                    .disabled(self.busy),
            )
            .child(
                line()
                    .h(px(32.))
                    .px(px(4.))
                    .gap(px(2.))
                    .justify_end()
                    .child(commit)
                    .child(more),
            );
        let mut body = column().mx(px(10.)).flex_none().child(field);
        if let Some(guidance) = selected_guidance {
            body = body.child(
                self.note(guidance)
                    .id("selected-commit-guidance")
                    .accessibility_id("selected-commit-guidance"),
            );
        }
        if !staged.is_empty() {
            let included: Vec<_> = staged
                .iter()
                .filter(|c| {
                    self.scm.selected_staged.is_empty()
                        || self.scm.selected_staged.contains(&c.path)
                })
                .collect();
            let label = if self.lang == Language::Chinese {
                format!("此次提交包含 {} 个暂存文件", included.len())
            } else {
                format!("{} staged files in this commit", included.len())
            };
            let names: Vec<_> = included.into_iter().map(|c| c.path.clone()).collect();
            let height = (names.len().min(6) * 16) as f32;
            let text = self.theme.muted;
            let list = uniform_list("staged-for-commit", names.len(), move |range, _, _| {
                range
                    .filter_map(|i| names.get(i))
                    .map(|path| {
                        div()
                            .id(SharedString::from(format!("included/{path}")))
                            .role(Role::ListItem)
                            .aria_label(path.clone())
                            .h(px(16.))
                            .w_full()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(text)
                            .child(path.clone())
                    })
                    .collect()
            })
            .h(px(height))
            .w_full();
            body = body.child(
                column()
                    .id("commit-preview")
                    .role(Role::List)
                    .aria_label(label.clone())
                    .flex_none()
                    .gap(px(2.))
                    .child(div().text_size(px(12.)).child(label))
                    .child(list),
            );
        }
        body.into_any_element()
    }

    fn review_choice(
        &self,
        id: &'static str,
        label: &'static str,
        current: String,
        options: Vec<(String, String)>,
        set: fn(&mut Self, String, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
        let selected = options
            .iter()
            .find(|(id, _)| id == &current)
            .map(|(_, text)| text.clone())
            .unwrap_or_default();
        let owner = cx.weak_entity();
        self.text_button(id, selected)
            .w_full()
            .h(px(mac::FIELD_HEIGHT))
            .justify_between()
            .border_1()
            .border_color(self.theme.border)
            .rounded(px(6.))
            .accessibility_label(label)
            .bg(self.theme.background)
            // A picker outside Settings carries no chevron (standard §3).
            .dropdown_menu(move |mut menu, _, _| {
                for (id, label) in &options {
                    let value = id.clone();
                    let owner = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(id == &current)
                            .on_click(move |_, _, cx| {
                                let _ = owner.update(cx, |this, cx| set(this, value.clone(), cx));
                            }),
                    );
                }
                menu.scrollable(true)
            })
            .into_any_element()
    }

    fn review_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut form = column()
            .p(px(10.))
            .gap(px(8.))
            .child(self.t("Reviewer agent", "审查智能体"))
            .child(self.review_choice(
                "review-provider",
                self.t("Reviewer agent", "审查智能体"),
                self.scm.review_agent.clone().unwrap_or_default(),
                self.scm.reviewers.clone(),
                |this, id, cx| {
                    this.scm.review_agent = Some(id);
                    cx.notify();
                },
                cx,
            ))
            .child(self.t("What to review", "审查范围"));
        let ready = self
            .review
            .as_ref()
            .is_some_and(|r| r.checkpoints.iter().any(|c| c.status == "ready"));
        for (i, (scope, label, available)) in [
            (
                ReviewScope::Turn,
                self.t("Selected turn", "选中的回合"),
                self.checkpoint.is_some(),
            ),
            (
                ReviewScope::Session,
                self.t("Whole session", "整个会话"),
                ready,
            ),
            (
                ReviewScope::Uncommitted,
                self.t("Uncommitted changes", "未提交的改动"),
                true,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if available {
                form = form.child(
                    self.text_button(("review-scope", i), label)
                        .selected(scope == self.scm.review_scope)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.scm.review_scope = scope;
                            cx.notify();
                        })),
                );
            }
        }
        form.child(self.note(self.t(
            "The reviewer gets a snapshot of these changes and is asked not to edit files.",
            "审查智能体会收到这些改动的快照，并被要求不要编辑文件。",
        )))
        .child(
            line()
                .child(
                    self.text_button("cancel-review", self.t("Cancel", "取消"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.scm.review_start_pending = false;
                            cx.notify();
                        })),
                )
                .child(
                    self.text_button("confirm-review", self.t("Start review", "开始审查"))
                        .primary()
                        .disabled(self.busy || self.scm.review_agent.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.start_agent_review(cx))),
                ),
        )
        .into_any_element()
    }

    pub(super) fn parity_review_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = column()
            .id("agent-changes")
            .accessibility_id("agent-changes")
            .size_full()
            .overflow_y_scroll()
            .p(px(10.))
            .gap(px(6.));
        if self.session.is_none() {
            return body
                .child(self.note(self.t("No sessions in this workspace", "此工作区没有会话")))
                .into_any_element();
        }
        if self.scm.review_start_pending {
            return self.review_options(cx);
        }
        let mut sessions: Vec<_> = self
            .sessions
            .iter()
            .map(|id| (id.clone(), self.session_names.get(id).unwrap_or(id).clone()))
            .collect();
        sessions.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let current = self.session.clone().unwrap_or_default();
        if sessions.len() > 1 {
            body = body.child(self.review_choice(
                "review-session",
                self.t("Session", "会话"),
                current,
                sessions,
                |this, id, cx| this.select_review_session(id, cx),
                cx,
            ));
        } else {
            body = body.child(
                div()
                    .truncate()
                    .child(self.session_names.get(&current).cloned().unwrap_or(current)),
            );
        }
        if let Some(review) = &self.review {
            if !review.available {
                return body
                    .child(self.note(self.t("Change review is unavailable", "无法审查改动")))
                    .child(
                        self.note(if review.reason.as_deref() == Some("git_unavailable") {
                            self.t(
                                "Checkpoints need a Git repository. Files and search still work.",
                                "检查点需要 Git 仓库；文件和搜索功能仍可使用。",
                            )
                        } else {
                            self.t(
                                "This session is not attached to a project folder.",
                                "此会话未关联项目目录。",
                            )
                        }),
                    )
                    .into_any_element();
            }
            if let Some(error) = crate::review::checkpoint_git_error(review)
                .filter(|error| self.issue.as_deref() != Some(error.summary.as_str()))
            {
                let detail = error.detail;
                body = body.child(
                    div()
                        .id("agent-checkpoint-error")
                        .accessibility_id("agent-checkpoint-error")
                        .p(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .rounded(px(6.))
                        .bg(self.theme.background)
                        .text_color(self.theme.danger)
                        .child(error.summary)
                        .when(!detail.is_empty(), |banner| {
                            banner.child(
                                self.text_button(
                                    "agent-checkpoint-error-details",
                                    self.t("Details", "详情"),
                                )
                                .accessibility_id("agent-checkpoint-error-details")
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.show_issue_detail = !this.show_issue_detail;
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .when(self.show_issue_detail && !detail.is_empty(), |banner| {
                            banner.child(
                                div()
                                    .id("agent-checkpoint-error-detail")
                                    .accessibility_id("agent-checkpoint-error-detail")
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
            let ready = review.checkpoints.iter().any(|checkpoint| {
                checkpoint.status == "ready"
                    && crate::review::checkpoint_end(review, &checkpoint.id).is_some()
            });
            body = body.child(line().mt(px(6.)).ml(px(4.)).mr(px(-2.)).flex_none().min_h(px(28.)).child(div().flex_1().text_size(px(11.)).text_color(self.theme.muted)
                .child(if ready {self.t("Since latest checkpoint", "最新检查点以来")} else {self.t("No checkpoint yet", "暂无检查点")}))
                .child(self.text_button("checkpoint", self.t("Checkpoint", "检查点")).h(px(28.)).bg(self.theme.background).rounded(px(5.)).border_1().border_color(self.theme.border)
                    .icon(glyph(Glyph::GitCommitHorizontal)).disabled(self.busy).on_click(cx.listener(|this, _, _, cx| this.create_review_checkpoint(cx)))))
                .child(div().mx(px(4.)).mt(px(-2.)).text_size(px(12.)).line_height(px(17.25)).text_color(self.theme.muted).child(self.t(
                    "Any edit in this worktree since then counts, whether from this agent, another session or you.",
                    "包含此后此工作树中的所有编辑，可能来自此 Agent、其他会话或你自己。")));
            if !ready {
                body = body.child(div().mx(px(4.)).mt(px(12.)).text_size(px(12.)).line_height(px(18.)).text_color(self.theme.muted).child(self.t(
                    "Checkpoints are captured before each chat turn and when an agent terminal starts.",
                    "每次发送对话前、以及 Agent 终端启动时都会自动创建检查点。")));
            }
            for checkpoint in review.checkpoints.iter().filter(|checkpoint| {
                checkpoint.status == "ready"
                    && crate::review::checkpoint_end(review, &checkpoint.id).is_some()
            }) {
                let id = checkpoint.id.clone();
                let label = if crate::review::checkpoint_end(review, &checkpoint.id) == Some(None) {
                    self.t("Since latest checkpoint", "最新检查点以来")
                        .to_owned()
                } else {
                    checkpoint
                        .label
                        .clone()
                        .unwrap_or_else(|| checkpoint.kind.clone())
                };
                body = body.child(
                    self.text_button(SharedString::from(format!("checkpoint/{id}")), label)
                        .selected(self.checkpoint.as_ref() == Some(&id))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.review_checkpoint(id.clone(), cx)
                        })),
                );
            }
        }
        if let (Some(files), Some(id)) = (&self.review_files, &self.checkpoint) {
            if files.files.is_empty() {
                body = body.child(self.note(self.t("No file changes.", "没有文件更改。")));
            }
            for file in &files.files {
                let target = Target::Review {
                    path: file.path.clone(),
                    from: id.clone(),
                    to: self
                        .review
                        .as_ref()
                        .and_then(|review| crate::review::checkpoint_end(review, id))
                        .flatten()
                        .map(str::to_owned),
                };
                let counts = if file.binary == Some(true) {
                    div()
                        .text_size(px(11.))
                        .text_color(self.theme.muted)
                        .child(self.t("Binary", "二进制"))
                } else {
                    div()
                        .flex()
                        .gap(px(4.))
                        .text_size(px(11.))
                        .child(
                            div()
                                .text_color(self.theme.success)
                                .child(format!("+{}", file.added.unwrap_or(0))),
                        )
                        .child(
                            div()
                                .text_color(self.theme.danger)
                                .child(format!("−{}", file.removed.unwrap_or(0))),
                        )
                };
                body = body.child(
                    self.row(format!("review/{}", file.path))
                        .child(glyph(Glyph::File))
                        .child(div().flex_1().truncate().child(file.path.clone()))
                        .child(counts)
                        .child(file.status.clone())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.open_diff(target.clone(), cx)),
                        ),
                );
            }
        }
        body.into_any_element()
    }
}

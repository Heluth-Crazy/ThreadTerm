use super::*;
use crate::scm_ui::ScmSurface;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum StagedSnapshot {
    Fingerprint(String),
    Entries(Vec<(String, Option<String>, String)>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlainCommitDecision {
    Commit,
    Refresh,
}

pub(super) fn staged_snapshot(status: &Status) -> StagedSnapshot {
    if let Some(fingerprint) = status
        .selected_commit
        .as_ref()
        .and_then(|snapshot| snapshot["indexFingerprint"].as_str())
        .filter(|value| !value.is_empty())
    {
        return StagedSnapshot::Fingerprint(fingerprint.to_owned());
    }
    let mut entries = staged_changes(status)
        .map(|change| {
            (
                change.path.clone(),
                change.original_path.clone(),
                change.index_status.clone(),
            )
        })
        .collect::<Vec<_>>();
    entries.sort();
    entries.dedup();
    StagedSnapshot::Entries(entries)
}

pub(super) fn plain_commit_decision(
    displayed: &StagedSnapshot,
    refreshed: &Status,
) -> PlainCommitDecision {
    if &staged_snapshot(refreshed) == displayed {
        PlainCommitDecision::Commit
    } else {
        PlainCommitDecision::Refresh
    }
}

pub(super) fn selected_commit_guidance(status: &Status, lang: Language) -> Option<&'static str> {
    let snapshot = status.selected_commit.as_ref()?;
    if snapshot["supported"] == true {
        return None;
    }
    let reason = snapshot["unsupportedReason"].as_str();
    Some(match (reason, lang) {
        (Some("git_unavailable"), Language::Chinese) => {
            "无法运行 Git。请从 git-scm.com 安装 Git 并确保它在 PATH 中，然后重启 ThreadTerm。"
        }
        (Some("git_unavailable"), Language::English) => {
            "Git could not run. Install Git from git-scm.com and make sure it is on PATH, then restart ThreadTerm."
        }
        (Some("git_capability_probe_failed"), Language::Chinese) => {
            "无法检查 Git 是否支持选择性提交。请检查 Git 是否能正常运行，并确认临时文件夹可写，然后重启 ThreadTerm。"
        }
        (Some("git_capability_probe_failed"), Language::English) => {
            "Git support for selected commits could not be checked. Check that Git runs and the temporary folder is writable, then restart ThreadTerm."
        }
        (Some("git_hook_run_unavailable"), Language::Chinese) => {
            "提交所选文件需要 Git 2.36 或更新版本（支持 git hook run）。请从 git-scm.com 更新 Git，然后重启 ThreadTerm。"
        }
        (Some("git_hook_run_unavailable"), Language::English) => {
            "Committing selected files needs Git 2.36 or newer (git hook run support). Update Git from git-scm.com, then restart ThreadTerm."
        }
        (Some("git_ref_transaction_unavailable"), Language::Chinese) => {
            "当前 Git 不支持选择性提交所需的引用事务。请从 git-scm.com 更新 Git，然后重启 ThreadTerm。"
        }
        (Some("git_ref_transaction_unavailable"), Language::English) => {
            "This Git does not support the reference transactions needed for selected commits. Update Git from git-scm.com, then restart ThreadTerm."
        }
        (_, Language::Chinese) => {
            "选择性提交不可用。请更新 Git 并重启 ThreadTerm；如果仍有问题，请在报告中附上提示中的诊断代码。"
        }
        (_, Language::English) => {
            "Selected commits are unavailable. Update Git and restart ThreadTerm; if the problem persists, include the diagnostic code from the tooltip in your report."
        }
    })
}

/// Reconstructs the complete HEAD -> working-tree pair from the two views the
/// runtime intentionally exposes: HEAD -> index and index -> working tree.
/// This is also used by the review sidebar so its counts and opened diff share
/// exactly the same endpoints.
pub(crate) async fn branch_pair(
    client: Client,
    scope: Scope,
    path: String,
    original_path: Option<String>,
) -> anyhow::Result<Pair> {
    // A rename no longer has a HEAD blob at `path`. Read the old endpoint
    // through the status row's original name, then the editable endpoint
    // through its current name. Copies are safe for the same reason: only the
    // staged pair's old endpoint is used below.
    let head_path = original_path.unwrap_or_else(|| path.clone());
    let staged: Pair = client
        .call(
            "git.diff",
            scope.params(json!({"path": head_path, "staged": true})),
        )
        .await?;
    let unstaged: Pair = client
        .call(
            "git.diff",
            scope.params(json!({"path": path, "staged": false})),
        )
        .await?;
    Ok(Pair {
        old_text: staged.old_text,
        new_text: unstaged.new_text,
        binary: staged.binary || unstaged.binary,
    })
}

pub(super) fn staged_changes(status: &Status) -> impl Iterator<Item = &Change> {
    let mut seen = HashSet::new();
    status.changes.iter().filter(move |change| {
        change.groups().contains(&Group::Staged) && seen.insert(change.path.as_str())
    })
}

pub(super) fn commit_snapshot(status: &Status) -> Option<&Value> {
    status.selected_commit.as_ref().filter(|snapshot| {
        snapshot["supported"] == true
            && snapshot["head"].is_object()
            && snapshot["indexFingerprint"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
    })
}

pub(super) fn stale_commit_notice(error: &str, lang: Language) -> Option<&'static str> {
    let code = error.split(':').next()?.trim();
    matches!(
        code,
        "git_selected_commit_stale" | "git_selected_commit_ref_conflict"
    )
    .then_some(match lang {
        Language::Chinese => "暂存内容或分支已变更，请重新核对刷新后的清单。",
        Language::English => {
            "The staged contents or branch changed. Review the refreshed list before committing."
        }
    })
}

pub(super) fn selected_commit_payload(
    status: &Status,
    selected_staged: Option<&HashSet<String>>,
    message: &str,
) -> Option<Value> {
    let snapshot = commit_snapshot(status)?;
    let selected = staged_changes(status)
        .filter(|change| selected_staged.is_none_or(|paths| paths.contains(&change.path)))
        .map(|change| {
            let mut entry = json!({"path": change.path, "indexStatus": change.index_status});
            if let Some(original_path) = change.original_path.as_ref() {
                entry["originalPath"] = json!(original_path);
            }
            entry
        })
        .collect::<Vec<_>>();
    (!selected.is_empty()).then(|| {
        json!({
            "message": message,
            "selected": selected,
            "expectedHead": snapshot["head"],
            "expectedIndexFingerprint": snapshot["indexFingerprint"],
        })
    })
}

fn compare_files_params(compare: &crate::scm_compare::CompareState) -> Value {
    let mut params = json!({});
    if let Some(base) = compare.base.as_ref() {
        params["base"] = json!(base);
    }
    if compare.committed_only {
        params["committedOnly"] = json!(true);
    }
    params
}

fn compare_diff_params(
    path: String,
    original_path: Option<String>,
    base: Value,
    merge_base: String,
    committed_only: bool,
) -> Value {
    let mut params = json!({
        "path": path,
        "base": base,
        "mergeBase": merge_base,
    });
    if let Some(original_path) = original_path {
        params["originalPath"] = json!(original_path);
    }
    if committed_only {
        params["committedOnly"] = json!(true);
    }
    params
}

fn commit_diff_params(path: String, original_path: Option<String>, commit: String) -> Value {
    let mut params = json!({"path": path, "commit": commit});
    if let Some(original_path) = original_path {
        params["originalPath"] = json!(original_path);
    }
    params
}

impl Workbench {
    pub(super) fn reset_message(&mut self, cx: &mut Context<Self>) {
        self.clear_message = true;
        cx.notify();
    }
    pub(super) fn load_status(&mut self, cx: &mut Context<Self>) {
        // A refresh supersedes the displayed index snapshot immediately. Keep
        // commit/stage actions fenced until the runtime returns a new one.
        self.status = None;
        self.status_fresh = false;
        self.status_refresh_failed = false;
        self.confirm = None;
        self.scm.actions.amend_subject = None;
        self.request(
            "status",
            self.client.call("git.status", self.scope.params(json!({}))),
            |this, status, _| {
                let (staged, changes, untracked) = status_selection_paths(&status);
                this.scm
                    .selected_staged
                    .retain(|path| staged.contains(path));
                this.scm
                    .selected_changes
                    .retain(|path| changes.contains(path));
                this.scm
                    .selected_untracked
                    .retain(|path| untracked.contains(path));
                this.status = Some(status);
                this.status_fresh = true;
                this.status_refresh_failed = false;
            },
            cx,
        );
        self.load_stash_list(cx);
    }
    pub(super) fn load_branches(&mut self, cx: &mut Context<Self>) {
        self.request(
            "branches",
            self.client
                .call("git.branches", self.scope.params(json!({}))),
            |this, mut b: Branches, _| {
                b.branches
                    .sort_by_key(|b| (b.remote, !b.current, b.name.to_lowercase()));
                this.branches = Some(b);
            },
            cx,
        )
    }
    pub(super) fn show_scm_history(&mut self, cx: &mut Context<Self>) {
        self.scm.surface = ScmSurface::History;
        self.scm.history = None;
        self.scm.history_detail = None;
        self.scm.history_failed = false;
        self.tickets.remove("commit-detail");
        self.request(
            "scm-history",
            self.client
                .call("git.log", self.scope.params(json!({"limit": 50}))),
            |this, history, _| this.scm.history = Some(history),
            cx,
        );
        cx.notify();
    }
    pub(super) fn show_commit(&mut self, commit: String, cx: &mut Context<Self>) {
        self.scm.history_detail = None;
        self.request(
            "commit-detail",
            self.client.call(
                "git.commit.show",
                self.scope.params(json!({"commit": commit})),
            ),
            |this, detail, _| this.scm.history_detail = Some(detail),
            cx,
        );
    }
    pub(super) fn show_scm_stashes(&mut self, cx: &mut Context<Self>) {
        self.scm.surface = ScmSurface::Stashes;
        self.scm.stashes = None;
        self.load_stash_list(cx);
    }
    /// Select the workspace (unstaged/staged/untracked) changes surface.
    /// Shell entry points use this even when Source Control is already visible.
    pub fn show_scm_changes(&mut self, cx: &mut Context<Self>) {
        self.scm.surface = ScmSurface::Changes;
        self.scm.branch_menu_open = false;
        self.scm.push_preview = None;
        self.scm.branch_mode = false;
        cx.notify();
    }
    pub(super) fn show_branch_comparison(&mut self, cx: &mut Context<Self>) {
        self.scm.branch_menu_open = false;
        self.scm.branch_mode = true;
        self.scm.branch_compare = None;
        if self.branches.is_none() {
            self.load_branches(cx);
        }
        let params = compare_files_params(&self.scm.compare);
        self.request(
            "branch-compare",
            self.client
                .call("git.compare.files", self.scope.params(params)),
            |this, comparison, _| this.scm.branch_compare = Some(comparison),
            cx,
        );
    }
    pub(super) fn prepare_push(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.scm.push_preview = None;
        self.request(
            "push-preview",
            self.client
                .call("git.push.preview", self.scope.params(json!({}))),
            |this, preview, _| this.scm.push_preview = Some(preview),
            cx,
        );
    }
    pub(super) fn confirm_push(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.scm.push_preview.as_ref() else {
            return;
        };
        self.mutation("git.push", json!({"setUpstream": preview.set_upstream}), cx);
        self.scm.push_preview = None;
    }
    pub(super) fn save_stash(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let message = self
            .scm
            .actions
            .stash_message
            .as_ref()
            .map(|input| {
                input
                    .read(cx)
                    .value()
                    .trim()
                    .replace(['\r', '\n', '\t'], "")
            })
            .filter(|message| !message.is_empty());
        let mut args = json!({"includeUntracked": self.scm.actions.stash_include_untracked});
        if let Some(message) = message {
            args["message"] = json!(message);
        }
        args["operationId"] = json!(uuid::Uuid::new_v4().to_string());
        self.busy = true;
        self.issue = None;
        self.issue_detail = None;
        self.show_issue_detail = false;
        self.request(
            "mutation",
            self.client
                .request("git.stash.push", self.scope.params(args)),
            |this, _: Value, cx| {
                this.scm.actions.clear_stash = true;
                this.scm.actions.stash_dialog = false;
                this.refresh(cx);
                this.load_stash_list(cx);
            },
            cx,
        );
    }
    fn commit_with_options(&mut self, amend: bool, push: bool, cx: &mut Context<Self>) {
        if !amend {
            self.commit_all_staged(push, cx);
            return;
        }
        if self.busy || self.confirm.is_some() || !self.status_fresh {
            return;
        }
        let msg = self.message.read(cx).value().trim().to_owned();
        if msg.is_empty() {
            self.issue = Some(self.t("Enter a commit message.", "请输入提交说明。").into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.issue = None;
        self.request(
            "mutation",
            self.client.request("git.commit", self.scope.params(json!({"message": msg, "amend": amend, "operationId": uuid::Uuid::new_v4().to_string()}))),
            move |this, _: Value, cx| {
                this.reset_message(cx);
                this.branches = None;
                this.scm.branch_menu_open = false;
                this.refresh(cx);
                if push {
                    this.prepare_push(cx);
                }
            },
            cx,
        );
    }
    pub(super) fn commit_then_push(&mut self, cx: &mut Context<Self>) {
        self.commit_with_options(false, true, cx);
    }
    pub(super) fn commit_amend(&mut self, cx: &mut Context<Self>) {
        self.commit_with_options(true, false, cx);
    }
    pub(super) fn commit(&mut self, cx: &mut Context<Self>) {
        if !self.status_fresh {
            return;
        }
        if self.commit_selected(cx) {
            return;
        }
        self.commit_all_staged(false, cx);
    }
    pub(super) fn commit_selected(&mut self, cx: &mut Context<Self>) -> bool {
        if self.scm.selected_staged.is_empty() {
            return false;
        }
        if !self.status_fresh || self.busy || self.confirm.is_some() {
            return true;
        }
        let message = self.message.read(cx).value().trim().to_owned();
        if message.is_empty() {
            self.issue = Some(self.t("Enter a commit message.", "请输入提交说明。").into());
            cx.notify();
            return true;
        };
        let Some(status) = &self.status else {
            return true;
        };
        let Some(mut payload) =
            selected_commit_payload(status, Some(&self.scm.selected_staged), &message)
        else {
            self.issue = Some(
                self.t(
                    "Selected commits are not available for this repository.",
                    "此仓库无法进行所选提交。",
                )
                .into(),
            );
            cx.notify();
            return true;
        };
        self.busy = true;
        self.issue = None;
        payload["operationId"] = json!(uuid::Uuid::new_v4().to_string());
        self.request(
            "mutation",
            self.client
                .request("git.commit.selected", self.scope.params(payload)),
            |this, _: Value, cx| {
                this.scm.selected_staged.clear();
                this.reset_message(cx);
                this.refresh(cx);
            },
            cx,
        );
        true
    }
    fn commit_all_staged(&mut self, push: bool, cx: &mut Context<Self>) {
        if !self.status_fresh || self.busy || self.confirm.is_some() {
            return;
        }
        let message = self.message.read(cx).value().trim().to_owned();
        if message.is_empty() {
            self.issue = Some(self.t("Enter a commit message.", "请输入提交说明。").into());
            cx.notify();
            return;
        }
        let Some(status) = &self.status else {
            return;
        };
        if staged_changes(status).next().is_none() {
            return;
        }
        let displayed = staged_snapshot(status);
        let client = self.client.clone();
        let scope = self.scope.clone();
        let status_params = scope.params(json!({}));
        let commit_params = scope.params(json!({
            "message": message,
            "operationId": uuid::Uuid::new_v4().to_string()
        }));
        self.busy = true;
        self.issue = None;
        self.request(
            "mutation",
            async move {
                let refreshed: Status = client.call("git.status", status_params).await?;
                if plain_commit_decision(&displayed, &refreshed) == PlainCommitDecision::Refresh {
                    return Ok::<_, anyhow::Error>((refreshed, None));
                }
                let committed = client
                    .request("git.commit", commit_params)
                    .await
                    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
                Ok::<_, anyhow::Error>((refreshed, Some(committed)))
            },
            move |this, refreshed, cx| {
                let (refreshed, committed): (Status, Option<Value>) = refreshed;
                if committed.is_none() {
                    let (staged, changes, untracked) = status_selection_paths(&refreshed);
                    this.scm
                        .selected_staged
                        .retain(|path| staged.contains(path));
                    this.scm
                        .selected_changes
                        .retain(|path| changes.contains(path));
                    this.scm
                        .selected_untracked
                        .retain(|path| untracked.contains(path));
                    this.status = Some(refreshed);
                    this.status_fresh = true;
                    this.issue = Some(
                        this.t(
                            "The staged list changed. Review the refreshed files and retry.",
                            "暂存清单已变更，请核对刷新后的文件并重试。",
                        )
                        .into(),
                    );
                    return;
                }
                this.scm.selected_staged.clear();
                this.reset_message(cx);
                this.branches = None;
                this.scm.branch_menu_open = false;
                this.refresh(cx);
                if push {
                    this.prepare_push(cx);
                }
            },
            cx,
        );
    }
    pub(super) fn open_diff(&mut self, target: Target, cx: &mut Context<Self>) {
        // ux-w2 · retain the exact index/checkpoint/base selected in the list.
        if self.navigation_host {
            cx.emit(WorkbenchEvent::OpenContentDiff {
                path: target.path().to_owned(),
                scope: serde_json::to_string(&target).expect("serializable diff target"),
            });
            return;
        }
        self.leave_detail(cx);
        self.target = Some(target.clone());
        self.read_diff(target, cx)
    }
    pub(super) fn read_diff(&mut self, target: Target, cx: &mut Context<Self>) {
        if let Target::GitBranch(path) = target {
            let original_path = self
                .status
                .as_ref()
                .and_then(|status| status.changes.iter().find(|change| change.path == path))
                .and_then(|change| change.original_path.clone());
            let read = branch_pair(self.client.clone(), self.scope.clone(), path, original_path);
            let compute = cx.background_spawn(async move {
                let pair = read.await?;
                Ok::<_, anyhow::Error>((!pair.binary).then(|| pair.rows()))
            });
            self.request(
                "detail",
                compute,
                |this, rows, _| {
                    this.detail = match rows {
                        Some(rows) => Detail::Diff(rows),
                        None => Detail::Notice(this.t("Binary file", "二进制文件").into()),
                    }
                },
                cx,
            );
            return;
        }
        let initial_worktree = if let Target::InitialWorkingTree(path) = &target {
            Some(self.scope.params(json!({"path":path})))
        } else {
            None
        };
        let (method, params) = match target {
            Target::InitialWorkingTree(path) => (
                "git.diff",
                self.scope.params(json!({"path":path,"staged":false})),
            ),
            Target::Git(path, staged) => (
                "git.diff",
                self.scope.params(json!({"path":path,"staged":staged})),
            ),
            Target::Compare {
                path,
                original_path,
                base,
                merge_base,
                committed_only,
            } => (
                "git.compare.diff",
                self.scope.params(compare_diff_params(
                    path,
                    original_path,
                    base,
                    merge_base,
                    committed_only,
                )),
            ),
            Target::Commit {
                path,
                original_path,
                commit,
            } => (
                "git.commit.diff",
                self.scope
                    .params(commit_diff_params(path, original_path, commit)),
            ),
            Target::Review { path, from, to } => {
                let mut args = json!({"path":path,"from":from,"sessionId":self.session});
                if let Some(to) = to {
                    args["to"] = json!(to);
                }
                ("review.diff", args)
            }
            Target::GitBranch(_) => unreachable!("handled above"),
            _ => return,
        };
        let read = self.client.call::<Pair>(method, params);
        let client = self.client.clone();
        let compute = cx.background_spawn(async move {
            let mut pair = read.await?;
            if let Some(file_params) = initial_worktree {
                // An unborn repository has an empty base. The unstaged response
                // supplies the current worktree, including edits made after staging.
                pair.old_text.clear();
                if pair.binary {
                    // git.diff also marks a pair binary when only its index side is binary.
                    if let Ok(document) = client
                        .call::<Document>("filesystem.read", file_params)
                        .await
                    {
                        pair.new_text = document.content;
                        pair.binary = false;
                    }
                }
            }
            Ok::<_, anyhow::Error>((!pair.binary).then(|| pair.rows()))
        });
        self.request(
            "detail",
            compute,
            |this, rows, _| {
                this.detail = match rows {
                    Some(rows) => Detail::Diff(rows),
                    None => Detail::Notice(this.t("Binary file", "二进制文件").into()),
                }
            },
            cx,
        )
    }
    pub(super) fn mutation(
        &mut self,
        method: &'static str,
        mut args: Value,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        args["operationId"] = json!(uuid::Uuid::new_v4().to_string());
        let params = self.scope.params(args);
        self.busy = true;
        self.issue = None;
        self.request(
            "mutation",
            self.client.request(method, params),
            move |this, result, cx| {
                if method == "git.commit" {
                    this.reset_message(cx)
                }
                this.branches = None;
                this.scm.branch_menu_open = false;
                this.refresh(cx);
                if let Some(w) = result["warning"].as_str() {
                    this.issue = Some(w.to_owned());
                }
            },
            cx,
        )
    }
    pub(super) fn stage(&mut self, path: String, group: Group, cx: &mut Context<Self>) {
        if !self.status_fresh {
            return;
        }
        if group != Group::Conflicts {
            let method = if group == Group::Staged {
                "git.unstage"
            } else {
                "git.stage"
            };
            self.mutation(method, json!({"paths":[path]}), cx);
            return;
        }
        if self.busy {
            return;
        }
        // A resolved text conflict is staged only against the exact saved bytes inspected here.
        let args = self.scope.params(json!({"path":path}));
        self.busy = true;
        self.request(
            "mutation",
            self.client.call("filesystem.read", args),
            move |this, doc: Document, cx| {
                if doc.content.lines().any(|line| {
                    ["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
                        .iter()
                        .any(|m| line.starts_with(m))
                }) {
                    this.issue = Some(
                        this.t(
                            "Resolve all conflict markers and save before staging.",
                            "请解决所有冲突标记并保存后再暂存。",
                        )
                        .into(),
                    );
                    return;
                }
                this.mutation(
                    "git.stage",
                    json!({"paths":[path],"expectedFingerprints":{(path):doc.fingerprint}}),
                    cx,
                );
            },
            cx,
        );
    }
    pub(super) fn begin_discard(&mut self, path: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self
            .drafts
            .contains_key(&(self.scope.clone(), path.clone()))
        {
            self.issue = Some(
                self.t(
                    "Save the unsaved editor before discarding changes.",
                    "请先保存未保存的编辑器，再丢弃更改。",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let params = self.scope.params(json!({"paths":[path]}));
        self.busy = true;
        self.request(
            "mutation",
            self.client.call("git.fingerprints", params),
            move |this, snapshot: Fingerprints, _| {
                if this.view != View::SourceControl || this.target.is_some() || !this.visible {
                    return;
                }
                if snapshot.fingerprints.contains_key(&path)
                    && snapshot.index_fingerprints.contains_key(&path)
                {
                    let untracked = this
                        .status
                        .as_ref()
                        .is_some_and(|s| s.changes.iter().any(|c| c.path == path && c.untracked));
                    this.confirm = Some(Confirmation {
                        path,
                        untracked,
                        snapshot,
                    })
                } else {
                    this.issue = Some(
                        this.t(
                            "Could not verify the file before discard.",
                            "无法在丢弃前验证文件。",
                        )
                        .into(),
                    )
                }
            },
            cx,
        )
    }
    pub(super) fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.confirm.take() {
            self.mutation(
                "git.discard",
                json!({
                    "paths": [c.path],
                    "expectedFingerprints": c.snapshot.fingerprints,
                    "expectedIndexFingerprints": c.snapshot.index_fingerprints
                }),
                cx,
            )
        }
    }
    pub(super) fn load_review(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.show_issue_detail = false;
        self.request(
            "review",
            self.client
                .call("review.list", json!({"sessionId":session})),
            |this, r: Review, cx| {
                let ready = r.checkpoints.iter().filter(|c| {
                    r.available
                        && c.status == "ready"
                        && crate::review::checkpoint_end(&r, &c.id).is_some()
                });
                let selected = this
                    .checkpoint
                    .as_ref()
                    .filter(|id| ready.clone().any(|c| &c.id == *id))
                    .cloned()
                    .or_else(|| ready.clone().next().map(|c| c.id.clone()));
                this.review = Some(r);
                if let Some(id) = selected {
                    this.review_checkpoint(id, cx)
                } else {
                    this.checkpoint = None;
                    this.review_files = None;
                }
            },
            cx,
        )
    }
    pub(super) fn review_checkpoint(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(to) = self
            .review
            .as_ref()
            .and_then(|review| crate::review::checkpoint_end(review, &id))
        else {
            self.checkpoint = None;
            self.review_files = None;
            self.issue = Some(
                self.t(
                    "This checkpoint range is unavailable because its next checkpoint failed.",
                    "后一检查点失败，无法读取此检查点范围。",
                )
                .into(),
            );
            cx.notify();
            return;
        };
        self.checkpoint = Some(id.clone());
        self.review_files = None;
        let mut args = json!({"sessionId":self.session,"from":id});
        if let Some(to) = to {
            args["to"] = json!(to);
        }
        self.request(
            "review-files",
            self.client.call("review.changes", args),
            |this, files, _| this.review_files = Some(files),
            cx,
        )
    }
    pub(super) fn select_review_session(&mut self, session: String, cx: &mut Context<Self>) {
        if self.session.as_deref() == Some(&session) || !self.sessions.contains(&session) {
            return;
        }
        self.leave_detail(cx);
        self.session = Some(session);
        self.review = None;
        self.review_files = None;
        self.checkpoint = None;
        self.tickets.remove("review");
        self.tickets.remove("review-files");
        self.load_review(cx);
        cx.notify();
    }

    pub(super) fn create_review_checkpoint(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.issue = None;
        self.request(
            "mutation",
            self.client.request(
                "review.checkpoint",
                json!({"sessionId": session, "kind": "manual", "operationId": uuid::Uuid::new_v4().to_string()}),
            ),
            |this, _: Value, cx| this.load_review(cx),
            cx,
        );
    }
    pub fn set_reviewers(&mut self, reviewers: Vec<(String, String)>, cx: &mut Context<Self>) {
        if self.scm.reviewers == reviewers {
            return;
        }
        if !reviewers
            .iter()
            .any(|(id, _)| Some(id) == self.scm.review_agent.as_ref())
        {
            self.scm.review_agent = reviewers.first().map(|(id, _)| id.clone());
        }
        self.scm.reviewers = reviewers;
        cx.notify();
    }
    pub(super) fn start_agent_review(&mut self, cx: &mut Context<Self>) {
        let (Some(session), Some(agent)) = (self.session.clone(), self.scm.review_agent.clone())
        else {
            return;
        };
        if self.busy {
            return;
        }
        use crate::scm_ui::ReviewScope;
        let Some(review) = &self.review else { return };
        let scope = match self.scm.review_scope {
            ReviewScope::Uncommitted if review.available => json!({"kind":"uncommitted"}),
            ReviewScope::Turn => {
                let Some(from) = &self.checkpoint else { return };
                let Some(to) = crate::review::checkpoint_end(review, from) else {
                    self.issue = Some(
                        self.t(
                            "This checkpoint range is unavailable because its next checkpoint failed.",
                            "后一检查点失败，无法审查此检查点范围。",
                        )
                        .into(),
                    );
                    cx.notify();
                    return;
                };
                let mut scope = json!({"kind":"checkpoints","from":from});
                if let Some(to) = to {
                    scope["to"] = json!(to);
                }
                scope
            }
            ReviewScope::Session => {
                let Some(first) = review
                    .checkpoints
                    .iter()
                    .rev()
                    .find(|c| c.status == "ready")
                else {
                    return;
                };
                json!({"kind":"checkpoints","from":first.id})
            }
            _ => return,
        };
        self.busy = true;
        self.issue = None;
        self.request(
            "mutation",
            self.client.request(
                "agentReview.start",
                json!({"sessionId": session, "agent": agent, "scope": scope, "operationId": uuid::Uuid::new_v4().to_string()}),
            ),
            |this, _: Value, cx| {this.scm.review_start_pending = false; this.load_review(cx)},
            cx,
        );
    }
}

fn status_selection_paths(status: &Status) -> (HashSet<String>, HashSet<String>, HashSet<String>) {
    let mut staged = HashSet::new();
    let mut changes = HashSet::new();
    let mut untracked = HashSet::new();
    for change in &status.changes {
        let groups = change.groups();
        if groups.contains(&Group::Staged) {
            staged.insert(change.path.clone());
        }
        if groups.contains(&Group::Changes) {
            changes.insert(change.path.clone());
        }
        if groups.contains(&Group::Untracked) {
            untracked.insert(change.path.clone());
        }
    }
    (staged, changes, untracked)
}

pub(super) fn checkpoint_pair(scope: &str) -> Option<(&str, &str)> {
    scope.strip_prefix("checkpoint:")?.split_once(':')
}

#[cfg(test)]
mod scm_tests;

#[cfg(test)]
mod turn_range_tests {
    use super::checkpoint_pair;

    #[test]
    fn content_scope_keeps_both_captured_checkpoints() {
        assert_eq!(
            checkpoint_pair("checkpoint:before:after"),
            Some(("before", "after"))
        );
        assert_eq!(checkpoint_pair("checkpoint:before"), None);
        assert_eq!(checkpoint_pair("branch"), None);
    }
}

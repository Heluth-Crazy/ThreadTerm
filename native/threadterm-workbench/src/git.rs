use super::*;

impl Workbench {
    pub(super) fn load_status(&mut self, cx: &mut Context<Self>) {
        self.request(
            "status",
            self.client.call("git.status", self.scope.params(json!({}))),
            |this, status, _| this.status = Some(status),
            cx,
        )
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
    pub(super) fn open_diff(&mut self, target: Target, cx: &mut Context<Self>) {
        self.leave_detail(cx);
        self.target = Some(target.clone());
        self.read_diff(target, cx)
    }
    pub(super) fn read_diff(&mut self, target: Target, cx: &mut Context<Self>) {
        let (method, params) = match target {
            Target::Git(path, staged) => (
                "git.diff",
                self.scope.params(json!({"path":path,"staged":staged})),
            ),
            Target::Review { path, from, to } => {
                let mut args = json!({"path":path,"from":from,"sessionId":self.session});
                if let Some(to) = to {
                    args["to"] = json!(to);
                }
                ("review.diff", args)
            }
            _ => return,
        };
        let read = self.client.call::<Pair>(method, params);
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
                this.refresh(cx);
                if let Some(w) = result["warning"].as_str() {
                    this.issue = Some(w.to_owned());
                }
            },
            cx,
        )
    }
    pub(super) fn stage(&mut self, path: String, group: Group, cx: &mut Context<Self>) {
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
        self.request(
            "review",
            self.client
                .call("review.list", json!({"sessionId":session})),
            |this, r: Review, cx| {
                let ready = r
                    .checkpoints
                    .iter()
                    .filter(|c| r.available && c.status == "ready");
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
        self.checkpoint = Some(id.clone());
        self.review_files = None;
        let mut args = json!({"sessionId":self.session,"from":id});
        if let Some(to) = self.review.as_ref().and_then(|review| review.end_of(&id)) {
            args["to"] = json!(to);
        }
        self.request(
            "review-files",
            self.client.call("review.changes", args),
            |this, files, _| this.review_files = Some(files),
            cx,
        )
    }
}

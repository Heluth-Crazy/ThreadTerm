//! File and diff projections for the session content pane. // ux-w2
use super::*;
use crate::git::checkpoint_pair;

impl Workbench {
    pub fn set_navigation_host(&mut self) {
        self.navigation_host = true;
    }

    pub fn content_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let body = self
            .workspace_body(window, cx)
            .unwrap_or_else(|| self.detail_ui(cx));
        gpui_kit::div()
            .size_full()
            .flex()
            .flex_col()
            .children(
                self.issue
                    .as_ref()
                    .map(|issue| self.note(issue.clone()).text_color(self.theme.danger)),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// The workspace scope compares the working copy to HEAD, including staged and unstaged changes together.
    /// Review callers may pass an exact checkpoint id, or the round/session scope of their list.
    pub fn open_content_diff(&mut self, path: String, scope: &str, cx: &mut Context<Self>) {
        if let Ok(target) = serde_json::from_str::<Target>(scope)
            && target.path() == path
            && !matches!(target, Target::File(_) | Target::External { .. })
        {
            self.open_diff(target, cx);
            return;
        }
        self.leave_detail(cx);
        if matches!(
            scope,
            "working-tree" | "workspace" | "branch" | "head" | "HEAD"
        ) {
            let request = self
                .client
                .call::<Value>("git.status", self.scope.params(json!({})));
            self.request(
                "detail",
                request,
                move |this, status, cx| {
                    let change = status["changes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|entry| entry["path"] == path);
                    let target =
                        if let Some(head) = status["selectedCommit"]["head"]["oid"].as_str() {
                            Target::Compare {
                                path,
                                original_path: change
                                    .and_then(|entry| entry["originalPath"].as_str())
                                    .map(str::to_owned),
                                base: json!({"ref":"HEAD","oid":head}),
                                merge_base: head.to_owned(),
                                committed_only: false,
                            }
                        } else {
                            Target::InitialWorkingTree(path)
                        };
                    this.open_diff(target, cx);
                },
                cx,
            );
        } else if matches!(scope, "round" | "session" | "turn") {
            let whole_session = scope == "session";
            let request = self
                .client
                .call::<Review>("review.list", json!({"sessionId": self.session}));
            self.request(
                "detail",
                request,
                move |this, review, cx| {
                    let mut ready = review
                        .checkpoints
                        .iter()
                        .filter(|entry| review.available && entry.status == "ready");
                    let checkpoint = if whole_session {
                        ready.next_back()
                    } else {
                        ready.next()
                    };
                    if let Some(checkpoint) = checkpoint {
                        this.open_diff(
                            Target::Review {
                                path,
                                from: checkpoint.id.clone(),
                                to: None,
                            },
                            cx,
                        );
                    } else {
                        this.detail = Detail::Notice(
                            this.t("No review checkpoint.", "暂无可审查的记录。").into(),
                        );
                    }
                },
                cx,
            );
        } else if matches!(scope, "staged" | "unstaged" | "working") {
            self.open_diff(Target::Git(path, scope == "staged"), cx);
        } else if let Some((from, to)) =
            checkpoint_pair(scope).filter(|(from, to)| !from.is_empty() && !to.is_empty())
        {
            self.open_diff(
                Target::Review {
                    path,
                    from: from.to_owned(),
                    to: Some(to.to_owned()),
                },
                cx,
            );
        } else {
            let checkpoint = scope.strip_prefix("checkpoint:").unwrap_or(scope);
            self.open_diff(
                Target::Review {
                    path,
                    from: checkpoint.to_owned(),
                    to: None,
                },
                cx,
            );
        }
    }
}

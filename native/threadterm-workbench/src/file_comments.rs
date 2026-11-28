use super::*;
use chrono::Utc;
use serde::Deserialize;

pub(crate) const MAX_REVIEW_COMMENT_BODY: usize = 4_000;
pub(crate) const MAX_FILE_COMMENTS: usize = 200;

#[derive(Clone)]
pub(super) enum CommentAnchor {
    Selection(String),
    Lines(String, u32, u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommentScope {
    pub project_id: String,
    pub root: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingFileComment {
    pub id: String,
    pub project_id: String,
    pub root: String,
    pub path: String,
    pub excerpt: String,
    pub body: String,
    pub created_at: String,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub end_line: Option<u32>,
}

#[derive(Default)]
pub(crate) struct FileCommentsState {
    pub scope: Option<CommentScope>,
    pub comments: Vec<PendingFileComment>,
    pub revisions: HashMap<String, u64>,
    rows: Vec<ReviewDraft>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDraft {
    draft_id: String,
    scope_project_id: Option<String>,
    scope_root: Option<String>,
    draft: Value,
    revision: u64,
    #[serde(default)]
    deleted: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDraftList {
    drafts: Vec<ReviewDraft>,
    next_after: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDraftMutation {
    status: String,
    draft: Option<ReviewDraft>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDraftDelete {
    status: String,
}

fn canonical_root(root: &str) -> String {
    let root = root.trim().replace('/', "\\");
    let root = root.trim_start_matches("\\\\?\\");
    let root = root.trim_end_matches('\\');
    if root.starts_with("\\\\") || root.as_bytes().get(1) == Some(&b':') {
        root.to_ascii_lowercase()
    } else {
        root.to_owned()
    }
}

fn excerpt(text: Option<&str>) -> String {
    let Some(text) = text else {
        return String::new();
    };
    let mut non_empty = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let Some(first) = non_empty.next() else {
        return String::new();
    };
    let more = non_empty.next().is_some() || first.chars().count() > 160;
    let mut result = first.chars().take(160).collect::<String>();
    if more {
        result.push_str(" …");
    }
    result
}

fn valid_note(value: Value, scope: &CommentScope) -> Option<PendingFileComment> {
    let object = value.as_object()?;
    let note = object.get("kind").and_then(Value::as_str) == Some("note");
    let line = object.get("kind").is_none()
        && value.pointer("/version/kind").and_then(Value::as_str) == Some("file")
        && value.get("side").and_then(Value::as_str) == Some("new");
    if !note && !line {
        return None;
    }
    let comment: PendingFileComment = serde_json::from_value(value).ok()?;
    ((comment.project_id == scope.project_id
        && canonical_root(&comment.root) == canonical_root(&scope.root)
        && !comment.id.is_empty()
        && !comment.path.is_empty()
        && !comment.body.trim().is_empty()
        && comment.body.encode_utf16().count() <= MAX_REVIEW_COMMENT_BODY)
        && (note
            || matches!((comment.start_line, comment.end_line), (Some(start), Some(end)) if start > 0 && end >= start)))
        .then_some(comment)
}

impl Workbench {
    pub(super) fn comment_scope(&self) -> Option<CommentScope> {
        let root = if let Some(root) = self.scope.worktree_path.as_ref() {
            root.clone()
        } else {
            self.project_root.as_ref()?.to_string_lossy().into_owned()
        };
        (!root.trim().is_empty()).then(|| CommentScope {
            project_id: self.scope.project_id.clone(),
            root: canonical_root(&root),
        })
    }

    pub(super) fn load_file_comments(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.comment_scope() else {
            self.file_comments = FileCommentsState::default();
            return;
        };
        self.file_comments.scope = Some(scope.clone());
        self.file_comments.rows.clear();
        self.load_file_comments_page(scope, None, cx);
    }

    fn load_file_comments_page(
        &mut self,
        scope: CommentScope,
        after: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut params = json!({
            "scopeProjectId": scope.project_id,
            "scopeRoot": scope.root,
            "limit": 200,
        });
        if let Some(after) = after {
            params["after"] = json!(after);
        }
        self.request(
            "file-comments",
            self.client.call("reviewDrafts.list", params),
            move |this, list: ReviewDraftList, cx| {
                if this.comment_scope().as_ref() != Some(&scope) {
                    return;
                }
                this.file_comments.rows.extend(list.drafts);
                if let Some(after) = list.next_after {
                    this.load_file_comments_page(scope, Some(after), cx);
                    return;
                }
                let mut revisions = HashMap::new();
                let mut comments = std::mem::take(&mut this.file_comments.rows)
                    .into_iter()
                    .filter(|row| {
                        !row.deleted
                            && row.scope_project_id.as_deref() == Some(scope.project_id.as_str())
                            && row.scope_root.as_deref().is_some_and(|root| {
                                canonical_root(root) == canonical_root(&scope.root)
                            })
                    })
                    .filter_map(|row| {
                        let comment = valid_note(row.draft, &scope)?;
                        revisions.insert(row.draft_id, row.revision);
                        Some(comment)
                    })
                    .collect::<Vec<_>>();
                comments.sort_by(|left, right| {
                    left.created_at
                        .cmp(&right.created_at)
                        .then_with(|| left.id.cmp(&right.id))
                });
                this.file_comments.scope = Some(scope);
                this.file_comments.comments = comments;
                this.file_comments.revisions = revisions;
            },
            cx,
        );
    }

    pub(super) fn save_file_comment(
        &mut self,
        path: String,
        body: String,
        selection: Option<CommentAnchor>,
        cx: &mut Context<Self>,
    ) {
        let body = body.trim().to_owned();
        if body.is_empty() {
            self.issue = Some(
                self.t("Enter a comment first.", "请先填写审查意见。")
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        if body.encode_utf16().count() > MAX_REVIEW_COMMENT_BODY {
            self.issue = Some(
                self.t(
                    "A comment can be at most 4000 characters.",
                    "一条审查意见最多 4000 个字符。",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        }
        if self.file_comments.comments.len() >= MAX_FILE_COMMENTS {
            self.issue = Some(
                self.t(
                    "This folder already has 200 comments. Add them to a message or remove some first.",
                    "此文件夹已有 200 条评论。请先加入消息或删除一些。",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        }
        let Some(scope) = self.comment_scope() else {
            self.issue = Some(
                self.t(
                    "Comments cannot be stored without a workspace root.",
                    "没有工作区根目录，无法保存评论。",
                )
                .to_owned(),
            );
            cx.notify();
            return;
        };
        let id = uuid::Uuid::new_v4().to_string();
        let draft = if let Some(CommentAnchor::Lines(text, start_line, end_line)) = selection {
            json!({
            "id": id,
            "projectId": scope.project_id,
            "root": scope.root,
            "path": path,
            "version": {"kind":"file"},
            "side": "new",
            "startLine": start_line,
            "endLine": end_line,
            "excerpt": excerpt(Some(&text)),
            "body": body,
            "createdAt": Utc::now().to_rfc3339(),
            })
        } else {
            let quote = match selection {
                Some(CommentAnchor::Selection(text)) => excerpt(Some(&text)),
                _ => String::new(),
            };
            json!({
                "kind": "note", "id": id, "projectId": scope.project_id,
                "root": scope.root, "path": path, "excerpt": quote, "body": body,
                "createdAt": Utc::now().to_rfc3339(),
            })
        };
        self.busy = true;
        self.issue = None;
        self.request(
            "mutation",
            self.client.call::<ReviewDraftMutation>(
                "reviewDrafts.upsert",
                json!({
                    "draftId": id,
                    "scopeProjectId": scope.project_id,
                    "scopeRoot": scope.root,
                    "draft": draft,
                    "assetPaths": [],
                    "expectedRevision": 0,
                    "operationId": uuid::Uuid::new_v4().to_string(),
                }),
            ),
            move |this, result: ReviewDraftMutation, cx| {
                if this.comment_scope().as_ref() != Some(&scope) {
                    return;
                }
                if result.status != "ok" || result.draft.is_none() {
                    this.issue = Some(this.t(
                        "Comments changed in another window. The latest comments were loaded; try again.",
                        "评论已在另一个窗口更改。已加载最新评论，请重试。",
                    ).to_owned());
                } else {
                    this.clear_comment_input();
                }
                this.load_file_comments(cx);
            },
            cx,
        );
    }

    pub(super) fn delete_file_comment(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(revision) = self.file_comments.revisions.get(&id).copied() else {
            return;
        };
        let scope = self.comment_scope();
        self.request(
            format!("file-comment-delete/{id}"),
            self.client.call::<ReviewDraftDelete>(
                "reviewDrafts.delete",
                json!({
                    "draftId": id,
                    "expectedRevision": revision,
                    "operationId": uuid::Uuid::new_v4().to_string(),
                }),
            ),
            move |this, result: ReviewDraftDelete, cx| {
                if this.comment_scope() != scope {
                    return;
                }
                if result.status == "deleted" {
                    this.file_comments.comments.retain(|comment| comment.id != id);
                    this.file_comments.revisions.remove(&id);
                } else {
                    this.issue = Some(this.t(
                        "Comments changed in another window. The latest comments were loaded; try again.",
                        "评论已在另一个窗口更改。已加载最新评论，请重试。",
                    ).to_owned());
                    this.load_file_comments(cx);
                }
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{CommentScope, MAX_FILE_COMMENTS, MAX_REVIEW_COMMENT_BODY, excerpt, valid_note};
    use serde_json::json;

    #[test]
    fn excerpt_uses_first_non_empty_line_and_marks_more_content() {
        assert_eq!(excerpt(Some("\n  first line\nsecond")), "first line …");
        assert_eq!(excerpt(Some("  only line  ")), "only line");
        assert_eq!(excerpt(None), "");
    }

    #[test]
    fn persisted_note_must_match_its_project_and_root() {
        let scope = CommentScope {
            project_id: "project".into(),
            root: "D:/Repo/".into(),
        };
        let value = json!({
            "kind":"note", "id":"draft", "projectId":"project", "root":"d:\\repo",
            "path":"src/lib.rs", "excerpt":"selected", "body":"Review this", "createdAt":"2026-11-28T00:00:00Z"
        });
        assert!(valid_note(value, &scope).is_some());
        let wrong_project = json!({
            "kind":"note", "id":"draft", "projectId":"other", "root":"d:\\repo",
            "path":"src/lib.rs", "excerpt":"", "body":"Review this", "createdAt":"2026-11-28T00:00:00Z"
        });
        assert!(valid_note(wrong_project, &scope).is_none());
        assert!(valid_note(json!({"id":"unrelated-draft"}), &scope).is_none());
        assert_eq!(MAX_REVIEW_COMMENT_BODY, 4000);
        assert_eq!(MAX_FILE_COMMENTS, 200);
    }

    #[test]
    fn legacy_line_comment_row_is_retained_with_its_line_target() {
        let scope = CommentScope {
            project_id: "project".into(),
            root: "/repo".into(),
        };
        let comment = valid_note(
            json!({
                "id":"line", "projectId":"project", "root":"/repo", "path":"src/lib.rs",
                "version":{"kind":"file"}, "side":"new", "startLine":4, "endLine":6,
                "excerpt":"selected", "body":"Review this", "createdAt":"2026-11-28T00:00:00Z"
            }),
            &scope,
        )
        .unwrap();
        assert_eq!((comment.start_line, comment.end_line), (Some(4), Some(6)));
    }

    #[test]
    fn roots_are_case_sensitive_off_windows_and_conflicts_remain_distinct() {
        let scope = CommentScope {
            project_id: "project".into(),
            root: "/Repo".into(),
        };
        let other_case = json!({
            "kind":"note", "id":"draft", "projectId":"project", "root":"/repo",
            "path":"src/lib.rs", "excerpt":"", "body":"Review this", "createdAt":"2026-11-28T00:00:00Z"
        });
        assert!(valid_note(other_case, &scope).is_none());
    }

    #[test]
    fn conflict_reply_keeps_the_runtime_revision_available_for_reload() {
        let result: super::ReviewDraftMutation = serde_json::from_value(json!({
            "status":"conflict",
            "draft":{"draftId":"draft","scopeProjectId":"project","scopeRoot":"/repo", "draft":{}, "revision":9, "updatedAt":"2026-11-28T00:00:00Z"}
        })).unwrap();
        assert_eq!(result.status, "conflict");
        assert_eq!(result.draft.unwrap().revision, 9);
    }
}

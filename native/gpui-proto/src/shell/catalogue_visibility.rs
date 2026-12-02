//! Fresh-snapshot catalogue archive/remove workflow.  Visibility is local
//! catalogue metadata only: it never deletes a worktree or touches disk.

use super::*;
use crate::store::operation_id;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScopedSession {
    id: String,
    title: String,
    live: bool,
}

fn canonical_scope(path: &str) -> String {
    crate::sidebar::canonical(path)
}

fn is_live(value: &Value) -> bool {
    !value
        .get("readOnly")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && matches!(
            value.get("status").and_then(Value::as_str),
            Some("starting" | "running" | "idle" | "waiting")
        )
}

/// A worktree scope falls back to the project's canonical root when old
/// sessions have no worktreePath (the desktop's `path ?? project.path`).
fn sessions_in_scope(
    snapshot: &Value,
    project_id: Option<&str>,
    worktree_path: Option<&str>,
) -> Vec<ScopedSession> {
    let project_root = project_id.and_then(|id| {
        snapshot
            .get("projects")?
            .as_array()?
            .iter()
            .find(|project| project.get("id").and_then(Value::as_str) == Some(id))?
            .get("path")?
            .as_str()
    });
    snapshot
        .get("sessions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|session| {
            project_id.map_or(true, |id| {
                session.get("projectId").and_then(Value::as_str) == Some(id)
            })
        })
        .filter(|session| {
            worktree_path.map_or(true, |path| {
                let session_path = session
                    .get("worktreePath")
                    .and_then(Value::as_str)
                    .or(project_root);
                session_path.is_some_and(|value| canonical_scope(value) == canonical_scope(path))
            })
        })
        .filter_map(|session| {
            Some(ScopedSession {
                id: session.get("id")?.as_str()?.to_owned(),
                title: session
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Session")
                    .to_owned(),
                live: is_live(session),
            })
        })
        .collect()
}

fn snapshot_is_usable(snapshot: &Value) -> bool {
    snapshot.get("sessions").and_then(Value::as_array).is_some()
        && snapshot.get("projects").and_then(Value::as_array).is_some()
}

fn same_dialog(dialog: &Option<Dialog>, id: &str, visibility: &str) -> bool {
    matches!(dialog, Some(Dialog::CatalogueVisibility { id: current, visibility: current_visibility, .. }) if current == id && *current_visibility == visibility)
}

impl Shell {
    pub(super) fn confirm_catalogue_visibility(
        &mut self,
        kind: &'static str,
        id: String,
        title: String,
        visibility: &'static str,
        project_id: Option<String>,
        worktree_path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        // The background snapshot must retain its own immutable scope after the
        // dialog takes ownership of the display values.
        let snapshot_project_id = project_id.clone();
        let snapshot_worktree_path = worktree_path.clone();
        self.dialog = Some(Dialog::CatalogueVisibility {
            kind,
            id: id.clone(),
            title,
            visibility,
            project_id,
            worktree_path,
            sessions: Vec::new(),
            busy: true,
            issue: None,
        });
        self.dialog_cancel_focus.focus(window, cx);
        let store = self.store.clone();
        let snapshot = store.read(cx).request("runtime.snapshot", json!({}));
        cx.spawn(async move |this, cx| {
            let outcome = snapshot.await;
            let _ = this.update(cx, |this, cx| {
                if !same_dialog(&this.dialog, &id, visibility) {
                    return;
                }
                let Some(Dialog::CatalogueVisibility {
                    busy,
                    issue,
                    sessions,
                    ..
                }) = this.dialog.as_mut()
                else {
                    return;
                };
                *busy = false;
                match outcome {
                    Ok(snapshot) if snapshot_is_usable(&snapshot) => {
                        *sessions = sessions_in_scope(
                            &snapshot,
                            snapshot_project_id.as_deref(),
                            snapshot_worktree_path.as_deref(),
                        )
                        .into_iter()
                        .filter(|session| session.live)
                        .map(|session| (session.id, session.title))
                        .collect();
                    }
                    Ok(_) => {
                        *issue = Some(if this.zh {
                            "运行时快照格式无效，未更改目录记录。".into()
                        } else {
                            "Runtime snapshot was incomplete; catalogue entry was not changed."
                                .into()
                        })
                    }
                    Err(error) => *issue = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn apply_catalogue_visibility(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::CatalogueVisibility {
            kind,
            id,
            visibility,
            project_id,
            worktree_path,
            sessions,
            busy,
            ..
        }) = self.dialog.as_ref()
        else {
            return;
        };
        if *busy {
            return;
        }
        let (kind, id, visibility, project_id, worktree_path, confirmed_sessions) = (
            *kind,
            id.clone(),
            *visibility,
            project_id.clone(),
            worktree_path.clone(),
            sessions.clone(),
        );
        if let Some(Dialog::CatalogueVisibility { busy, .. }) = self.dialog.as_mut() {
            *busy = true;
        }
        let store = self.store.clone();
        let snapshot = store.read(cx).request("runtime.snapshot", json!({}));
        cx.spawn(async move |this, cx| {
            let snapshot = match snapshot.await {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        if same_dialog(&this.dialog, &id, visibility) && let Some(Dialog::CatalogueVisibility { busy, issue, .. }) = this.dialog.as_mut() {
                            *busy = false; *issue = Some(error.message);
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            if !snapshot_is_usable(&snapshot) {
                let _ = this.update(cx, |this, cx| {
                    if same_dialog(&this.dialog, &id, visibility) && let Some(Dialog::CatalogueVisibility { busy, issue, .. }) = this.dialog.as_mut() {
                        *busy = false; *issue = Some(if this.zh { "运行时快照格式无效，未更改目录记录。".into() } else { "Runtime snapshot was incomplete; catalogue entry was not changed.".into() });
                    }
                    cx.notify();
                });
                return;
            }
            let scoped = sessions_in_scope(&snapshot, project_id.as_deref(), worktree_path.as_deref());
            let live: Vec<_> = scoped.iter().filter(|session| session.live).cloned().collect();
            let listed: Vec<_> = live.iter().map(|session| (session.id.clone(), session.title.clone())).collect();
            // Archive may safely release the exact freshly-read active set.
            // Removal requires an explicit second confirmation when that set has
            // changed, so a newly-started session is never silently removed.
            if visibility == "removed" && !live.is_empty() && confirmed_sessions != listed {
                let _ = this.update(cx, |this, cx| {
                    if same_dialog(&this.dialog, &id, visibility) && let Some(Dialog::CatalogueVisibility { busy, issue, sessions, .. }) = this.dialog.as_mut() {
                        *busy = false;
                        *sessions = listed;
                        *issue = Some(if this.zh { "活动会话已变化；请确认列出的会话后重试删除。".into() } else { "Active sessions changed; review the listed sessions and confirm removal again.".into() });
                    }
                    cx.notify();
                });
                return;
            }
            if !live.is_empty() {
                let ids: Vec<_> = live.iter().map(|session| session.id.clone()).collect();
                let release = if visibility == "removed" {
                    // Removal stops exactly the user-confirmed fresh list; it never
                    // sends a bulk resource release for an arbitrary scope.
                    let mut failure = None;
                    for session_id in &ids {
                        let request = store.read_with(cx, |store, _| store.request("session.stop", json!({"sessionId":session_id,"force":true,"operationId":operation_id()})));
                        if let Err(error) = request.await { failure = Some(error); break; }
                    }
                    failure.map_or(Ok(Value::Null), Err)
                } else {
                    let request = store.read_with(cx, |store, _| {
                        store.request(
                            "session.releaseResources.bulk",
                            json!({"sessionIds":ids,"operationId":operation_id()}),
                        )
                    });
                    request.await
                };
                let released = match release {
                    Ok(value) => value,
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            if same_dialog(&this.dialog, &id, visibility) && let Some(Dialog::CatalogueVisibility { busy, issue, .. }) = this.dialog.as_mut() { *busy = false; *issue = Some(error.message); }
                            cx.notify();
                        });
                        return;
                    }
                };
                if released.get("refused").and_then(Value::as_array).is_some_and(|rows| !rows.is_empty()) {
                    let _ = this.update(cx, |this, cx| {
                        if same_dialog(&this.dialog, &id, visibility) && let Some(Dialog::CatalogueVisibility { busy, issue, sessions, .. }) = this.dialog.as_mut() {
                            *busy = false;
                            *sessions = live.iter().map(|s| (s.id.clone(), s.title.clone())).collect();
                            *issue = Some(if this.zh { "部分会话拒绝释放，未更改目录记录。".into() } else { "Some sessions refused release; catalogue entry was not changed.".into() });
                        }
                        cx.notify();
                    });
                    return;
                }
                // A release can refuse a session or a new session can enter the
                // scope; always take a second fresh snapshot before archiving.
                let check = store.read_with(cx, |store, _| store.request("runtime.snapshot", json!({})));
                match check.await {
                    Ok(after) if !snapshot_is_usable(&after) => {
                        let _ = this.update(cx, |this, cx| {
                            if same_dialog(&this.dialog, &id, visibility) && let Some(Dialog::CatalogueVisibility { busy, issue, .. }) = this.dialog.as_mut() {
                                *busy = false;
                                *issue = Some(if this.zh { "运行时快照格式无效，未更改目录记录。".into() } else { "Runtime snapshot was incomplete; catalogue entry was not changed.".into() });
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Ok(after) if sessions_in_scope(&after, project_id.as_deref(), worktree_path.as_deref()).iter().any(|s| s.live) => {
                        let _ = this.update(cx, |this, cx| {
                            if same_dialog(&this.dialog, &id, visibility) && let Some(Dialog::CatalogueVisibility { busy, issue, sessions, .. }) = this.dialog.as_mut() {
                                *busy = false;
                                *sessions = sessions_in_scope(&after, project_id.as_deref(), worktree_path.as_deref()).into_iter().filter(|s| s.live).map(|s| (s.id, s.title)).collect();
                                *issue = Some(if this.zh { "仍有活动会话，未更改目录记录。".into() } else { "Some sessions refused release; catalogue entry was not changed.".into() });
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            if same_dialog(&this.dialog, &id, visibility) && let Some(Dialog::CatalogueVisibility { busy, issue, .. }) = this.dialog.as_mut() { *busy = false; *issue = Some(error.message); }
                            cx.notify();
                        });
                        return;
                    }
                    _ => {}
                }
            }
            let _ = this.update(cx, |this, cx| {
                if !same_dialog(&this.dialog, &id, visibility) { return; }
                this.dialog = None;
                this.set_visibility(kind, vec![id], visibility, cx);
                cx.notify();
            });
            store.update(cx, |store, cx| store.reload_soon(cx));
        }).detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::sessions_in_scope;
    use serde_json::json;

    #[test]
    fn scope_uses_project_root_when_session_has_no_worktree() {
        let snapshot = json!({"projects":[{"id":"p","path":"D:/Work"}],"sessions":[{"id":"s","title":"S","projectId":"p","status":"idle"}]});
        assert_eq!(
            sessions_in_scope(&snapshot, Some("p"), Some(r"d:\work\")).len(),
            1
        );
    }

    #[test]
    fn scope_excludes_other_project_and_read_only_is_not_live() {
        let snapshot = json!({"projects":[{"id":"p","path":"D:/p"}],"sessions":[{"id":"mine","title":"Mine","projectId":"p","status":"running","readOnly":true},{"id":"other","projectId":"q","status":"running"}]});
        let rows = sessions_in_scope(&snapshot, Some("p"), None);
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].live);
    }
}

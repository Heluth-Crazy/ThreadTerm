//! Archiving moves a session and its delegates from the project tree to the 已归档 shelf.
//! It never stops a process. The shelf lists archived sessions ten at a time, newest first,
//! each with 回到列表. Archiving shows a 撤销 notice for 6 s.

use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::Session;

use super::Shell;
use crate::store::{Store, operation_id};
use crate::{icon, tile};

/// `SETTLED_PAGE`.
const PAGE: usize = 10;

impl Store {
    // ux2-d: a completed inbox delivery and the ordinary archive command share
    // the same catalogue operation, including compatibility with a live process.
    pub(crate) async fn archive_catalogue_member(
        store: &Entity<Store>,
        id: &str,
        previously_archived: bool,
        rows: &[Value],
        keep_process: bool,
        cx: &mut AsyncApp,
    ) -> Result<bool, String> {
        let row = rows
            .iter()
            .find(|r| r["kind"] == "session" && r["id"] == id);
        if previously_archived
            || row.is_some_and(|r| matches!(r["visibility"].as_str(), Some("archived" | "removed")))
            || store.read_with(cx, |store, _| store.has_live_archive(id))
        {
            return Ok(false);
        }
        let request = store.read_with(cx, |store, _| {
            let revision = row
                .and_then(|row| row["revision"].as_i64())
                .or_else(|| store.session(id).map(|s| s.organization_revision))
                .unwrap_or_default();
            store.request(
                "catalog.visibility.update",
                json!({
                    "kind":"session","id":id,"visibility":"archived",
                    "expectedRevision":revision,"operationId":operation_id()
                }),
            )
        });
        match request.await {
            Ok(_) => Ok(true),
            Err(error)
                if keep_process
                    && error
                        .message
                        .contains("end_active_sessions_before_changing_catalog_visibility") =>
            {
                store
                    .update(cx, |store, cx| store.change_live_archive(id, true, cx))
                    .map(|()| true)
            }
            Err(error) => Err(error.message),
        }
    }
}

/// `sessionWorking`: a turn runs, or it waits for someone.
pub fn working(session: &Session) -> bool {
    if session.read_only {
        return false;
    }
    if session.status == "starting"
        || (session.mode == "chat" && matches!(session.status.as_str(), "running" | "waiting"))
    {
        return true;
    }
    let activity = session
        .activity
        .as_ref()
        .map(|a| a.state.as_str())
        .unwrap_or_default();
    if matches!(
        activity,
        "running" | "awaiting_approval" | "awaiting_input" | "awaiting_parent"
    ) {
        return true;
    }
    let delegation = session
        .delegation
        .as_ref()
        .map(|d| d.state.as_str())
        .unwrap_or_default();
    matches!(
        delegation,
        "starting"
            | "running"
            | "awaiting_parent"
            | "awaiting_user"
            | "cancelling"
            | "cancel_failed"
    )
}

/// `settleGroup`: the session and the delegates it started (and theirs).
pub fn group(id: &str, sessions: &[Session]) -> Vec<Session> {
    let Some(root) = sessions.iter().find(|s| s.id == id) else {
        return Vec::new();
    };
    let mut out = vec![root.clone()];
    let mut seen: HashSet<String> = HashSet::from([id.to_owned()]);
    let mut at = 0;
    while at < out.len() {
        let parent = out[at].id.clone();
        for child in sessions {
            if child
                .delegation
                .as_ref()
                .is_some_and(|d| d.parent_session_id == parent)
                && seen.insert(child.id.clone())
            {
                out.push(child.clone());
            }
        }
        at += 1;
    }
    out
}

/// "刚刚", "5 分钟前", "3 小时前", "2 天前".
fn when(updated_at: &str, zh: bool) -> String {
    let Some(at) = crate::island::parse_utc(updated_at) else {
        return String::new();
    };
    let minutes = SystemTime::now()
        .duration_since(at)
        .unwrap_or_default()
        .as_secs()
        / 60;
    let (hours, days) = (minutes / 60, minutes / 60 / 24);
    match (minutes, zh) {
        (0, true) => "刚刚".into(),
        (0, false) => "Just now".into(),
        _ if days > 0 => {
            if zh {
                format!("{days} 天前")
            } else {
                format!("{days} d ago")
            }
        }
        _ if hours > 0 => {
            if zh {
                format!("{hours} 小时前")
            } else {
                format!("{hours} h ago")
            }
        }
        _ => {
            if zh {
                format!("{minutes} 分钟前")
            } else {
                format!("{minutes} min ago")
            }
        }
    }
}

impl Shell {
    /// Settled sessions whose project is shown, newest first; delegates stay with their parent.
    fn settled(&self, cx: &App) -> Vec<Session> {
        let store = self.store.read(cx);
        let settled: Vec<&Session> = self
            .sessions
            .iter()
            .filter(|s| {
                let own_archive = s.archived
                    || self
                        .visibility
                        .get(&("session".into(), s.id.clone()))
                        .is_some_and(|v| v == "archived");
                let active_project = s.project_id.as_ref().is_none_or(|id| {
                    !self
                        .visibility
                        .contains_key(&("project".into(), id.clone()))
                });
                let active_branch = s
                    .project_id
                    .as_ref()
                    .zip(s.worktree_path.as_ref())
                    .is_none_or(|(id, path)| {
                        !store
                            .worktree_visibility
                            .contains_key(&(id.clone(), crate::sidebar::canonical(path)))
                    });
                own_archive
                    && active_project
                    && active_branch
                    && store.page_visibility(s) == "archived"
                    && self
                        .catalogue_state
                        .scope_project
                        .as_ref()
                        .is_none_or(|id| s.project_id.as_ref() == Some(id))
            })
            .collect();
        let ids: HashSet<&str> = settled.iter().map(|s| s.id.as_str()).collect();
        let mut out: Vec<Session> = settled
            .into_iter()
            .filter(|s| {
                s.delegation
                    .as_ref()
                    .is_none_or(|d| !ids.contains(d.parent_session_id.as_str()))
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
        out
    }

    /// Archive the session and its delegated group without touching their processes.
    /// A running process stays available after its catalogue row moves to 已归档.
    pub(crate) fn settle(&mut self, id: &str, cx: &mut Context<Self>) {
        // ux2-d
        self.archive(group(id, &self.sessions), None, cx);
    }

    pub(super) fn archive_after_stopping(
        &mut self,
        root: &str,
        confirmed: &[String],
        stopped_any: bool,
        cx: &mut Context<Self>,
    ) {
        let members = confirmed
            .iter()
            .filter_map(|id| self.sessions.iter().find(|s| &s.id == id).cloned())
            .collect::<Vec<_>>();
        if members.first().is_some_and(|s| s.id == root) {
            self.archive(members, Some(stopped_any), cx);
        }
    }

    fn archive(
        &mut self,
        members: Vec<Session>,
        stop_confirmation: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = members.first().cloned() else {
            return;
        };
        let has_live_process = members.iter().any(super::menus::live);
        let members: Vec<(String, bool)> = members
            .iter()
            .map(|session| (session.id.clone(), session.archived))
            .collect();
        let store = self.store.clone();
        let zh = self.zh;
        let list = store.read(cx).request("catalog.visibility.list", json!({}));
        cx.spawn(async move |this, cx| {
            let rows = match list.await {
                Ok(value) if value.is_array() => value.as_array().unwrap().clone(),
                result => {
                    let message = result
                        .err()
                        .map(|e| e.message)
                        .unwrap_or_else(|| "Invalid catalogue response".into());
                    let _ = this.update(cx, |shell, cx| shell.show_issue(message, cx));
                    return;
                }
            };
            let mut archived = Vec::new();
            let mut failures = Vec::new();
            for (id, legacy_archived) in members {
                match Store::archive_catalogue_member(
                    &store,
                    &id,
                    legacy_archived,
                    &rows,
                    stop_confirmation.is_none(),
                    cx,
                )
                .await
                {
                    Ok(true) => archived.push(id),
                    Ok(false) => {}
                    Err(reason) => failures.push(reason),
                }
            }
            store.update(cx, |store, cx| store.reload_soon(cx));
            let _ = this.update(cx, |this, cx| {
                if !archived.is_empty() {
                    let text = if zh {
                        if stop_confirmation == Some(true) {
                            format!("已停止进程并归档「{}」", root.title)
                        } else if has_live_process && stop_confirmation.is_none() {
                            format!("已归档「{}」· 进程仍在运行", root.title)
                        } else {
                            format!("已归档「{}」", root.title)
                        }
                    } else if stop_confirmation == Some(true) {
                        format!("Stopped processes and archived “{}”", root.title)
                    } else if has_live_process && stop_confirmation.is_none() {
                        format!("Archived “{}” · process is still running", root.title)
                    } else {
                        format!("Archived “{}”", root.title)
                    };
                    this.settle_notice = Some((archived, text));
                    this.settle_notice_task = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(6)).await;
                        let _ = this.update(cx, |this, cx| {
                            this.settle_notice = None;
                            cx.notify();
                        });
                    }));
                }
                if !failures.is_empty() {
                    let message = if zh {
                        "部分会话未能归档，未归档的会话仍保留在列表中。"
                    } else {
                        "Some sessions could not be archived and remain in the list."
                    };
                    this.show_issue(message.to_owned(), cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Restore an archived group to the tree without changing its processes.
    pub(crate) fn unsettle(&mut self, id: &str, cx: &mut Context<Self>) {
        // ux2-d
        let ids = self
            .settle_notice
            .as_ref()
            .filter(|(ids, _)| ids.iter().any(|saved| saved == id))
            .map(|(ids, _)| ids.clone())
            .unwrap_or_else(|| {
                group(id, &self.sessions)
                    .into_iter()
                    .map(|session| session.id)
                    .collect()
            });
        self.settle_notice = None;
        let mut canonical = Vec::new();
        for id in ids {
            if self.store.read(cx).has_live_archive(&id) {
                if let Err(reason) = self
                    .store
                    .update(cx, |store, cx| store.change_live_archive(&id, false, cx))
                {
                    self.show_issue(reason, cx);
                    continue;
                }
                if !self.store.read(cx).session(&id).is_some_and(|s| s.archived) {
                    continue;
                }
            }
            canonical.push(id);
        }
        if !canonical.is_empty() {
            self.set_visibility("session", canonical, "active", cx);
        }
        cx.notify();
    }

    /// The 已归档 shelf at the bottom of the sidebar, and the 撤销 notice after archiving.
    pub(super) fn render_settled(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let settled = self.settled(cx);
        let open = self.settled_open;
        let shown = self.settled_shown;
        let more = settled.len().saturating_sub(shown);
        div()
            .flex_none()
            .flex()
            .flex_col()
            .when(!settled.is_empty(), |this| {
                this.child(
                    div()
                        .id("settled-head")
                        .accessibility_id("settled-head")
                        .role(Role::Button)
                        .aria_label(if zh {
                            "已归档的会话"
                        } else {
                            "Archived sessions"
                        })
                        .aria_expanded(open)
                        .h(px(28.))
                        .ml(px(10.))
                        .mr(px(22.))
                        .px(px(8.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.fill_hover))
                        .active(move |s| s.bg(p.fill_selected))
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(move |s| s.border_2().border_color(p.primary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settled_open = !this.settled_open;
                            this.settled_shown = PAGE;
                            if this.settled_open {
                                this.catalogue_state.tree_scroll.scroll_to_bottom();
                            }
                            this.persist_settled_shelf();
                            cx.notify();
                        }))
                        .child(icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            12.,
                            p.faint,
                        ))
                        .child(if zh { "已归档" } else { "Archived" })
                        .child(
                            div()
                                .text_color(p.faint)
                                .child(SharedString::from(settled.len().to_string())),
                        ),
                )
                .when(open, |this| {
                    this.child(
                        div()
                            .id("settled-list")
                            .max_h(px(308.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(settled.iter().take(shown).map(|session| {
                                let (open_id, restore_id) =
                                    (session.id.clone(), session.id.clone());
                                let active = self.active.as_deref() == Some(session.id.as_str());
                                div()
                                    .id(SharedString::from(format!("settled-{}", session.id)))
                                    .accessibility_id(format!("settled-{}", session.id))
                                    .role(Role::Button)
                                    .aria_label(session.title.clone())
                                    .flex_none()
                                    .h(px(28.))
                                    .ml(px(10.))
                                    .mr(px(22.))
                                    .pl(px(36.))
                                    .pr(px(10.))
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .cursor_pointer()
                                    .when(active, |this| this.bg(p.fill_selected))
                                    .when(!active, |this| this.hover(move |s| s.bg(p.fill_hover)))
                                    .active(move |s| s.bg(p.fill_selected))
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_session(open_id.clone(), window, cx)
                                    }))
                                    .child(tile(&session.provider, 16., &p))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(12.5))
                                            .text_color(p.muted)
                                            .child(SharedString::from(session.title.clone())),
                                    )
                                    .child(
                                        div().text_size(px(11.)).text_color(p.faint).child(
                                            SharedString::from(when(&session.updated_at, zh)),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "restore-{}",
                                                session.id
                                            )))
                                            .accessibility_id(format!("restore-{}", session.id))
                                            .role(Role::Button)
                                            .aria_label(if zh {
                                                "回到列表"
                                            } else {
                                                "Back to the list"
                                            })
                                            .size(px(22.))
                                            .rounded(px(5.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .hover(move |s| s.bg(p.fill_hover))
                                            .tooltip(move |window, cx| {
                                                crate::tooltip(
                                                    if zh {
                                                        "回到列表"
                                                    } else {
                                                        "Back to the list"
                                                    },
                                                    window,
                                                    cx,
                                                )
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.unsettle(&restore_id, cx);
                                            }))
                                            .child(icon("undo-2", 12., p.muted)),
                                    )
                            }))
                            .when(more > 0, |this| {
                                let next = more.min(PAGE);
                                this.child(
                                    div()
                                        .id("settled-more")
                                        .accessibility_id("settled-more")
                                        .role(Role::Button)
                                        .aria_label(if zh {
                                            format!("再显示 {next} 个")
                                        } else {
                                            format!("Show {next} more")
                                        })
                                        .h(px(28.))
                                        .ml(px(10.))
                                        .mr(px(22.))
                                        .pl(px(36.))
                                        .rounded(px(6.))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(12.))
                                        .text_color(p.muted)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(p.fill_hover))
                                        .active(move |s| s.bg(p.fill_selected))
                                        .focusable()
                                        .tab_stop(true)
                                        .focus_visible(move |s| {
                                            s.border_2().border_color(p.primary)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.settled_shown += PAGE;
                                            cx.notify();
                                        }))
                                        .child(icon("chevron-down", 12., p.faint))
                                        .child(SharedString::from(if zh {
                                            format!("再显示 {next} 个")
                                        } else {
                                            format!("Show {next} more")
                                        })),
                                )
                            }),
                    )
                })
            })
            .into_any_element()
    }

    pub(super) fn archive_notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (ids, text) = self.settle_notice.as_ref()?;
        let first = ids.first()?.clone();
        let p = self.p;
        Some(
            div()
                .id("archive-notice")
                .accessibility_id("archive-notice")
                .role(Role::Status)
                .absolute()
                .left(px(18.))
                .bottom(px(50.))
                .max_w(px(540.))
                .px(px(12.))
                .py(px(7.))
                .rounded(px(8.))
                .bg(p.raised)
                .border_1()
                .border_color(p.border)
                .shadow_md()
                .flex()
                .items_center()
                .gap(px(9.))
                .text_size(px(12.5))
                .text_color(p.text)
                .child(div().min_w_0().truncate().child(text.clone()))
                .child(div().text_color(p.muted).child("·"))
                .child(
                    div()
                        .id("settle-undo")
                        .accessibility_id("settle-undo")
                        .role(Role::Button)
                        .focusable()
                        .tab_stop(true)
                        .rounded(px(5.))
                        .px(px(6.))
                        .text_color(p.primary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.fill_hover))
                        .active(move |s| s.bg(p.fill_selected))
                        .focus_visible(move |s| s.border_2().border_color(p.primary))
                        .on_click(cx.listener(move |shell, _, _, cx| shell.unsettle(&first, cx)))
                        .child(if self.zh { "撤销" } else { "Undo" }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{group, working};
    use threadterm_client::protocol::Session;

    fn session(id: &str, extra: serde_json::Value) -> Session {
        let mut base = serde_json::json!({"id": id, "title": id, "provider": "codex", "mode": "chat", "status": "idle"});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn archive_groups_include_running_descendants_and_track_their_activity() {
        let sessions = vec![
            session("root", serde_json::json!({})),
            session(
                "child",
                serde_json::json!({"delegation": {"id": "d1", "parentSessionId": "root", "state": "completed"}}),
            ),
            session(
                "grandchild",
                serde_json::json!({"delegation": {"id": "d2", "parentSessionId": "child", "state": "running"}}),
            ),
            session("other", serde_json::json!({})),
        ];
        let ids: Vec<String> = group("root", &sessions).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["root", "child", "grandchild"]);
        assert!(!working(&sessions[0]));
        assert!(working(&sessions[2]));
        assert!(working(&session(
            "x",
            serde_json::json!({"status": "running"})
        )));
        assert!(!working(&session(
            "x",
            serde_json::json!({"mode": "terminal", "status": "running"})
        )));
    }

    #[test]
    fn a_session_settles_with_its_delegates_and_never_while_working() {
        let sessions = vec![
            session("root", serde_json::json!({})),
            session(
                "child",
                serde_json::json!({"delegation": {"id": "d1", "parentSessionId": "root", "state": "completed"}}),
            ),
            session(
                "grandchild",
                serde_json::json!({"delegation": {"id": "d2", "parentSessionId": "child", "state": "running"}}),
            ),
            session("other", serde_json::json!({})),
        ];
        let ids: Vec<String> = group("root", &sessions).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["root", "child", "grandchild"]);
        assert!(!working(&sessions[0]));
        assert!(working(&sessions[2]));
        assert!(working(&session(
            "x",
            serde_json::json!({"status": "running"})
        )));
        assert!(!working(&session(
            "x",
            serde_json::json!({"mode": "terminal", "status": "running"})
        )));
    }
}

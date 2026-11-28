//! 收尾 (`sessionSettle.ts`, owner 11-24): a finished session leaves the project tree for the 已收尾 shelf with the
//! delegates it started, and what still runs is stopped. Release keeps a conversation resumable; a terminal ThreadTerm
//! cannot continue later is ended instead. A session that is working, or waiting for someone, is never settled. The
//! shelf lists settled sessions ten at a time, newest first, each with 回到列表; settling shows a 撤销 notice for 6 s.

use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::Session;

use super::Shell;
use crate::store::operation_id;
use crate::{icon, tile};

/// `SETTLED_PAGE`.
const PAGE: usize = 10;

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

fn live(session: &Session) -> bool {
    !session.read_only
        && matches!(
            session.status.as_str(),
            "starting" | "running" | "idle" | "waiting"
        )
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
    fn settled(&self) -> Vec<Session> {
        let state = |kind: &str, id: &str| {
            self.visibility
                .get(&(kind.to_owned(), id.to_owned()))
                .map(String::as_str)
                .unwrap_or("active")
                .to_owned()
        };
        let settled: Vec<&Session> = self
            .sessions
            .iter()
            .filter(|s| {
                state("session", &s.id) == "archived"
                    && s.project_id.as_deref().is_some_and(|p| {
                        state("project", p) == "active"
                            && self
                                .catalogue_state
                                .scope_project
                                .as_deref()
                                .is_none_or(|scope| scope == p)
                    })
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

    /// `settleSessions`: refuse while anyone in the group works; release the live ones (ending those that cannot be
    /// continued later), then archive each with its current revision.
    pub(super) fn settle(&mut self, id: &str, cx: &mut Context<Self>) {
        let members = group(id, &self.sessions);
        let Some(root) = members.first().cloned() else {
            return;
        };
        let zh = self.zh;
        let busy: Vec<&str> = members
            .iter()
            .filter(|s| working(s))
            .map(|s| s.title.as_str())
            .collect();
        if !busy.is_empty() {
            let names = busy.join(if zh { "、" } else { ", " });
            let text = if zh {
                format!("{names} 正在工作或在等待处理，完成后再收尾。")
            } else {
                format!(
                    "{names} {} working or waiting for an answer. Settle once done.",
                    if busy.len() == 1 { "is" } else { "are" }
                )
            };
            self.show_issue(text, cx);
            return;
        }
        let ids: Vec<String> = members.iter().map(|s| s.id.clone()).collect();
        let mut alive: Vec<String> = members
            .iter()
            .filter(|s| live(s))
            .map(|s| s.id.clone())
            .collect();
        let titles: Vec<(String, String)> = members
            .iter()
            .map(|s| (s.id.clone(), s.title.clone()))
            .collect();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            for attempt in 0..2 {
                if alive.is_empty() {
                    break;
                }
                let request = store.read_with(cx, |store, _| {
                    store.request(
                        "session.releaseResources.bulk",
                        json!({"sessionIds": alive, "operationId": operation_id()}),
                    )
                });
                let refused = match request.await {
                    Ok(result) => result
                        .get("refused")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| this.show_issue(error.message, cx));
                        return;
                    }
                };
                if refused.is_empty() {
                    break;
                }
                let text = |entry: &Value, key: &str| {
                    entry
                        .get(key)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                let endable: Vec<String> = refused
                    .iter()
                    .filter(|e| {
                        let message = text(e, "message").to_lowercase();
                        message.contains("no native session id")
                            || message.contains("cannot resume a terminal")
                    })
                    .map(|e| text(e, "sessionId"))
                    .collect();
                if attempt == 1 || endable.len() != refused.len() {
                    let names = refused
                        .iter()
                        .map(|e| {
                            let id = text(e, "sessionId");
                            titles
                                .iter()
                                .find(|(i, _)| *i == id)
                                .map(|(_, t)| t.clone())
                                .unwrap_or(id)
                        })
                        .collect::<Vec<_>>()
                        .join(if zh { "、" } else { ", " });
                    let message = if zh {
                        format!("{names} 现在无法停止，稍后再收尾。")
                    } else {
                        format!("{names} cannot be stopped right now. Settle again later.")
                    };
                    let _ = this.update(cx, |this, cx| this.show_issue(message, cx));
                    return;
                }
                for id in &endable {
                    let stop = store.read_with(cx, |store, _| {
                        store.request(
                            "session.stop",
                            json!({"sessionId": id, "force": true, "operationId": operation_id()}),
                        )
                    });
                    let _ = stop.await;
                }
                alive.retain(|id| !endable.contains(id));
            }
            let _ = this.update(cx, |this, cx| {
                this.set_visibility("session", ids.clone(), "archived", cx);
                let text = if zh {
                    format!("已收尾「{}」", root.title)
                } else {
                    format!("Settled “{}”", root.title)
                };
                this.settle_notice = Some((ids, text));
                this.settle_notice_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(6)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.settle_notice = None;
                        cx.notify();
                    });
                }));
                cx.notify();
            });
        })
        .detach();
    }

    /// `unsettleSessions`: back to the tree (their processes stay stopped until opened).
    pub(super) fn unsettle(&mut self, id: &str, cx: &mut Context<Self>) {
        let ids: Vec<String> = group(id, &self.sessions)
            .into_iter()
            .map(|s| s.id)
            .collect();
        self.settle_notice = None;
        self.set_visibility("session", ids, "active", cx);
        cx.notify();
    }

    /// The 已收尾 shelf at the bottom of the sidebar, and the 撤销 notice after a settle.
    pub(super) fn render_settled(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let settled = self.settled();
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
                            "已收尾的会话"
                        } else {
                            "Settled sessions"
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
                        .child(if zh { "已收尾" } else { "Settled" })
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
            .when_some(self.settle_notice.clone(), |this, (ids, text)| {
                let first = ids.first().cloned().unwrap_or_default();
                this.child(
                    div()
                        .mx(px(10.))
                        .my(px(4.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text)
                                .child(SharedString::from(text)),
                        )
                        .child(
                            div()
                                .id("settle-undo")
                                .px(px(6.))
                                .rounded(px(5.))
                                .text_color(p.primary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.fill_hover))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.unsettle(&first, cx)),
                                )
                                .child(if zh { "撤销" } else { "Undo" }),
                        ),
                )
            })
            .into_any_element()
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

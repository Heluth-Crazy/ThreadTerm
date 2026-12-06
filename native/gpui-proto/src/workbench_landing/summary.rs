//! The landing page below the shared new-session draft.
use super::*;
use crate::icon;
use threadterm_mac as mac;

impl WorkbenchLanding {
    pub(super) fn session_summary(&self, compact: bool, cx: &App) -> Div {
        let store = self.store.read(cx);
        let p = self.p;
        let zh = store.zh();
        let visited = self
            .shell
            .upgrade()
            .map(|s| s.read(cx).recent_sessions.clone())
            .unwrap_or_default();
        let recents =
            crate::shell::command::recent_session_ids(&store.sessions, &store.groups, &visited);
        let recent: Vec<_> = recents
            .into_iter()
            .filter_map(|key| {
                if let Some(id) = key.strip_prefix("group:") {
                    let group = store.groups.iter().find(|g| g.id == id)?;
                    if !store.catalogue_group(group) {
                        return None;
                    }
                    let project = store
                        .projects
                        .iter()
                        .find(|p| Some(&p.id) == group.project_id.as_ref());
                    return Some((
                        key,
                        group.title.clone(),
                        String::from("group"),
                        group_status(group, zh, p),
                        group.updated_at.clone(),
                        project.map(|p| p.name.clone()),
                    ));
                }
                let session = store.session(&key)?;
                if !store.catalogue_session(session) {
                    return None;
                }
                let agent = if session.mode == "terminal" {
                    session.terminal_agent.as_deref().unwrap_or("shell")
                } else {
                    &session.provider
                };
                let project = store
                    .projects
                    .iter()
                    .find(|p| Some(&p.id) == session.project_id.as_ref());
                Some((
                    key,
                    session.title.clone(),
                    agent.to_owned(),
                    Some({
                        let (label, color) = super::status(session, store, p, zh);
                        (SharedString::from(label), color)
                    }),
                    session.updated_at.clone(),
                    project.map(|p| p.name.clone()),
                ))
            })
            .take(5)
            .collect();
        let pending = store.pending_count();
        let total = store.catalogue_count();
        div()
            .flex()
            .flex_col()
            .when(!recent.is_empty(), |this| {
                this.child(
                    div()
                        .mt(px(if compact { 16. } else { 26. }))
                        .h(px(22.))
                        .px(px(8.))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.faint)
                        .flex()
                        .items_center()
                        .child(if zh {
                            "最近会话"
                        } else {
                            "Recent sessions"
                        }),
                )
                .children(recent.into_iter().map(
                    |(id, title, agent, status, updated, project)| {
                        recent_row(
                            id,
                            title,
                            agent,
                            status,
                            &updated,
                            project,
                            self.shell.clone(),
                            p,
                            zh,
                        )
                    },
                ))
            })
            .child({
                let inbox = self.shell.clone();
                let catalogue = self.shell.clone();
                let add_project = self.shell.clone();
                div()
                    .mt(px(if compact { 10. } else { 14. }))
                    .px(px(4.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        landing_link("landing-inbox", p)
                            .child(icon("inbox", 14., p.muted))
                            .child(if zh {
                                format!("需要我 {pending}")
                            } else {
                                format!("Needs me {pending}")
                            })
                            .on_click(move |_, w, cx| {
                                let _ = inbox.update(cx, |s, cx| s.show_page(Page::Inbox, w, cx));
                            }),
                    )
                    .child(
                        landing_link("landing-all-terminals", p)
                            .child(icon("layers", 14., p.muted))
                            .child(if zh {
                                format!("全部会话 {total}")
                            } else {
                                format!("All sessions {total}")
                            })
                            .on_click(move |_, w, cx| {
                                let _ = catalogue
                                    .update(cx, |s, cx| s.show_page(Page::Terminals, w, cx));
                            }),
                    )
                    .child(
                        landing_link("landing-add-project", p)
                            .child(icon("folder-plus", 14., p.muted))
                            .child(if zh { "添加项目" } else { "Add project" })
                            .on_click(move |_, w, cx| {
                                let _ =
                                    add_project.update(cx, |s, cx| s.landing_add_project(w, cx));
                            }),
                    )
            })
    }
}

fn landing_link(id: &'static str, p: Palette) -> gpui_kit::base::Button {
    gpui_kit::base::Button::new(id)
        .accessibility_id(id)
        .h(px(28.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(5.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(p.muted)
        .cursor_pointer()
        .hover(move |s| s.bg(p.fill_hover))
        .active(move |s| s.bg(p.fill_selected))
        .focus_visible(move |s| threadterm_mac::focus_ring(s, p.into()))
}

fn recent_row(
    id: String,
    title: String,
    agent: String,
    status: Option<(SharedString, Hsla)>,
    updated: &str,
    project: Option<String>,
    shell: WeakEntity<Shell>,
    p: Palette,
    zh: bool,
) -> Stateful<Div> {
    let stamp = crate::pages::session_time(updated, zh);
    let detail = project.map_or_else(|| stamp.clone(), |name| format!("{name} · {stamp}"));
    let key = SharedString::from(format!("landing-recent-{id}"));
    let tooltip_title = title.clone();
    mac::list_row(key.clone(), p.into(), false)
        .accessibility_id(key)
        .aria_label(title.clone())
        .h(px(34.))
        .tooltip(move |window, cx| crate::tooltip(tooltip_title.clone(), window, cx))
        .on_click(move |_, window, cx| {
            let _ = shell.update(cx, |s, cx| s.open_session(id.clone(), window, cx));
        })
        .child(if agent == "group" {
            icon("users", 16., p.muted).into_any_element()
        } else {
            tile(&agent, 18., &p).into_any_element()
        })
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .child(title),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(p.muted)
                .child(detail),
        )
        .child(
            div()
                .flex_none()
                .w(px(56.))
                .truncate()
                .text_right()
                .text_size(px(11.))
                .line_height(px(16.))
                .when_some(status, |slot, (label, color)| {
                    slot.text_color(color).child(label)
                }),
        )
}

fn group_status(
    group: &threadterm_client::protocol::group::GroupSummary,
    zh: bool,
    p: Palette,
) -> Option<(SharedString, Hsla)> {
    let state = if group.members.iter().any(|member| member.state == "failed") {
        "failed"
    } else if group.members.iter().any(|member| member.state == "needs_user") {
        "needs_user"
    } else if group.members.iter().any(|member| member.state == "working") {
        "working"
    } else if group.members.iter().any(|member| member.state == "queued") {
        "queued"
    } else if !group.members.is_empty() && group.members.iter().all(|member| member.state == "completed") {
        "completed"
    } else if !group.members.is_empty() && group.members.iter().all(|member| member.state == "replied") {
        "replied"
    } else if !group.members.is_empty() && group.members.iter().all(|member| member.state == "stopped") {
        "stopped"
    } else if group.members.iter().any(|member| member.state == "idle") {
        "idle"
    } else {
        return None;
    };
    let word = crate::widgets_status::StatusWord::from_state(state);
    Some((SharedString::from(word.label(zh)), word.ink(p)))
}

#[cfg(test)]
mod tests {
    use super::group_status;
    use threadterm_client::protocol::{Session, group::GroupSummary};

    #[test]
    fn recent_session_status_preserves_main_workbench_state_labels() {
        let statuses = [
            ("starting", "Working", "进行中"),
            ("running", "Working", "进行中"),
            ("idle", "Idle", "空闲"),
            ("waiting", "Reply", "待回答"),
            ("exited", "Ended", "已结束"),
            ("interrupted", "Interrupted", "已中断"),
            ("error", "Error", "出错"),
        ];
        for (raw, english, chinese) in statuses {
            let session: Session = serde_json::from_value(serde_json::json!({
                "id":"session", "title":"Long title", "mode":"chat", "provider":"codex", "status":raw
            }))
            .unwrap();
            let store = crate::store::Store::fixture(vec![], vec![session.clone()]);
            assert_eq!(super::super::status(&session, &store, crate::palette::Palette::light(), false).0, english);
            assert_eq!(super::super::status(&session, &store, crate::palette::Palette::light(), true).0, chinese);
        }
        let read_only: Session = serde_json::from_value(serde_json::json!({
            "id":"history", "title":"History", "mode":"chat", "provider":"codex", "status":"exited", "readOnly":true
        }))
        .unwrap();
        let store = crate::store::Store::fixture(vec![], vec![read_only.clone()]);
        assert_eq!(super::super::status(&read_only, &store, crate::palette::Palette::light(), false).0, "Ended");
    }

    #[test]
    fn group_status_keeps_failed_running_and_completed_distinct() {
        let group = |states: &[&str]| serde_json::from_value::<GroupSummary>(serde_json::json!({
            "id":"group", "title":"Group", "updatedAt":"2026-11-29T00:00:00Z",
            "members":states.iter().enumerate().map(|(i, state)| serde_json::json!({
                "sessionId":format!("s{i}"), "provider":"codex", "handle":format!("a{i}"), "state":state
            })).collect::<Vec<_>>()
        })).unwrap();
        let p = crate::palette::Palette::light();
        let label = |states: &[&str]| group_status(&group(states), false, p).map(|(label, _)| label.to_string());
        assert_eq!(label(&["completed", "failed"]), Some("Error".into()));
        assert_eq!(label(&["idle", "needs_user"]), Some("Reply".into()));
        assert_eq!(label(&["completed", "working"]), Some("Working".into()));
        assert_eq!(label(&["queued", "queued"]), Some("Working".into()));
        assert_eq!(label(&["replied", "replied"]), Some("Ended".into()));
        assert_eq!(label(&["stopped", "stopped"]), Some("Ended".into()));
    }
}

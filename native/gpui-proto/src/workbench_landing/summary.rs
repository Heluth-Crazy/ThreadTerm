//! The landing page below the shared new-session draft.
use super::*;
use crate::icon;

impl WorkbenchLanding {
    pub(super) fn session_summary(&self, cx: &App) -> Div {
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
                        .mt(px(26.))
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
                    |(id, title, agent, updated, project)| {
                        recent_row(
                            id,
                            title,
                            agent,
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
                    .mt(px(14.))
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
        .focus_visible(move |s| s.border_2().border_color(p.primary))
}

fn recent_row(
    id: String,
    title: String,
    agent: String,
    updated: &str,
    project: Option<String>,
    shell: WeakEntity<Shell>,
    p: Palette,
    zh: bool,
) -> gpui_kit::base::Button {
    let stamp = crate::pages::session_time(updated, zh);
    let detail = project.map_or_else(|| stamp.clone(), |name| format!("{name} · {stamp}"));
    let key = SharedString::from(format!("landing-recent-{id}"));
    gpui_kit::base::Button::new(key.clone())
        .accessibility_id(key)
        .aria_label(title.clone())
        .h(px(34.))
        .px(px(8.))
        .rounded(px(6.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .hover(move |s| s.bg(p.fill_hover))
        .active(move |s| s.bg(p.fill_selected))
        .focus_visible(move |s| s.border_2().border_color(p.primary))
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
}

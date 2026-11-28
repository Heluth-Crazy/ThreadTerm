//! The tab strip's existing-session switcher (SessionWorkspace.tsx, fill mode).
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use threadterm_client::protocol::Session;

use super::Shell;
use crate::{icon, sidebar};

pub(super) struct SessionPicker {
    input: Entity<InputState>,
    project: Option<String>,
    folder: String,
    project_root: String,
    selection: Option<usize>,
    scroll: ScrollHandle,
    return_focus: Option<FocusHandle>,
    _input_events: Subscription,
}

fn available(
    session: &Session,
    project: Option<&str>,
    folder: &str,
    root: &str,
    tabs: &[String],
    query: &str,
) -> bool {
    !session.archived
        && session.code_review.is_none()
        && !tabs.contains(&session.id)
        && session.project_id.as_deref() == project
        && sidebar::canonical(session.worktree_path.as_deref().unwrap_or(root)) == folder
        && (query.is_empty()
            || format!("{} {}", session.title, session.provider)
                .to_lowercase()
                .contains(query))
}

impl Shell {
    pub(super) fn created_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, issue) = self.created_notices.first()?.clone();
        let open = id.clone();
        let p = self.p;
        let zh = self.zh;
        Some(
            div()
                .id("created-session-notice")
                .occlude()
                .absolute()
                .bottom(px(18.))
                .left(px(18.))
                .rounded(px(8.))
                .bg(p.control)
                .border_1()
                .border_color(p.border)
                .shadow_md()
                .px(px(10.))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(8.))
                .when_some(issue, |row, detail| {
                    row.child(div().text_size(px(12.)).text_color(p.warning).child(detail))
                })
                .child(
                    div()
                        .id("open-created-session")
                        .accessibility_id("open-created-session")
                        .role(Role::Button)
                        .cursor_pointer()
                        .text_size(px(13.))
                        .text_color(p.primary)
                        .child(if zh {
                            "已创建 · 打开"
                        } else {
                            "Created · Open"
                        })
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.created_notices.retain(|(other, _)| other != &open);
                            s.open_session(open.clone(), w, cx);
                        })),
                )
                .child(
                    crate::icon_button("dismiss-created-session", "x", &p)
                        .role(Role::Button)
                        .aria_label(if zh { "关闭" } else { "Dismiss" })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.created_notices.retain(|(other, _)| other != &id);
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn pick_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self
            .sessions
            .iter()
            .find(|s| Some(&s.id) == self.active.as_ref());
        let group = self.group_scope(cx);
        let project = session
            .and_then(|s| s.project_id.clone())
            .or_else(|| group.as_ref().map(|g| g.project_id.clone()));
        let root = self
            .projects
            .iter()
            .find(|p| Some(&p.id) == project.as_ref())
            .map(|p| p.path.clone())
            .unwrap_or_default();
        let folder = sidebar::canonical(
            session
                .and_then(|s| s.worktree_path.as_deref())
                .or_else(|| group.as_ref().and_then(|g| g.worktree_path.as_deref()))
                .unwrap_or(&root),
        );
        let return_focus = window.focused(cx);
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if self.zh {
                "搜索会话"
            } else {
                "Search sessions"
            })
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, w, cx| match event {
                InputEvent::Change => {
                    if let Some(picker) = this.session_picker.as_mut() {
                        picker.selection = None;
                        picker.scroll.scroll_to_item(0);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let chosen = this
                        .picker_results(cx)
                        .get(
                            this.session_picker
                                .as_ref()
                                .and_then(|p| p.selection)
                                .unwrap_or(0),
                        )
                        .map(|s| s.id.clone());
                    if let Some(id) = chosen {
                        this.choose_session(id, w, cx);
                    }
                }
                _ => {}
            },
        );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.session_picker = Some(SessionPicker {
            input,
            project,
            folder,
            project_root: root,
            selection: None,
            scroll: ScrollHandle::new(),
            return_focus,
            _input_events: sub,
        });
        cx.notify();
    }

    fn picker_results(&self, cx: &App) -> Vec<&Session> {
        let Some(picker) = &self.session_picker else {
            return Vec::new();
        };
        let query = picker.input.read(cx).value().to_lowercase();
        self.sessions
            .iter()
            .filter(|s| {
                self.store.read(cx).page_visibility(s) == "active"
                    && available(
                        s,
                        picker.project.as_deref(),
                        &picker.folder,
                        &picker.project_root,
                        &self.tabs,
                        &query,
                    )
            })
            .collect()
    }

    fn close_session_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.session_picker.take() {
            window.focus(picker.return_focus.as_ref().unwrap_or(&self.focus), cx);
            cx.notify();
        }
    }

    fn choose_session(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_results(cx).iter().any(|s| s.id == id) {
            self.close_session_picker(window, cx);
            self.open_session(id, window, cx);
        }
    }

    pub(super) fn render_session_picker(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picker = self.session_picker.as_ref()?;
        let p = self.p;
        let zh = self.zh;
        let store = self.store.read(cx);
        let results = self.picker_results(cx);
        let count = results.len();
        let title = if zh { "选择会话" } else { "Choose session" };
        let top = (f32::from(window.viewport_size().height) * 0.08).min(66.);
        let max_list_height = (f32::from(window.viewport_size().height) - top - 155.).max(40.);
        let mut list = div()
            .id("session-picker-results")
            .min_h_0()
            .max_h(px(max_list_height))
            .overflow_y_scroll()
            .track_scroll(&picker.scroll)
            .flex()
            .flex_col()
            .gap(px(2.));
        for (index, session) in results.into_iter().enumerate() {
            let id = session.id.clone();
            let provider = store
                .providers
                .iter()
                .find(|cap| cap.id == session.provider)
                .map(|cap| cap.name.as_str())
                .unwrap_or(match session.provider.as_str() {
                    "custom" => "Custom",
                    "shell" => "Shell",
                    other => other,
                });
            let mark = if session.mode == "terminal" {
                session.terminal_agent.as_deref().unwrap_or("shell")
            } else {
                &session.provider
            };
            let label = SharedString::from(format!("{} · {provider}", session.title));
            let row = div()
                .id(SharedString::from(format!("pick-{id}")))
                .accessibility_id(SharedString::from(format!("pick-{id}")))
                .role(Role::Button)
                .aria_label(label)
                .h(px(31.))
                .flex_none()
                .px(px(10.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.soft))
                .active(move |s| s.bg(p.fill_selected))
                .when(picker.selection == Some(index), |s| s.bg(p.fill_selected))
                .on_click(cx.listener(move |this, _, w, cx| this.choose_session(id.clone(), w, cx)))
                .child(crate::settings::terminal_icons::mark(
                    mark,
                    16.,
                    p,
                    &store.settings,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .child(session.title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(p.faint)
                        .child(provider.to_owned()),
                );
            list = list.child(row);
        }
        if count == 0 {
            let text = match (zh, picker.input.read(cx).value().is_empty()) {
                (true, true) => "没有其他可选会话。",
                (false, true) => "No other sessions are available.",
                (true, false) => "没有匹配的会话。",
                (false, false) => "No matching sessions.",
            };
            list = list.child(
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .text_color(p.muted)
                    .text_size(px(13.))
                    .child(text),
            );
        }
        let close = if zh { "关闭" } else { "Close" };
        Some(
            div()
                .id("session-picker-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(p.bg.opacity(0.6))
                .pt(px(top))
                .px(px(16.))
                .flex()
                .justify_center()
                .items_start()
                .on_click(cx.listener(|s, _, w, cx| s.close_session_picker(w, cx)))
                .child(
                    div()
                        .id("session-picker")
                        .role(Role::Dialog)
                        .aria_label(title)
                        .tab_group()
                        .occlude()
                        .w(px(560.))
                        .max_w_full()
                        .bg(p.bg)
                        .text_color(p.text)
                        .rounded(px(12.))
                        .shadow(vec![BoxShadow {
                            color: hsla(0., 0., 0., 0.40),
                            offset: point(px(0.), px(24.)),
                            blur_radius: px(70.),
                            spread_radius: px(-10.),
                            inset: false,
                        }])
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .capture_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                            match e.keystroke.key.as_str() {
                                "escape" => s.close_session_picker(w, cx),
                                "up" | "down" if count > 0 => {
                                    if let Some(picker) = s.session_picker.as_mut() {
                                        let at = match (picker.selection, e.keystroke.key.as_str())
                                        {
                                            (Some(i), "up") => i.saturating_sub(1),
                                            (None, "up") => count - 1,
                                            (Some(i), _) => (i + 1).min(count - 1),
                                            (None, _) => 0,
                                        }
                                        .min(count - 1);
                                        picker.selection = Some(at);
                                        picker.scroll.scroll_to_item(at);
                                        cx.notify();
                                    }
                                }
                                _ => return,
                            }
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex_none()
                                .h(px(50.))
                                .px(px(20.))
                                .pt(px(14.))
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(
                                    crate::tip(
                                        crate::icon_button("close-session-picker", "x", &p),
                                        close,
                                    )
                                    .role(Role::Button)
                                    .aria_label(close)
                                    .on_click(
                                        cx.listener(|s, _, w, cx| s.close_session_picker(w, cx)),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .px(px(20.))
                                .py(px(16.))
                                .child(
                                    div()
                                        .py(px(8.))
                                        .px(px(10.))
                                        .border_b_1()
                                        .border_color(p.border)
                                        .child(
                                            div()
                                                .h(px(32.))
                                                .px(px(10.))
                                                .flex()
                                                .gap(px(8.))
                                                .items_center()
                                                .border_1()
                                                .border_color(p.primary)
                                                .rounded(px(9.))
                                                .bg(p.control)
                                                .child(icon("search", 16., p.muted))
                                                .child(
                                                    div().flex_1().min_w_0().child(
                                                        Input::new(&picker.input)
                                                            .appearance(false)
                                                            .accessibility_id(
                                                                "session-picker-query",
                                                            ),
                                                    ),
                                                ),
                                        ),
                                )
                                .child(div().h(px(8.)).flex_none())
                                .child(list),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::available;
    use threadterm_client::protocol::Session;

    #[test]
    fn pane_scope_uses_project_and_canonical_worktree_and_excludes_open_tabs() {
        let mut s: Session = serde_json::from_value(
            serde_json::json!({"id":"1","title":"Release","provider":"codex",
            "projectId":"project","mode":"chat","status":"idle","worktreePath":"D:\\repo\\"}),
        )
        .unwrap();
        assert!(available(
            &s,
            Some("project"),
            "d:/repo",
            "D:/repo",
            &[],
            "codex"
        ));
        assert!(!available(&s, Some("other"), "d:/repo", "D:/repo", &[], ""));
        assert!(!available(
            &s,
            Some("project"),
            "d:/repo/branch",
            "D:/repo",
            &[],
            ""
        ));
        assert!(!available(
            &s,
            Some("project"),
            "d:/repo",
            "D:/repo",
            &["1".into()],
            "release"
        ));
        s.worktree_path = None;
        assert!(available(
            &s,
            Some("project"),
            "d:/repo",
            "D:/repo",
            &[],
            "release"
        ));
        s.archived = true;
        assert!(!available(
            &s,
            Some("project"),
            "d:/repo",
            "D:/repo",
            &[],
            ""
        ));
    }
}

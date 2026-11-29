use super::*;

/// Caption icons use the desktop's 10px coordinate space.
fn caption_mark(glyph: &'static str, ink: Hsla) -> AnyElement {
    if glyph == "max" {
        return div()
            .size(px(10.))
            .border_1()
            .border_color(ink)
            .rounded(px(1.))
            .into_any_element();
    }
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |x, y| point(bounds.left() + px(x), bounds.top() + px(y));
            let mut path = PathBuilder::stroke(px(1.));
            if glyph == "min" {
                path.move_to(at(0., 5.5));
                path.line_to(at(10., 5.5));
            } else if glyph == "restore" {
                path.move_to(at(0.5, 2.5));
                path.line_to(at(7.5, 2.5));
                path.line_to(at(7.5, 9.5));
                path.line_to(at(0.5, 9.5));
                path.close();
                path.move_to(at(2.5, 0.5));
                path.line_to(at(9.5, 0.5));
                path.line_to(at(9.5, 7.5));
                path.line_to(at(7.5, 7.5));
                path.move_to(at(2.5, 0.5));
                path.line_to(at(2.5, 2.5));
            } else {
                path.move_to(at(0.5, 0.5));
                path.line_to(at(9.5, 9.5));
                path.move_to(at(9.5, 0.5));
                path.line_to(at(0.5, 9.5));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, ink);
            }
        },
    )
    .size(px(10.))
    .into_any_element()
}

pub(super) fn caption_controls(p: Palette, window: &Window) -> Div {
    let control = |id: &'static str, area: WindowControlArea, danger: bool, glyph: &'static str| {
        div()
            .id(id)
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .window_control_area(area)
            .hover(move |s| {
                s.bg(if danger {
                    rgb(0xe81123).into()
                } else {
                    p.fill_hover
                })
            })
            .child(caption_mark(glyph, p.text))
    };
    div()
        .flex_none()
        .h_full()
        .flex()
        .child(control("min", WindowControlArea::Min, false, "min"))
        .child(control(
            "max",
            WindowControlArea::Max,
            false,
            if window.is_maximized() { "restore" } else { "max" },
        ))
        .child(control("close", WindowControlArea::Close, true, "close"))
}

fn live_service_preview_url(session: &Session) -> Option<String> {
    if !matches!(
        session.status.as_str(),
        "starting" | "running" | "idle" | "waiting"
    ) {
        return None;
    }
    let run = session.run.as_ref()?;
    if run["kind"].as_str() != Some("service")
        || run["readiness"].as_str() != Some("ready")
        || run["stopRequested"] == true
    {
        return None;
    }
    run["url"].as_str().map(str::to_owned).or_else(|| {
        run["port"]
            .as_u64()
            .map(|port| format!("http://localhost:{port}"))
    })
}

impl Shell {
    /// Runtime-backed previews belonging to the selected session's folder.
    /// A service that has exited may leave URL metadata behind, so it is never
    /// advertised as a live preview.
    pub(super) fn folder_preview_urls(&self) -> Vec<String> {
        let Some((project, cwd)) = self.run_scope() else {
            return Vec::new();
        };
        let scope = super::run::RunScope { project, cwd };
        let mut urls: Vec<_> = self
            .sessions
            .iter()
            .filter(|session| {
                !session.archived
                    && super::run::session_in_run_scope(session, &scope, &self.projects)
                    && matches!(
                        session.status.as_str(),
                        "starting" | "running" | "idle" | "waiting"
                    )
                    && session
                        .run
                        .as_ref()
                        .is_some_and(|run| run["kind"].as_str() == Some("service"))
            })
            .filter_map(live_service_preview_url)
            .collect();
        urls.extend(self.preview_servers.verified.iter().cloned());
        urls.sort();
        urls.dedup();
        urls
    }

    pub(super) fn header(
        &self,
        session: Option<&Session>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use gpui_kit::base::Button;
        let p = self.p;
        let zh = self.zh;
        if self.page == Page::Landing {
            return self.landing_header(cx);
        }
        let eligible =
            self.page == Page::Session && self.active.is_some() && self.catalogue_scope.is_none();
        let scope = self.panel_scope(cx);
        let project = scope
            .as_ref()
            .and_then(|scope| self.projects.iter().find(|p| p.id == scope.project_id));
        let title = session.map(|s| s.title.clone()).or_else(|| {
            self.active
                .as_ref()
                .and_then(|id| self.rooms.get(id))
                .map(|room| room.read(cx).title.clone())
        });
        let crumb_button = |id: &'static str, name: String| {
            Button::new(id)
                .accessibility_id(id)
                .accessibility_label(name)
                .h(px(28.))
                .min_w_0()
                .max_w(px(270.))
                .px(px(4.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
                .focus_visible(move |s| s.border_2().border_color(p.primary))
        };
        let breadcrumb = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(5.))
            .pl(px(16.))
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .when_some(project, |row, project| {
                let target = WbScope {
                    project_id: project.id.clone(),
                    worktree_path: None,
                };
                row.child(
                    crumb_button("project-crumb", project.name.clone())
                        .text_color(p.muted)
                        .child(div().truncate().child(project.name.clone()))
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.open_catalogue(target.clone(), cx)),
                        ),
                )
                .child(div().text_color(p.faint).child("/"))
            })
            .when_some(title, |row, title| {
                row.child(
                    crumb_button("session-title", title.clone())
                        .child(div().truncate().child(title))
                        .child(crate::icon("chevron-down", 12., p.muted).relative().top(px(1.5)))
                        .on_click(cx.listener(|s, event: &ClickEvent, _, cx| {
                            if let Some(id) = s.active.clone() {
                                if let Some(room) = s.rooms.get(&id) {
                                    room.update(cx, |r, cx| r.toggle_actions(cx));
                                } else {
                                    s.open_session_menu(&id, event.position(), cx);
                                }
                            }
                        }))
                        .on_key_down(cx.listener(|s, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "enter"
                                && event.keystroke.modifiers == Modifiers::alt()
                            {
                                s.open_session_details(window.focused(cx), window, cx);
                                cx.stop_propagation();
                            }
                        })),
                )
            });
        let mut toggles = div().flex_none().flex().gap(px(4.)).pr(px(10.));
        for (index, id, glyph, label, chord, pressed) in [
            (
                0,
                "toggle-overview",
                "square-menu",
                if zh {
                    "会话概览"
                } else {
                    "Session overview"
                },
                "Ctrl+Shift+B",
                self.overview_visible(),
            ),
            (
                1,
                "toggle-terminal-drawer",
                "panel-bottom",
                if zh {
                    "终端抽屉"
                } else {
                    "Terminal drawer"
                },
                "Ctrl+J",
                self.drawer_visible(),
            ),
            (
                2,
                "toggle-right-panel",
                "panel-right",
                if zh { "右侧面板" } else { "Right panel" },
                "Ctrl+Alt+B",
                self.panel_open(),
            ),
        ] {
            let verb = match (zh, pressed) {
                (true, true) => "隐藏",
                (true, false) => "显示",
                (false, true) => "Hide ",
                (false, false) => "Show ",
            };
            let tip = format!("{verb}{label} · {chord}");
            toggles = toggles.child(
                Button::new(id)
                    .accessibility_id(id)
                    .accessibility_label(label)
                    .aria_toggled(if pressed {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .aria_keyshortcuts(chord)
                    .size(px(28.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(pressed, |b| b.bg(p.fill_selected))
                    .when(!eligible, |b| b.opacity(0.64))
                    .tooltip(move |w, cx| crate::tooltip(tip.clone(), w, cx))
                    .hover(move |b| b.bg(p.fill_hover))
                    .focus_visible(move |b| b.border_2().border_color(p.primary))
                    .child(crate::icon(
                        glyph,
                        16.,
                        if pressed { p.text } else { p.muted },
                    ))
                    .when(eligible, |b| {
                        b.cursor_pointer()
                            .on_click(cx.listener(move |s, _, w, cx| match index {
                                0 => s.toggle_overview(w, cx),
                                1 => s.toggle_terminal_drawer(w, cx),
                                _ => s.toggle_right_panel(w, cx),
                            }))
                    }),
            );
        }
        div()
            .flex_none()
            .h(px(SESSION_HEADER_HEIGHT))
            .bg(p.bg)
            .border_b_1()
            .border_color(p.border)
            .pr(px(138.))
            .flex()
            .items_center()
            .window_control_area(WindowControlArea::Drag)
            .child(breadcrumb)
            .child(toggles)
    }
}

#[cfg(test)]
mod tests {
    use super::live_service_preview_url;
    use threadterm_client::protocol::Session;

    fn session(status: &str, run: serde_json::Value) -> Session {
        serde_json::from_value(serde_json::json!({
            "id": "run", "title": "Dev", "provider": "shell", "mode": "terminal",
            "status": status, "run": run
        }))
        .unwrap()
    }

    #[test]
    fn preview_requires_a_live_service_and_its_ready_address() {
        let ready = session(
            "running",
            serde_json::json!({
                "kind": "service", "readiness": "ready", "port": 5173
            }),
        );
        assert_eq!(
            live_service_preview_url(&ready).as_deref(),
            Some("http://localhost:5173")
        );

        let waiting = session(
            "running",
            serde_json::json!({
                "kind": "service", "readiness": "waiting", "url": "http://localhost:5173"
            }),
        );
        assert_eq!(live_service_preview_url(&waiting), None);

        let not_ready = session(
            "running",
            serde_json::json!({
                "kind": "service", "readiness": "none", "url": "http://localhost:5173"
            }),
        );
        assert_eq!(live_service_preview_url(&not_ready), None);

        let stop_requested = session(
            "running",
            serde_json::json!({
                "kind": "service", "readiness": "ready", "url": "http://localhost:5173", "stopRequested": true
            }),
        );
        assert_eq!(live_service_preview_url(&stop_requested), None);

        let stopped = session(
            "exited",
            serde_json::json!({
                "kind": "service", "readiness": "ready", "url": "http://localhost:5173"
            }),
        );
        assert_eq!(live_service_preview_url(&stopped), None);
    }
}

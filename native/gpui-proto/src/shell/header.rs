use super::*;
use threadterm_mac as mac;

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

pub(super) fn caption_controls(p: Palette, zh: bool, radius: f32, window: &Window) -> Div {
    let t = p.into();
    let maximized = window.is_maximized();
    let (minimize, maximize, restore, close) = if zh {
        ("最小化", "最大化", "还原", "关闭窗口")
    } else {
        ("Minimize", "Maximize", "Restore", "Close window")
    };
    let control = |id, label, area, glyph: AnyElement| {
        mac::caption_button(id, label, t, area, radius, glyph)
            .on_click(move |event, window, _| {
                if !event.is_keyboard() {
                    return;
                }
                match area {
                    WindowControlArea::Min => window.minimize_window(),
                    WindowControlArea::Max => window.zoom_window(),
                    WindowControlArea::Close => super::frame::close_window(window),
                    _ => {}
                }
            })
    };
    div()
        .flex_none()
        .h_full()
        .flex()
        .child(control("min", minimize, WindowControlArea::Min, caption_mark("min", p.text)))
        .child(control(
            "max",
            if maximized { restore } else { maximize },
            WindowControlArea::Max,
            caption_mark(if maximized { "restore" } else { "max" }, p.text),
        ))
        .child(control("close", close, WindowControlArea::Close, mac::caption_close_glyph(t).into_any_element()))
}

struct HeaderTip {
    shell: WeakEntity<Shell>,
    title: SharedString,
    toggle: Option<(usize, &'static str)>,
    tokens: mac::Tokens,
}

impl Render for HeaderTip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.toggle.and_then(|(index, shortcut)| {
            let shell = self.shell.upgrade()?;
            let shell = shell.read(cx);
            let pressed = match index {
                0 => shell.overview_visible(),
                1 => shell.drawer_visible(),
                _ => shell.panel_open(),
            };
            let verb = match (shell.zh, pressed) {
                (true, true) => "隐藏",
                (true, false) => "显示",
                (false, true) => "Hide ",
                (false, false) => "Show ",
            };
            Some(SharedString::from(format!("{verb}{} · {shortcut}", self.title)))
        }).unwrap_or_else(|| self.title.clone());
        let below_titlebar = (px(SESSION_HEADER_HEIGHT + 5.) - window.mouse_position().y).max(px(0.));
        div().pt(below_titlebar).child(
            mac::tooltip_label(self.tokens, text, window.viewport_size().width)
                .font(crate::ui_font()),
        )
    }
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
        window: &mut Window,
        cx: &mut Context<Self>,
        picture: bool,
    ) -> impl IntoElement {
        use gpui_kit::base::Button;
        let p = self.p;
        let zh = self.zh;
        let t: mac::Tokens = p.into();
        let shell = cx.weak_entity();
        if self.page == Page::Landing {
            return self.landing_header(cx);
        }
        let eligible =
            self.page == Page::Session && self.active.is_some() && self.catalogue_scope.is_none();
        let scope = self.catalogue_scope.clone().or_else(|| self.panel_scope(cx));
        let project = scope
            .as_ref()
            .and_then(|scope| self.projects.iter().find(|p| p.id == scope.project_id));
        let branch = self.catalogue_scope.as_ref().and_then(|scope| {
            scope.worktree_path.as_ref().map(|path| self.catalogue_branch_name(&scope.project_id, path))
        });
        let title = self.catalogue_scope.is_none().then(|| session.map(|s| s.title.clone()).or_else(|| {
            self.active
                .as_ref()
                .and_then(|id| self.rooms.get(id))
                .map(|room| room.read(cx).title.clone())
        })).flatten();
        let crumb_button = |id: &'static str, name: String| {
            let weak = shell.clone();
            let tip = SharedString::from(name.clone());
            mac::style_button(Button::new(id).accessibility_id(id).accessibility_label(name), t, mac::ButtonKind::Ghost)
                .h(px(mac::FIELD_HEIGHT))
                .flex_shrink(1.)
                .min_w_0()
                .max_w(px(270.))
                .px(px(4.))
                .justify_start()
                .gap(px(5.))
                .text_size(px(14.))
                .line_height(px(21.))
                .font_weight(FontWeight::MEDIUM)
                .tooltip(move |_, cx| cx.new(|_| HeaderTip {
                    shell: weak.clone(),
                    title: tip.clone(),
                    toggle: None,
                    tokens: t,
                }).into())
        };
        let title_trigger = mac::MenuTrigger::default();
        let title_menu_open = matches!(
            self.menu.as_ref(),
            Some((MenuTarget::Session(id), _)) if self.active.as_ref() == Some(id)
        );
        let crumb_focus = window.use_keyed_state("shell-session-crumb", cx, |_, cx| cx.focus_handle()).read(cx).clone();
        let crumb_focused = crumb_focus.is_focused(window) && window.last_input_was_keyboard();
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
                        .text_color(self.chrome_muted.unwrap_or(p.muted))
                        .child(div().min_w_0().truncate().line_height(px(21.)).child(project.name.clone()))
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.open_catalogue(target.clone(), cx)),
                        ),
                )
                .when(title.is_some() || branch.is_some(), |row| row.child(div()
                        .text_color(self.chrome_muted.unwrap_or(p.faint))
                        .child("/")))
            })
            .when_some(branch, |row, name| {
                row.child(div().min_w_0().truncate().child(name))
            })
            .when_some(title, |row, title| {
                row.child(
                    title_trigger.track(mac::menu_trigger(
                        crumb_button("session-title", title.clone()),
                        title_menu_open,
                    ))
                        .group("shell-session-crumb")
                        .track_focus(&crumb_focus)
                        .child(div().min_w_0().truncate().line_height(px(21.)).child(title))
                        .child(crate::icon("chevron-down", 14., p.muted)
                            .text_color(if crumb_focused { p.muted } else { transparent_black() })
                            .group_hover("shell-session-crumb", move |style| style.text_color(p.muted)))
                        .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                            if let Some(id) = s.active.clone() {
                                if let Some(room) = s.rooms.get(&id) {
                                    room.update(cx, |r, cx| r.toggle_actions(cx));
                                } else {
                                    let at = title_trigger.bounds().map_or(
                                        mac::MenuPosition::Context(event.position()),
                                        |bounds| mac::MenuPosition::Below(bounds, mac::MenuAlignment::Leading),
                                    );
                                    s.open_session_menu(&id, at, cx);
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
            let weak = shell.clone();
            toggles = toggles.child(mac::menu_trigger(
                mac::style_button(Button::new(id).accessibility_label(label), t, mac::ButtonKind::Ghost)
                    .accessibility_id(id)
                    .aria_toggled(if pressed { Toggled::True } else { Toggled::False })
                    .aria_keyshortcuts(chord)
                    .size(px(28.))
                    .px_0()
                    .disabled(!eligible)
                    .styles(|styles| styles.disabled(|button| button.opacity(0.45)))
                    .when(pressed, |b| b.bg(t.selected))
                    .hover(move |b| b.bg(if pressed { t.selected } else { t.hover }))
                    .tooltip(move |_, cx| cx.new(|cx| {
                        if let Some(shell) = weak.upgrade() {
                            cx.observe(&shell, |_, _, cx| cx.notify()).detach();
                        }
                        HeaderTip { shell: weak.clone(), title: label.into(), toggle: Some((index, chord)), tokens: t }
                    }).into())
                    .child(if eligible {
                        let mark = crate::icons::tool_icon(glyph, 16., p, p.bg);
                        if picture && mac::ToolCategory::from_glyph(glyph).is_some() {
                            mac::edge_fill(div().size(px(20.)).flex().items_center().justify_center().bg(p.bg.alpha(1.)),
                                mac::radius::ROW, 0., mac::Edge::All).child(mark).into_any_element()
                        } else {
                            mark
                        }
                    } else {
                        crate::icons::tool_icon_with_ink(glyph, 16., p.muted)
                    })
                    .on_click(cx.listener(move |s, _, w, cx| match index {
                        0 => s.toggle_overview(w, cx),
                        1 => s.toggle_terminal_drawer(w, cx),
                        _ => s.toggle_right_panel(w, cx),
                    })),
                pressed,
            ));
        }
        div()
            .flex_none()
            .h(px(SESSION_HEADER_HEIGHT))
            .relative()
            // Over a window picture the header sits on the shell's frosted top band, which it shares with the tab
            // row and the sidebar: no fill and no divider of its own.
            .when(!picture, |header| {
                header.bg(p.bg).border_b_1().border_color(p.border)
            })
            .pr(px(138.))
            .flex()
            .items_center()
            .child(div().absolute().inset_0().window_control_area(WindowControlArea::Drag))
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

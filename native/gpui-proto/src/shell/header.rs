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

fn live_service_preview_url(session: &Session) -> Option<String> {
    if !matches!(
        session.status.as_str(),
        "starting" | "running" | "idle" | "waiting"
    ) {
        return None;
    }
    let run = session.run.as_ref()?;
    if run["kind"].as_str() != Some("service") || run["readiness"].as_str() == Some("waiting") {
        return None;
    }
    run["url"].as_str().map(str::to_owned).or_else(|| {
        (run["readiness"].as_str() == Some("ready"))
            .then(|| run["port"].as_u64())
            .flatten()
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

    fn header_preview_url(&self) -> Option<String> {
        self.folder_preview_urls().into_iter().next()
    }

    pub(super) fn header(
        &self,
        session: Option<&Session>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let control = |id: &'static str, area: WindowControlArea, danger: bool| {
            div()
                .id(id)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(area)
                .hover(move |s| {
                    if danger {
                        s.bg(rgb(0xe81123))
                    } else {
                        s.bg(p.fill_hover)
                    }
                })
                .child(caption_mark(id, p.text))
        };
        let caption = div()
            .flex_none()
            .h_full()
            .flex()
            .child(control("min", WindowControlArea::Min, false))
            .child(control("max", WindowControlArea::Max, false))
            .child(control("close", WindowControlArea::Close, true));
        if matches!(self.page, Page::Inbox | Page::Terminals) {
            return div().h(px(46.)).flex().child(caption);
        }
        if self.page == Page::Landing {
            return self.landing_header(caption, cx);
        }
        let on_session = self.page == Page::Session && self.catalogue_scope.is_none();
        let can_configure = on_session && session.is_some();
        let session = session
            .or_else(|| self.group_header_session(cx))
            .filter(|_| on_session);
        let title = session.map(|s| s.title.clone()).or_else(|| {
            self.active
                .as_ref()
                .and_then(|id| self.rooms.get(id))
                .filter(|_| on_session)
                .map(|room| room.read(cx).title.clone())
        });
        let scope = self.panel_scope(cx).filter(|_| on_session);
        let project = scope
            .as_ref()
            .and_then(|s| self.projects.iter().find(|p| p.id == s.project_id));
        let branch = scope
            .as_ref()
            .map(|s| self.branch_name(s))
            .unwrap_or_default();
        let back = if on_session {
            let name = if project.is_some() {
                branch.clone()
            } else if zh {
                "所有终端".into()
            } else {
                "all terminals".into()
            };
            if zh {
                format!("返回 {name}")
            } else {
                format!("Back to {name}")
            }
        } else if zh {
            "返回".into()
        } else {
            "Back".into()
        };
        let crumb = |id: &'static str| {
            div()
                .id(id)
                .accessibility_id(id)
                .role(Role::Button)
                .cursor_pointer().focusable()
                .tab_stop(true)
                .rounded(px(3.))
                .hover(move |s| s.bg(p.fill_hover).text_color(p.text))
                .active(move |s| s.bg(p.fill_selected))
                .focus_visible(move |s| s.border_2().border_color(p.primary))
        };
        div()
            .h(px(SESSION_HEADER_HEIGHT))
            .flex_none()
            .pl(px(10.))
            .flex()
            .items_center()
            .bg(p.bg)
            .border_b_1()
            .border_color(p.border)
            .window_control_area(WindowControlArea::Drag)
            .when(self.sidebar_collapsed, |bar| {
                bar.child(
                    tip(
                        icon_button("show-sidebar", "panel-left", &p),
                        if zh { "显示侧栏" } else { "Show sidebar" },
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.sidebar_collapsed = false;
                        cx.notify();
                    })),
                )
            })
            .child(
                div()
                    .id("back")
                    .accessibility_id("back")
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    .aria_label(back.clone())
                    .tooltip(move |w, cx| crate::tooltip(back.clone(), w, cx))
                    .w(px(30.))
                    .h(px(28.))
                    .rounded(px(6.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .active(move |s| s.bg(p.fill_selected))
                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                    .on_click(cx.listener(|s, _, w, cx| s.go_back(w, cx)))
                    .child(icon("chevron-left", 17., p.muted)),
            )
            .when_some(title, |el, title| {
                el.child(
                    div()
                        .ml(px(10.))
                        .mr(px(6.))
                        .w(px(200.))
                        .min_w(px(160.))
                        .flex_shrink(1.)
                        .flex()
                        .flex_col()
                        .justify_center()
                        .child(
                            crumb("session-title")
                                .aria_label(title.clone())
                                .h(px(17.))
                                .line_height(px(17.))
                                .truncate()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .when(can_configure, |el| {
                                    el.on_click(cx.listener(|s, _, w, cx| s.open_config(w, cx)))
                                })
                                .child(title),
                        )
                        .when_some(project.zip(scope.as_ref()), |col, (project, scope)| {
                            let project_target = WbScope {
                                project_id: project.id.clone(),
                                worktree_path: None,
                            };
                            let branch_target = WbScope {
                                project_id: project.id.clone(),
                                worktree_path: Some(
                                    scope
                                        .worktree_path
                                        .clone()
                                        .unwrap_or_else(|| project.path.clone()),
                                ),
                            };
                            col.child(
                                div()
                                    .h(px(16.))
                                    .overflow_hidden()
                                    .flex()
                                    .gap(px(3.))
                                    .items_center()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.muted)
                                    .child(
                                        crumb("project-crumb")
                                            .h(px(16.))
                                            .line_height(px(16.))
                                            .px(px(3.))
                                            .mx(px(-3.))
                                            .min_w_0()
                                            .truncate()
                                            .on_click(cx.listener(move |s, _, _, cx| {
                                                s.open_catalogue(project_target.clone(), cx)
                                            }))
                                            .child(project.name.clone()),
                                    )
                                    .child("›")
                                    .child(
                                        crumb("branch-crumb")
                                            .track_focus(&self.branch_crumb_focus)
                                            .tab_stop(true)
                                            .h(px(16.))
                                            .line_height(px(16.))
                                            .px(px(3.))
                                            .mx(px(-3.))
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.))
                                            .on_click(cx.listener(
                                                move |s, event: &ClickEvent, window, cx| {
                                                    s.open_header_branch_menu(
                                                        branch_target.clone(),
                                                        event.position(),
                                                        window,
                                                        cx,
                                                    )
                                                },
                                            ))
                                            .child(icon("git-branch", 11., p.muted))
                                            .child(div().min_w_0().truncate().child(branch)),
                                    ),
                            )
                        }),
                )
            })
            .child(div().flex_1().min_w_0())
            .when(self.run_scope().is_some(), |el| {
                el.child(self.run_control(compact, cx))
            })
            .when_some(self.header_preview_url(), |el, url| {
                let label = if zh { "预览" } else { "Preview" };
                let url_for_click = url.clone();
                let port_label = url::Url::parse(&url)
                    .ok()
                    .and_then(|url| url.port_or_known_default())
                    .map(|port| format!(":{port}"))
                    .unwrap_or_default();
                let preview_tip = format!("{label} {url}");
                el.child(
                    div()
                        .id("header-preview")
                        .accessibility_id("header-preview")
                        .role(Role::Button)
                        .focusable()
                        .tab_stop(true)
                        .aria_label(preview_tip.clone())
                        .tooltip(move |w, cx| crate::tooltip(preview_tip.clone(), w, cx))
                        .ml(px(6.))
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.fill_hover))
                        .active(move |s| s.bg(p.fill_selected))
                        .focus_visible(move |s| s.border_2().border_color(p.primary))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.preview_web(url_for_click.clone(), w, cx)
                        }))
                        .child(icon("globe", 14., p.muted))
                        .when(!compact, |button| {
                            button.child(div().text_size(px(12.5)).child(label)).child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(p.muted)
                                    .child(port_label),
                            )
                        }),
                )
            })
            .when_some(
                self.header_git.as_ref().and_then(|header| {
                    header
                        .paths
                        .first()
                        .map(|path| (path.clone(), header.paths.len(), header.truncated))
                }),
                |el, (first, count, truncated)| {
                    let count = if truncated {
                        format!("{count}+")
                    } else {
                        count.to_string()
                    };
                    let label = if zh {
                        format!("审查 {count} 个文件")
                    } else {
                        format!("Review {count} files")
                    };
                    let review_tip = label.clone();
                    el.child(
                        div()
                            .id("header-review")
                            .accessibility_id("header-review")
                            .role(Role::Button)
                            .focusable()
                            .tab_stop(true)
                            .aria_label(label.clone())
                            .tooltip(move |w, cx| crate::tooltip(review_tip.clone(), w, cx))
                            .ml(px(6.))
                            .h(px(26.))
                            .px(px(8.))
                            .rounded(px(7.))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .active(move |s| s.bg(p.fill_selected))
                            .focus_visible(move |s| s.border_2().border_color(p.primary))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                s.show_sidebar_view(super::sidebar_views::SidebarView::Git, w, cx);
                                s.open_content(
                                    super::content::Content::Diff {
                                        path: first.clone(),
                                        scope: "branch".into(),
                                    },
                                    w,
                                    cx,
                                );
                            }))
                            .child(icon("git-branch", 14., p.muted))
                            .when(!compact, |button| {
                                button.child(div().text_size(px(12.5)).child(label))
                            }),
                    )
                },
            )
            .child(div().flex_1().min_w_0())
            .when(on_session, |el| {
                el.child(
                    icon_button("more", "ellipsis", &p)
                        .w(px(30.))
                        .accessibility_id("session-more")
                        .role(Role::Button)
                        .focusable()
                        .tab_stop(true)
                        .aria_label(if zh {
                            "会话更多操作"
                        } else {
                            "More session actions"
                        })
                        .tooltip(move |w, cx| {
                            crate::tooltip(
                                if zh {
                                    "会话更多操作"
                                } else {
                                    "More session actions"
                                },
                                w,
                                cx,
                            )
                        })
                        .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
                            if let Some(id) = s.active.clone() {
                                s.open_session_menu(&id, e.position(), cx);
                            }
                        })),
                )
            })
            .child(div().flex_none().w(px(10.)))
            .child(caption)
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

        let stopped = session(
            "exited",
            serde_json::json!({
                "kind": "service", "readiness": "ready", "url": "http://localhost:5173"
            }),
        );
        assert_eq!(live_service_preview_url(&stopped), None);
    }
}

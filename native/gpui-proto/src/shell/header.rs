use super::*;

/// Caption icons use the desktop's 10px coordinate space.
fn caption_mark(glyph: &'static str, ink: Hsla) -> AnyElement {
    if glyph == "max" {
        return div().size(px(10.)).border_1().border_color(ink).rounded(px(1.)).into_any_element();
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

impl Shell {
    fn tool_group(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let open = self.open_tool(cx);
        let tools = [
            ("files", "file", Tool::View(WbView::Files), "文件", "Files"),
            ("find", "search", Tool::View(WbView::Search), "搜索", "Search"),
            (
                "git",
                "git-branch",
                Tool::View(WbView::SourceControl),
                "源代码管理",
                "Source Control",
            ),
            ("diff", "diff", Tool::View(WbView::AgentChanges), "Agent 改动", "Agent changes"),
            ("browser", "globe", Tool::Browser, "浏览器", "Browser"),
            ("info", "info", Tool::Details, "会话详情", "Session details"),
        ];
        let mut buttons = Vec::new();
        for (id, glyph, tool, cn, en) in tools {
            let active = open == Some(tool);
            let name = if self.zh { cn } else { en };
            let details = tool == Tool::Details;
            let button = div()
                .id(id)
                .accessibility_id(format!("tool-{id}"))
                .role(Role::Button)
                .aria_label(name)
                .flex_none()
                .h(px(if details { 28. } else { 24. }))
                .min_w(px(30.))
                .px(px(if details { 0. } else { 7. }))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .cursor_pointer()
                .when(active, |b| b.bg(if details { p.fill_selected } else { p.control }))
                .when(!active, |b| b.hover(move |s| s.bg(p.fill_hover)))
                .on_click(cx.listener(move |this, _, w, cx| this.toggle_tool(tool, w, cx)))
                .child(icon(glyph, if details { 17. } else { 16. }, if active { p.text } else { p.muted }))
                .when_some(
                    self.header_git.as_ref().map(|(_, _, n)| *n).filter(|n| id == "git" && *n > 0),
                    |b, count| {
                        b.child(
                            div()
                                .ml(px(-2.))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.muted)
                                .child(if count > 99 { "99+".into() } else { count.to_string() }),
                        )
                    },
                );
            buttons.push(if active {
                button.into_any_element()
            } else {
                crate::toolbar_tip(button, name, p).into_any_element()
            });
        }
        let details = buttons.pop();
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .h(px(28.))
                    .p(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(1.))
                    .rounded(px(7.))
                    .bg(p.fill_hover)
                    .children(buttons),
            )
            .children(details)
    }

    pub(super) fn header(&self, session: Option<&Session>, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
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
                .hover(move |s| if danger { s.bg(rgb(0xe81123)) } else { s.bg(p.fill_hover) })
                .child(caption_mark(id, p.text))
        };
        let on_session = self.page == Page::Session && self.catalogue_scope.is_none();
        let session = session.filter(|_| on_session);
        let title = session.map(|s| s.title.clone()).or_else(|| {
            self.active
                .as_ref()
                .and_then(|id| self.rooms.get(id))
                .filter(|_| on_session)
                .map(|room| room.read(cx).title.clone())
        });
        let scope = self.panel_scope(cx).filter(|_| on_session);
        let project = scope.as_ref().and_then(|s| self.projects.iter().find(|p| p.id == s.project_id));
        let branch = scope.as_ref().map(|s| self.branch_name(s)).unwrap_or_default();
        let back = if on_session {
            let name = if project.is_some() {
                branch.clone()
            } else if zh {
                "所有终端".into()
            } else {
                "all terminals".into()
            };
            if zh { format!("返回 {name}") } else { format!("Back to {name}") }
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
                .cursor_pointer()
                .rounded(px(3.))
                .hover(move |s| s.bg(p.fill_hover).text_color(p.text))
        };
        div()
            .h(px(46.))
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
                    .on_click(cx.listener(|s, _, w, cx| s.go_back(w, cx)))
                    .child(icon("chevron-left", 17., p.muted)),
            )
            .when_some(title, |el, title| {
                el.child(
                    div()
                        .ml(px(10.))
                        .mr(px(6.))
                        .w(px(if compact { 92. } else { 200. }))
                        .min_w(px(64.))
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
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .when(session.is_some(), |el| el.on_click(cx.listener(|s, _, w, cx| s.open_config(w, cx))))
                                .child(title),
                        )
                        .when_some(project.zip(scope.as_ref()), |col, (project, scope)| {
                            let project_target = WbScope {
                                project_id: project.id.clone(),
                                worktree_path: None,
                            };
                            let branch_target = WbScope {
                                project_id: project.id.clone(),
                                worktree_path: Some(scope.worktree_path.clone().unwrap_or_else(|| project.path.clone())),
                            };
                            col.child(
                                div()
                                    .h(px(16.))
                                    .overflow_hidden()
                                    .flex()
                                    .gap(px(3.))
                                    .items_center()
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(
                                        crumb("project-crumb")
                                            .h(px(16.)).line_height(px(16.)).px(px(3.)).mx(px(-3.))
                                            .min_w_0()
                                            .truncate()
                                            .on_click(cx.listener(move |s, _, _, cx| s.open_catalogue(project_target.clone(), cx)))
                                            .child(project.name.clone()),
                                    )
                                    .child("·")
                                    .child(
                                        crumb("branch-crumb")
                                            .h(px(16.)).line_height(px(16.)).px(px(3.)).mx(px(-3.))
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.))
                                            .on_click(cx.listener(move |s, _, _, cx| s.open_catalogue(branch_target.clone(), cx)))
                                            .child(icon("git-branch", 11., p.muted))
                                            .child(div().min_w_0().truncate().child(branch)),
                                    ),
                            )
                        }),
                )
            })
            .child(div().flex_1().min_w_0())
            .when(session.is_some() && self.run_scope().is_some(), |el| {
                el.child(self.run_control(compact, cx))
            })
            .child(div().flex_1().min_w_0())
            .when(on_session, |el| {
                el.child(self.tool_group(cx)).child(div().w(px(6.))).child(
                    icon_button("more", "ellipsis", &p)
                        .w(px(30.))
                        .accessibility_id("session-more")
                        .role(Role::Button)
                        .aria_label(if zh { "会话更多操作" } else { "More session actions" })
                        .when(self.more_menu.is_none(), |b| {
                            tip(b, if zh { "会话更多操作" } else { "More session actions" })
                        })
                        .relative()
                        .child({
                            let anchor = self.more_anchor.clone();
                            canvas(move |at, _, _| anchor.set(Some(at)), |_, _, _, _| {}).absolute().inset_0()
                        })
                        .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
                            s.more_selection = 0;
                            s.more_menu = s
                                .more_menu
                                .is_none()
                                .then(|| s.more_anchor.get().map_or(e.position(), |b| b.origin));
                            cx.notify();
                        })),
                )
            })
            .child(div().flex_none().w(px(10.)))
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .child(control("min", WindowControlArea::Min, false))
                    .child(control("max", WindowControlArea::Max, false))
                    .child(control("close", WindowControlArea::Close, true)),
            )
    }
}

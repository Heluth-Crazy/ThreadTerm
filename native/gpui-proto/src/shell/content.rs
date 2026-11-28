//! ux-stub (W2): bridge sidebar selection to the baseline scoped editor, diff and browser.
use super::*;

pub enum Content {
    File { path: String },
    Diff { path: String, scope: String },
    Browser,
    Details,
}

impl Shell {
    pub(super) fn open_document_at(
        &mut self,
        path: String,
        location: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_content(Content::File { path }, window, cx);
        if let Some(position) = location
            && let Some(panel) = self.workspace_workbench(cx)
        {
            panel.update(cx, |editor, cx| {
                editor.reveal_content_location(position, cx)
            });
        }
    }

    pub fn open_content(&mut self, content: Content, window: &mut Window, cx: &mut Context<Self>) {
        if (self.page != Page::Session || self.catalogue_scope.is_some())
            && let Some(id) = self.active.clone()
        {
            self.open_session(id, window, cx);
        }
        self.content_file = matches!(content, Content::File { .. });
        match content {
            Content::Browser => {
                if !self.browser_open {
                    self.toggle_browser(window, cx);
                }
                if let Some((browser, _)) = &self.browser {
                    browser.update(cx, |browser, cx| browser.focus_content(window, cx));
                }
            }
            Content::Details => {
                if !self.details_open {
                    self.toggle_details(cx)
                }
            }
            Content::File { .. } | Content::Diff { .. } => {
                let view = if self.content_file {
                    WbView::Files
                } else {
                    WbView::SourceControl
                };
                if self.open_tool(cx) != Some(Tool::View(view)) {
                    self.toggle_panel(view, window, cx);
                }
                if let Some(panel) = self.workspace_workbench(cx) {
                    panel.update(cx, |panel, cx| match content {
                        Content::File { path } => panel.open_file(path, None, cx),
                        Content::Diff { path, scope } => panel.open_review_diff(&path, &scope, cx),
                        _ => unreachable!(),
                    });
                }
            }
        }
        cx.notify();
    }

    pub(super) fn content_file_pane(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.details_open {
            return None;
        }
        let panel = self.workspace_workbench(cx)?;
        if panel.read(cx).open_view().is_none() {
            return None;
        }
        let doc = panel.update(cx, |panel, cx| panel.workspace_body(window, cx))?;
        let p = self.p;
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(30.))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .items_center()
                        .bg(p.soft)
                        .child(
                            tip(
                                icon_button("close-content", "x", &p),
                                if self.zh {
                                    "关闭内容"
                                } else {
                                    "Close content"
                                },
                            )
                            .on_click(cx.listener(
                                |shell, _, _, cx| {
                                    shell.content_file = false;
                                    if let Some(panel) = shell.wb() {
                                        panel.update(cx, |panel, cx| {
                                            panel.show_session(cx);
                                            panel.hide(cx);
                                        });
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(div().flex_1().min_h_0().child(doc))
                .into_any_element(),
        )
    }
}

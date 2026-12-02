//! File and diff projections for the session content pane. // ux-w2
use super::*;
use crate::git::checkpoint_pair;
pub(super) fn responsive_explorer_width(preferred: f32, available: f32) -> f32 {
    let preferred = preferred.clamp(160., 560.);
    if available <= 0. {
        return preferred;
    }
    preferred.min((available * 0.40).max(160.))
}

impl Workbench {
    pub fn set_navigation_host(&mut self) {
        self.navigation_host = true;
    }

    /// Lets a right-panel host mirror file previews in its own tab strip.
    /// The workbench still owns the editor buffer, drafts and file loading so
    /// returning to a Files surface never discards in-progress edits.
    pub fn set_panel_host(&mut self, enabled: bool) {
        self.panel_host = enabled;
        if !enabled {
            self.panel_document_projection = false;
        }
    }

    /// Select whether the panel is showing a navigator tab or a file/diff
    /// tab. The retained target alone cannot answer that question because a
    /// Search or Files tab may follow an already-open document.
    pub fn set_panel_document_projection(&mut self, document: bool) {
        self.panel_document_projection = document;
    }

    pub fn set_panel_available_width(&mut self, width: f32) {
        self.panel_explorer_available_width = width;
    }

    pub fn content_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let body = self
            .workspace_body(window, cx)
            .unwrap_or_else(|| self.detail_ui(cx));
        gpui_kit::div()
            .size_full()
            .flex()
            .flex_col()
            .children(
                self.issue
                    .as_ref()
                    .map(|issue| self.note(issue.clone()).text_color(self.theme.danger)),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// The right-panel host always chooses a real navigator for empty Files
    /// and Search states. The generic content projection would otherwise draw
    /// `Detail::Loading`, which belongs only to a pending file document.
    pub fn panel_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.panel_host {
            return self.content_body(window, cx);
        }
        // A diff is a document projection too. Restricting this to editable
        // file targets made a retained Search or Files navigator paint behind
        // a selected diff after navigation or restoration.
        if self.panel_document_projection {
            if self.file_is_active() {
                return self.panel_file_body(window, cx);
            }
            return gpui_kit::div()
                .size_full()
                .bg(self.theme.background)
                .child(self.content_body(window, cx))
                .into_any_element();
        }
        match self.view {
            View::Files => self.files_tree_ui(cx),
            View::Search => self.search_ui(window, cx),
            View::SourceControl => self.parity_scm_ui(cx),
            _ => self.content_body(window, cx),
        }
    }

    fn panel_file_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let document = self
            .workspace_body(window, cx)
            .unwrap_or_else(|| self.detail_ui(cx));
        let p = self.theme.clone();
        let collapsed = self.panel_explorer_collapsed;
        // The flex document column yields on narrow panels while retaining a
        // persistent, user-resizable explorer width on larger windows.
        let width = responsive_explorer_width(
            self.panel_explorer_width,
            self.panel_explorer_available_width,
        );
        let tree = self.files_tree_ui(cx);
        let entity = cx.entity();
        let resize_explorer = self.t("Resize file explorer", "调整文件资源管理器宽度");
        let mut body = gpui_kit::div()
            .size_full()
            .relative()
            .flex()
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if let Some((origin, start_width)) = this.panel_explorer_drag
                    && event.pressed_button == Some(MouseButton::Left)
                {
                    this.panel_explorer_width =
                        (start_width + f32::from(event.position.x) - origin).clamp(160., 560.);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.panel_explorer_drag = None;
                    cx.notify();
                }),
            );
        if collapsed {
            body = body.child(document);
        } else {
            let divider_owner = entity.clone();
            body = body
                // Keep the tree at the Files surface's left edge. A preview
                // opens beside it, so the row that received the click never
                // moves under the pointer.
                .child(
                    gpui_kit::div()
                        .w(px(width))
                        .flex_none()
                        .min_w(px(160.))
                        .min_h_0()
                        .relative()
                        .overflow_hidden()
                        .border_r_1()
                        .border_color(p.border)
                        .child(tree),
                )
                .child(
                    gpui_kit::div()
                        .id("panel-files-divider")
                        .absolute()
                        .left(px(width - 4.))
                        .top_0()
                        .bottom_0()
                        .role(Role::Splitter)
                        .aria_label(resize_explorer)
                        .aria_orientation(Orientation::Vertical)
                        .focusable()
                        .tab_stop(true)
                        .w(px(4.))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .hover({
                            let border = p.border;
                            move |style| style.bg(border)
                        })
                        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
                            let origin = f32::from(event.position.x);
                            divider_owner.update(cx, |this, cx| {
                                this.panel_explorer_drag =
                                    Some((origin, width));
                                cx.notify();
                            });
                        })
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                            let next_width = match event.keystroke.key.as_str() {
                                "left" => width - 16.,
                                "right" => width + 16.,
                                "home" => 160.,
                                "end" => 560.,
                                _ => return,
                            };
                            this.panel_explorer_width =
                                next_width.clamp(160., 560.);
                            cx.notify();
                            cx.stop_propagation();
                        })),
                )
                .child(
                    gpui_kit::div()
                        .flex_1()
                        // The normal 540 px panel leaves the document at
                        // least 320 px beside the compact explorer. A sheet
                        // may shrink below that combined width, so keep the
                        // flex item able to yield instead of forcing overflow.
                        .min_w(px(0.))
                        .min_h_0()
                        .overflow_hidden()
                        .child(document),
                );
        }
        body.into_any_element()
    }

    /// The workspace scope compares the working copy to HEAD, including staged and unstaged changes together.
    /// Review callers may pass an exact checkpoint id, or the round/session scope of their list.
    pub fn open_content_diff(&mut self, path: String, scope: &str, cx: &mut Context<Self>) {
        if let Ok(target) = serde_json::from_str::<Target>(scope)
            && target.path() == path
            && !matches!(target, Target::File(_) | Target::External { .. })
        {
            self.open_diff(target, cx);
            return;
        }
        self.leave_detail(cx);
        if matches!(
            scope,
            "working-tree" | "workspace" | "branch" | "head" | "HEAD"
        ) {
            let request = self
                .client
                .call::<Value>("git.status", self.scope.params(json!({})));
            self.request(
                "detail",
                request,
                move |this, status, cx| {
                    let change = status["changes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|entry| entry["path"] == path);
                    let target =
                        if let Some(head) = status["selectedCommit"]["head"]["oid"].as_str() {
                            Target::Compare {
                                path,
                                original_path: change
                                    .and_then(|entry| entry["originalPath"].as_str())
                                    .map(str::to_owned),
                                base: json!({"ref":"HEAD","oid":head}),
                                merge_base: head.to_owned(),
                                committed_only: false,
                            }
                        } else {
                            Target::InitialWorkingTree(path)
                        };
                    this.open_diff(target, cx);
                },
                cx,
            );
        } else if matches!(scope, "round" | "session" | "turn") {
            let whole_session = scope == "session";
            let request = self
                .client
                .call::<Review>("review.list", json!({"sessionId": self.session}));
            self.request(
                "detail",
                request,
                move |this, review, cx| {
                    let mut ready = review
                        .checkpoints
                        .iter()
                        .filter(|entry| review.available && entry.status == "ready");
                    let checkpoint = if whole_session {
                        ready.next_back()
                    } else {
                        ready.next()
                    };
                    if let Some(checkpoint) = checkpoint {
                        this.open_diff(
                            Target::Review {
                                path,
                                from: checkpoint.id.clone(),
                                to: None,
                            },
                            cx,
                        );
                    } else {
                        this.detail = Detail::Notice(
                            this.t("No review checkpoint.", "暂无可审查的记录。").into(),
                        );
                    }
                },
                cx,
            );
        } else if matches!(scope, "staged" | "unstaged" | "working") {
            self.open_diff(Target::Git(path, scope == "staged"), cx);
        } else if let Some((from, to)) =
            checkpoint_pair(scope).filter(|(from, to)| !from.is_empty() && !to.is_empty())
        {
            self.open_diff(
                Target::Review {
                    path,
                    from: from.to_owned(),
                    to: Some(to.to_owned()),
                },
                cx,
            );
        } else {
            let checkpoint = scope.strip_prefix("checkpoint:").unwrap_or(scope);
            self.open_diff(
                Target::Review {
                    path,
                    from: checkpoint.to_owned(),
                    to: None,
                },
                cx,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::responsive_explorer_width;

    #[test]
    fn explorer_keeps_sixty_percent_for_the_document() {
        assert_eq!(responsive_explorer_width(256., 540.), 216.);
        assert_eq!(responsive_explorer_width(560., 540.), 216.);
        assert_eq!(responsive_explorer_width(560., 1440.), 560.);
    }
}

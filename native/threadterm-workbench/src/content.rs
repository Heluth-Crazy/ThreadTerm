//! File and diff projections for the session content pane. // ux-w2
use super::*;
use crate::git::checkpoint_pair;
use gpui_kit::assets::IconName as Glyph;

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
        if self.panel_document_projection && self.file_is_active() {
            return self.panel_file_body(window, cx);
        }
        match self.view {
            View::Files => self.files_tree_ui(cx),
            View::Search => self.search_ui(window, cx),
            _ => self.content_body(window, cx),
        }
    }

    fn panel_file_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let document = self
            .workspace_body(window, cx)
            .unwrap_or_else(|| self.detail_ui(cx));
        let p = self.theme.clone();
        let collapsed = self.panel_explorer_collapsed;
        let width = self.panel_explorer_width.clamp(160., 560.);
        let tree = self.files_tree_ui(cx);
        let entity = cx.entity();
        let toggle = |collapsed: bool| {
            self.icon(
                "panel-files-collapse",
                if collapsed {
                    Glyph::ChevronLeft
                } else {
                    Glyph::ChevronRight
                },
                if collapsed {
                    "Show file explorer"
                } else {
                    "Hide file explorer"
                },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.panel_explorer_collapsed = !this.panel_explorer_collapsed;
                this.panel_explorer_drag = None;
                cx.notify();
            }))
        };
        let mut body = gpui_kit::div()
            .size_full()
            .relative()
            .flex()
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if let Some((origin, start_width)) = this.panel_explorer_drag
                    && event.pressed_button == Some(MouseButton::Left)
                {
                    this.panel_explorer_width =
                        (start_width + origin - f32::from(event.position.x)).clamp(160., 560.);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.panel_explorer_drag = None;
                    cx.notify();
                }),
            )
            .child(
                gpui_kit::div()
                    .flex_1()
                    // The normal 540 px panel leaves the document at least
                    // 256 px beside the 256 px explorer. A sheet may shrink
                    // below that combined width, so keep the flex item able
                    // to yield instead of forcing horizontal overflow.
                    .min_w(px(0.))
                    .min_h_0()
                    .overflow_hidden()
                    .child(document),
            );
        if collapsed {
            body = body.child(
                gpui_kit::div()
                    .absolute()
                    .right(px(6.))
                    .top(px(6.))
                    .child(toggle(true)),
            );
        } else {
            let divider_owner = entity.clone();
            body = body
                .child(
                    gpui_kit::div()
                        .id("panel-files-divider")
                        .role(Role::Splitter)
                        .aria_label("Resize file explorer")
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
                                    Some((origin, this.panel_explorer_width));
                                cx.notify();
                            });
                        })
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            let delta = match event.keystroke.key.as_str() {
                                "left" => 16.,
                                "right" => -16.,
                                "home" => 256. - this.panel_explorer_width,
                                "end" => 560. - this.panel_explorer_width,
                                _ => return,
                            };
                            this.panel_explorer_width =
                                (this.panel_explorer_width + delta).clamp(160., 560.);
                            cx.notify();
                            cx.stop_propagation();
                        })),
                )
                .child(
                    gpui_kit::div()
                        .w(px(width))
                        .min_w(px(160.))
                        .min_h_0()
                        .overflow_hidden()
                        .border_l_1()
                        .border_color(p.border)
                        .flex()
                        .flex_col()
                        .child(
                            gpui_kit::div()
                                .h(px(30.))
                                .px(px(6.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_end()
                                .child(toggle(false)),
                        )
                        .child(
                            gpui_kit::div()
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .child(tree),
                        ),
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

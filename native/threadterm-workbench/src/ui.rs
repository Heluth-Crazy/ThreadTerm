use super::*;
use gpui_kit::{
    assets::IconName as Glyph,
    component::{
        Disableable, Icon, Selectable, Sizable,
        button::{Button, ButtonVariants},
        input::{Editor, Input},
    },
    prelude::FluentBuilder,
};
use similar::ChangeTag;
use threadterm_mac as mac;

pub(super) fn glyph(name: Glyph) -> Icon {
    Icon::new(name).with_size(px(15.))
}
pub(super) fn line() -> Div {
    div().flex().items_center().gap(px(6.))
}
pub(super) fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
pub(super) fn toggle<T: std::hash::Hash + Eq + Clone>(set: &mut HashSet<T>, key: &T) {
    if !set.remove(key) {
        set.insert(key.clone());
    }
}

impl Workbench {
    pub(super) fn title(&self, view: View) -> &'static str {
        match view {
            View::Files => self.t("Files", "文件"),
            View::Search => self.t("Search", "搜索"),
            View::SourceControl => self.t("Source Control", "源代码管理"),
            View::AgentChanges => self.t("Agent changes", "Agent 改动"),
        }
    }
    pub(super) fn icon(
        &self,
        id: impl Into<ElementId>,
        name: Glyph,
        label: &'static str,
    ) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .w(px(26.))
            .h(px(24.))
            .p_0()
            .child(
                Icon::new(name)
                    .with_size(px(15.))
                    .text_color(self.theme.muted),
            )
            .tooltip(label)
            .accessibility_label(label)
    }
    pub(super) fn refresh_button(&self, cx: &mut Context<Self>) -> Button {
        self.icon("refresh", Glyph::RotateCw, self.t("Refresh", "刷新"))
            .disabled(self.busy)
            .on_click(cx.listener(|this, _, _, cx| {
                this.issue = None;
                this.refresh(cx);
            }))
    }
    pub(super) fn text_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
    ) -> Button {
        Button::new(id).ghost().small().label(label)
    }
    pub(super) fn row(&self, id: String) -> Stateful<Div> {
        let hover = self.theme.hover;
        let accent = self.theme.accent;
        line()
            .id(SharedString::from(id.clone()))
            .accessibility_id(id)
            .role(Role::Button)
            .focusable()
            .tab_stop(true)
            .w_full()
            .h(px(26.))
            .flex_shrink_0()
            .px(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.border_1().border_color(accent))
    }
    pub(super) fn note(&self, text: impl Into<SharedString>) -> Div {
        div()
            .mx(px(14.))
            .my(px(10.))
            .text_size(px(12.))
            .text_color(self.theme.muted)
            .child(text.into())
    }
    pub(super) fn detail_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        // Typography is read while rendering rather than stored on the editor
        // state. Editor's display map then remeasures in place, preserving the
        // draft, cursor, and scroll handle when the setting changes.
        let typography = mac::Typography::current(cx);
        let code_font = typography.code_font();
        let code_size = typography.code_size();
        let diff_row_height = code_size * 1.8;
        match &self.detail {
            Detail::Loading => self
                .note(self.t("Loading…", "正在加载…"))
                .into_any_element(),
            Detail::Notice(s) => self.note(s.clone()).into_any_element(),
            Detail::Office(preview) => office::Preview::view(preview, &self.theme, self.lang, cx),
            Detail::Image(image) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Detail::Text(b) => Editor::new(&b.state)
                .appearance(false)
                .bordered(false)
                .readonly(b.readonly)
                .h(relative(1.))
                .font(code_font.clone())
                .text_size(code_size)
                .into_any_element(),
            Detail::Page(page, state) => {
                let prev = page.start.saturating_sub(PAGE_SIZE);
                let next = page.end;
                let last = page.size.saturating_sub(PAGE_SIZE);
                let controls = line()
                    .child(
                        self.icon(
                            "first",
                            Glyph::ArrowLeftToLine,
                            self.t("Start of file", "文件开头"),
                        )
                        .disabled(page.start == 0)
                        .on_click(cx.listener(|this, _, _, cx| this.read_page(0, cx))),
                    )
                    .child(
                        self.icon("prev", Glyph::ArrowLeft, self.t("Previous", "上一页"))
                            .disabled(page.start == 0)
                            .on_click(cx.listener(move |this, _, _, cx| this.read_page(prev, cx))),
                    )
                    .child(
                        self.icon("next", Glyph::ArrowRight, self.t("Next", "下一页"))
                            .disabled(page.end >= page.size)
                            .on_click(cx.listener(move |this, _, _, cx| this.read_page(next, cx))),
                    )
                    .child(
                        self.icon(
                            "last",
                            Glyph::ArrowRightToLine,
                            self.t("End of file", "文件末尾"),
                        )
                        .disabled(page.end >= page.size)
                        .on_click(cx.listener(move |this, _, _, cx| this.read_page(last, cx))),
                    )
                    .child(
                        div().w(px(56.)).child(
                            Input::new(&self.page_percent)
                                .accessibility_id("page-percent")
                                .small()
                                .aria_label(self.t("Jump to percentage", "跳转到百分比")),
                        ),
                    )
                    .child("%");
                column()
                    .size_full()
                    .child(controls)
                    .child(self.note(format!(
                        "{} · {}–{} / {} B",
                        self.t("Read-only", "只读"),
                        page.start,
                        page.end,
                        page.size
                    )))
                    .when(page.starts_mid_line || page.ends_mid_line, |d| {
                        d.child(
                            self.note(
                                self.t("Line clipped at window boundary", "行在窗口边界处截断"),
                            ),
                        )
                    })
                    .child(
                        div().flex_1().min_h_0().child(
                            Editor::new(state)
                                .readonly(true)
                                .appearance(false)
                                .h(relative(1.))
                                .font(code_font.clone())
                                .text_size(code_size),
                        ),
                    )
                    .into_any_element()
            }
            Detail::Diff(rows) => {
                if rows.is_empty() {
                    return self
                        .note(self.t("No differences.", "没有差异。"))
                        .into_any_element();
                }
                let entity = cx.entity();
                let widest = rows
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, row)| row.text.len())
                    .map(|(index, _)| index);
                uniform_list("diff-lines", rows.len(), move |range, _, cx| {
                    let this = entity.read(cx);
                    let Detail::Diff(rows) = &this.detail else {
                        return vec![];
                    };
                    range
                        .filter_map(|i| rows.get(i))
                        .map(|r| {
                            if r.old.is_none() && r.new.is_none() {
                                return line()
                                    .min_w_full()
                                    .h(diff_row_height)
                                    .px(px(8.))
                                    .font(code_font.clone())
                                    .text_size(code_size)
                                    .line_height(relative(1.6))
                                    .text_color(this.theme.muted)
                                    .bg(this.theme.hover)
                                    .child(r.text.clone());
                            }
                            let (mark, color) = match r.tag {
                                ChangeTag::Delete => ("−", this.theme.danger),
                                ChangeTag::Insert => ("+", this.theme.success),
                                ChangeTag::Equal => (" ", this.theme.muted),
                            };
                            let number = |n: Option<usize>| {
                                div()
                                    .w(px(33.))
                                    .flex_shrink_0()
                                    .text_right()
                                    .text_color(this.theme.faint)
                                    .child(n.map(|n| n.to_string()).unwrap_or_default())
                            };
                            line()
                                .min_w_full()
                                .h(diff_row_height)
                                .font(code_font.clone())
                                .text_size(code_size)
                                .line_height(relative(1.6))
                                .whitespace_nowrap()
                                .when(r.tag != ChangeTag::Equal, |d| d.bg(color.opacity(0.12)))
                                .child(number(r.old))
                                .child(number(r.new))
                                .child(div().text_color(color).child(mark))
                                .child(r.text.clone())
                        })
                        .collect()
                })
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .with_width_from_item(widest)
                .size_full()
                .into_any_element()
            }
        }
    }
}
impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.scm.actions.clear_stash)
            && let Some(input) = &self.scm.actions.stash_message
        {
            input.update(cx, |field, cx| field.set_value("", window, cx));
        }
        if self.clear_message {
            self.clear_message = false;
            self.message.update(cx, |s, cx| s.set_value("", window, cx));
        }
        if self.sidebar_list {
            // ux-w1: a retained list with its document shown by the host
            return self.sidebar_body(window, cx).into_any_element();
        }
        self.prepare_editor(window, cx);
        let mut strip = line().h(px(42.)).flex_shrink_0().gap(px(2.));
        for (i, (view, name)) in [
            (View::Files, Glyph::Files),
            (View::Search, Glyph::Search),
            (View::SourceControl, Glyph::GitBranch),
            (View::AgentChanges, Glyph::FileDiff),
        ]
        .into_iter()
        .enumerate()
        {
            strip = strip.child(
                self.icon(("view", i), name, self.title(view))
                    .selected(self.visible && self.view == view)
                    .w(px(28.))
                    .h(px(28.))
                    .rounded(px(7.))
                    .when(self.visible && self.view == view, |b| {
                        b.bg(self.theme.selected).text_color(self.theme.accent)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.visible && this.view == view && this.target.is_none() {
                            this.visible = false;
                            cx.emit(WorkbenchEvent::Closed);
                            cx.notify()
                        } else {
                            this.select_view(view, cx);
                            if view == View::Search {
                                this.query.update(cx, |input, cx| input.focus(window, cx))
                            }
                        }
                    })),
            )
        }
        let mut base = column()
            .size_full()
            .font_family(self.theme.ui_font.clone())
            .text_size(px(13.))
            .text_color(self.theme.text)
            .bg(self.theme.background)
            .when(self.strip, |this| this.child(strip));
        let inline_detail = self.target.is_some() && !self.file_is_active();
        if self.visible {
            let mut header = line()
                .h(px(43.))
                .pt(px(10.))
                .flex_shrink_0()
                .pl(px(14.))
                .pr(px(6.))
                .gap(px(2.))
                .border_b_1()
                .border_color(self.theme.border);
            if inline_detail {
                header = header.child(
                    self.icon("back", Glyph::ArrowLeft, self.t("Back", "返回"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.leave_detail(cx);
                            this.refresh(cx)
                        })),
                )
            }
            let title = if inline_detail {
                self.target.as_ref().unwrap().path()
            } else {
                self.title(self.view)
            };
            header = header.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            );
            if !inline_detail && self.view == View::Files {
                header = self.files_header(header, cx);
            } else {
                if !inline_detail {
                    header = match self.view {
                        View::SourceControl => self.scm_header(header, cx),
                        View::AgentChanges => self.review_header(header, cx),
                        _ => header,
                    };
                }
                if inline_detail || !matches!(self.view, View::SourceControl | View::Search) {
                    header = header.child(self.refresh_button(cx));
                }
            }
            header = header.child(
                self.icon("close", Glyph::X, self.t("Close side bar", "关闭侧栏"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hide(cx);
                        cx.emit(WorkbenchEvent::Closed);
                    })),
            );
            let body = if inline_detail {
                self.detail_ui(cx)
            } else {
                match self.view {
                    View::Files => self.files_tree_ui(cx),
                    View::Search => self.search_ui(window, cx),
                    View::SourceControl => self.parity_scm_ui(cx),
                    View::AgentChanges => self.parity_review_ui(cx),
                }
            };
            let mut card = column()
                .flex_1()
                .overflow_hidden()
                .border_l_1()
                .border_color(self.theme.border)
                .bg(self.theme.panel)
                .child(header);
            if self.confirm_reload {
                card = card
                    .child(self.note(self.t(
                        "Discard unsaved edits and reload from disk?",
                        "放弃未保存的更改并从磁盘重新加载？",
                    )))
                    .child(
                        line()
                            .child(
                                self.text_button("keep-edits", self.t("Cancel", "取消"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_reload = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                self.text_button(
                                    "reload-file",
                                    self.t("Discard and reload", "放弃并重新加载"),
                                )
                                .danger()
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if let Some(Target::File(path)) = this.target.clone() {
                                            this.detail = Detail::Loading;
                                            this.confirm_reload = false;
                                            this.issue = None;
                                            this.read_file(path, cx);
                                        }
                                    },
                                )),
                            ),
                    );
            }
            if let Some(issue) = &self.issue {
                card = card.child(
                    line()
                        .child(
                            self.note(issue.clone())
                                .text_color(self.theme.danger)
                                .flex_1(),
                        )
                        .when_some(self.issue_detail.as_ref(), |row, _| {
                            row.child(
                                self.text_button("git-error-details", self.t("Details", "详情"))
                                    .accessibility_id("git-error-details")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.show_issue_detail = !this.show_issue_detail;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            }
            if self.show_issue_detail
                && let Some(detail) = self.issue_detail.as_ref()
            {
                card = card.child(
                    self.note(detail.clone())
                        .id("git-error-detail")
                        .accessibility_id("git-error-detail")
                        .font_family(self.theme.mono_font.clone())
                        .text_size(px(11.))
                        .max_h(px(160.))
                        .overflow_y_scroll(),
                );
            }
            base = base.child(card.child(column().flex_1().overflow_hidden().child(body)))
        }
        let base = if self.strip
            && let Some(doc) = self.workspace_body(window, cx)
        {
            div()
                .flex()
                .size_full()
                .child(div().flex_1().min_w_0().child(doc))
                .child(div().w(px(304.)).flex_none().child(base))
        } else {
            base
        };
        base.on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            let k = &event.keystroke;
            if k.modifiers.control && k.key == "s" && matches!(this.detail, Detail::Text(_)) {
                this.save(cx);
                cx.stop_propagation()
            }
        }))
        .into_any_element() // ux-w1
    }
}

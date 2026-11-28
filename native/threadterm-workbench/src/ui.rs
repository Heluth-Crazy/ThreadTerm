use super::*;
use gpui_kit::{
    assets::IconName as Glyph,
    component::{
        Disableable, Icon, Selectable, Sizable,
        button::{Button, ButtonVariants},
        input::{Editor, Input, Textarea},
    },
    prelude::FluentBuilder,
};
use similar::ChangeTag;

fn glyph(name: Glyph) -> Icon {
    Icon::new(name).with_size(px(15.))
}
fn line() -> Div {
    div().flex().items_center().gap(px(6.))
}
fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
fn toggle<T: std::hash::Hash + Eq + Clone>(set: &mut HashSet<T>, key: &T) {
    if !set.remove(key) {
        set.insert(key.clone());
    }
}

impl Workbench {
    fn title(&self, view: View) -> &'static str {
        match view {
            View::Files => self.t("Files", "文件"),
            View::Search => self.t("Search", "搜索"),
            View::SourceControl => self.t("Source Control", "源代码管理"),
            View::AgentChanges => self.t("Agent changes", "Agent 改动"),
        }
    }
    fn icon(&self, id: impl Into<ElementId>, name: Glyph, label: &'static str) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .w(px(26.))
            .h(px(26.))
            .p_0()
            .child(Icon::new(name).with_size(px(16.)))
            .tooltip(label)
            .accessibility_label(label)
    }
    fn text_button(&self, id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
        Button::new(id).ghost().small().label(label)
    }
    fn row(&self, id: String) -> Stateful<Div> {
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
    fn note(&self, text: impl Into<SharedString>) -> Div {
        div()
            .mx(px(14.))
            .my(px(10.))
            .text_size(px(12.))
            .text_color(self.theme.muted)
            .child(text.into())
    }
    fn files_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.tree.rows();
        if rows.is_empty() {
            return self
                .note(if self.tree.children.contains_key("") {
                    self.t("This folder is empty.", "此文件夹为空。")
                } else {
                    self.t("Loading…", "正在加载…")
                })
                .into_any_element();
        }
        let entity = cx.entity();
        uniform_list("explorer-tree", rows.len(), move |range, _, cx| {
            let this = entity.read(cx);
            range
                .map(|n| {
                    let (depth, e) = &rows[n];
                    let dir = e.directory();
                    let path = e.path.clone();
                    let icon = if !dir {
                        Glyph::File
                    } else if this.tree.expanded.contains(&path) {
                        Glyph::FolderOpen
                    } else {
                        Glyph::Folder
                    };
                    let chevron = if this.tree.expanded.contains(&path) {
                        Glyph::ChevronDown
                    } else {
                        Glyph::ChevronRight
                    };
                    let owner = entity.clone();
                    this.row(format!("entry/{path}"))
                        .aria_label(path.clone())
                        .when(this.tree.selected.as_deref() == Some(&path), |r| {
                            r.bg(this.theme.selected)
                        })
                        .pl(px(8. + *depth as f32 * 14.))
                        .child(div().w(px(12.)).when(dir, |d| d.child(glyph(chevron))))
                        .child(glyph(icon))
                        .child(e.name.clone())
                        .when(
                            this.drafts
                                .contains_key(&(this.scope.clone(), path.clone())),
                            |r| r.child("●"),
                        )
                        .on_click(move |_, _, cx| {
                            owner.update(cx, |this, cx| {
                                if dir {
                                    this.toggle_dir(path.clone(), cx)
                                } else {
                                    this.open_file(path.clone(), None, cx)
                                }
                            })
                        })
                })
                .collect()
        })
        .size_full()
        .into_any_element()
    }
    fn search_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut field = line().child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&self.query).small()),
        );
        for (i, (label, tip)) in [
            ("Aa", self.t("Match case", "区分大小写")),
            ("ab", self.t("Match whole word", "全字匹配")),
            (".*", self.t("Use regular expression", "使用正则表达式")),
        ]
        .into_iter()
        .enumerate()
        {
            field = field.child(
                self.text_button(("option", i), label)
                    .tooltip(tip)
                    .selected(self.options[i])
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.options[i] = !this.options[i];
                        this.queue_search(cx)
                    })),
            )
        }
        let mut controls = column().p(px(8.)).gap(px(4.)).child(field).child(
            line().child(
                self.text_button(
                    "filters",
                    self.t("Files to include / exclude", "包含 / 排除的文件"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filters = !this.filters;
                    cx.notify()
                })),
            ),
        );
        if self.filters {
            controls = controls
                .child(Input::new(&self.include).small())
                .child(Input::new(&self.exclude).small())
        }
        let mut body = column().id("search-results").flex_1().overflow_y_scroll();
        if let Some(result) = &self.search {
            let total = result.count();
            let files = result.files.len();
            let mut summary = if total == 0 {
                self.t("No results.", "没有结果。").into()
            } else if self.lang == Language::Chinese {
                format!("{files} 个文件中 {total} 个结果")
            } else {
                format!(
                    "{total} {} in {files} {}",
                    if total == 1 { "result" } else { "results" },
                    if files == 1 { "file" } else { "files" }
                )
            };
            if result.truncated {
                summary += self.t(
                    " · Results truncated; refine the search.",
                    " · 结果已截断，请缩小搜索范围。",
                )
            }
            body = body.child(self.note(summary));
            for file in &result.files {
                let path = file.path.clone();
                let closed = self.closed_files.contains(&path);
                body = body.child(
                    self.row(format!("result/{path}"))
                        .child(glyph(if closed {
                            Glyph::ChevronRight
                        } else {
                            Glyph::ChevronDown
                        }))
                        .child(glyph(Glyph::File))
                        .child(path.clone())
                        .child(file.matches.len().to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            toggle(&mut this.closed_files, &path);
                            cx.notify()
                        })),
                );
                if closed {
                    continue;
                }
                for (i, hit) in file.matches.iter().enumerate() {
                    let path = file.path.clone();
                    let pos = (hit.line, hit.column);
                    let (before, hit, after) = hit.fragments();
                    let preview = format!("{before}{hit}{after}");
                    let text = StyledText::new(preview).with_highlights([(
                        before.len()..before.len() + hit.len(),
                        HighlightStyle {
                            background_color: Some(self.theme.warning.opacity(0.25)),
                            ..Default::default()
                        },
                    )]);
                    body = body.child(
                        self.row(format!("hit/{path}/{i}"))
                            .pl(px(32.))
                            .child(div().text_color(self.theme.faint).child(pos.0.to_string()))
                            .child(div().whitespace_nowrap().overflow_hidden().child(text))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_file(path.clone(), Some(pos), cx)
                            })),
                    )
                }
            }
        } else if self.query.read(cx).value().trim().is_empty() {
            body = body.child(self.note(self.t(
                "Search is gitignore-aware and skips binary files and files over 1 MB.",
                "搜索会遵循 .gitignore，并跳过二进制文件和超过 1 MB 的文件。",
            )))
        } else if self.issue.is_none() {
            body = body.child(self.note(self.t("Searching…", "正在搜索…")))
        }
        column()
            .size_full()
            .child(controls)
            .child(body)
            .into_any_element()
    }
    fn scm_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = column()
            .id("source-control")
            .size_full()
            .overflow_y_scroll()
            .px(px(6.));
        if let Some(confirm) = &self.confirm {
            return body
                .child(self.note(self.t("Discard changes?", "丢弃更改？")))
                .child(self.note(confirm.path.clone()))
                .child(self.note(if confirm.untracked {
                    self.t(
                        "Untracked files go to the Recycle Bin.",
                        "未跟踪文件将移到回收站。",
                    )
                } else {
                    self.t(
                        "Tracked files return to their staged version.",
                        "已跟踪文件将恢复为暂存区版本。",
                    )
                }))
                .child(
                    line()
                        .child(
                            self.text_button("cancel", self.t("Cancel", "取消"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm = None;
                                    cx.notify()
                                })),
                        )
                        .child(
                            self.text_button(
                                "discard-confirm",
                                self.t("Discard changes", "丢弃更改"),
                            )
                            .danger()
                            .on_click(cx.listener(|this, _, _, cx| this.discard(cx))),
                        ),
                )
                .into_any_element();
        }
        let Some(status) = &self.status else {
            return body
                .child(self.note(if self.issue.is_none() {
                    self.t("Loading…", "正在加载…")
                } else {
                    ""
                }))
                .into_any_element();
        };
        let branch = status.branch.as_deref().unwrap_or("HEAD").to_owned();
        body = body.child(
            line().py(px(5.)).child(
                self.text_button("branch", branch)
                    .icon(glyph(Glyph::GitBranch))
                    .tooltip(self.t("Switch branch", "切换分支"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.branches.take().is_none() {
                            this.load_branches(cx)
                        }
                        cx.notify()
                    })),
            ),
        );
        if let Some(list) = &self.branches {
            for b in &list.branches {
                let name = b.name.clone();
                body = body.child(
                    self.text_button(SharedString::from(format!("branch/{name}")), name.clone())
                        .icon(glyph(if b.current {
                            Glyph::Check
                        } else if b.remote {
                            Glyph::Globe
                        } else {
                            Glyph::GitBranch
                        }))
                        .disabled(self.busy || b.current || b.worktree_path.is_some())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mutation("git.checkout", json!({"branch":name}), cx)
                        })),
                )
            }
            return body.into_any_element();
        }
        let staged = status
            .changes
            .iter()
            .any(|c| c.groups().contains(&Group::Staged));
        body = body
            .child(
                Textarea::new(&self.message)
                    .h(px(56.))
                    .accessibility_id("commit-message")
                    .aria_label(self.t("Commit message", "提交说明"))
                    .small()
                    .disabled(self.busy),
            )
            .child(
                line().mt(px(6.)).mb(px(6.)).w_full().child(
                    self.text_button("commit", self.t("Commit all staged", "提交全部暂存"))
                        .primary()
                        .when(staged && !self.busy, |button| {
                            button.bg(self.theme.accent).text_color(rgb(0xffffff))
                        })
                        .w_full()
                        .h(px(32.))
                        .disabled(self.busy || !staged)
                        .on_click(cx.listener(|this, _, _, cx| this.commit(cx))),
                ),
            );
        for group in GROUPS {
            let changes: Vec<_> = status
                .changes
                .iter()
                .filter(|c| c.groups().contains(&group))
                .collect();
            if changes.is_empty() {
                continue;
            }
            let label = match group {
                Group::Conflicts => self.t("Merge conflicts", "合并冲突"),
                Group::Staged => self.t("Staged changes", "已暂存的更改"),
                Group::Changes => self.t("Changes", "更改"),
                Group::Untracked => self.t("Untracked", "未跟踪"),
            };
            let closed = self.closed_groups.contains(&group);
            body = body.child(
                self.row(format!("group/{group:?}"))
                    .mt(px(6.))
                    .child(glyph(if closed {
                        Glyph::ChevronRight
                    } else {
                        Glyph::ChevronDown
                    }))
                    .child(label)
                    .child(changes.len().to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        toggle(&mut this.closed_groups, &group);
                        cx.notify()
                    })),
            );
            if closed {
                continue;
            }
            for change in changes {
                let path = change.path.clone();
                let staged = group == Group::Staged;
                let color = match change.letter(group) {
                    "!" | "D" => self.theme.danger,
                    "A" | "U" => self.theme.success,
                    _ => self.theme.warning,
                };
                let open = path.clone();
                let discard = path.clone();
                let name = self
                    .row(format!("diff/{group:?}/{path}"))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_color(color)
                    .child(glyph(Glyph::File))
                    .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_diff(Target::Git(open.clone(), staged), cx)
                    }));
                let mut actions = line().invisible().group_hover("scm-row", |s| s.visible());
                actions = actions.child(
                    self.icon(
                        SharedString::from(format!("stage/{group:?}/{path}")),
                        if staged { Glyph::Minus } else { Glyph::Plus },
                        if staged {
                            self.t("Unstage", "取消暂存")
                        } else {
                            self.t("Stage", "暂存")
                        },
                    )
                    .disabled(self.busy)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.stage(path.clone(), group, cx)),
                    ),
                );
                if !staged && group != Group::Conflicts {
                    actions = actions.child(
                        self.icon(
                            SharedString::from(format!("discard/{discard}")),
                            Glyph::Undo2,
                            self.t("Discard changes", "丢弃更改"),
                        )
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.begin_discard(discard.clone(), cx)
                        })),
                    )
                }
                let row = line()
                    .group("scm-row")
                    .pl(px(16.))
                    .child(name)
                    .child(actions)
                    .child(div().w(px(14.)).flex_none().text_color(color).child(change.letter(group).to_owned()));
                body = body.child(row)
            }
        }
        if status.changes.is_empty() {
            body = body.child(self.note(self.t("No changes.", "没有更改。")))
        }
        body.into_any_element()
    }
    pub(super) fn commit(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || self.confirm.is_some()
            || !self.status.as_ref().is_some_and(|s| {
                s.changes
                    .iter()
                    .any(|c| c.groups().contains(&Group::Staged))
            })
        {
            return;
        }
        let msg = self.message.read(cx).value().trim().to_owned();
        if msg.is_empty() {
            self.issue = Some(self.t("Enter a commit message.", "请输入提交说明。").into());
            cx.notify();
            return;
        }
        self.mutation("git.commit", json!({"message":msg}), cx)
    }
    pub(super) fn reset_message(&mut self, cx: &mut Context<Self>) {
        self.clear_message = true;
        cx.notify()
    }
    fn review_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = column()
            .id("agent-changes")
            .size_full()
            .overflow_y_scroll()
            .p(px(6.));
        if self.session.is_none() {
            return body
                .child(self.note(self.t("No sessions in this workspace", "此工作区没有会话")))
                .into_any_element();
        }
        if let Some(review) = &self.review {
            if !review.available || review.checkpoints.is_empty() {
                body = body.child(
                    self.note(
                        review
                            .reason
                            .clone()
                            .unwrap_or_else(|| self.t("No checkpoint yet", "暂无检查点").into()),
                    ),
                )
            }
            for (index, c) in review
                .checkpoints
                .iter()
                .filter(|c| c.status == "ready")
                .enumerate()
            {
                let id = c.id.clone();
                let label = if index == 0 {
                    self.t("Since latest checkpoint", "最新检查点以来")
                        .to_owned()
                } else {
                    c.label.clone().unwrap_or_else(|| c.kind.clone())
                };
                body = body.child(
                    self.text_button(SharedString::from(format!("checkpoint/{id}")), label)
                        .selected(self.checkpoint.as_ref() == Some(&id))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.review_checkpoint(id.clone(), cx)
                        })),
                )
            }
        }
        if let (Some(list), Some(id)) = (&self.review_files, &self.checkpoint) {
            if list.files.is_empty() {
                body = body.child(self.note(self.t("No file changes.", "没有文件更改。")))
            }
            for f in &list.files {
                let target = Target::Review {
                    path: f.path.clone(),
                    from: id.clone(),
                    to: self
                        .review
                        .as_ref()
                        .and_then(|r| r.end_of(id))
                        .map(str::to_owned),
                };
                let counts = if f.binary == Some(true) {
                    self.t("Binary", "二进制").into()
                } else {
                    format!("+{}  −{}", f.added.unwrap_or(0), f.removed.unwrap_or(0))
                };
                body = body.child(
                    self.row(format!("review/{}", f.path))
                        .child(glyph(Glyph::File))
                        .child(div().flex_1().child(f.path.clone()))
                        .child(counts)
                        .child(f.status.clone())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.open_diff(target.clone(), cx)),
                        ),
                )
            }
        }
        body.into_any_element()
    }
    fn detail_ui(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.detail {
            Detail::Loading => self
                .note(self.t("Loading…", "正在加载…"))
                .into_any_element(),
            Detail::Notice(s) => self.note(s.clone()).into_any_element(),
            Detail::Image(image) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Detail::Text(b) => Editor::new(&b.state)
                .appearance(false)
                .bordered(false)
                .readonly(b.readonly)
                .h(relative(1.))
                .font_family(self.theme.mono_font.clone())
                .into_any_element(),
            Detail::Page(page, state) => {
                let prev = page.start.saturating_sub(PAGE_SIZE);
                let next = page.end;
                let last = page.size.saturating_sub(PAGE_SIZE);
                let controls = line()
                    .child(
                        self.icon(
                            "first",
                            Glyph::ChevronsLeft,
                            self.t("Start of file", "文件开头"),
                        )
                        .disabled(page.start == 0)
                        .on_click(cx.listener(|this, _, _, cx| this.read_page(0, cx))),
                    )
                    .child(
                        self.icon("prev", Glyph::ChevronLeft, self.t("Previous", "上一页"))
                            .disabled(page.start == 0)
                            .on_click(cx.listener(move |this, _, _, cx| this.read_page(prev, cx))),
                    )
                    .child(
                        self.icon("next", Glyph::ChevronRight, self.t("Next", "下一页"))
                            .disabled(page.end >= page.size)
                            .on_click(cx.listener(move |this, _, _, cx| this.read_page(next, cx))),
                    )
                    .child(
                        self.icon(
                            "last",
                            Glyph::ChevronsRight,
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
                                .h(relative(1.)),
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
                                    .h(px(22.))
                                    .px(px(8.))
                                    .font_family(this.theme.mono_font.clone())
                                    .text_size(px(12.))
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
                                .h(px(22.))
                                .font_family(this.theme.mono_font.clone())
                                .text_size(px(12.))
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
        if self.clear_message {
            self.clear_message = false;
            self.message.update(cx, |s, cx| s.set_value("", window, cx));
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
        if self.visible {
            let mut header = line()
                .h(px(44.))
                .flex_shrink_0()
                .pl(px(14.))
                .pr(px(6.))
                .border_b_1()
                .border_color(self.theme.border);
            if self.target.is_some() {
                header = header.child(
                    self.icon("back", Glyph::ArrowLeft, self.t("Back", "返回"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.leave_detail(cx);
                            this.refresh(cx)
                        })),
                )
            }
            let title = self
                .target
                .as_ref()
                .map(|t| t.path())
                .unwrap_or_else(|| self.title(self.view));
            header = header.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            );
            if let Detail::Text(b) = &self.detail {
                header = header.child(
                    self.text_button("save", self.t("Save", "保存"))
                        .disabled(b.readonly || self.busy || !self.dirty(cx))
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                );
            }
            header = header
                .child(
                    self.icon("refresh", Glyph::RotateCw, self.t("Refresh", "刷新"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.dirty(cx) {
                                this.confirm_reload = true;
                                cx.notify();
                                return;
                            }
                            this.issue = None;
                            this.refresh(cx)
                        })),
                )
                .child(
                    self.icon("close", Glyph::X, self.t("Close side bar", "关闭侧栏"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.visible = false;
                            cx.emit(WorkbenchEvent::Closed);
                            cx.notify()
                        })),
                );
            let body = if self.target.is_some() {
                self.detail_ui(cx)
            } else {
                match self.view {
                    View::Files => self.files_ui(cx),
                    View::Search => self.search_ui(cx),
                    View::SourceControl => self.scm_ui(cx),
                    View::AgentChanges => self.review_ui(cx),
                }
            };
            let mut card = column()
                .flex_1()
                .overflow_hidden()
                .rounded(px(8.))
                .border_1()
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
                card = card.child(self.note(issue.clone()).text_color(self.theme.danger))
            }
            base = base.child(card.child(column().flex_1().overflow_hidden().child(body)))
        }
        base.on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            let k = &event.keystroke;
            if k.modifiers.control && k.key == "s" && matches!(this.detail, Detail::Text(_)) {
                this.save(cx);
                cx.stop_propagation()
            }
        }))
    }
}

use super::*;

fn footer_button(id: String, label: &str, p: Palette, focus: FocusHandle) -> Stateful<Div> {
    div()
        .id(SharedString::from(id.clone()))
        .accessibility_id(id)
        .role(Role::Button)
        .aria_label(label.to_owned())
        .track_focus(&focus)
        .h(px(24.))
        .px(px(6.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .gap(px(5.))
        .cursor_pointer()
        .hover(move |s| s.bg(p.fill_hover))
        .active(move |s| s.bg(p.fill_selected))
        .focus_visible(move |s| s.border_2().border_color(p.primary))
}

/// The checkpoint may know one metric without the other.
fn line_counts(added: Option<u64>, removed: Option<u64>, p: Palette) -> Div {
    let mut row = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(5.))
        .font_family(MONO_FONT)
        .text_size(px(12.));
    let (add_color, remove_color) = if p.dark {
        (rgb(0x00d492).into(), rgb(0xffa1ad).into())
    } else {
        (rgb(0x007a55).into(), rgb(0xb21133).into())
    };
    for (value, sign, color) in [(added, "+", add_color), (removed, "−", remove_color)] {
        if let Some(n) = value {
            row = row.child(
                div()
                    .text_color(if n == 0 { p.muted } else { color })
                    .child(format!("{sign}{n}")),
            );
        }
    }
    row
}

impl ChatView {
    // ux2-c: immutable per-turn checkpoint card. The request is started only
    // for a visible completed turn by `turn_changes_state`.
    pub(super) fn turn_changes_card(
        &mut self,
        turn: &Turn,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let range = turn.review.as_ref()?.clone();
        if range.file_count == 0 || turn.live() {
            return None;
        }
        let p = self.p;
        let zh = self.zh;
        let state = self.turn_changes_state(turn, cx)?;
        let key = format!("turn-changes-{}", turn.key);
        let expanded = self.open_folds.contains(&key);
        let summary_label = if zh {
            format!("本轮改了 {} 个文件", range.file_count)
        } else {
            format!("{} files changed this turn", range.file_count)
        };
        let control = |id: String, label: String| {
            footer_button(id.clone(), &label, p, self.control_focus(&id, cx))
        };
        let toggle_key = key.clone();
        let mut card = div()
            .id(SharedString::from(format!(
                "turn-changes-card-{}",
                turn.key
            )))
            .accessibility_id(format!("turn-changes-card-{}", turn.key))
            .role(Role::Group)
            .aria_label(summary_label.clone())
            .mt(px(12.))
            .w_full()
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .bg(p.soft)
            .px(px(8.))
            .py(px(4.))
            .flex()
            .flex_col()
            .gap(px(4.));

        let totals = match &state {
            TurnChangesState::Ready(changes) if changes.files.len() as u64 == range.file_count => {
                (changes.added, changes.removed)
            }
            _ => (None, None),
        };
        let disclosure = match (zh, expanded) {
            (true, true) => "收起本轮文件",
            (true, false) => "展开本轮文件",
            (false, true) => "Collapse changed files",
            (false, false) => "Expand changed files",
        };
        let mut spoken = format!("{disclosure} · {summary_label}");
        if let Some(a) = totals.0 {
            spoken.push_str(&format!(" +{a}"));
        }
        if let Some(d) = totals.1 {
            spoken.push_str(&format!(" −{d}"));
        }
        let summary = control(key.clone(), spoken)
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .gap(px(9.))
            .aria_expanded(expanded)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(13.))
                    .child(summary_label),
            )
            .child(line_counts(totals.0, totals.1, p))
            .child(div().flex_1())
            .child(icon(
                if expanded {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                15.,
                p.muted,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open_folds.remove(&toggle_key) {
                    this.open_folds.insert(toggle_key.clone());
                }
                this.list.remeasure_items(index..index + 1);
                cx.notify();
            }));
        let open_label = if zh { "打开差异" } else { "Open diff" }.to_owned();
        let open_range = range.clone();
        let header = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(5.))
            .child(summary)
            .child(
                control(format!("{key}-open"), open_label.clone())
                    .text_color(p.primary)
                    .gap(px(5.))
                    .text_size(px(12.))
                    // ux2-icons: D replaces this with the shared FileDiff glyph.
                    .child(icon("file-diff", 14., p.primary))
                    .child(open_label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(open) = &this.on_review_turn {
                            open(open_range.clone(), None, window, cx);
                        }
                    })),
            );
        card = card.child(header);
        if !expanded {
            return Some(card.into_any_element());
        }
        match state {
            TurnChangesState::Loading => {
                card = card.child(
                    div()
                        .h(px(28.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(if zh {
                            "正在载入本轮文件…"
                        } else {
                            "Loading changed files…"
                        }),
                );
            }
            TurnChangesState::Failed(error) => {
                let retry_key = turn.key.clone();
                let retry = if zh { "重试" } else { "Retry" }.to_owned();
                card = card.child(
                    div()
                        .id(SharedString::from(format!("{key}-unavailable")))
                        .min_h(px(32.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(if zh {
                            "无法载入本轮差异"
                        } else {
                            "Could not load this turn's diff"
                        })
                        .child(div().flex_1())
                        .child(
                            control(format!("{key}-retry"), retry.clone())
                                .text_color(p.primary)
                                .child(retry)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.retry_turn_changes(&retry_key, cx)
                                })),
                        )
                        .tooltip(move |window, cx| crate::tooltip(error.clone(), window, cx)),
                );
            }
            TurnChangesState::Ready(changes) if changes.files.is_empty() => {
                card = card.child(
                    div()
                        .h(px(28.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(if zh {
                            "暂无检查点文件详情"
                        } else {
                            "No checkpoint file details"
                        }),
                );
            }
            TurnChangesState::Ready(changes) => {
                let mut folders: Vec<(String, Vec<turns::ChangedFile>)> = Vec::new();
                for file in changes.files {
                    let folder = file
                        .path
                        .rsplit_once('/')
                        .map(|(folder, _)| folder)
                        .unwrap_or("")
                        .to_owned();
                    if let Some((_, files)) = folders.iter_mut().find(|(known, _)| known == &folder)
                    {
                        files.push(file);
                    } else {
                        folders.push((folder, vec![file]));
                    }
                }
                for (folder, files) in folders {
                    let folder_added = files
                        .iter()
                        .try_fold(0_u64, |total, file| file.added.map(|count| total + count));
                    let folder_removed = files
                        .iter()
                        .try_fold(0_u64, |total, file| file.removed.map(|count| total + count));
                    let folder_key = format!("{key}-folder-{folder}");
                    let folder_open = self.open_folds.contains(&folder_key);
                    let label = if folder.is_empty() {
                        if zh {
                            "根目录".to_owned()
                        } else {
                            "Root".to_owned()
                        }
                    } else {
                        folder
                    };
                    let toggle = folder_key.clone();
                    let folder_action = match (zh, folder_open) {
                        (true, true) => "收起",
                        (true, false) => "展开",
                        (false, true) => "Collapse",
                        (false, false) => "Expand",
                    };
                    let mut folder_row = control(folder_key, format!("{folder_action} {label}"))
                        .w_full()
                        .h(px(32.))
                        .gap(px(9.))
                        .aria_expanded(folder_open)
                        // ux2-icons: replace with Pierre's folder glyph.
                        .child(icon(
                            if folder_open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            14.,
                            p.muted,
                        ))
                        .child(icon("folder", 14., p.faint))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .truncate()
                                .child(label),
                        )
                        .child(
                            div()
                                .font_family(MONO_FONT)
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(format!("{}", files.len())),
                        );
                    folder_row = folder_row.child(line_counts(folder_added, folder_removed, p));
                    card = card.child(folder_row.on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open_folds.remove(&toggle) {
                            this.open_folds.insert(toggle.clone());
                        }
                        this.list.remeasure_items(index..index + 1);
                        cx.notify();
                    })));
                    if !folder_open {
                        continue;
                    }
                    for file in files {
                        let file_label = file.path.clone();
                        let file_range = range.clone();
                        let mut row = control(
                            format!("{key}-{}", file.path),
                            if zh {
                                format!("查看 {} 的本轮差异", file.path)
                            } else {
                                format!("Open turn diff for {}", file.path)
                            },
                        )
                        .w_full()
                        .h(px(32.))
                        .pl(px(24.))
                        .gap(px(9.))
                        // ux2-icons: replace with a Pierre file icon once available.
                        .child(icon("file", 14., p.faint))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .truncate()
                                .child(file_label),
                        );
                        row = row.child(line_counts(file.added, file.removed, p));
                        card = card.child(row.on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(open) = &this.on_review_turn {
                                open(file_range.clone(), Some(file.path.clone()), window, cx);
                            }
                        })));
                    }
                }
            }
        }
        Some(card.into_any_element())
    }

    pub(super) fn turn_footer(
        &self,
        turn: &Turn,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = self.p;
        let control = |id: String, label: &str| {
            let focus = self.control_focus(&id, cx);
            footer_button(id, label, p, focus)
        };
        let zh = self.zh;
        let details = turn
            .model
            .iter()
            .chain(&turn.usage)
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ");
        if turn.live()
            || (turn.elapsed_ms.is_none() && turn.answer.is_empty() && details.is_empty())
        {
            return None;
        }
        let key = format!("attribution-{}", turn.key);
        let expanded = self.open_folds.contains(&key);
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
        if let Some(elapsed) = turn.elapsed_ms {
            row = row.child(turns::duration(elapsed, zh));
        }
        if !details.is_empty() {
            let label = if zh { "用量详情" } else { "Usage details" };
            row = row.child(
                control(key.clone(), label)
                    .aria_expanded(expanded)
                    .child(label)
                    .child(icon(
                        if expanded {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.,
                        p.muted,
                    ))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.open_folds.remove(&key) {
                            s.open_folds.insert(key.clone());
                        }
                        s.list.remeasure_items(index..index + 1);
                        cx.notify();
                    })),
            );
        }
        row = row.child(div().flex_1());
        if let Some(item) = turn.fork_item_id.clone() {
            let label = if zh {
                "从这里分叉"
            } else {
                "Fork from here"
            };
            row = row.child(
                control(format!("fork-{}", turn.key), label)
                    .child(icon("git-branch", 13., p.muted))
                    .tooltip(move |w, cx| crate::tooltip(label, w, cx))
                    .on_click(cx.listener(move |s, _, w, cx| s.fork(Some(item.clone()), w, cx))),
            );
        }
        // Keep copy on the trailing edge whether or not this turn can fork.
        if !turn.answer.is_empty() {
            let answer = turn.answer.clone();
            let label = if zh { "复制" } else { "Copy" };
            row = row.child(
                control(format!("copy-{}", turn.key), label)
                    .child(icon("copy", 13., p.muted))
                    .child(label)
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(answer.clone()))
                    }),
            );
        }
        Some(
            div()
                .id(SharedString::from(format!("turn-footer-{}", turn.key)))
                .accessibility_id(format!("turn-footer-{}", turn.key))
                .role(Role::Group)
                .aria_label(if zh { "回合脚注" } else { "Turn footer" })
                .mt(px(8.))
                .flex()
                .flex_col()
                .text_size(px(11.5))
                .text_color(p.muted)
                .child(row)
                .when(expanded, |el| el.child(div().py(px(4.)).child(details)))
                .into_any_element(),
        )
    }
}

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
        .gap(px(4.))
        .cursor_pointer()
        .hover(move |s| s.bg(p.fill_hover))
        .active(move |s| s.bg(p.fill_selected))
        .focus_visible(move |s| s.border_2().border_color(p.primary))
}

impl ChatView {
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
        let range = turn.review.as_ref().filter(|r| r.file_count > 0);
        let details = turn
            .model
            .iter()
            .chain(&turn.usage)
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ");
        if turn.live()
            || (turn.elapsed_ms.is_none()
                && turn.answer.is_empty()
                && range.is_none()
                && details.is_empty())
        {
            return None;
        }
        let key = format!("attribution-{}", turn.key);
        let expanded = self.open_folds.contains(&key);
        let mut row = div().flex().flex_wrap().items_center().gap(px(4.));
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
        if let Some(range) = range.cloned() {
            let count = range.file_count;
            let label = if zh {
                format!("本轮改了 {count} 个文件")
            } else {
                format!("{count} files changed this turn")
            };
            row = row.child(
                control(format!("review-turn-{}", turn.key), &label)
                    .text_color(p.primary)
                    .child(label)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if let Some(open) = &s.on_review_turn {
                            open(range.clone(), w, cx);
                        }
                    })),
            );
        }
        row = row.child(div().flex_1());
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
        Some(
            div()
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

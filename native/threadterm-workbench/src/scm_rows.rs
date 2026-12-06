use super::*;
use crate::ui::{glyph, line, toggle};
use gpui_kit::{
    assets::IconName as Glyph,
    component::{Disableable, Icon, Sizable},
    prelude::FluentBuilder,
};

impl Workbench {
    fn selection(&self, group: Group) -> &HashSet<String> {
        match group {
            Group::Staged => &self.scm.selected_staged,
            Group::Untracked => &self.scm.selected_untracked,
            _ => &self.scm.selected_changes,
        }
    }

    fn select_paths(
        &mut self,
        group: Group,
        paths: &[String],
        checked: bool,
        cx: &mut Context<Self>,
    ) {
        let selected = match group {
            Group::Staged => &mut self.scm.selected_staged,
            Group::Untracked => &mut self.scm.selected_untracked,
            Group::Changes => &mut self.scm.selected_changes,
            Group::Conflicts => return,
        };
        for path in paths {
            if checked {
                selected.insert(path.clone());
            } else {
                selected.remove(path);
            }
        }
        cx.notify();
    }

    fn selection_box(
        &self,
        group: Group,
        paths: Vec<String>,
        label: String,
        id: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let keyboard_paths = paths.clone();
        let selected = paths
            .iter()
            .filter(|p| self.selection(group).contains(*p))
            .count();
        let checked = selected == paths.len();
        let mixed = selected > 0 && !checked;
        let mark = if mixed { Glyph::Minus } else { Glyph::Check };
        div()
            .id(SharedString::from(id.clone()))
            .accessibility_id(id)
            .role(Role::CheckBox)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .aria_toggled(if checked {
                Toggled::True
            } else if mixed {
                Toggled::Mixed
            } else {
                Toggled::False
            })
            .size(px(14.))
            .flex_none()
            .cursor_pointer()
            .border_1()
            .border_color(if selected > 0 {
                self.theme.accent
            } else {
                self.theme.faint
            })
            .rounded(px(3.))
            .when(selected > 0, |b| {
                b.bg(self.theme.accent)
                    .text_color(rgb(0xffffff))
                    .child(Icon::new(mark).with_size(px(12.)))
            })
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "space" | "enter") {
                    this.select_paths(group, &keyboard_paths, !checked, cx);
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_paths(group, &paths, !checked, cx);
                cx.stop_propagation();
            }))
    }

    pub(super) fn change_groups(&self, status: &Status, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = Vec::new();
        for group in GROUPS {
            let members: Vec<_> = status
                .changes
                .iter()
                .enumerate()
                .filter_map(|(i, change)| change.groups().contains(&group).then_some(i))
                .collect();
            if members.is_empty() {
                continue;
            }
            rows.push((group, None));
            if !self.closed_groups.contains(&group) {
                rows.extend(members.into_iter().map(|i| (group, Some(i))));
            }
        }
        let state = self
            .scm
            .change_list
            .get_or_init(|| ListState::new(rows.len(), ListAlignment::Top, px(200.)));
        if state.item_count() != rows.len() {
            state.reset(rows.len());
        }
        let owner = cx.entity();
        let list = list(state.clone(), move |i, _, cx| {
            owner.update(cx, |this, cx| {
                let Some((group, index)) = rows.get(i).copied() else {
                    return div().into_any_element();
                };
                let Some(status) = this.status.as_ref() else {
                    return div().into_any_element();
                };
                if let Some(index) = index {
                    status
                        .changes
                        .get(index)
                        .map(|change| this.change_row(group, change, cx))
                        .unwrap_or_else(|| div().into_any_element())
                } else {
                    div()
                        .w_full()
                        .when(i != 0, |v| v.pt(px(4.)))
                        .child(this.group_header(group, status, cx))
                        .into_any_element()
                }
            })
        })
        .size_full();
        div()
            .id("change-list")
            .role(Role::List)
            .aria_label(self.t("Changed files", "更改的文件"))
            .flex_1()
            .min_h_0()
            .mt(px(8.))
            .pt(px(4.))
            .px(px(8.))
            .border_t_1()
            .border_color(self.theme.border)
            .child(list)
            .into_any_element()
    }

    fn group_header(&self, group: Group, status: &Status, cx: &mut Context<Self>) -> AnyElement {
        let changes = status
            .changes
            .iter()
            .filter(|c| c.groups().contains(&group));
        let label = match group {
            Group::Staged => self.t("Staged changes", "已暂存的更改"),
            Group::Changes => self.t("Changes", "更改"),
            Group::Untracked => self.t("Untracked", "未跟踪"),
            Group::Conflicts => self.t("Merge conflicts", "合并冲突"),
        };
        let paths: Vec<String> = changes.map(|c| c.path.clone()).collect();
        let selected: Vec<String> = paths
            .iter()
            .filter(|p| self.selection(group).contains(*p))
            .cloned()
            .collect();
        let closed = self.closed_groups.contains(&group);
        let mut head = line()
            .w_full()
            .h(px(28.))
            .flex_none()
            .px(px(2.))
            .gap(px(6.));
        if group != Group::Conflicts {
            let title = format!("{} {label}", self.t("Select all", "全选"));
            head = head.child(self.selection_box(
                group,
                paths.clone(),
                title,
                format!("select-all/{group:?}"),
                cx,
            ));
        }
        head = head.child(
            self.row(format!("group/{group:?}"))
                .flex_1()
                .min_w_0()
                .px_0()
                .aria_label(format!("{label} ({})", paths.len()))
                .aria_expanded(!closed)
                .text_size(px(11.))
                .text_color(self.theme.muted)
                .child(div().truncate().child(label))
                .child(
                    div()
                        .text_color(self.theme.faint)
                        .child(paths.len().to_string()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    toggle(&mut this.closed_groups, &group);
                    cx.notify();
                })),
        );
        if group == Group::Changes {
            head = head.child(
                self.text_button("review-changes", self.t("Review", "评审"))
                    .icon(glyph(Glyph::FileDiff))
                    .h(px(28.))
                    .on_click(
                        cx.listener(|this, _, _, cx| this.select_view(View::AgentChanges, cx)),
                    ),
            );
        }
        if !selected.is_empty() {
            let staged = group == Group::Staged;
            head = head.child(
                self.icon(
                    SharedString::from(format!("index-selection/{group:?}")),
                    if staged { Glyph::Minus } else { Glyph::Plus },
                    if staged {
                        self.t("Unstage selected", "取消暂存所选文件")
                    } else {
                        self.t("Stage selected", "暂存所选文件")
                    },
                )
                .w(px(22.))
                .h(px(22.))
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mutation(
                        if staged { "git.unstage" } else { "git.stage" },
                        json!({"paths":selected}),
                        cx,
                    )
                })),
            );
        }
        head.into_any_element()
    }

    fn change_row(&self, group: Group, change: &Change, cx: &mut Context<Self>) -> AnyElement {
        let path = &change.path;
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        let staged = group == Group::Staged;
        let selected = group != Group::Conflicts && self.selection(group).contains(path);
        let label = format!(
            "{} · {} {path}",
            change.letter(group),
            self.t("Changed file", "更改的文件")
        );
        let mut row = line()
            .id(SharedString::from(format!("change/{group:?}/{path}")))
            .role(Role::ListItem)
            .aria_label(label.clone())
            .aria_selected(selected)
            .relative()
            .w_full()
            .group("change-row")
            .pl(px(6.))
            .pr(px(4.))
            .h(px(26.))
            .flex_none()
            .gap(px(4.))
            .rounded(px(5.))
            .hover({
                let hover = self.theme.hover;
                move |s| s.bg(hover)
            });
        if group != Group::Conflicts {
            let check = format!("{} {path}", self.t("Select", "选择"));
            row = row.child(self.selection_box(
                group,
                vec![path.clone()],
                check,
                format!("select/{group:?}/{path}"),
                cx,
            ));
        }
        let open = path.clone();
        let toggle_path = path.clone();
        let button = self
            .row(format!("diff/{group:?}/{path}"))
            .aria_label(label)
            .flex_1()
            .min_w_0()
            .px_0()
            .gap(px(4.))
            .child(glyph(Glyph::File))
            .child(div().min_w_0().truncate().child(name.to_owned()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(self.theme.muted)
                    .text_size(px(11.))
                    .child(parent.to_owned()),
            )
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let key = &e.keystroke;
                match key.key.as_str() {
                    "space" if key.modifiers.control && group != Group::Conflicts => {
                        let next = !this.selection(group).contains(&toggle_path);
                        this.select_paths(group, std::slice::from_ref(&toggle_path), next, cx);
                    }
                    "space" if !key.modifiers.shift => this.stage(toggle_path.clone(), group, cx),
                    "enter" if key.modifiers.shift => this.open_file(toggle_path.clone(), None, cx),
                    "enter" => this.open_diff(Target::Git(toggle_path.clone(), staged), cx),
                    "delete" if matches!(group, Group::Changes | Group::Untracked) => {
                        this.begin_discard(toggle_path.clone(), cx)
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_diff(Target::Git(open.clone(), staged), cx)
            }));
        let stage = path.clone();
        let discard = path.clone();
        let actions = line()
            .absolute()
            .right(px(17.))
            // Opaque, the row's hover colour over its panel, so a long file name never shows through the actions.
            .bg(self.theme.panel.alpha(1.).blend(self.theme.hover))
            .gap(px(1.))
            .flex_none()
            .invisible()
            .group_hover("change-row", |s| s.visible())
            .child(
                self.icon(
                    SharedString::from(format!("stage/{group:?}/{path}")),
                    if staged { Glyph::Minus } else { Glyph::Plus },
                    if staged {
                        self.t("Unstage", "取消暂存")
                    } else {
                        self.t("Stage", "暂存")
                    },
                )
                .w(px(22.))
                .h(px(22.))
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| this.stage(stage.clone(), group, cx))),
            )
            .when(!staged && group != Group::Conflicts, |b| {
                b.child(
                    self.icon(
                        SharedString::from(format!("discard/{path}")),
                        Glyph::Undo2,
                        self.t("Discard changes", "丢弃更改"),
                    )
                    .w(px(22.))
                    .h(px(22.))
                    .disabled(self.busy)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.begin_discard(discard.clone(), cx)),
                    ),
                )
            });
        let tone = match change.letter(group) {
            "A" | "U" => self.theme.success,
            "D" | "!" => self.theme.danger,
            _ => self.theme.warning,
        };
        row.child(button)
            .child(actions)
            .child(
                div()
                    .w(px(14.))
                    .text_center()
                    .text_color(tone)
                    .child(change.letter(group).to_owned()),
            )
            .into_any_element()
    }
}

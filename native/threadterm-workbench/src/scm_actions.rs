use super::*;
use crate::ui::{column, line};
use gpui_kit::component::{
    Disableable, Sizable,
    button::ButtonVariants,
    input::Input,
    menu::{DropdownMenu, PopupMenuItem},
};
use serde::Deserialize;

#[derive(Default)]
pub(crate) struct ScmActions {
    pub stash_dialog: bool,
    pub clear_stash: bool,
    pub amend_subject: Option<String>,
    pub stash_include_untracked: bool,
    pub stash_message: Option<Entity<InputState>>,
    pub recent_actions: bool,
    pub undo_entries: Option<UndoEntries>,
}

#[derive(Deserialize)]
pub(crate) struct UndoEntries {
    pub entries: Vec<UndoEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UndoEntry {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub available: bool,
    pub path_count: usize,
}

impl Workbench {
    pub(super) fn scm_actions_header(&self, header: Div, cx: &mut Context<Self>) -> Div {
        let owner = cx.weak_entity();
        let recent = self.t("Recent actions", "最近操作");
        header
            .child(
                self.icon(
                    "scm-history",
                    gpui_kit::assets::IconName::Clock,
                    self.t("Commit history", "提交历史"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.show_scm_history(cx))),
            )
            .child(self.refresh_button(cx))
            .child(
                self.icon(
                    "scm-stash",
                    gpui_kit::assets::IconName::Archive,
                    self.t("Stash changes…", "暂存更改…"),
                )
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, _, cx| this.open_stash_dialog(cx))),
            )
            .child(
                self.icon(
                    "scm-more",
                    gpui_kit::assets::IconName::Ellipsis,
                    self.t("More actions", "更多操作"),
                )
                .disabled(self.busy)
                .dropdown_menu(move |menu, _, _| {
                    let owner = owner.clone();
                    menu.item(PopupMenuItem::new(recent).on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |this, cx| this.open_recent_actions(cx));
                    }))
                }),
            )
    }
    pub(crate) fn init_scm_actions(&mut self, stash_message: Entity<InputState>) {
        self.scm.actions.stash_message = Some(stash_message);
        self.scm.actions.stash_include_untracked = true;
    }

    pub(super) fn open_stash_dialog(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.scm.actions.stash_dialog = true;
            cx.notify();
        }
    }

    pub(super) fn cancel_stash_dialog(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.scm.actions.stash_dialog = false;
            cx.notify();
        }
    }

    pub(super) fn open_recent_actions(&mut self, cx: &mut Context<Self>) {
        self.scm.actions.recent_actions = true;
        self.scm.actions.undo_entries = None;
        self.request(
            "undo-list",
            self.client
                .call("git.undo.list", self.scope.params(json!({}))),
            |this, entries, _| this.scm.actions.undo_entries = Some(entries),
            cx,
        );
    }

    pub(super) fn undo_scm_action(&mut self, id: String, cx: &mut Context<Self>) {
        self.mutation("git.undo", json!({"id": id}), cx);
        self.scm.actions.recent_actions = false;
    }

    pub(super) fn load_stash_list(&mut self, cx: &mut Context<Self>) {
        self.request(
            "scm-stashes",
            self.client
                .call("git.stash.list", self.scope.params(json!({}))),
            |this, stashes, _| this.scm.stashes = Some(stashes),
            cx,
        );
    }

    pub(super) fn commit_menu(
        &self,
        enabled: bool,
        publish: bool,
        status_fresh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner = cx.weak_entity();
        let all = self.t("Commit all staged", "提交全部暂存");
        let push = if publish {
            self.t("Commit & publish", "提交并发布")
        } else {
            self.t("Commit & push", "提交并推送")
        };
        let amend = self.t("Amend last commit…", "修改上次提交…");
        self.icon(
            "commit-actions",
            gpui_kit::assets::IconName::ChevronDown,
            self.t("Commit actions", "提交操作"),
        )
        .primary()
        // The split button's menu half: 22 px wide, as tall as 提交 beside it (standard §1/§3).
        .w(px(22.))
        .h(px(28.))
        .bg(self.theme.accent)
        .text_color(rgb(0xffffff))
        .disabled(self.busy)
        .dropdown_menu(move |menu, _, _| {
            let commit_owner = owner.clone();
            let push_owner = owner.clone();
            let amend_owner = owner.clone();
            menu.item(
                PopupMenuItem::new(all)
                    .disabled(!enabled)
                    .on_click(move |_, _, cx| {
                        let _ = commit_owner.update(cx, |this, cx| {
                            this.scm.selected_staged.clear();
                            this.commit(cx);
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(push)
                    .disabled(!enabled)
                    .on_click(move |_, _, cx| {
                        let _ = push_owner.update(cx, |this, cx| this.commit_then_push(cx));
                    }),
            )
            .item(
                PopupMenuItem::new(amend)
                    .disabled(!status_fresh)
                    .on_click(move |_, _, cx| {
                        let _ = amend_owner.update(cx, |this, cx| this.prepare_amend(cx));
                    }),
            )
        })
        .into_any_element()
    }

    fn prepare_amend(&mut self, cx: &mut Context<Self>) {
        if self.message.read(cx).value().trim().is_empty() {
            self.issue = Some(
                self.t("Write a commit message first.", "请先填写提交说明。")
                    .into(),
            );
            cx.notify();
            return;
        }
        self.request(
            "amend-preview",
            self.client
                .call("git.log", self.scope.params(json!({"limit":1}))),
            |this, log: crate::scm_ui::GitLog, _| {
                this.scm.actions.amend_subject = log.commits.into_iter().next().map(|c| c.subject)
            },
            cx,
        );
    }
    pub(super) fn render_scm_actions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(subject) = &self.scm.actions.amend_subject {
            return Some(
                column()
                    .p(px(12.))
                    .gap(px(8.))
                    .child(self.t("Amend last commit?", "修改上次提交？"))
                    .child(subject.clone())
                    .child(
                        line()
                            .child(
                                self.text_button("cancel-amend", self.t("Cancel", "取消"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.scm.actions.amend_subject = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                self.text_button("confirm-amend", self.t("Amend", "修改提交"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.scm.actions.amend_subject = None;
                                        this.commit_amend(cx);
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if self.scm.actions.stash_dialog {
            let message = self.scm.actions.stash_message.as_ref()?;
            let checked = self.scm.actions.stash_include_untracked;
            return Some(
                column()
                    .id("stash-dialog")
                    .m(px(10.))
                    .p(px(10.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(self.theme.border)
                    .bg(self.theme.panel)
                    .child(self.note(self.t("Stash changes", "暂存更改")))
                    .child(self.note(self.t(
                        "Save your current changes without committing them.",
                        "保存当前更改但不提交。",
                    )))
                    .child(
                        Input::new(message)
                            .h(px(28.))
                            .aria_label(self.t("Stash message", "暂存说明")),
                    )
                    .child(
                        self.text_button(
                            "stash-untracked",
                            if checked {
                                self.t("✓ Include untracked files", "✓ 包括未跟踪文件")
                            } else {
                                self.t("Include untracked files", "包括未跟踪文件")
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.scm.actions.stash_include_untracked =
                                !this.scm.actions.stash_include_untracked;
                            cx.notify();
                        })),
                    )
                    .child(
                        line()
                            .child(
                                self.text_button("stash-cancel", self.t("Cancel", "取消"))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.cancel_stash_dialog(cx)),
                                    ),
                            )
                            .child(
                                self.text_button(
                                    "stash-confirm",
                                    self.t("Stash changes", "暂存更改"),
                                )
                                .primary()
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| this.save_stash(cx))),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if self.scm.actions.recent_actions {
            let mut list = column()
                .id("recent-actions")
                .m(px(10.))
                .p(px(10.))
                .gap(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(self.theme.border)
                .bg(self.theme.panel)
                .child(
                    line()
                        .child(div().flex_1().child(self.t("Recent actions", "最近操作")))
                        .child(
                            self.icon(
                                "close-recent",
                                gpui_kit::assets::IconName::X,
                                self.t("Close", "关闭"),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.scm.actions.recent_actions = false;
                                cx.notify();
                            })),
                        ),
                );
            if let Some(entries) = &self.scm.actions.undo_entries {
                if entries.entries.is_empty() {
                    list =
                        list.child(self.note(self.t("No undoable actions.", "没有可撤销的操作。")));
                }
                for entry in &entries.entries {
                    let id = entry.id.clone();
                    list = list.child(
                        line()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(format!("{} · {}", entry.kind, entry.label)),
                            )
                            .child(entry.path_count.to_string())
                            .child(
                                self.text_button(
                                    SharedString::from(format!("undo/{id}")),
                                    self.t("Undo", "撤销"),
                                )
                                .disabled(self.busy || !entry.available)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| this.undo_scm_action(id.clone(), cx),
                                )),
                            ),
                    );
                }
            } else {
                list =
                    list.child(self.note(self.t("Loading recent actions…", "正在读取最近操作…")));
            }
            return Some(list.into_any_element());
        }
        None
    }
}

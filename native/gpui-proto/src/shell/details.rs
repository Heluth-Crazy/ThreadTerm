//! The header's ⓘ and ⋯ (`SessionWorkspace.tsx`): the session details panel on the right (session information with
//! 配置, 关注, 整理: pin, bookmark, archive, intent; 全屏), the ⋯ menu (配置, 切换会话), and the configuration dialog
//! (`SessionConfigDialog.tsx`: provider, mode, folder, executable, arguments, title; save, rerun in a new session, or
//! stop then rerun). Pinned documents are scoped to their session and worktree.

use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use threadterm_client::protocol::Session;
use threadterm_workbench::View as WbView;

use super::Shell;
use super::menus::display_path;
use crate::icon;
use crate::store::operation_id;

pub struct ConfigForm {
    session_id: String,
    loaded: bool,
    revision: i64,
    provider: String,
    mode: String,
    project_id: Option<String>,
    cwd: Entity<InputState>,
    executable: Entity<InputState>,
    args: Entity<TextareaState>,
    title: Entity<InputState>,
    busy: bool,
    /// Stop then rerun was pressed once; the second press confirms.
    confirm_stop: bool,
    issue: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionDocument {
    path: String,
    title: Option<String>,
    #[serde(default)]
    missing: bool,
}

#[derive(Default)]
pub struct DetailState {
    documents: HashMap<String, Vec<SessionDocument>>,
    loading_documents: HashSet<String>,
    document_issues: HashMap<String, String>,
    intent_menu_open: bool,
    intent_focus: Option<FocusHandle>,
    intent_index: usize,
}

fn active(session: &Session) -> bool {
    !session.read_only
        && matches!(
            session.status.as_str(),
            "starting" | "running" | "idle" | "waiting"
        )
}

impl Shell {
    fn active_session(&self) -> Option<Session> {
        self.active
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|s| &s.id == id))
            .cloned()
    }

    /// ⓘ: the details panel takes the right side (the workbench closes), or closes.
    pub(super) fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.details_open = !self.details_open;
        self.detail_state.intent_menu_open = false;
        if self.details_open {
            self.detail_state
                .intent_focus
                .get_or_insert_with(|| cx.focus_handle());
        }
        if self.details_open {
            self.browser_open = false;
        }
        if self.details_open
            && let Some(workbench) = self.wb()
        {
            workbench.update(cx, |workbench, cx| workbench.hide(cx));
        }
        if self.details_open
            && let Some(session) = self.active_session()
        {
            self.load_documents(&session.id, cx);
        }
        cx.notify();
    }

    pub(super) fn load_documents(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if !self
            .detail_state
            .loading_documents
            .insert(session_id.to_owned())
        {
            return;
        }
        self.detail_state.document_issues.remove(session_id);
        let id = session_id.to_owned();
        let request = self
            .store
            .read(cx)
            .request("session.documents.list", json!({"sessionId": id}));
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|e| e.to_string()).and_then(|v| {
                serde_json::from_value::<Vec<SessionDocument>>(v).map_err(|e| e.to_string())
            });
            let _ = this.update(cx, |this, cx| {
                this.detail_state.loading_documents.remove(&id);
                match result {
                    Ok(documents) => {
                        this.detail_state.documents.insert(id.clone(), documents);
                    }
                    Err(error) => {
                        this.detail_state.document_issues.insert(id, error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn unpin_document(&mut self, session_id: String, path: String, cx: &mut Context<Self>) {
        let request = self.store.read(cx).request(
            "session.documents.unpin",
            json!({"sessionId": session_id, "path": path, "operationId": operation_id()}),
        );
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.detail_state
                        .document_issues
                        .insert(session_id, error.message);
                } else {
                    this.detail_state.documents.remove(&session_id);
                    this.load_documents(&session_id, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_document(&mut self, session_id: String, root: String, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(if self.zh {
                "添加计划或文档".into()
            } else {
                "Add plan or document".into()
            }),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let relative = path
                .strip_prefix(&root)
                .ok()
                .map(|path| path.to_string_lossy().replace('\\', "/"));
            let _ = this.update(cx, |this, cx| {
                let Some(path) = relative else {
                    this.detail_state.document_issues.insert(
                        session_id,
                        if this.zh {
                            "文件必须位于会话工作目录中。"
                        } else {
                            "The file must be inside the session worktree."
                        }
                        .into(),
                    );
                    cx.notify();
                    return;
                };
                let request = this.store.read(cx).request(
                    "session.documents.pin",
                    json!({"sessionId": session_id, "path": path, "operationId": operation_id()}),
                );
                cx.spawn(async move |this, cx| {
                    let result = request.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Err(error) = result {
                            this.detail_state
                                .document_issues
                                .insert(session_id, error.message);
                        } else {
                            this.detail_state.documents.remove(&session_id);
                            this.load_documents(&session_id, cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
            });
        })
        .detach();
    }

    fn organize_active(&mut self, patch: Value, cx: &mut Context<Self>) {
        let Some(session) = self.active_session() else {
            return;
        };
        let mut params = json!({"sessionId": session.id, "expectedRevision": session.organization_revision, "operationId": operation_id()});
        if let (Some(params), Some(patch)) = (params.as_object_mut(), patch.as_object()) {
            params.extend(patch.clone());
        }
        let request = self.store.read(cx).request("session.organize", params);
        let store = self.store.clone();
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            store.update(cx, |store, cx| store.reload_soon(cx));
            if let Err(error) = outcome {
                let text = if error.message.is_empty() {
                    (if zh {
                        "会话更新失败。"
                    } else {
                        "Session update failed."
                    })
                    .to_owned()
                } else {
                    error.message
                };
                let _ = this.update(cx, |this, cx| this.show_issue(text, cx));
            }
        })
        .detach();
    }

    pub(super) fn render_details(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.details_open {
            return None;
        }
        let session = self.active_session()?;
        let p = self.p;
        let zh = self.zh;
        let t = move |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let root = session
            .worktree_path
            .clone()
            .or_else(|| {
                self.projects
                    .iter()
                    .find(|p| Some(&p.id) == session.project_id.as_ref())
                    .map(|p| p.path.clone())
            })
            .unwrap_or_default();
        let heading = |label: &'static str| {
            div()
                .h(px(15.))
                .flex_none()
                .text_size(px(11.))
                .line_height(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.faint)
                .child(label)
        };
        let block = || {
            div()
                .flex_none()
                .px(px(4.))
                .py(px(10.))
                .border_b_1()
                .border_color(p.border)
                .flex()
                .flex_col()
        };
        let button = |id: &'static str, glyph: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .accessibility_id(id)
                .role(Role::Button)
                .aria_label(label)
                .h(px(26.))
                .flex_none()
                .px(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(if on { p.primary } else { p.border })
                .bg(if on {
                    p.primary.opacity(0.10)
                } else {
                    p.control
                })
                .text_color(if on { p.primary } else { p.text })
                .flex()
                .justify_center()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.5))
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
                .when(!glyph.is_empty(), |b| {
                    b.child(icon(glyph, 13., if on { p.primary } else { p.text }))
                })
                .child(label)
        };
        let (state, ink) = match crate::sidebar::attention(&session) {
            "needs" => (t("Needs you", "等待你处理"), p.warning),
            "running" => (t("Working", "工作中"), p.running),
            "failed" => (t("Failed", "失败"), p.danger),
            _ if crate::sidebar::ended(&session) => (t("Ended", "已结束"), p.muted),
            _ => (t("Idle", "空闲"), p.muted),
        };
        let information = block()
            .child(heading(t("Session information", "会话信息")))
            .child(
                div().mt(px(9.)).h(px(20.)).flex().child(
                    div()
                        .px(px(7.))
                        .rounded(px(10.))
                        .bg(ink.opacity(0.11))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.5))
                        .text_color(ink)
                        .child(div().size(px(6.)).rounded_full().bg(ink))
                        .child(state),
                ),
            )
            .child(
                div()
                    .mt(px(4.))
                    .line_height(px(16.))
                    .text_size(px(12.5))
                    .text_color(p.muted)
                    .child(session.title.clone()),
            )
            .child(
                div()
                    .mt(px(4.))
                    .line_height(px(15.))
                    .font_family(crate::MONO_FONT)
                    .text_size(px(11.5))
                    .text_color(p.muted)
                    .child(display_path(&root)),
            )
            .child(
                button("details-config", "", t("Configure", "配置"), false)
                    .mt(px(8.))
                    .on_click(cx.listener(|s, _, w, cx| s.open_config(w, cx))),
            );
        let documents = self
            .detail_state
            .documents
            .get(&session.id)
            .cloned()
            .unwrap_or_default();
        let loading = self.detail_state.loading_documents.contains(&session.id);
        let plans = block()
            .child(
                div()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(heading(t("Plans & docs", "计划与文档")))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(p.faint)
                            .child(documents.len().to_string()),
                    )
                    .child(
                        button(
                            "details-add-document",
                            "",
                            t("Add file…", "添加文件…"),
                            false,
                        )
                        .h(px(22.))
                        .text_size(px(11.5))
                        .on_click({
                            let id = session.id.clone();
                            cx.listener(move |s, _, _, cx| {
                                s.pick_document(id.clone(), root.clone(), cx)
                            })
                        }),
                    ),
            )
            .when(documents.is_empty(), |el| {
                el.child(
                    div()
                        .mt(px(8.))
                        .line_height(px(19.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(if loading {
                            t("Loading documents…", "正在读取文档…")
                        } else {
                            t(
                                "Add plans or notes to keep them one click away.",
                                "添加计划或笔记，随时一键打开。",
                            )
                        }),
                )
            })
            .children(documents.into_iter().map(|doc| {
                let id = session.id.clone();
                let remove = doc.path.clone();
                div()
                    .id(format!("details-document-{}", doc.path))
                    .mt(px(4.))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(!doc.missing, |row| {
                        row.cursor_pointer()
                            .hover(move |r| r.bg(p.fill_hover))
                            .on_click({
                                let open = doc.path.clone();
                                cx.listener(move |s, _, w, cx| {
                                    s.toggle_panel(WbView::Files, w, cx);
                                    if let Some(panel) = s.wb() {
                                        panel.update(cx, |v, cx| {
                                            v.open_file(open.clone(), None, cx)
                                        });
                                    }
                                })
                            })
                    })
                    .child(icon("file", 13., p.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(if doc.missing { p.muted } else { p.text })
                            .child(doc.title.unwrap_or(doc.path)),
                    )
                    .child(
                        div()
                            .id(format!("details-unpin-{remove}"))
                            .role(Role::Button)
                            .aria_label(t("Unpin", "取消固定"))
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |s, _, _, cx| {
                                cx.stop_propagation();
                                s.unpin_document(id.clone(), remove.clone(), cx);
                            }))
                            .child(icon("x", 12., p.muted)),
                    )
            }))
            .when_some(
                self.detail_state.document_issues.get(&session.id).cloned(),
                |el, issue| el.child(div().text_size(px(11.5)).text_color(p.danger).child(issue)),
            );
        let following = block().child(heading(t("Following", "重点关注"))).child(
            button(
                "details-follow",
                "star",
                if session.followed {
                    t("Following · Unfollow", "已关注 · 点击取消")
                } else {
                    t("Follow session", "关注此会话")
                },
                session.followed,
            )
            .mt(px(16.))
            .on_click({
                let id = session.id.clone();
                let followed = session.followed;
                cx.listener(move |s, _, _, cx| {
                    let store = s.store.clone();
                    let req = store.read(cx).request(
                        "session.update",
                        json!({"sessionId":id,"followed":!followed,"operationId":operation_id()}),
                    );
                    cx.spawn(async move |this, cx| {
                        let result = req.await;
                        store.update(cx, |store, cx| store.reload_soon(cx));
                        if let Err(e) = result {
                            let _ = this.update(cx, |s, cx| s.show_issue(e.message, cx));
                        }
                    })
                    .detach();
                })
            }),
        );
        let live = active(&session);
        let toggle = |id: &'static str, glyph: &'static str, label: &'static str, on: bool| {
            gpui_kit::base::Button::new(id)
                .accessibility_id(id)
                .accessibility_label(label)
                .selected(on)
                .flex_1()
                .min_w_0()
                .h(px(52.))
                .px(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(if on { p.primary } else { p.border })
                .bg(if on {
                    p.primary.opacity(0.10)
                } else {
                    p.control
                })
                .text_color(if on { p.primary } else { p.text })
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap(px(4.))
                .text_size(px(11.))
                .cursor_pointer()
                .child(icon(glyph, 14., if on { p.primary } else { p.text }))
                .child(label)
        };
        let choices = [
            ("none", t("No tags", "无标签")),
            ("review", t("Review", "评审")),
            ("fix", t("Fix", "修复")),
            ("research", t("Research", "调研")),
            ("test", t("Test", "测试")),
            ("docs", t("Documentation", "文档")),
        ];
        let selected = session.intent.as_deref().unwrap_or("none");
        let index = choices
            .iter()
            .position(|(v, _)| *v == selected)
            .unwrap_or(0);
        let open = self.detail_state.intent_menu_open;
        let organize = block()
            .child(heading(t("Organize", "整理")))
            .child(
                div()
                    .mt(px(18.))
                    .flex()
                    .gap(px(6.))
                    .child(
                        toggle("details-pin", "pin", t("Pin", "固定"), session.pinned)
                            .disabled(session.archived)
                            .when(session.archived, |b| b.opacity(0.5).cursor_default())
                            .when(!session.archived, |b| {
                                b.on_click(cx.listener(move |s, _, _, cx| {
                                    s.organize_active(json!({"pinned":!session.pinned}), cx)
                                }))
                            }),
                    )
                    .child(
                        toggle(
                            "details-bookmark",
                            "bookmark",
                            t("Bookmark", "书签"),
                            session.bookmarked,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.organize_active(json!({"bookmarked":!session.bookmarked}), cx)
                        })),
                    )
                    .child(
                        toggle(
                            "details-archive",
                            "archive",
                            t("Archive", "归档"),
                            session.archived,
                        )
                        .disabled(live)
                        .when(live, |b| {
                            b.opacity(0.5)
                                .cursor_default()
                                .aria_description(t(
                                    "End the session before archiving",
                                    "结束会话后可归档",
                                ))
                                .tooltip(move |w, cx| {
                                    crate::tooltip(
                                        t("End the session before archiving", "结束会话后可归档"),
                                        w,
                                        cx,
                                    )
                                })
                        })
                        .when(!live, |b| {
                            b.on_click(cx.listener(move |s, _, _, cx| {
                                s.organize_active(json!({"archived":!session.archived}), cx)
                            }))
                        }),
                    ),
            )
            // ux-w4: the runtime stores one legacy intent value. Display it as
            // an editable tag alongside the other organization controls.
            .child(div().mt(px(10.)).flex().items_center().child(
                div()
                    .id("details-intent")
                    .accessibility_id("details-intent")
                    .role(Role::ComboBox)
                    .aria_label(format!("{} · {}", t("Tags", "标签"), choices[index].1))
                    .aria_expanded(open)
                    .tab_index(0)
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(12.))
                    .gap(px(5.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .bg(if index == 0 { p.soft } else { p.primary.opacity(0.12) })
                    .text_color(if index == 0 { p.muted } else { p.primary })
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.primary.opacity(0.18)))
                    .active(move |s| s.bg(p.primary.opacity(0.24)))
                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.detail_state.intent_menu_open = !open;
                        s.detail_state.intent_index = index;
                        if let Some(handle) = &s.detail_state.intent_focus {
                            handle.focus(w, cx);
                        }
                        cx.notify();
                    }))
                    .when_some(self.detail_state.intent_focus.as_ref(), |b, h| {
                        b.track_focus(h)
                    })
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                        match e.keystroke.key.as_str() {
                            "down" | "up" => {
                                if !s.detail_state.intent_menu_open {
                                    s.detail_state.intent_index = index;
                                }
                                let step = if e.keystroke.key == "down" {
                                    1
                                } else {
                                    choices.len() - 1
                                };
                                s.detail_state.intent_index =
                                    (s.detail_state.intent_index + step) % choices.len();
                                s.detail_state.intent_menu_open = true;
                            }
                            "enter" | "space" => {
                                if s.detail_state.intent_menu_open {
                                    s.organize_active(
                                        json!({"intent":choices[s.detail_state.intent_index].0}),
                                        cx,
                                    );
                                } else {
                                    s.detail_state.intent_index = index;
                                }
                                s.detail_state.intent_menu_open = !s.detail_state.intent_menu_open;
                            }
                            "escape" if s.detail_state.intent_menu_open => {
                                s.detail_state.intent_menu_open = false
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(icon(if index == 0 { "plus" } else { "tag" }, 12., if index == 0 { p.muted } else { p.primary }))
                    .child(if index == 0 { t("Add tag", "添加标签") } else { choices[index].1 })
                    .child(icon("chevron-down", 10., p.muted)),
            ))
            .when(open, |el| {
                el.child(
                    div()
                        .id("details-intent-menu")
                        .accessibility_id("details-intent-menu")
                        .role(Role::ListBox)
                        .rounded(px(6.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .p(px(4.))
                        .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                            s.detail_state.intent_menu_open = false;
                            cx.notify();
                        }))
                        .children(choices.into_iter().enumerate().map(|(i, (value, label))| {
                            div()
                                .id(format!("details-intent-{value}"))
                                .accessibility_id(format!("details-tag-{value}"))
                                .role(Role::ListBoxOption)
                                .aria_selected(i == index)
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(4.))
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .when(i == self.detail_state.intent_index, |r| {
                                    r.bg(p.fill_selected)
                                })
                                .cursor_pointer()
                                .hover(move |r| r.bg(p.fill_hover))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.detail_state.intent_menu_open = false;
                                    s.organize_active(json!({"intent":value}), cx);
                                }))
                                .child(label)
                        })),
                )
            })
            .when(session.mode == "chat", |el| {
                el.child(
                    button(
                        "details-start-group",
                        "",
                        t("Start a group from this chat", "从此聊天开始群聊"),
                        false,
                    )
                    .mt(px(10.))
                    .on_click({
                        let id = session.id.clone();
                        cx.listener(move |s, _, w, cx| s.start_group(None, Some(id.clone()), w, cx))
                    }),
                )
            });
        let fullscreen = block().child(
            button(
                "details-fullscreen",
                "",
                if session.mode == "chat" {
                    t("Fullscreen", "全屏")
                } else {
                    t("Fullscreen terminal", "全屏终端")
                },
                false,
            )
            .mt(px(8.))
            .on_click(cx.listener(|s, _, _, cx| {
                s.fullscreen = true;
                s.details_open = false;
                cx.notify();
            })),
        );
        Some(
            div()
                .id("details")
                .size_full()
                .flex()
                .flex_col()
                .bg(if p.dark {
                    p.raised
                } else {
                    rgb(0xf6f6f8).into()
                })
                .text_color(p.text)
                .child(
                    div()
                        .flex_none()
                        .h(px(43.))
                        .pt(px(10.))
                        .pl(px(14.))
                        .pr(px(6.))
                        .border_b_1()
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("Session details", "会话详情")),
                        )
                        .child(
                            div()
                                .id("details-close")
                                .accessibility_id("details-close")
                                .role(Role::Button)
                                .aria_label(t("Close", "关闭"))
                                .w(px(26.))
                                .h(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.fill_hover))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.details_open = false;
                                    cx.notify();
                                }))
                                .child(icon("x", 15., p.muted)),
                        ),
                )
                .child(
                    div()
                        .id("details-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(10.))
                        .pb(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .child(information)
                        .child(plans)
                        .child(following)
                        .child(organize)
                        .child(fullscreen),
                )
                .into_any_element(),
        )
    }

    // ── ⋯ menu ──────────────────────────────────────────────────────────────────────────────────

    pub(super) fn activate_more(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.more_menu = None;
        match index {
            0 => self.open_config(window, cx),
            1 => self.open_command(window, cx),
            _ => {
                if let Some(mut scope) = self.panel_scope(cx) {
                    if scope.worktree_path.is_none() {
                        scope.worktree_path = self
                            .projects
                            .iter()
                            .find(|p| p.id == scope.project_id)
                            .map(|p| p.path.clone());
                    }
                    self.open_catalogue(scope, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn render_more_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let at = self.more_menu?;
        let p = self.p;
        let rows = if self.zh {
            ["配置", "切换会话", "工作树"]
        } else {
            ["Configure", "Switch session", "Worktree"]
        };
        let can_open_worktree = self.panel_scope(cx).is_some();
        let ids = ["more-config", "more-switch", "more-worktree"];
        let icons = ["settings", "square-terminal", "folder"];
        let card = div()
            .id("more-menu")
            .accessibility_id("session-more-menu")
            .role(Role::Menu)
            .w(px(208.))
            .p(px(5.))
            .rounded(px(9.))
            .bg(super::menus::menu_fill(p))
            .shadow(super::menus::menu_shadow(p, false))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(rows.into_iter().enumerate().map(|(i, label)| {
                let selected = i == self.more_selection;
                let enabled = i != 2 || can_open_worktree;
                let ink = if selected { p.on_accent } else { p.text };
                div()
                    .id(ids[i])
                    .accessibility_id(ids[i])
                    .role(Role::MenuItem)
                    .aria_label(label)
                    .flex_none()
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(ink)
                    .when(selected, |b| b.bg(p.primary))
                    .when(!enabled, |b| b.opacity(0.45))
                    .when(enabled, |b| {
                        b.cursor_pointer()
                            .on_hover(cx.listener(move |s, hover: &bool, _, cx| {
                                if *hover && s.more_selection != i {
                                    s.more_selection = i;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |s, _, w, cx| s.activate_more(i, w, cx)))
                    })
                    .child(icon(icons[i], 13., ink))
                    .child(label)
            }));
        let origin = point(
            at.x.min(window.viewport_size().width - px(208.))
                .max(px(0.)),
            at.y,
        );
        Some(
            div()
                .id("more-scrim")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        s.more_menu = None;
                        cx.notify();
                    }),
                )
                .child(deferred(
                    anchored().position(origin).snap_to_window().child(card),
                ))
                .into_any_element(),
        )
    }

    // ── 配置 ────────────────────────────────────────────────────────────────────────────────────

    pub(super) fn open_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.active_session() else {
            return;
        };
        let zh = self.zh;
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let form = ConfigForm {
            session_id: session.id.clone(),
            loaded: false,
            revision: 0,
            provider: session.provider.clone(),
            mode: session.mode.clone(),
            project_id: session.project_id.clone(),
            cwd: input("", window, cx),
            executable: input(
                if zh {
                    "使用提供方默认值"
                } else {
                    "Provider default"
                },
                window,
                cx,
            ),
            args: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder(if zh {
                        "每行一个参数"
                    } else {
                        "One argument per line"
                    })
                    .auto_grow(3, 6)
            }),
            title: input("", window, cx),
            busy: false,
            confirm_stop: false,
            issue: None,
        };
        self.config = Some(form);
        let request = self
            .store
            .read(cx)
            .request("session.config.read", json!({"sessionId": session.id}));
        cx.spawn_in(window, async move |this, cx| {
            let outcome = request.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(form) = this.config.as_mut() else {
                    return;
                };
                match outcome {
                    Ok(config) => form.fill(&config, window, cx),
                    Err(error) => {
                        form.issue = Some(if error.message.is_empty() {
                            (if zh {
                                "无法读取此会话配置。"
                            } else {
                                "Unable to read this session configuration."
                            })
                            .into()
                        } else {
                            error.message
                        })
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `session.config.save`; then, for a rerun, `session.stop` (when asked) and `session.rerun`, opening the new one.
    fn save_config(&mut self, rerun: Option<bool>, cx: &mut Context<Self>) {
        let zh = self.zh;
        let Some(form) = self.config.as_mut() else {
            return;
        };
        if form.busy || !form.loaded {
            return;
        }
        if rerun == Some(true) && !form.confirm_stop {
            form.confirm_stop = true;
            cx.notify();
            return;
        }
        form.busy = true;
        form.issue = None;
        let text = |state: &Entity<InputState>, cx: &App| state.read(cx).value().trim().to_owned();
        let args: Vec<String> = form
            .args
            .read(cx)
            .value()
            .lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        let (title, executable) = (text(&form.title, cx), text(&form.executable, cx));
        let mut params = json!({
            "sessionId": form.session_id,
            "provider": form.provider,
            "mode": form.mode,
            "cwd": text(&form.cwd, cx),
            "args": args,
            "expectedRevision": form.revision,
            "operationId": operation_id(),
        });
        if let Some(project) = &form.project_id {
            params["projectId"] = json!(project);
        }
        if !title.is_empty() {
            params["title"] = json!(title);
        }
        if !executable.is_empty() {
            params["executable"] = json!(executable);
        }
        let id = form.session_id.clone();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let save = store.read_with(cx, |store, _| store.request("session.config.save", params));
            let saved = match save.await {
                Ok(saved) => saved,
                Err(error) => {
                    let message = if error.message.is_empty() {
                        (if zh {
                            "配置未保存。"
                        } else {
                            "Configuration was not saved."
                        })
                        .to_owned()
                    } else {
                        error.message
                    };
                    let _ = this.update(cx, |this, cx| this.config_failed(message, cx));
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = this.config.as_mut() {
                    form.revision = saved
                        .get("revision")
                        .and_then(Value::as_i64)
                        .unwrap_or(form.revision);
                }
                cx.notify();
            });
            let Some(stop_first) = rerun else {
                let _ = this.update(cx, |this, cx| {
                    this.config = None;
                    cx.notify();
                });
                store.update(cx, |store, cx| store.reload_soon(cx));
                return;
            };
            if stop_first {
                let stop = store.read_with(cx, |store, _| {
                    store.request(
                        "session.stop",
                        json!({"sessionId": id, "operationId": operation_id()}),
                    )
                });
                let _ = stop.await;
            }
            let request = store.read_with(cx, |store, _| {
                store.request(
                    "session.rerun",
                    json!({"sessionId": id, "operationId": operation_id()}),
                )
            });
            match request.await {
                Ok(created) => {
                    let session: Option<Session> = serde_json::from_value(created).ok();
                    if let Some(session) = session {
                        let new_id = session.id.clone();
                        store.update(cx, |store, cx| {
                            if store.session(&new_id).is_none() {
                                store.sessions.push(session);
                            }
                            store.reload_soon(cx);
                        });
                        let _ = this.update(cx, |this, cx| {
                            this.config = None;
                            this.created(new_id, cx);
                        });
                    }
                }
                Err(error) => {
                    let message = if error.message.is_empty() {
                        (if zh {
                            "无法重新运行此会话。"
                        } else {
                            "Unable to rerun this session."
                        })
                        .to_owned()
                    } else {
                        error.message
                    };
                    let _ = this.update(cx, |this, cx| this.config_failed(message, cx));
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn config_failed(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(form) = self.config.as_mut() {
            form.busy = false;
            form.confirm_stop = false;
            form.issue = Some(message);
        }
        cx.notify();
    }

    pub(super) fn render_config(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.config.as_ref()?;
        let session = self
            .sessions
            .iter()
            .find(|s| s.id == form.session_id)
            .cloned();
        let p = self.p;
        let zh = self.zh;
        let t = move |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let store = self.store.read(cx);
        // `agentIds` + shell + custom; providers that are not installed cannot be chosen.
        let mut providers: Vec<(String, String, bool)> = store
            .providers
            .iter()
            .map(|p| (p.id.clone(), p.name.clone(), p.installed))
            .collect();
        for (id, name) in [
            ("shell", t("Terminal", "终端")),
            ("custom", t("Custom", "自定义")),
        ] {
            if !providers.iter().any(|(p, _, _)| p == id) {
                providers.push((id.into(), name.into(), true));
            }
        }
        let chip = |id: String, label: String, on: bool, enabled: bool| {
            div()
                .id(SharedString::from(id))
                .h(px(26.))
                .px(px(9.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .text_size(px(12.))
                .when(on, |this| {
                    this.bg(p.primary.opacity(0.16)).text_color(p.primary)
                })
                .when(!on, |this| this.bg(p.soft).text_color(p.text))
                .when(!enabled, |this| this.opacity(0.4))
                .when(enabled, |this| this.cursor_pointer())
                .child(SharedString::from(label))
        };
        let field =
            |label: &'static str| div().text_size(px(11.5)).text_color(p.muted).child(label);
        let button = |id: &'static str, text: String, kind: u8| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(12.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .text_size(px(12.5))
                .cursor_pointer()
                .map(|this| match kind {
                    1 => this.bg(p.primary).text_color(rgb(0xffffff)),
                    2 => this.bg(rgb(0xff453a)).text_color(rgb(0xffffff)),
                    _ => this.bg(p.control).text_color(p.text),
                })
                .when(form.busy, |this| this.opacity(0.5))
                .child(SharedString::from(text))
        };
        let live = session.as_ref().is_some_and(active);
        let body = if !form.loaded && form.issue.is_none() {
            div()
                .text_size(px(12.5))
                .text_color(p.muted)
                .child(t("Loading configuration…", "正在加载配置…"))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(field(t("Provider", "提供方")))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(providers.into_iter().map(|(id, name, installed)| {
                            let value = id.clone();
                            chip(format!("config-provider-{id}"), name, form.provider == id, installed).when(installed, |this| {
                                this.on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(form) = this.config.as_mut() {
                                        form.provider = value.clone();
                                    }
                                    cx.notify();
                                }))
                            })
                        })),
                )
                .child(field(t("Mode", "模式")))
                .child(
                    div().flex().gap(px(6.)).children(
                        [("terminal", t("Terminal", "终端")), ("chat", t("Structured chat", "结构化聊天"))]
                            .into_iter()
                            .map(|(mode, label)| {
                                chip(format!("config-mode-{mode}"), label.into(), form.mode == mode, true).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(form) = this.config.as_mut() {
                                            form.mode = mode.into();
                                        }
                                        cx.notify();
                                    },
                                ))
                            }),
                    ),
                )
                .child(field(t("Working directory", "工作目录")))
                .child(Input::new(&form.cwd))
                .child(field(t("Executable", "可执行文件")))
                .child(Input::new(&form.executable))
                .child(field(t("Arguments", "参数")))
                .child(Textarea::new(&form.args))
                .child(field(t("Title", "标题")))
                .child(Input::new(&form.title))
                .when(form.confirm_stop, |this| {
                    this.child(div().text_size(px(12.)).text_color(rgb(0xff9f0a)).child(t(
                        "End this active session and create a new session from its saved configuration? Press again to confirm.",
                        "结束此活动会话，并按其已保存的配置创建新会话？再按一次确认。",
                    )))
                })
                .into_any_element()
        };
        Some(
            div()
                .id("config-scrim")
                .absolute()
                .inset_0()
                .bg(hsla(0., 0., 0., 0.35))
                .flex()
                .justify_center()
                .items_start()
                .pt(px(70.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if !this.config.as_ref().is_some_and(|f| f.busy) {
                            this.config = None;
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .id("config")
                        .w(px(520.))
                        .max_h(px(720.))
                        .overflow_y_scroll()
                        .p(px(18.))
                        .rounded(px(12.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(t("Session configuration", "会话配置")),
                                )
                                .when_some(
                                    session.as_ref().map(|s| s.title.clone()),
                                    |this, title| {
                                        this.child(
                                            div()
                                                .truncate()
                                                .text_size(px(12.))
                                                .text_color(p.muted)
                                                .child(SharedString::from(title)),
                                        )
                                    },
                                ),
                        )
                        .child(body)
                        .when_some(form.issue.clone(), |this, issue| {
                            this.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(0xff453a))
                                    .child(SharedString::from(issue)),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    button("config-cancel", t("Cancel", "取消").into(), 0)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.config = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    button(
                                        "config-save",
                                        t("Save configuration", "保存配置").into(),
                                        1,
                                    )
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.save_config(None, cx)),
                                    ),
                                )
                                .child(if live {
                                    button(
                                        "config-stop-rerun",
                                        t("Stop then rerun", "停止后重新运行").into(),
                                        2,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| this.save_config(Some(true), cx),
                                    ))
                                } else {
                                    button(
                                        "config-rerun",
                                        t("Rerun in new session", "在新会话中重新运行").into(),
                                        0,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| this.save_config(Some(false), cx),
                                    ))
                                }),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl ConfigForm {
    fn fill(&mut self, config: &Value, window: &mut Window, cx: &mut App) {
        let text = |key: &str| {
            config
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        self.revision = config.get("revision").and_then(Value::as_i64).unwrap_or(0);
        self.provider = text("provider");
        self.mode = text("mode");
        self.project_id = config
            .get("projectId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let args = config
            .get("args")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let (cwd, executable, title) = (
            display_path(&text("cwd")),
            text("executable"),
            text("title"),
        );
        self.cwd.update(cx, |s, cx| s.set_value(cwd, window, cx));
        self.executable
            .update(cx, |s, cx| s.set_value(executable, window, cx));
        self.title
            .update(cx, |s, cx| s.set_value(title, window, cx));
        self.args.update(cx, |s, cx| s.set_value(args, window, cx));
        self.loaded = true;
    }
}

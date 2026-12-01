//! The compact, session-scoped overview that lives over the chat canvas.
//!
//! It intentionally owns presentation state only.  Run state, Git state and
//! preview discovery remain in their domain modules so a late response from a
//! different worktree cannot repaint this card with stale actions.
use super::*;
use threadterm_mac as mac;
use serde::{Deserialize, Serialize};
use std::io::Write as _;

const CARD_WIDTH: f32 = 280.;
const INLINE_MIN_CANVAS: f32 = 1012.;
const MIN_CARD_HEIGHT: f32 = 160.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Density {
    Full,
    Compact,
    Essential,
}

fn required_card_height(rows: usize) -> f32 {
    // Include the two section insets, the divider, the bottom clearance and the border.
    47. + rows as f32 * 32.
}

fn density_for_height(available_height: f32, compact_rows: usize, full_rows: usize) -> Density {
    if available_height >= required_card_height(full_rows) {
        Density::Full
    } else if available_height >= required_card_height(compact_rows) {
        Density::Compact
    } else {
        Density::Essential
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum OverviewRow {
    Workspace,
    Editor,
    Run,
    Preview,
    Branch,
    Git,
    Changes,
    TaskProgress,
    GroupMembers,
}

pub(super) struct OverviewState {
    loaded: bool,
    current_session: Option<String>,
    session_preferences: std::collections::HashMap<String, OverviewPreferences>,
    inline: bool,
    visible: bool,
    popover_open: bool,
    focus: FocusHandle,
    density: Density,
    available_height: f32,
    pub(super) customize_open: bool,
    customize_focus: FocusHandle,
    customize_anchor: Option<Point<Pixels>>,
    branch_trigger: mac::MenuTrigger,
    git_menu_open: bool,
    pushing: std::collections::HashSet<WbScope>,
    pub(super) git_refresh_token: u64,
    hidden: std::collections::HashSet<OverviewRow>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct OverviewPreferences {
    visible: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct StoredPreferences {
    hidden: std::collections::HashSet<OverviewRow>,
    sessions: std::collections::HashMap<String, OverviewPreferences>,
}

impl OverviewState {
    pub(super) fn new(_cx: &mut Context<Shell>) -> Self {
        Self {
            loaded: false,
            current_session: None,
            session_preferences: Default::default(),
            inline: true,
            visible: true,
            popover_open: false,
            focus: _cx.focus_handle(),
            density: Density::Full,
            available_height: 0.,
            customize_open: false,
            customize_focus: _cx.focus_handle(),
            customize_anchor: None,
            branch_trigger: mac::MenuTrigger::default(),
            git_menu_open: false,
            pushing: Default::default(),
            git_refresh_token: 0,
            hidden: Default::default(),
        }
    }

    fn shows(&self, row: OverviewRow) -> bool {
        !self.hidden.contains(&row)
    }

    fn switch_session(&mut self, next: Option<&str>) {
        if self.current_session.as_deref() == next {
            return;
        }
        if let Some(previous) = self.current_session.take() {
            self.session_preferences.insert(
                previous,
                OverviewPreferences {
                    visible: self.visible,
                },
            );
        }
        self.current_session = next.map(str::to_owned);
        let preferences = next
            .and_then(|id| self.session_preferences.get(id))
            .cloned()
            .unwrap_or(OverviewPreferences { visible: true });
        self.visible = preferences.visible;
        self.popover_open = false;
        self.customize_open = false;
        self.customize_anchor = None;
        self.git_menu_open = false;
    }

    fn load_once(&mut self, root: Option<&std::path::Path>) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(root) = root else { return };
        let path = root.join("overview-card-preferences.json");
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let Ok(preferences) = serde_json::from_slice::<StoredPreferences>(&bytes) else {
            return;
        };
        self.hidden = preferences.hidden;
        self.session_preferences = preferences.sessions;
    }

    fn save(&self, root: Option<&std::path::Path>) {
        let Some(root) = root else { return };
        let preferences = StoredPreferences {
            hidden: self.hidden.clone(),
            sessions: self.session_preferences.clone(),
        };
        let result = (|| -> anyhow::Result<()> {
            std::fs::create_dir_all(root)?;
            let mut file = tempfile::NamedTempFile::new_in(root)?;
            file.write_all(&serde_json::to_vec_pretty(&preferences)?)?;
            file.persist(root.join("overview-card-preferences.json"))
                .map_err(|error| anyhow::anyhow!(error.error))?;
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("overview preferences write: {error:#}");
        }
    }
}

impl Shell {
    fn overview_push(&mut self, cx: &mut Context<Self>) {
        if self.store.read(cx).is_peer() {
            return;
        }
        let Some(scope) = self.panel_scope(cx) else {
            return;
        };
        if !self.overview.pushing.insert(scope.clone()) {
            return;
        }
        self.overview.git_menu_open = false;
        let mut params = serde_json::json!(scope);
        params["operationId"] = serde_json::json!(crate::store::operation_id());
        let request = self.store.read(cx).request("git.push", params);
        cx.spawn(async move |shell, cx| {
            let result = request.await;
            let _ = shell.update(cx, |shell, cx| {
                shell.overview.pushing.remove(&scope);
                if shell.panel_scope(cx).as_ref() != Some(&scope) {
                    return;
                }
                match result {
                    Ok(_) => {
                        shell.header_git = None;
                        shell.store.update(cx, |store, cx| store.reload_soon(cx));
                    }
                    Err(error) => shell.show_issue(error.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Layout is evaluated independently from the 980 px right-panel sheet
    /// breakpoint. The card needs a wide enough remaining chat canvas and at
    /// least 160 px of usable height before it may float inline.
    pub(super) fn layout_overview(&mut self, chat_width: f32, available_height: f32) -> bool {
        self.overview
            .load_once(self.catalogue_preferences_root.as_deref());
        self.overview.switch_session(self.active.as_deref());
        // The density follows rows that can actually appear. Essential retains
        // Run, Branch and Changes rather than relying on their source order.
        let (_essential, compact, full) = {
            let shown = |row| self.overview.shows(row);
            let scoped = self.active.is_some() && self.run_scope().is_some();
            let essential = usize::from(scoped && shown(OverviewRow::Run))
                + usize::from(scoped && shown(OverviewRow::Branch))
                + usize::from(self.header_git.is_some() && shown(OverviewRow::Changes));
            let compact = essential
                + usize::from(scoped && shown(OverviewRow::Workspace))
                + usize::from(scoped && shown(OverviewRow::Editor))
                + usize::from(self.header_git.is_some() && shown(OverviewRow::Git));
            let preview_rows =
                self.overview_preview_services().len() * usize::from(shown(OverviewRow::Preview));
            let task_rows = self.active.as_ref().map_or(0, |parent_id| {
                let children = self
                    .sessions
                    .iter()
                    .filter(|session| {
                        session
                            .delegation
                            .as_ref()
                            .is_some_and(|delegate| delegate.parent_session_id == *parent_id)
                    })
                    .count()
                    .min(4);
                usize::from(children > 0 && shown(OverviewRow::TaskProgress)) * (children + 1)
            });
            let member_rows = self
                .active
                .as_deref()
                .and_then(|key| key.strip_prefix("group:"))
                .and_then(|id| self.groups.iter().find(|group| group.id == id))
                .map_or(0, |_| usize::from(shown(OverviewRow::GroupMembers)));
            let full = compact + preview_rows + task_rows + member_rows;
            (essential, compact, full)
        };
        // Rows are a compact contiguous 32 px stack. The 9 px token belongs
        // to icon-to-label spacing, never vertical row spacing.
        let state = &mut self.overview;
        state.available_height = available_height.max(0.);
        state.inline = chat_width >= INLINE_MIN_CANVAS && available_height >= MIN_CARD_HEIGHT;
        state.density = density_for_height(available_height, compact, full);
        if state.inline {
            state.popover_open = false;
        }
        state.inline && state.visible
    }

    pub(super) fn overview_visible(&self) -> bool {
        (self.overview.inline && self.overview.visible) || self.overview.popover_open
    }

    pub(super) fn overview_overlay_open(&self) -> bool {
        self.overview.popover_open
    }

    pub(super) fn dismiss_overview_popover(&mut self) {
        if self.overview.popover_open || self.overview.customize_open {
            self.overview.popover_open = false;
            self.overview.customize_open = false;
            self.overview.customize_anchor = None;
            self.overview.git_menu_open = false;
        }
    }

    pub fn toggle_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overview.inline {
            self.overview.visible = !self.overview.visible;
            if let Some(session) = self.overview.current_session.clone() {
                self.overview.session_preferences.insert(
                    session,
                    OverviewPreferences {
                        visible: self.overview.visible,
                    },
                );
            }
        } else {
            self.overview.popover_open = !self.overview.popover_open;
            self.overview.customize_open = false;
            self.overview.customize_anchor = None;
            if self.overview.popover_open {
                self.overview.focus.focus(window, cx);
            }
        }
        self.overview
            .save(self.catalogue_preferences_root.as_deref());
        cx.notify();
    }

    pub(super) fn render_overview_card(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.overview_visible() || self.page != Page::Session || self.catalogue_scope.is_some()
        {
            return None;
        }
        let p = self.p;
        let t: mac::Tokens = p.into();
        let zh = self.zh;
        let density = self.overview.density;
        let overview_focus = self.overview.focus.clone();
        let row = |id: SharedString, glyph: &'static str, label: String| {
            let optical_offset = match glyph {
                "upload" if zh => -1.5,
                _ => 0.,
            };
            mac::list_row(id, t, false)
                .aria_label(label.clone())
                .h(px(32.))
                .w_full()
                .px(px(10.))
                .gap(px(9.))
                .text_size(px(13.))
                .line_height(px(18.))
                .child(
                    div().size(px(16.)).flex_none().relative().top(px(optical_offset))
                        .child(crate::icons::tool_icon(glyph, 16., p, t.group_fill())),
                )
                .child(div().min_w_0().truncate().child(label))
        };
        let scope = self.panel_scope(cx);
        let project = scope.as_ref().and_then(|scope| {
            self.projects
                .iter()
                .find(|project| project.id == scope.project_id)
                .map(|project| (scope.clone(), project.clone()))
        });
        let mut body = div().flex().flex_col().pb(px(10.));
        if scope.is_none() && self.active.is_some() {
            body = body.child(
                row(
                    "overview-choose-folder".into(),
                    "folder-open",
                    if zh {
                        "选择文件夹…"
                    } else {
                        "Choose folder…"
                    }
                    .into(),
                )
                .role(Role::Button)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.choose_panel_folder(window, cx);
                })),
            );
        }
        let mut customize_menu = None;
        if density != Density::Essential
            && (self.overview.shows(OverviewRow::Workspace)
                || self.overview.shows(OverviewRow::Editor))
        {
            if let Some((scope, project)) = project.clone() {
                let path = scope
                    .worktree_path
                    .clone()
                    .unwrap_or_else(|| project.path.clone());
                let machine = if self.store.read(cx).is_peer() {
                    self.machine
                        .as_ref()
                        .map(|m| m.name.as_str())
                        .unwrap_or(if zh {
                            "远程电脑"
                        } else {
                            "Remote computer"
                        })
                } else if zh {
                    "本机"
                } else {
                    "This machine"
                };
                let text = format!("{machine} · {}", project.name);
                let mut local_actions = div().px(px(8.)).pt(px(8.)).pb(px(10.)).flex().flex_col();
                let folder = path.clone();
                if self.overview.shows(OverviewRow::Workspace) {
                    local_actions = local_actions.child(
                        row("overview-workspace".into(), "monitor", text)
                            .role(Role::Button)
                            .focusable()
                            .tab_stop(true)
                            .aria_label(if zh {
                                "打开项目文件夹"
                            } else {
                                "Open project folder"
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                shell.reveal_local_folder(folder.clone(), cx);
                            }))
                            .into_any_element(),
                    );
                }
                if self.overview.shows(OverviewRow::Editor) {
                    // The launcher owns local-editor discovery, its split
                    // chooser and all peer/invalid-path disabled states.
                    local_actions = local_actions.child(self.overview_editor_row(path, cx));
                }
                body = body.child(local_actions);
            }
        }
        if self.overview.shows(OverviewRow::Run) {
            if let Some(run) = self.overview_run_control(cx) {
                body = body.child(div().mx(px(8.)).child(run));
            }
        }
        if density == Density::Full && self.overview.shows(OverviewRow::Preview) {
            let previews = self.overview_preview_services();
            if !previews.is_empty() {
                let mut previews_body = div().mx(px(8.)).flex().flex_col();
                for (index, preview) in previews.into_iter().enumerate() {
                    let url = preview.url.clone();
                    previews_body = previews_body.child(
                        row(
                            format!("overview-preview-{index}").into(),
                            "globe",
                            if zh {
                                format!("预览 {}", preview.port_label)
                            } else {
                                format!("Preview {}", preview.port_label)
                            },
                        )
                        .role(Role::Button)
                        .focusable()
                        .tab_stop(true)
                        .aria_label(if zh {
                            format!("打开预览 {url}")
                        } else {
                            format!("Open preview {url}")
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                shell.preview_service(url.clone(), window, cx);
                            },
                        )),
                    );
                }
                body = body.child(previews_body);
            }
        }
        if let Some(scope) = scope {
            if self.overview.shows(OverviewRow::Branch) {
                let branch_scope = scope.clone();
                let branch_trigger = self.overview.branch_trigger.clone();
                body = body.child(
                    div()
                        .mx(px(8.))
                        .mt(px(8.))
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(p.border)
                        .child(
                            branch_trigger.track(row(
                                "overview-branch".into(),
                                "git-branch",
                                self.branch_name(&scope),
                            )
                            .role(Role::Button)
                            .focusable()
                            .tab_stop(true)
                            .aria_label(if zh {
                                "切换分支或新建工作树"
                            } else {
                                "Switch branch or create worktree"
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                if let Some(bounds) = shell.overview.branch_trigger.bounds() {
                                    shell.open_header_branch_menu(branch_scope.clone(), bounds, window, cx);
                                }
                            }))
                            .child(
                                div().ml_auto().child(crate::icon(
                                    "chevron-down",
                                    14.,
                                    p.muted,
                                )),
                            )),
                        ),
                );
            }
        }
        if density != Density::Essential
            && self.header_git.is_some()
            && self.overview.shows(OverviewRow::Git)
        {
            body = body.child(
                div().mx(px(8.)).child(
                    row(
                        "overview-git".into(),
                        "upload",
                        if zh {
                            "提交、推送"
                        } else {
                            "Commit and push"
                        }
                        .to_owned(),
                    )
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    .aria_label(if zh {
                        "打开提交和推送"
                    } else {
                        "Open commit and push"
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.overview.git_menu_open = !shell.overview.git_menu_open;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .ml_auto()
                            .child(crate::icon("chevron-down", 14., p.muted)),
                    ),
                ),
            );
            if self.overview.git_menu_open {
                let disabled = self.store.read(cx).is_peer();
                body = body.child(
                    div()
                        .mx(px(8.))
                        .p(px(4.))
                        .rounded(px(8.))
                        .bg(p.soft)
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("overview-git-commit")
                                .h(px(28.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .opacity(if disabled { 0.5 } else { 1. })
                                .hover(move |style| style.bg(p.fill_hover))
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    if !shell.store.read(cx).is_peer() {
                                        shell.open_surface(
                                            Surface::Review {
                                                scope: ReviewScope::WorkingTree,
                                            },
                                            window,
                                            cx,
                                        );
                                    }
                                }))
                                .child(if zh { "提交…" } else { "Commit…" }),
                        )
                        .child(
                            div()
                                .id("overview-git-push")
                                .h(px(28.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .opacity(if disabled { 0.5 } else { 1. })
                                .hover(move |style| style.bg(p.fill_hover))
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    shell.overview_push(cx);
                                }))
                                .child(if zh { "推送" } else { "Push" }),
                        ),
                );
            }
        }
        if self.overview.shows(OverviewRow::Changes) {
            if let Some(header) = &self.header_git {
                let count = header.paths.len();
                let stats = header
                    .line_stats
                    .map(|(added, removed)| format!("  +{added} −{removed}"))
                    .or_else(|| (count == 0).then(|| "  +0 −0".to_owned()))
                    .unwrap_or_default();
                let label = if zh {
                    format!("审查 {count} 个文件{stats}")
                } else {
                    format!("Review {count} files{stats}")
                };
                body = body.child(
                    div().mx(px(8.)).child(
                        row("overview-changes".into(), "file-diff", label)
                            .role(Role::Button)
                            .focusable()
                            .tab_stop(true)
                            .aria_label(if zh {
                                "在工作区审查改动"
                            } else {
                                "Review workspace changes"
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.open_surface(
                                    Surface::Review {
                                        scope: ReviewScope::WorkingTree,
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    ),
                );
            }
        }
        if density == Density::Full {
            if let Some(parent_id) = self.active.as_ref() {
                use crate::chat::overview::{Tone, state_text};
                let now = std::time::SystemTime::now();
                let mut children: Vec<_> = self
                    .sessions
                    .iter()
                    .filter(|session| {
                        session
                            .delegation
                            .as_ref()
                            .is_some_and(|delegate| delegate.parent_session_id == *parent_id)
                    })
                    .map(|session| (session, state_text(session, zh, now)))
                    .collect();
                children.sort_by_key(|(session, (_, tone))| {
                    let needs_attention = session.delegation.as_ref().is_some_and(|delegate| {
                        matches!(delegate.state.as_str(), "awaiting_user" | "awaiting_parent")
                    });
                    (!needs_attention, *tone != Tone::Fail)
                });
                if !children.is_empty() && self.overview.shows(OverviewRow::TaskProgress) {
                    let failures = children.iter().filter(|(_, (_, tone))| *tone == Tone::Fail).count();
                    let failure_ink = mac::label_ink(p.danger, t.group_fill());
                    let failure_count = match (failures, zh) {
                        (0, _) => None,
                        (count, true) => Some(format!("{count} 个失败")),
                        (count, false) => Some(format!("{count} failed")),
                    };
                    let mut tasks = div()
                        .mx(px(8.))
                        .mt(px(8.))
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .h(px(20.))
                                .px(px(10.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.muted)
                                .child(if zh { "任务进展" } else { "Task progress" })
                                .when_some(failure_count, |header, count| {
                                    header.child(div().text_color(failure_ink).child(count))
                                }),
                        );
                    for (child, (status, tone)) in children.into_iter().take(4) {
                        let id = child.id.clone();
                        let keyboard_id = id.clone();
                        let provider = child.provider.clone();
                        let title = child.title.clone();
                        let full_title = title.clone();
                        let failed = tone == Tone::Fail;
                        tasks = tasks.child(
                            mac::list_row(SharedString::from(format!("overview-task-{id}")), t, false)
                                .aria_label(format!("{title} · {status}"))
                                .tooltip(move |window, cx| crate::tooltip(full_title.clone(), window, cx))
                                .h(px(32.))
                                .px(px(10.))
                                .gap(px(9.))
                                .cursor_pointer()
                                .on_key_down(cx.listener(move |shell, event: &KeyDownEvent, window, cx| {
                                    if !event.is_held
                                        && event.keystroke.modifiers == Modifiers::default()
                                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                    {
                                        shell.open_session(keyboard_id.clone(), window, cx);
                                        cx.stop_propagation();
                                    }
                                }))
                                .on_click(cx.listener(move |shell, _, window, cx| {
                                    shell.open_session(id.clone(), window, cx);
                                }))
                                .child(crate::tiles::tile(&provider, 16., &p))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_size(px(11.))
                                                .text_color(if failed { failure_ink } else { p.muted })
                                                .when(failed, |label| label.font_weight(FontWeight::SEMIBOLD))
                                                .child(status),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(13.))
                                                .child(title),
                                        ),
                                ),
                        );
                    }
                    body = body.child(tasks);
                }
            }
            if self.overview.shows(OverviewRow::GroupMembers)
                && let Some(group_id) = self
                    .active
                    .as_deref()
                    .and_then(|key| key.strip_prefix("group:"))
                && let Some(group) = self.groups.iter().find(|group| group.id == group_id)
            {
                let names = group
                    .members
                    .iter()
                    .map(|member| format!("@{}", member.handle))
                    .collect::<Vec<_>>()
                    .join(" · ");
                body = body.child(
                    div()
                        .mx(px(8.))
                        .mt(px(8.))
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(p.border)
                        .child(
                            row(
                                "overview-group-members".into(),
                                "users",
                                if zh {
                                    format!("群聊成员 · {names}")
                                } else {
                                    format!("Group members · {names}")
                                },
                            )
                            .role(Role::Button)
                            .focusable()
                            .tab_stop(true)
                            .cursor_pointer()
                            .on_click(cx.listener(
                                |shell, _, window, cx| {
                                    shell.open_surface(Surface::Details, window, cx)
                                },
                            )),
                        ),
                );
            }
        }
        if self.overview.customize_open {
            let menu_label = if zh { "显示的行" } else { "Visible rows" };
            let mut menu = mac::menu(t)
                .id("overview-customize")
                .accessibility_id("overview-customize")
                .role(Role::Menu)
                .aria_label(menu_label)
                .w(px(200.))
                .max_h((window.viewport_size().height - px(16.)).max(px(70.)))
                .overflow_y_scroll()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        shell.overview.customize_open = false;
                        shell.overview.customize_anchor = None;
                        shell.overview.focus.focus(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(mac::menu_header(menu_label, t));
            for (row_kind, label) in [
                (OverviewRow::Workspace, if zh { "项目" } else { "Project" }),
                (OverviewRow::Editor, if zh { "编辑器" } else { "Editor" }),
                (OverviewRow::Run, if zh { "运行" } else { "Run" }),
                (OverviewRow::Preview, if zh { "预览" } else { "Preview" }),
                (OverviewRow::Branch, if zh { "分支" } else { "Branch" }),
                (
                    OverviewRow::Git,
                    if zh {
                        "提交、推送"
                    } else {
                        "Commit and push"
                    },
                ),
                (OverviewRow::Changes, if zh { "审查" } else { "Review" }),
                (
                    OverviewRow::TaskProgress,
                    if zh { "任务进展" } else { "Task progress" },
                ),
                (
                    OverviewRow::GroupMembers,
                    if zh { "群聊成员" } else { "Group members" },
                ),
            ] {
                let shown = self.overview.shows(row_kind);
                let key = format!("overview-row-{row_kind:?}");
                menu = menu.child(
                    mac::menu_item(SharedString::from(key.clone()), label, t, false, false)
                        .role(Role::MenuItemCheckBox)
                        .accessibility_id(key)
                        .aria_toggled(if shown { Toggled::True } else { Toggled::False })
                        .when(row_kind == OverviewRow::Workspace, |item| item.track_focus(&self.overview.customize_focus))
                        .on_click(cx.listener(move |shell, _, _, cx| {
                            if !shell.overview.hidden.insert(row_kind) {
                                shell.overview.hidden.remove(&row_kind);
                            }
                            shell.overview.save(shell.catalogue_preferences_root.as_deref());
                            cx.notify();
                        }))
                        .child(mac::check(shown))
                        .child(label),
                );
            }
            let restore = if zh { "恢复默认" } else { "Restore defaults" };
            menu = menu.child(
                mac::menu_item("overview-restore-defaults", restore, t, false, false)
                    .accessibility_id("overview-restore-defaults")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.overview.hidden.clear();
                        shell.overview.save(shell.catalogue_preferences_root.as_deref());
                        cx.notify();
                    }))
                    .child(restore),
            );
            customize_menu = Some(menu.into_any_element());
        }
        let max_height = self.overview.available_height.max(1.);
        let card = mac::overview_card(t)
            .id("session-overview-card")
            .accessibility_id("session-overview-card")
            .role(if self.overview.popover_open { Role::Dialog } else { Role::Group })
            .aria_label(if zh { "会话概览" } else { "Session overview" })
            .absolute()
            .top(px(12.))
            .right(px(12.))
            .w(px(CARD_WIDTH))
            .max_h(px(max_height))
            .overflow_y_scroll()
            .occlude()
            .track_focus(&overview_focus)
            .tab_stop(true)
            .capture_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "f10" && event.keystroke.modifiers.shift {
                    shell.overview.customize_open = true;
                    shell.overview.customize_anchor = Some(point(window.viewport_size().width - px(297.), px(124.)));
                    shell.overview.customize_focus.focus(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                } else if event.keystroke.key == "escape" {
                    shell.dismiss_overview_popover();
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|shell, event: &MouseDownEvent, window, cx| {
                    shell.overview.customize_open = true;
                    shell.overview.customize_anchor = Some(event.position);
                    shell.overview.customize_focus.focus(window, cx);
                    cx.notify();
                }),
            )
            .child(body);
        let mut overlay = div().absolute().inset_0().child(card);
        if let (Some(menu), Some(at)) = (customize_menu, self.overview.customize_anchor) {
            overlay = overlay
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|shell, _, _, cx| {
                        shell.overview.customize_open = false;
                        shell.overview.customize_anchor = None;
                        cx.notify();
                    }),
                )
                .child(deferred(
                    threadterm_mac::context_menu(at)
                        .child(menu),
                ));
        }
        Some(overlay.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{Density, density_for_height, required_card_height};

    #[test]
    fn density_uses_the_fixed_row_height_without_vertical_icon_gap() {
        assert_eq!(required_card_height(3), 143.);
        assert_eq!(density_for_height(143., 5, 7), Density::Essential);
        assert_eq!(density_for_height(207., 5, 7), Density::Compact);
        assert_eq!(density_for_height(271., 5, 7), Density::Full);
    }
}

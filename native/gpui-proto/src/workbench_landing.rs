//! The desktop-equivalent Workbench landing page.

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::new_session::NewSession;
use crate::palette::Palette;
use crate::shell::{Page, Shell};
use crate::store::{Store, StoreEvent};
use crate::{icon, tile};

pub struct WorkbenchLanding {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    draft: Entity<TextareaState>,
    project: Option<String>,
    provider: Option<String>,
    worktree: Option<String>,
    menu: Option<Chooser>,
    menu_focus: FocusHandle,
    menu_index: usize,
    menu_scroll: ScrollHandle,
    draft_mode: Option<(bool, bool)>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq)]
enum Chooser {
    Agent,
    Project,
    Worktree,
}

impl WorkbenchLanding {
    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let zh = store.read(cx).zh();
        let draft = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(if zh {
                    "聊天草稿（可选）— 打开后由你点击发送…"
                } else {
                    "Chat draft (optional) — press Send after opening…"
                })
                .auto_grow(3, 3)
                .submit_on_enter(false)
        });
        let project = store
            .read(cx)
            .projects
            .first()
            .map(|project| project.id.clone());
        let provider = ready_provider(&store.read(cx));
        let content_changed =
            cx.subscribe_in(&draft, window, |_, input, event: &InputEvent, w, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value();
                    if let Some(shortened) = crate::new_session::limited_input(&text, 500) {
                        let shortened = shortened.to_owned();
                        input.update(cx, |input, cx| input.set_value(shortened, w, cx));
                    }
                }
            });
        let subscriptions = vec![
            content_changed,
            cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Ready | StoreEvent::Changed) {
                    cx.notify();
                }
            }),
        ];
        Self {
            store,
            shell,
            p,
            draft,
            project,
            provider,
            worktree: None,
            menu: None,
            menu_focus: cx.focus_handle(),
            menu_index: 0,
            menu_scroll: ScrollHandle::new(),
            draft_mode: None,
            _subscriptions: subscriptions,
        }
    }

    fn choose_project(&mut self, project: String, cx: &mut Context<Self>) {
        self.project = Some(project);
        self.worktree = None;
        self.menu = None;
        cx.notify();
    }
    fn choose_worktree(&mut self, worktree: String, cx: &mut Context<Self>) {
        self.worktree = Some(worktree);
        self.menu = None;
        cx.notify();
    }
    fn choose_provider(&mut self, provider: String, cx: &mut Context<Self>) {
        self.provider = Some(provider);
        self.menu = None;
        cx.notify();
    }
    fn toggle_menu(&mut self, menu: Chooser, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = (self.menu != Some(menu)).then_some(menu);
        if self.menu.is_some() {
            self.menu_index = 0;
            self.menu_scroll.scroll_to_item(0);
            window.focus(&self.menu_focus, cx);
        }
        cx.notify();
    }

    fn activate_choice(
        &mut self,
        choice: Chooser,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match choice {
            Chooser::Agent => {
                let provider = self
                    .store
                    .read(cx)
                    .providers
                    .iter()
                    .find(|cap| cap.id == value)
                    .cloned();
                if let Some(cap) = provider
                    && crate::new_session::availability(&cap, false).1 != "ready"
                {
                    self.menu = None;
                    self.provider_remedy(cap, window, cx);
                } else {
                    self.choose_provider(value, cx);
                }
            }
            Chooser::Project => self.choose_project(value, cx),
            Chooser::Worktree => self.choose_worktree(value, cx),
        }
        cx.notify();
    }
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft.read(cx).value().to_string();
        let _ = self.shell.update(cx, |shell, cx| {
            shell.landing_new_session(
                self.project.clone(),
                self.worktree.clone(),
                self.provider.clone(),
                draft,
                window,
                cx,
            )
        });
    }

    fn provider_remedy(
        &self,
        provider: threadterm_client::protocol::ProviderCapability,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.draft.read(cx).value().to_string();
        crate::new_session::offer_readiness(
            &self.shell,
            self.project.clone(),
            self.worktree.clone(),
            draft,
            provider,
            window,
            cx,
        );
    }

    fn render_chooser(&self, kind: Chooser, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let zh = store.zh();
        let p = self.p;
        let mut choices: Vec<(String, String, &str, &str)> = Vec::new();
        let (prefix, selected) = match kind {
            Chooser::Agent => {
                for cap in &store.providers {
                    if matches!(cap.id.as_str(), "shell" | "custom") {
                        continue;
                    }
                    let (reason, action) = crate::new_session::availability(cap, zh);
                    choices.push((cap.id.clone(), cap.name.clone(), reason, action));
                }
                choices.push(("shell".into(), "Shell".into(), "", "ready"));
                choices.push((
                    "custom".into(),
                    if zh { "预设" } else { "Preset" }.into(),
                    "",
                    "ready",
                ));
                ("landing-provider-", self.provider.as_ref())
            }
            Chooser::Project => {
                choices.extend(
                    store
                        .projects
                        .iter()
                        .map(|project| (project.id.clone(), project.name.clone(), "", "ready")),
                );
                ("landing-project-option-", self.project.as_ref())
            }
            Chooser::Worktree => {
                if let Some(trees) = self.project.as_ref().and_then(|id| store.trees.get(id)) {
                    choices.extend(trees.iter().filter(|tree| !tree.missing).map(|tree| {
                        (
                            tree.path.clone(),
                            tree.branch.clone().unwrap_or_else(|| tree.path.clone()),
                            "",
                            "ready",
                        )
                    }));
                }
                ("landing-worktree-option-", self.worktree.as_ref())
            }
        };
        let values = choices
            .iter()
            .map(|(v, _, _, _)| v.clone())
            .collect::<Vec<_>>();
        let mut menu = div()
            .id("landing-chooser")
            .accessibility_id("landing-chooser")
            .role(Role::Menu)
            .track_focus(&self.menu_focus)
            .track_scroll(&self.menu_scroll)
            .occlude()
            .absolute()
            .top(px(34.))
            .left_0()
            .w(px(if kind == Chooser::Agent { 248. } else { 265. }))
            .max_h(px(
                (f32::from(window.viewport_size().height) * 0.4).clamp(100., 360.)
            ))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(p.border)
            .bg(p.control)
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(2.))
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, w, cx| {
                let last = values.len().saturating_sub(1);
                match event.keystroke.key.as_str() {
                    "escape" | "tab" => {
                        view.menu = None;
                    }
                    "up" => {
                        view.menu_index = if view.menu_index == 0 {
                            last
                        } else {
                            view.menu_index - 1
                        };
                    }
                    "down" => {
                        view.menu_index = if view.menu_index >= last {
                            0
                        } else {
                            view.menu_index + 1
                        };
                    }
                    "home" => view.menu_index = 0,
                    "end" => view.menu_index = last,
                    "enter" | "space" => {
                        if let Some(value) = values.get(view.menu_index) {
                            view.activate_choice(kind, value.clone(), w, cx);
                        }
                    }
                    _ => return,
                }
                view.menu_scroll.scroll_to_item(view.menu_index);
                cx.stop_propagation();
                cx.notify();
            }));
        for (i, (value, label, reason, action)) in choices.into_iter().enumerate() {
            let id = format!("{prefix}{value}");
            let chosen = selected == Some(&value);
            let mark = match kind {
                Chooser::Agent => tile(&value, 16., &p).into_any_element(),
                Chooser::Project => icon("folder", 14., p.muted).into_any_element(),
                Chooser::Worktree => icon("git-branch", 14., p.muted).into_any_element(),
            };
            let remedy = match (action, zh) {
                ("signIn", true) => "登录",
                ("signIn", false) => "Sign in",
                ("install", true) => "安装…",
                ("install", false) => "Install…",
                (_, true) => "打开提供商设置",
                (_, false) => "Open provider settings",
            };
            menu = menu.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .accessibility_id(id)
                    .role(Role::MenuItem)
                    .aria_label(label.clone())
                    .min_h(px(32.))
                    .flex_none()
                    .py(px(3.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .when(chosen, |row| row.bg(p.fill_selected))
                    .when(
                        self.menu_index == i && self.menu_focus.is_focused(window),
                        |row| row.bg(p.fill_hover),
                    )
                    .cursor_pointer()
                    .hover(move |row| row.bg(p.fill_hover))
                    .on_click(cx.listener(move |view, _, w, cx| {
                        view.activate_choice(kind, value.clone(), w, cx)
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(mark)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .text_color(p.text)
                                    .child(label),
                            )
                            .when(!reason.is_empty(), |r| {
                                r.child(div().text_size(px(11.)).text_color(p.muted).child(reason))
                            })
                            .when(chosen, |r| r.child(icon("check", 14., p.primary))),
                    )
                    .when(action != "ready", |row| {
                        row.child(
                            div()
                                .pl(px(24.))
                                .text_size(px(11.5))
                                .text_color(p.primary)
                                .child(remedy),
                        )
                    }),
            );
        }
        menu.on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                view.menu = None;
                cx.notify();
            }))
            .into_any_element()
    }
}

fn ready_provider(store: &Store) -> Option<String> {
    store
        .providers
        .iter()
        .filter(|p| {
            !matches!(p.id.as_str(), "shell" | "custom")
                && crate::new_session::availability(p, false).1 == "ready"
        })
        .min_by_key(|p| p.id != "codex")
        .map(|p| p.id.clone())
}

impl Render for WorkbenchLanding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let store = self.store.read(cx);
        let zh = store.zh();
        if self
            .project
            .as_ref()
            .is_none_or(|id| !store.projects.iter().any(|p| &p.id == id))
        {
            self.project = store.projects.first().map(|p| p.id.clone());
            self.worktree = None;
        }
        let trees = self.project.as_ref().and_then(|id| store.trees.get(id));
        if let Some(trees) = trees
            && self
                .worktree
                .as_ref()
                .is_none_or(|path| !trees.iter().any(|t| !t.missing && &t.path == path))
        {
            self.worktree = trees.iter().find(|t| !t.missing).map(|t| t.path.clone());
        }
        if self.provider.is_none() {
            self.provider = ready_provider(store);
        }
        let project_name = self
            .project
            .as_ref()
            .and_then(|id| store.projects.iter().find(|project| &project.id == id))
            .map(|project| project.name.clone())
            .unwrap_or_else(|| {
                if zh {
                    "选择项目".into()
                } else {
                    "Choose project".into()
                }
            });
        let worktree_name = self
            .worktree
            .as_ref()
            .and_then(|path| {
                self.project
                    .as_ref()
                    .and_then(|project| store.trees.get(project))
                    .and_then(|trees| trees.iter().find(|tree| &tree.path == path))
                    .map(|tree| tree.branch.clone().unwrap_or_else(|| tree.path.clone()))
            })
            .unwrap_or_else(|| {
                if zh {
                    "选择目录".into()
                } else {
                    "Choose worktree".into()
                }
            });
        let provider_name = self
            .provider
            .as_ref()
            .and_then(|id| store.providers.iter().find(|provider| &provider.id == id))
            .map(|provider| provider.name.clone())
            .or_else(|| match self.provider.as_deref() {
                Some("shell") => Some("Shell".into()),
                Some("custom") => Some(if zh { "预设" } else { "Preset" }.into()),
                _ => None,
            })
            .unwrap_or_else(|| {
                if zh {
                    "选择 Agent".into()
                } else {
                    "Choose agent".into()
                }
            });
        let mut recent: Vec<_> = store
            .sessions
            .iter()
            .filter(|session| {
                store.page_visibility(session) == "active" && session.code_review.is_none()
            })
            .cloned()
            .collect();
        recent.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        if let Some(shell) = self.shell.upgrade() {
            let shell = shell.read(cx);
            recent.sort_by_key(|session| {
                shell
                    .recent_sessions
                    .iter()
                    .position(|id| id == &session.id)
                    .unwrap_or(usize::MAX)
            });
        }
        recent.truncate(5);
        let pending = store.inbox;
        let projects = store.projects.clone();
        let no_projects = projects.is_empty();
        let no_ready_provider = ready_provider(store).is_none();
        let remedies = ["install", "signIn"]
            .into_iter()
            .filter_map(|action| {
                store
                    .providers
                    .iter()
                    .find(|provider| crate::new_session::availability(provider, zh).1 == action)
                    .cloned()
                    .map(|provider| (action, provider))
            })
            .collect::<Vec<_>>();
        let worktrees_available = trees.is_some_and(|trees| trees.iter().any(|tree| !tree.missing));
        let detecting = store.providers.is_empty() && store.provider_issue.is_none();
        let enabled =
            self.provider.as_ref().is_some_and(|id| {
                matches!(id.as_str(), "shell" | "custom")
                    || self.store.read(cx).providers.iter().any(|p| {
                        &p.id == id && crate::new_session::availability(p, zh).1 == "ready"
                    })
            });
        let chooser = self.menu;
        let chat_mode = self.provider.as_ref().is_some_and(|id| {
            self.store
                .read(cx)
                .providers
                .iter()
                .any(|cap| &cap.id == id && cap.chat)
        });
        if self.draft_mode != Some((chat_mode, zh)) {
            self.draft_mode = Some((chat_mode, zh));
            let hint = match (chat_mode, zh) {
                (true, true) => "聊天草稿（可选）— 打开后由你点击发送…",
                (true, false) => "Chat draft (optional) — press Send after opening…",
                (false, true) => "会话标题（可选）",
                (false, false) => "Session title (optional)",
            };
            self.draft
                .update(cx, |d, cx| d.set_placeholder(hint, window, cx));
        }

        let composer = div()
            .id("landing-composer")
            .relative()
            .h(px(144.5))
            .flex_none()
            .px(px(16.))
            .pt(px(14.))
            .pb(px(12.))
            .gap(px(12.))
            .rounded(px(12.))
            .shadow(vec![BoxShadow {
                color: black().opacity(if p.dark { 0.18 } else { 0.07 }),
                offset: point(px(0.), px(5.)),
                blur_radius: px(18.),
                spread_radius: px(0.),
                inset: false,
            }])
            .bg(p.composer)
            .border_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(76.5))
                    .flex_none()
                    .pt(px(10.))
                    .px(px(12.))
                    .min_w_0()
                    .text_size(px(13.5))
                    .child(
                        Textarea::new(&self.draft)
                            .appearance(false)
                            .bordered(false)
                            .text_size(px(13.5)),
                    ),
            )
            .child(
                div()
                    .h(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        chip(
                            "landing-agent",
                            self.provider.clone().unwrap_or_else(|| "custom".into()),
                            provider_name,
                            p,
                            cx.listener(|this, _, w, cx| this.toggle_menu(Chooser::Agent, w, cx)),
                        )
                        .relative()
                        .when(chooser == Some(Chooser::Agent), |chip| {
                            chip.child(deferred(self.render_chooser(Chooser::Agent, window, cx)))
                        }),
                    )
                    .child(
                        chip(
                            "landing-project",
                            "folder".into(),
                            project_name,
                            p,
                            cx.listener(|this, _, w, cx| this.toggle_menu(Chooser::Project, w, cx)),
                        )
                        .relative()
                        .when(chooser == Some(Chooser::Project), |chip| {
                            chip.child(deferred(self.render_chooser(Chooser::Project, window, cx)))
                        }),
                    )
                    .child(
                        chip(
                            "landing-worktree",
                            "git-branch".into(),
                            worktree_name,
                            p,
                            cx.listener(move |this, _, w, cx| {
                                if worktrees_available {
                                    this.toggle_menu(Chooser::Worktree, w, cx);
                                }
                            }),
                        )
                        .relative()
                        .when(!worktrees_available, |chip| {
                            chip.opacity(0.5).cursor_default()
                        })
                        .when(chooser == Some(Chooser::Worktree), |chip| {
                            chip.child(deferred(self.render_chooser(Chooser::Worktree, window, cx)))
                        }),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("landing-create")
                            .accessibility_id("landing-create")
                            .role(Role::Button)
                            .aria_label(match (chat_mode, zh) {
                                (true, true) => "新建聊天",
                                (true, false) => "New chat",
                                (false, true) => "新建终端",
                                (false, false) => "New terminal",
                            })
                            .size(px(26.))
                            .rounded_full()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(enabled, |this| {
                                this.cursor_pointer()
                                    .bg(p.primary)
                                    .hover(move |style| style.bg(p.primary.opacity(0.86)))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.create(window, cx)),
                                    )
                            })
                            .when(!enabled, |this| this.bg(p.faint.opacity(0.4)).opacity(0.6))
                            .child(icon("chevron-right", 14., p.on_accent)),
                    ),
            );
        let content =
            div()
                .w(px(680.))
                .max_w_full()
                .flex_none()
                .my_auto()
                .pt(px(32.))
                .pb(px(32. + f32::from(window.viewport_size().height) * 0.08))
                .flex()
                .flex_col()
                .child(composer)
                .when(no_ready_provider && !detecting, |this| {
                    this.child(
                        div()
                            .mt(px(12.))
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(7.))
                            .bg(p.soft)
                            .border_1()
                            .border_color(p.border)
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("info", 14., p.warning))
                            .child(div().flex_1().text_size(px(12.)).text_color(p.text).child(
                                if zh {
                                    "没有可用的智能体。请安装或登录智能体。"
                                } else {
                                    "No agent is ready. Install or sign in to an agent."
                                },
                            ))
                            .flex_wrap()
                            .children(remedies.into_iter().map(|(action, provider)| {
                                let label = match (action, zh) {
                                    ("install", true) => "安装",
                                    ("install", false) => "Install",
                                    (_, true) => "登录",
                                    (_, false) => "Sign in",
                                };
                                readiness_button(action, label, p).on_click(cx.listener(
                                    move |view, _, w, cx| {
                                        view.provider_remedy(provider.clone(), w, cx);
                                    },
                                ))
                            }))
                            .child(
                                readiness_button(
                                    "landing-provider-settings",
                                    if zh {
                                        "打开提供商设置"
                                    } else {
                                        "Open provider settings"
                                    },
                                    p,
                                )
                                .on_click(cx.listener(
                                    |view, _, w, cx| {
                                        let _ = view.shell.update(cx, |shell, cx| {
                                            shell.open_settings("agents", w, cx)
                                        });
                                    },
                                )),
                            ),
                    )
                })
                .when(!recent.is_empty(), |this| {
                    this.child(
                        div()
                            .mt(px(26.))
                            .h(px(22.))
                            .px(px(8.))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.faint)
                            .flex()
                            .items_center()
                            .child(if zh { "最近" } else { "Recent" }),
                    )
                    .children(
                        recent.into_iter().map(|session| {
                            recent_row(session, &projects, self.shell.clone(), p, zh)
                        }),
                    )
                })
                .when(pending > 0, |this| {
                    let shell = self.shell.clone();
                    this.child(
                        div()
                            .id("landing-inbox")
                            .accessibility_id("landing-inbox")
                            .role(Role::Button)
                            .h(px(32.))
                            .mt(px(10.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .hover(move |style| style.bg(p.fill_hover))
                            .on_click(move |_, window, cx| {
                                let _ = shell.update(cx, |shell, cx| {
                                    shell.show_page(Page::Inbox, window, cx)
                                });
                            })
                            .child(div().size(px(7.)).rounded_full().bg(p.warning))
                            .child(div().flex_1().text_size(px(12.5)).text_color(p.text).child(
                                if zh {
                                    format!("{pending} 项需要你")
                                } else {
                                    format!("{pending} need your attention")
                                },
                            ))
                            .child(div().text_size(px(12.)).text_color(p.primary).child(if zh {
                                "查看全部"
                            } else {
                                "View all"
                            }))
                            .child(icon("chevron-right", 13., p.primary)),
                    )
                })
                .child({
                    let shell = self.shell.clone();
                    let open_project = shell.clone();
                    div()
                        .mt(px(18.))
                        .px(px(8.))
                        .h(px(18.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(
                            div()
                                .id("landing-all-terminals")
                                .accessibility_id("landing-all-terminals")
                                .role(Role::Button)
                                .tab_stop(true)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(p.text))
                                .child(if zh { "所有终端" } else { "All terminals" })
                                .on_click(move |_, w, cx| {
                                    let _ = shell
                                        .update(cx, |s, cx| s.show_page(Page::Terminals, w, cx));
                                }),
                        )
                        .when(no_projects, |row| {
                            row.child(
                                div()
                                    .id("landing-add-project")
                                    .accessibility_id("landing-add-project")
                                    .role(Role::Button)
                                    .tab_stop(true)
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(p.text))
                                    .child(if zh { "添加项目" } else { "Add project" })
                                    .on_click(move |_, w, cx| {
                                        let _ = open_project
                                            .update(cx, |s, cx| s.landing_add_project(w, cx));
                                    }),
                            )
                        })
                });
        div()
            .id("workbench-landing")
            .accessibility_id("workbench-landing")
            .role(Role::Group)
            .aria_label(if zh { "工作台" } else { "Workbench" })
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .px(px(24.))
            .bg(p.bg)
            .child(content)
    }
}

fn readiness_button(id: &'static str, label: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .accessibility_id(id)
        .role(Role::Button)
        .tab_stop(true)
        .h(px(26.))
        .px(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(p.border)
        .bg(p.control)
        .text_size(px(12.))
        .flex()
        .items_center()
        .cursor_pointer()
        .hover(move |row| row.bg(p.fill_hover))
        .child(label)
}

fn chip(
    id: &'static str,
    mark: String,
    label: String,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .accessibility_id(id)
        .role(Role::Button)
        .tab_stop(true)
        .aria_label(label.clone())
        .h(px(28.))
        .max_w(px(204.))
        .px(px(8.))
        .when(id == "landing-agent", |chip| {
            chip.min_w(px(95.)).font_weight(FontWeight::SEMIBOLD)
        })
        .when(id == "landing-project", |chip| chip.min_w(px(115.)))
        .rounded(px(7.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(p.text)
        .cursor_pointer()
        .hover(move |style| style.bg(p.fill_hover))
        .on_click(on_click)
        .child(if mark == "folder" || mark == "git-branch" {
            icon(&mark, 14., p.muted).into_any_element()
        } else {
            tile(&mark, 16., &p).into_any_element()
        })
        .child(div().min_w_0().truncate().child(label))
        .child(icon("chevron-down", 12., p.faint))
}

fn recent_row(
    session: threadterm_client::protocol::Session,
    projects: &[crate::sidebar::ProjectRow],
    shell: WeakEntity<Shell>,
    p: Palette,
    zh: bool,
) -> Stateful<Div> {
    let id = session.id.clone();
    let project = session
        .project_id
        .as_ref()
        .and_then(|id| projects.iter().find(|project| &project.id == id))
        .map(|project| project.name.clone())
        .unwrap_or_else(|| {
            if zh {
                "未归属".into()
            } else {
                "Unattributed".into()
            }
        });
    let (label, color) = status(&session, p, zh);
    div()
        .id(SharedString::from(format!("landing-recent-{}", session.id)))
        .accessibility_id(format!("landing-recent-{}", session.id))
        .role(Role::Button)
        .aria_label(session.title.clone())
        .tab_stop(true)
        .h(px(32.))
        .flex_none()
        .px(px(8.))
        .rounded(px(6.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .hover(move |style| style.bg(p.fill_hover))
        .on_click(move |_, window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.open_session(id.clone(), window, cx));
        })
        .child(tile(
            if session.mode == "terminal" {
                session.terminal_agent.as_deref().unwrap_or("shell")
            } else {
                &session.provider
            },
            16.,
            &p,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child(session.title),
        )
        .child(div().text_size(px(12.)).text_color(p.faint).child(format!(
            "{project} · {}",
            crate::pages::session_time(&session.updated_at, zh)
        )))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(color)
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(label),
        )
}

fn status(
    session: &threadterm_client::protocol::Session,
    p: Palette,
    zh: bool,
) -> (&'static str, Hsla) {
    if session.read_only {
        return (if zh { "只读" } else { "Read-only" }, p.muted);
    }
    match session.status.as_str() {
        "starting" => (if zh { "正在启动" } else { "Starting" }, p.running),
        "running" => (if zh { "运行中" } else { "Running" }, p.running),
        "idle" => (if zh { "空闲" } else { "Idle" }, p.running),
        "waiting" => (if zh { "等待中" } else { "Waiting" }, p.warning),
        "error" => (if zh { "错误" } else { "Error" }, p.danger),
        "interrupted" => (if zh { "已中断" } else { "Interrupted" }, p.warning),
        _ => (if zh { "已退出" } else { "Exited" }, p.muted),
    }
}

fn read_recents(root: &std::path::Path) -> Vec<String> {
    std::fs::read(root.join("recent-sessions.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .take(12)
        .collect()
}

pub(super) fn recent_sessions(store: &Entity<Store>, fixture: bool, cx: &App) -> Vec<String> {
    if fixture {
        return Vec::new();
    }
    store
        .read(cx)
        .browser_profile_root()
        .as_deref()
        .map(read_recents)
        .unwrap_or_default()
}

fn touch_recent(recent: &mut Vec<String>, id: &str) {
    recent.retain(|old| old != id);
    recent.insert(0, id.into());
    recent.truncate(8);
}

fn save_recent(root: &std::path::Path, id: &str) -> anyhow::Result<Vec<String>> {
    use std::io::Write;
    std::fs::create_dir_all(root)?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("recent-sessions.lock"))?;
    lock.lock()?;
    let mut recent = read_recents(root);
    touch_recent(&mut recent, id);
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(file.as_file_mut(), &recent)?;
    file.flush()?;
    file.persist(root.join("recent-sessions.json"))?;
    Ok(recent)
}

impl Shell {
    pub(crate) fn provider_remedy_form(
        &mut self,
        project: Option<String>,
        cwd: Option<String>,
        draft: String,
        provider: &threadterm_client::protocol::ProviderCapability,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<NewSession>> {
        if crate::new_session::availability(provider, self.zh).1 == "settings" {
            self.open_settings("agents", window, cx);
            return None;
        }
        self.landing_new_session(project, cwd, Some(provider.id.clone()), draft, window, cx);
        self.picker.clone()
    }

    pub(crate) fn catalog_sidebar_width(&self) -> f32 {
        if self.sidebar_collapsed || self.fullscreen {
            0.
        } else {
            244.
        }
    }

    pub(crate) fn sidebar_hidden(&self) -> bool {
        self.sidebar_collapsed
    }

    // ux-w2 · carry the active folder into the tab-bar draft.
    pub(super) fn new_session_in_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self
            .catalogue_scope
            .clone()
            .or_else(|| self.panel_scope(cx));
        let (project_id, worktree_path) = scope
            .map(|scope| (Some(scope.project_id), scope.worktree_path))
            .unwrap_or_default();
        self.open_new_draft(
            crate::new_session::DraftScope {
                project_id,
                worktree_path,
                ..Default::default()
            },
            window,
            cx,
        );
    }

    pub(super) fn remember_session(&mut self, id: &str, cx: &App) {
        if self.fixture || self.store.read(cx).session(id).is_none() {
            return;
        }
        if let Some(root) = self.store.read(cx).browser_profile_root()
            && let Ok(updated) = save_recent(&root, id)
        {
            self.recent_sessions = updated;
        } else {
            touch_recent(&mut self.recent_sessions, id);
        }
    }

    pub(super) fn landing_header(&self, caption: Div, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        div()
            .h(px(46.))
            .flex_none()
            .flex()
            .items_center()
            .pl(px(14.))
            .bg(p.bg)
            .border_b_1()
            .border_color(p.border)
            .window_control_area(WindowControlArea::Drag)
            .when(self.sidebar_collapsed, |bar| {
                bar.child(
                    crate::icon_button("show-sidebar", "panel-left", &p).on_click(cx.listener(
                        |s, _, _, cx| {
                            s.sidebar_collapsed = false;
                            cx.notify();
                        },
                    )),
                )
            })
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if self.zh { "工作台" } else { "Workbench" }),
            )
            .child(caption)
    }

    // parity-p4: creation defaults from the Workbench, with an unsent draft.
    pub(crate) fn landing_new_session(
        &mut self,
        project: Option<String>,
        cwd: Option<String>,
        provider: Option<String>,
        draft: String,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (store, shell) = (self.store.clone(), cx.weak_entity());
        self.picker = Some(cx.new(|_| {
            NewSession::landing(
                store,
                shell,
                self.p,
                self.zh,
                project,
                cwd,
                provider,
                Some(draft),
            )
        }));
        cx.notify();
    }

    // parity-p4: a completed request belongs to the exact form that submitted it.
    pub(crate) fn created_if_picker(&mut self, form: EntityId, id: String, cx: &mut Context<Self>) {
        if crate::new_session::should_open_created(
            self.picker.as_ref().map(|picker| picker.entity_id()),
            form,
        ) {
            self.created(id, cx);
        } else {
            self.created_notices.push((id, None));
            cx.notify();
        }
    }

    /// Keeps the landing's empty project state on the same creation flow as the sidebar.
    pub(crate) fn landing_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shell = cx.weak_entity();
        self.project_form = Some(cx.new(|cx| {
            crate::machines::ProjectForm::new(self.store.clone(), shell, self.p, window, cx)
        }));
        cx.notify();
    }
}

pub(super) fn show_sidebar(p: Palette, cx: &mut Context<Shell>) -> impl IntoElement {
    div().absolute().left(px(8.)).top(px(8.)).child(
        crate::icon_button("show-sidebar", "panel-left", &p).on_click(cx.listener(
            |s, _, _, cx| {
                s.sidebar_collapsed = false;
                cx.notify();
            },
        )),
    )
}

#[cfg(test)]
mod recent_tests {
    use super::{read_recents, save_recent};
    #[test]
    fn recent_files_merge_windows_without_duplicating_session_ids() {
        let root = tempfile::tempdir().unwrap();
        for n in 0..10 {
            save_recent(root.path(), &n.to_string()).unwrap();
        }
        save_recent(root.path(), "6").unwrap();
        assert_eq!(
            read_recents(root.path()),
            ["6", "9", "8", "7", "5", "4", "3", "2"]
        );
    }
}

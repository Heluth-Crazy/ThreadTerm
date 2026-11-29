use super::*;
use gpui_kit::component::input::InputEvent;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Menu {
    Machine,
    Project,
    Branch,
    Agent,
    Model,
    Permission,
}

impl Menu {
    fn id(self) -> &'static str {
        match self {
            Self::Machine => "draft-machine",
            Self::Project => "draft-project",
            Self::Branch => "draft-branch",
            Self::Agent => "draft-agent",
            Self::Model => "draft-model",
            Self::Permission => "draft-permission",
        }
    }
}

#[derive(Default)]
pub(super) struct FormState {
    embedded: bool,
    focus_on_return: bool,
    pub(super) awaiting_external_install: bool,
    menu: Option<Menu>,
    active: usize,
    triggers: HashMap<Menu, FocusHandle>,
    menu_focus: Option<FocusHandle>,
    scroll: ScrollHandle,
    seeded: Option<String>,
    editor_events: Option<Subscription>,
}

#[derive(Clone)]
struct Choice {
    value: String,
    label: String,
    selected: bool,
    suffix: Option<String>,
    option_id: Option<String>,
}

impl Choice {
    fn new(value: &str, label: &str, selected: bool) -> Self {
        Self {
            value: value.to_owned(),
            label: label.to_owned(),
            selected,
            suffix: None,
            option_id: None,
        }
    }
}

fn button(id: impl Into<SharedString>, label: &str, p: Palette, enabled: bool) -> Stateful<Div> {
    let id = id.into();
    let primary = id.as_str() == "draft-send-start";
    div()
        .id(id.clone())
        .accessibility_id(id)
        .role(Role::Button)
        .aria_label(label.to_owned())
        .focusable()
        .tab_stop(enabled)
        .h(px(28.))
        .px(px(8.))
        .rounded(px(7.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .text_size(px(12.5))
        .when(enabled, |b| {
            b.cursor_pointer()
                .hover(move |s| s.bg(if primary { p.primary.opacity(0.9) } else { p.fill_hover }))
                .active(move |s| s.bg(if primary { p.primary.opacity(0.78) } else { p.fill_selected }))
                .focus_visible(move |s| s.border_2().border_color(p.primary))
        })
        .when(!enabled, |b| b.opacity(0.6))
}

impl NewSession {
    pub(crate) fn resume_draft(&mut self, cx: &mut Context<Self>) {
        self.form.focus_on_return = true;
        cx.notify();
    }

    pub(crate) fn focus_project(&self, window: &mut Window, cx: &mut App) {
        if let Some(trigger) = self.form.triggers.get(&Menu::Project) {
            trigger.focus(window, cx);
        }
    }

    pub(crate) fn set_embedded(&mut self) {
        self.form.embedded = true;
    }
    pub(crate) fn set_initial_text(&mut self, text: String) {
        self.draft = Some(text);
    }
    pub(crate) fn set_colors(&mut self, p: Palette, zh: bool, cx: &mut Context<Self>) {
        if self.p != p || self.zh != zh {
            self.p = p;
            self.zh = zh;
            cx.notify();
        }
    }

    fn t<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        if self.zh { zh } else { en }
    }

    fn choices(&self, menu: Menu, cx: &App) -> Vec<Choice> {
        let store = self.store.read(cx);
        let provider = self.preferred_provider.as_deref();
        match menu {
            Menu::Machine => {
                let Some(shell) = self.shell.upgrade() else {
                    return Vec::new();
                };
                let shell = shell.read(cx);
                let current = shell.machine.as_ref().map_or("local", |m| m.id.as_str());
                let mut rows = vec![Choice::new(
                    "local",
                    self.t("本机", "Local"),
                    current == "local",
                )];
                if let Some(hub) = &shell.computers {
                    rows.extend(
                        hub.read(cx)
                            .entries()
                            .iter()
                            .map(|m| Choice::new(&m.id, &m.name, m.id == current)),
                    );
                }
                rows
            }
            Menu::Project => store
                .projects
                .iter()
                .map(|p| Choice::new(&p.id, &p.name, self.project.as_ref() == Some(&p.id)))
                .chain(std::iter::once(Choice::new(
                    "",
                    self.t("添加项目…", "Add project…"),
                    false,
                )))
                .collect(),
            Menu::Branch => {
                let Some(project) = store
                    .projects
                    .iter()
                    .find(|p| Some(&p.id) == self.project.as_ref())
                else {
                    return Vec::new();
                };
                let selected =
                    crate::sidebar::canonical(self.cwd.as_deref().unwrap_or(&project.path));
                let mut rows: Vec<_> = store
                    .trees
                    .get(&project.id)
                    .into_iter()
                    .flatten()
                    .filter(|t| !t.missing)
                    .map(|t| {
                        Choice::new(
                            &t.path,
                            t.branch.as_deref().unwrap_or(&t.path),
                            crate::sidebar::canonical(&t.path) == selected,
                        )
                    })
                    .collect();
                let missing_selected = self.cwd.as_ref().and_then(|cwd| {
                    store.trees.get(&project.id).and_then(|trees| trees.iter().find(|tree| tree.missing && crate::sidebar::canonical(&tree.path) == crate::sidebar::canonical(cwd)))
                });
                if let Some(tree) = missing_selected {
                    let mut missing = Choice::new(&tree.path, tree.branch.as_deref().unwrap_or(&tree.path), true);
                    missing.suffix = Some(self.t("分支不可用", "Branch unavailable").into());
                    rows.insert(0, missing);
                } else if !rows.iter().any(|r| r.selected) && self.cwd.is_none() {
                    let path = self.cwd.as_deref().unwrap_or(&project.path);
                    rows.insert(
                        0,
                        Choice::new(
                            path,
                            if project.git {
                                path
                            } else {
                                self.t("项目目录", "Project folder")
                            },
                            true,
                        ),
                    );
                }
                rows
            }
            Menu::Agent => {
                let mut rows: Vec<_> = store
                    .providers
                    .iter()
                    .filter(|cap| !matches!(cap.id.as_str(), "custom" | "shell"))
                    .map(|cap| {
                        let (reason, action) = availability(cap, self.zh);
                        let mut choice =
                            Choice::new(&cap.id, &cap.name, provider == Some(cap.id.as_str()));
                        if action != "ready" {
                            let action = match action {
                                "signIn" => self.t("登录", "Sign in"),
                                "install" => self.t("安装", "Install"),
                                _ => self.t("设置", "Settings"),
                            };
                            choice.suffix = Some(format!("{reason}  ·  {action}"));
                        }
                        choice
                    })
                    .collect();
                rows.sort_by_key(|r| r.suffix.is_some());
                rows.push(Choice::new(
                    "shell",
                    self.t("终端", "Terminal"),
                    provider == Some("shell"),
                ));
                rows.push(Choice::new(
                    "group",
                    self.t("群聊", "Group chat"),
                    provider == Some("group"),
                ));
                rows
            }
            Menu::Model | Menu::Permission => {
                let options = self.draft_options();
                let rows = if menu == Menu::Model {
                    [options.model(), None]
                } else {
                    [options.permission(), None]
                };
                rows.into_iter()
                    .flatten()
                    .flat_map(|row| {
                        row.choices.iter().map(move |choice| {
                            let mut r = Choice::new(
                                &choice.value,
                                &choice.localized_label(self.zh),
                                choice.value == row.value,
                            );
                            r.option_id = Some(row.id.clone());
                            r
                        })
                    })
                    .collect()
            }
        }
    }

    fn close_menu(&mut self, restore: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.form.menu.take() {
            if restore && let Some(trigger) = self.form.triggers.get(&menu) {
                trigger.focus(w, cx);
            }
            cx.notify();
        }
    }

    fn pick(&mut self, menu: Menu, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.pending_created.is_some() {
            return;
        }
        if let Some(id) = &choice.option_id {
            self.select_draft_option(id, &choice.value, cx);
            if menu == Menu::Permission {
                self.close_menu(true, w, cx);
            }
            return;
        }
        self.close_menu(true, w, cx);
        self.error = None;
        match menu {
            Menu::Machine if !choice.selected => {
                let text = self
                    .draft_input
                    .as_ref()
                    .map(|d| d.read(cx).value().to_string())
                    .unwrap_or_default();
                let scope = DraftScope {
                    machine: Some(choice.value.clone()),
                    agent: self.preferred_provider.clone(),
                    ..Default::default()
                };
                let hub = self
                    .shell
                    .upgrade()
                    .and_then(|s| s.read(cx).computers.clone());
                if let Some(hub) = hub {
                    let action = crate::machines::Action::Draft(scope, text);
                    match hub.update(cx, |h, cx| h.open(&choice.value, action, cx)) {
                        Ok(()) if !self.form.embedded => {
                            let _ = self.shell.update(cx, |s, cx| s.close_picker(cx));
                        }
                        Err(error) => self.error = Some(error.to_string()),
                        _ => {}
                    }
                }
            }
            Menu::Project if choice.value.is_empty() => {
                let _ = self.shell.update(cx, |s, cx| s.landing_add_project(w, cx));
            }
            Menu::Project => {
                if self.project.as_ref() != Some(&choice.value) {
                    self.project = Some(choice.value);
                    self.cwd = None;
                }
            }
            Menu::Branch => self.cwd = Some(choice.value),
            Menu::Agent => {
                self.form.seeded = Some(choice.value.clone());
                self.select_provider(choice.value.clone(), cx);
                let cap = self
                    .store
                    .read(cx)
                    .providers
                    .iter()
                    .find(|p| p.id == choice.value)
                    .cloned();
                if let Some(cap) = cap.filter(|c| availability(c, self.zh).1 != "ready") {
                    self.remedy(&cap, w, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn menu_list(&self, menu: Menu, rows: &[Choice], cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let mut list = div()
            .id("draft-choice-list")
            .accessibility_id("draft-choice-list")
            .role(Role::ListBox)
            .occlude()
            .w(px(if menu == Menu::Agent { 284. } else { 246. }))
            .flex()
            .flex_col()
            .p(px(4.))
            .rounded(px(9.))
            .bg(p.control)
            .border_1()
            .border_color(p.border)
            .shadow_md()
            .when_some(self.form.menu_focus.as_ref(), |el, h| el.track_focus(h))
            .on_mouse_down_out(cx.listener(|s, _, w, cx| s.close_menu(false, w, cx)))
            .capture_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                let choices = s.choices(menu, cx);
                let n = choices.len();
                match event.keystroke.key.as_str() {
                    "escape" => s.close_menu(true, w, cx),
                    "left" | "right" if menu == Menu::Model => {
                        if let Some(row) = s.draft_options().thinking() {
                            let id = row.id.clone();
                            let choices = row.choices.clone();
                            if !choices.is_empty() {
                                let at = choices.iter().position(|choice| choice.value == row.value).unwrap_or(0);
                                let next = if event.keystroke.key == "left" { (at + choices.len() - 1) % choices.len() } else { (at + 1) % choices.len() };
                                s.select_draft_option(&id, &choices[next].value, cx);
                            }
                        }
                    }
                    "up" if n > 0 => s.form.active = (s.form.active + n - 1) % n,
                    "down" if n > 0 => s.form.active = (s.form.active + 1) % n,
                    "home" => s.form.active = 0,
                    "end" => s.form.active = n.saturating_sub(1),
                    "enter" | "space" => {
                        if let Some(c) = choices.get(s.form.active) {
                            s.pick(menu, c.clone(), w, cx);
                        }
                    }
                    _ => return,
                }
                if s.form.menu.is_some() {
                    s.form.scroll.scroll_to_item(s.form.active);
                }
                cx.stop_propagation();
                cx.notify();
            }));
        if menu == Menu::Model {
            if let Some(effort) = self.draft_options().thinking() {
                let option_id = effort.id.clone();
                let selected = effort.value.clone();
                let mut segmented = div()
                    .px(px(7.))
                    .pt(px(6.))
                    .pb(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(11.)).text_color(p.muted).child(effort.localized_name(self.zh)));
                let choices = effort.choices.clone();
                segmented = segmented.child(div().flex().gap(px(3.)).children(choices.into_iter().map(|choice| {
                    let option_id = option_id.clone();
                    let value = choice.value.clone();
                    let label = choice.localized_label(self.zh);
                    let active = value == selected;
                    div().id(SharedString::from(format!("draft-effort-{value}"))).accessibility_id(format!("draft-effort-{value}"))
                        .role(Role::Button).aria_label(label.clone()).focusable().tab_stop(true).focus_visible(move |s| s.border_2().border_color(p.primary)).h(px(26.)).px(px(7.)).rounded(px(6.))
                        .text_size(px(11.5)).cursor_pointer().bg(if active { p.fill_selected } else { p.soft })
                        .hover(move |el| el.bg(p.fill_hover)).active(move |el| el.bg(p.fill_selected))
                        .child(label).on_click(cx.listener(move |s, _, _, cx| s.select_draft_option(&option_id, &value, cx)))
                })));
                list = list.child(segmented).child(div().h(px(1.)).mx(px(7.)).bg(p.border));
            }
        }
        let mut choices_list = div().id("draft-menu-options").max_h(px(236.)).overflow_y_scroll().track_scroll(&self.form.scroll);
        for (i, choice) in rows.iter().cloned().enumerate() {
            let id = format!("{}-item-{i}", menu.id());
            let selected = choice.selected;
            let text = choice.label.clone();
            let suffix = choice.suffix.clone();
            let glyph = if menu == Menu::Agent && choice.value != "group" {
                Some(tile(&choice.value, 15., &p))
            } else {
                None
            };
            choices_list = choices_list.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .accessibility_id(id)
                    .role(Role::ListBoxOption)
                    .aria_label(text.clone())
                    .aria_selected(selected)
                    .h(px(30.))
                    .flex_none()
                    .px(px(7.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .when(i == self.form.active, |el| el.bg(p.fill_selected))
                    .hover(move |el| el.bg(p.fill_hover))
                    .active(move |el| el.bg(p.fill_selected))
                    .when_some(glyph, |el, t| el.child(t))
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .when_some(suffix, |el, s| {
                        el.child(div().text_size(px(11.5)).text_color(p.muted).child(s))
                    })
                    .when(selected, |el| el.child(icon("check", 13., p.primary)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.pick(menu, choice.clone(), w, cx);
                    })),
            );
        }
        list.child(choices_list).with_animation(
            "draft-menu-in",
            Animation::new(std::time::Duration::from_millis(120)),
            |el, v| el.opacity(v),
        )
        .into_any_element()
    }

    fn chip(
        &mut self,
        menu: Menu,
        glyph: &str,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let rows = self.choices(menu, cx);
        let mut labels = rows
            .iter()
            .filter(|r| r.selected)
            .map(|r| r.label.clone())
            .collect::<Vec<_>>();
        let effort = (menu == Menu::Model).then(|| self.options.thinking()).flatten();
        if let Some(row) = effort && let Some(choice) = row.choices.iter().find(|choice| choice.value == row.value) {
            labels.push(choice.localized_label(self.zh));
        }
        let label = labels.join(" · ");
        let missing = label.is_empty();
        let unavailable_branch = menu == Menu::Branch && self.selected_branch_is_missing(cx);
        let label = if missing { placeholder } else { label.as_str() };
        let enabled = !self.busy && self.pending_created.is_none() && (!rows.is_empty() || effort.is_some_and(|row| !row.choices.is_empty()));
        let focus = self
            .form
            .triggers
            .entry(menu)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let open = self.form.menu == Some(menu);
        let unavailable = (!enabled && matches!(menu, Menu::Model | Menu::Permission)).then(|| {
            self.options.unavailable_reason(self.zh).unwrap_or_else(|| {
                self.t(
                    "智能体当前未提供此选项",
                    "The agent has no choices available",
                )
                .into()
            })
        });
        let control = button(menu.id(), label, p, enabled)
            .track_focus(&focus)
            .bg(p.soft)
            .max_w(px(if menu == Menu::Model { 200. } else { 170. }))
            .when(
                (missing && matches!(menu, Menu::Project | Menu::Agent)) || unavailable_branch,
                |el| el.border_1().border_color(p.warning),
            )
            .when_some(unavailable, |el, text| {
                el.tooltip(move |w, cx| crate::tooltip(text.clone(), w, cx))
            })
            .child(
                if menu == Menu::Agent
                    && !missing
                    && self.preferred_provider.as_deref() != Some("group")
                {
                    tile(
                        self.preferred_provider.as_deref().unwrap_or("shell"),
                        15.,
                        &p,
                    )
                    .into_any_element()
                } else {
                    icon(glyph, 13., p.muted).into_any_element()
                },
            )
            .child(div().min_w_0().truncate().child(label.to_owned()))
            .child(icon("chevron-down", 11., p.muted))
            .when(enabled, |el| {
                el.on_click(cx.listener(move |s, _, w, cx| {
                    if s.form.menu == Some(menu) {
                        s.close_menu(true, w, cx);
                        return;
                    }
                    s.form.active = s
                        .choices(menu, cx)
                        .iter()
                        .position(|r| r.selected)
                        .unwrap_or(0);
                    s.form.scroll = ScrollHandle::new();
                    s.form.scroll.scroll_to_item(s.form.active);
                    s.form.menu = Some(menu);
                    s.form
                        .menu_focus
                        .get_or_insert_with(|| cx.focus_handle())
                        .focus(w, cx);
                    cx.notify();
                }))
            });
        let popup = open.then(|| self.menu_list(menu, &rows, cx));
        div()
            .flex_none()
            .relative()
            .child(control)
            .when_some(popup, |el, list| {
                el.child(deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .offset(point(px(0.), px(30.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(list),
                ))
            })
            .into_any_element()
    }

    fn submit(&mut self, send: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.form.menu.is_some() {
            return;
        }
        let Some(agent) = self.preferred_provider.clone() else {
            return;
        };
        if self.selected_branch_is_missing(cx) {
            self.error = Some(self.t("所选分支不可用，请选择其他分支。", "The selected branch is unavailable. Choose another branch.").into());
            cx.notify();
            return;
        }
        if self.project.is_none()
            || (agent != "group"
                && agent != "shell"
                && !self
                    .store
                    .read(cx)
                    .providers
                    .iter()
                    .any(|cap| cap.id == agent && availability(cap, self.zh).1 == "ready"))
        {
            return;
        }
        if agent == "group" {
            let Some(project) = &self.project else { return };
            let cwd = self
                .cwd
                .clone()
                .or_else(|| {
                    self.store
                        .read(cx)
                        .projects
                        .iter()
                        .find(|p| &p.id == project)
                        .map(|p| p.path.clone())
                })
                .unwrap_or_default();
            let _ = self.shell.update(cx, |s, cx| {
                s.group_form(
                    crate::group::FormTarget::Create { source: None },
                    Some(project.clone()),
                    cwd,
                    w,
                    cx,
                )
            });
        } else if send {
            if self
                .draft_input
                .as_ref()
                .is_some_and(|d| !d.read(cx).value().trim().is_empty())
            {
                self.send_and_start(cx);
            }
        } else {
            self.create(agent, cx);
        }
    }

    fn selected_branch_is_missing(&self, cx: &App) -> bool {
        let (Some(project), Some(cwd)) = (&self.project, &self.cwd) else { return false };
        self.store.read(cx).trees.get(project).is_some_and(|trees| {
            trees.iter().any(|tree| tree.missing && crate::sidebar::canonical(&tree.path) == crate::sidebar::canonical(cwd))
        })
    }
}

impl Render for NewSession {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        if self.draft_input.is_none() {
            let placeholder = self.t(
                "告诉智能体你想做什么…",
                "What would you like the agent to do?",
            );
            let editor = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder(placeholder)
                    .auto_grow(4, 7)
                    .submit_on_enter(true)
            });
            if let Some(text) = &self.draft {
                editor.update(cx, |d, cx| d.set_value(text.clone(), window, cx));
            }
            self.form.editor_events =
                Some(
                    cx.subscribe_in(&editor, window, |s, _, event: &InputEvent, w, cx| {
                        if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                            s.submit(true, w, cx);
                        }
                        cx.notify();
                    }),
                );
            cx.observe_window_activation(window, |form, window, cx| {
                if window.is_window_active() && std::mem::take(&mut form.form.awaiting_external_install) {
                    form.refresh_providers(cx);
                }
            }).detach();
            self.draft_input = Some(editor.clone());
            let focus = editor.read(cx).focus_handle(cx);
            cx.on_focus(&focus, window, |_, _, cx| cx.notify()).detach();
            cx.on_blur(&focus, window, |_, _, cx| cx.notify()).detach();
            if self
                .shell
                .upgrade()
                .and_then(|s| s.read(cx).visible_draft(cx))
                .is_some_and(|d| d.entity_id() == cx.entity_id())
            {
                focus.focus(window, cx);
            }
        }
        let draft = self.draft_input.clone().unwrap();
        if std::mem::take(&mut self.form.focus_on_return) {
            draft.read(cx).focus_handle(cx).focus(window, cx);
        }
        if self.preferred_provider.is_none() {
            self.preferred_provider = self
                .store
                .read(cx)
                .providers
                .iter()
                .find(|cap| cap.chat && availability(cap, zh).1 == "ready")
                .map(|c| c.id.clone());
        }
        if let Some(provider) = self.preferred_provider.clone()
            && self.form.seeded.as_ref() != Some(&provider)
        {
            self.form.seeded = Some(provider.clone());
            self.select_provider(provider, cx);
        }
        let provider = self.preferred_provider.as_deref().unwrap_or("");
        let group = provider == "group";
        let terminal = provider == "shell"
            || self
                .store
                .read(cx)
                .providers
                .iter()
                .any(|c| c.id == provider && !c.chat && c.terminal);
        let chat = !group && !terminal;
        let ready = group
            || provider == "shell"
            || self
                .store
                .read(cx)
                .providers
                .iter()
                .any(|c| c.id == provider && availability(c, zh).1 == "ready");
        let enabled = self.project.is_some() && !self.selected_branch_is_missing(cx) && ready && !self.busy;
        // An unknown receipt may already represent an admitted turn. Preserve the
        // draft and direct the user through the blank chat instead of submitting it
        // again under a fresh identity.
        let can_send = enabled
            && chat
            && !self.initial_send_uncertain
            && !draft.read(cx).value().trim().is_empty();
        let focused = draft.read(cx).focus_handle(cx).is_focused(window);
        let mut location = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(p.muted)
            .child(self.t("位置", "Location"))
            .child(self.chip(Menu::Machine, "monitor", self.t("本机", "Local"), cx))
            .child("/")
            .child(self.chip(
                Menu::Project,
                "folder",
                self.t("选择项目", "Choose project"),
                cx,
            ))
            .child("/")
            .child(self.chip(
                Menu::Branch,
                "git-branch",
                self.t("选择分支", "Choose branch"),
                cx,
            ));
        location =
            location.child(self.chip(Menu::Agent, "bot", self.t("选择智能体", "Choose agent"), cx));
        let mut actions = div().flex().flex_wrap().items_center().gap(px(6.));
        if chat {
            actions = actions
                .child(self.chip(
                    Menu::Model,
                    "sliders-horizontal",
                    self.t("模型 · 强度", "Model · effort"),
                    cx,
                ))
                .child(self.chip(
                    Menu::Permission,
                    "shield",
                    self.t("权限", "Permissions"),
                    cx,
                ));
        }
        let blank = if group {
            self.t("开始群聊", "Start group chat")
        } else if terminal {
            self.t("打开终端", "Open terminal")
        } else {
            self.t("打开空白聊天", "Open blank chat")
        };
        let send = self.t("发送并开始 ⏎", "Send and start ⏎");
        actions = actions.child(div().flex_1()).child(
            button("draft-open-blank", blank, p, enabled)
                .child(blank)
                .when(enabled, |b| {
                    b.on_click(cx.listener(|s, _, w, cx| s.submit(false, w, cx)))
                }),
        );
        if chat {
            actions = actions.child(
                button("draft-send-start", send, p, can_send)
                    .bg(p.primary)
                    .text_color(p.on_accent)
                    .child(send)
                    .when(can_send, |b| {
                        b.on_click(cx.listener(|s, _, w, cx| s.submit(true, w, cx)))
                    }),
            );
        }
        let existing = self.t("打开已有会话", "Open an existing session");
        let shell = self.shell.clone();
        let close = self.shell.clone();
        let embedded = self.form.embedded;
        let card = div()
            .id("new-session-form")
            .accessibility_id("new-session-form")
            .role(if embedded { Role::Group } else { Role::Dialog })
            .w_full()
            .max_w(px(680.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_color(p.text)
            .when(!embedded, |card| {
                card.w(px(
                    (f32::from(window.viewport_size().width) - 40.).clamp(280., 680.)
                ))
                .px(px(28.))
                .py(px(26.))
                .bg(p.raised)
                .border_1()
                .border_color(p.border)
                .rounded(px(12.))
                .shadow_lg()
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.t("新会话", "New session")),
                    )
                    .when(!embedded, |bar| {
                        bar.child(
                            button("new-session-close", self.t("关闭", "Close"), p, true)
                                .child(icon("x", 14., p.muted))
                                .on_click(move |_, _, cx| {
                                    let _ = close.update(cx, |s, cx| s.close_picker(cx));
                                }),
                        )
                    }),
            )
            .child(location)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(10.))
                    .bg(p.composer)
                    .border_1()
                    .border_color(if focused { p.primary } else { p.border })
                    .when(focused, |el| {
                        el.shadow(vec![BoxShadow {
                            color: p.primary.opacity(0.18),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(2.),
                            inset: false,
                        }])
                    })
                    .when(!group, |el| {
                        el.child(
                            div().min_h(px(96.)).child(
                                Textarea::new(&draft)
                                    .appearance(false)
                                    .bordered(false)
                                    .disabled(self.busy || self.pending_created.is_some())
                                    .accessibility_id("new-session-message"),
                            ),
                        )
                    })
                    .child(actions),
            )
            .when_some(self.error.clone(), |el, err| {
                el.child(div().text_size(px(12.)).text_color(p.danger).child(err))
            })
            .child(
                div().flex().child(
                    button("draft-open-existing", existing, p, true)
                        .text_color(p.primary)
                        .child(existing)
                        .on_click(move |_, w, cx| {
                            let _ = shell.update(cx, |s, cx| s.pick_session(w, cx));
                        }),
                ),
            );
        if embedded {
            card.into_any_element()
        } else {
            card.with_animation(
                "draft-card-in",
                Animation::new(std::time::Duration::from_millis(120)),
                |el, v| el.opacity(v),
            )
            .into_any_element()
        }
    }
}

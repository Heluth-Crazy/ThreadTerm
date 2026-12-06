use super::*;
use crate::chat::model_menu;
use gpui_kit::component::input::InputEvent;
use gpui_kit::base::Button;
use std::collections::HashMap;
use threadterm_mac as mac;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Menu {
    Machine,
    Project,
    Branch,
    Agent,
}

impl Menu {
    fn id(self) -> &'static str {
        match self {
            Self::Machine => "draft-machine",
            Self::Project => "draft-project",
            Self::Branch => "draft-branch",
            Self::Agent => "draft-agent",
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
    keyboard_active: bool,
    triggers: HashMap<Menu, FocusHandle>,
    menu_triggers: HashMap<Menu, mac::MenuTrigger>,
    menu_focus: Option<FocusHandle>,
    scroll: ScrollHandle,
    pub(super) seeded: Option<String>,
    pub(super) model_menu: model_menu::State,
    model_open: bool,
    compact_model: bool,
    editor_events: Option<Subscription>,
}

#[derive(Clone)]
struct Choice {
    value: String,
    label: String,
    selected: bool,
    suffix: Option<String>,
}

impl Choice {
    fn new(value: &str, label: &str, selected: bool) -> Self {
        Self {
            value: value.to_owned(),
            label: label.to_owned(),
            selected,
            suffix: None,
        }
    }
}

fn menu_row_index(menu: Menu, choices: &[Choice], choice: usize) -> usize {
    choice + if menu != Menu::Agent || choice == 0 {
        0
    } else if choices.get(choice).is_some_and(|row| row.value == "shell") && choice > 1 {
        2
    } else {
        1
    }
}

fn button(id: impl Into<SharedString>, label: &str, p: Palette, enabled: bool) -> Button {
    let id = id.into();
    let kind = if matches!(id.as_str(), "draft-send-start" | "group-create-send") {
        mac::ButtonKind::Primary
    } else {
        mac::ButtonKind::Default
    };
    mac::style_button(Button::new(id.clone()), p.into(), kind)
        .accessibility_id(id)
        .accessibility_label(label.to_owned())
        .styles(|s| s.disabled(|s| s.opacity(0.45)))
        .disabled(!enabled)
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
                            &t.branch.clone().unwrap_or_else(|| crate::shell::menus::display_path(&t.path)),
                            crate::sidebar::canonical(&t.path) == selected,
                        )
                    })
                    .collect();
                let missing_selected = self.cwd.as_ref().and_then(|cwd| {
                    store.trees.get(&project.id).and_then(|trees| trees.iter().find(|tree| tree.missing && crate::sidebar::canonical(&tree.path) == crate::sidebar::canonical(cwd)))
                });
                if let Some(tree) = missing_selected {
                    let mut missing = Choice::new(&tree.path, &tree.branch.clone().unwrap_or_else(|| crate::shell::menus::display_path(&tree.path)), true);
                    missing.suffix = Some(self.t("分支不可用", "Branch unavailable").into());
                    rows.insert(0, missing);
                } else if !rows.iter().any(|r| r.selected) && self.cwd.is_none() {
                    let path = self.cwd.as_deref().unwrap_or(&project.path);
                    rows.insert(
                        0,
                        Choice::new(
                            path,
                            &if project.git {
                                crate::shell::menus::display_path(path)
                            } else {
                                self.t("项目目录", "Project folder").to_owned()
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
                let mut group = Choice::new(
                    "group",
                    self.t("群聊", "Group chat"),
                    provider == Some("group"),
                );
                group.suffix = Some(self.t("多个智能体一起", "Work with several agents").into());
                rows.insert(0, group);
                rows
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
                if choice.value == "group" {
                    self.enter_group(w, cx);
                    return;
                }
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
        let list = mac::menu(p.into())
            .id("draft-choice-list")
            .accessibility_id("draft-choice-list")
            .role(Role::ListBox)
            .w(px(if menu == Menu::Agent { 284. } else { 246. }))
            .when_some(self.form.menu_focus.as_ref(), |el, h| el.track_focus(h))
            .on_mouse_down_out(cx.listener(move |s, event: &MouseDownEvent, w, cx| {
                if !s.form.menu_triggers.get(&menu).and_then(mac::MenuTrigger::bounds)
                    .is_some_and(|bounds| bounds.contains(&event.position))
                {
                    s.close_menu(false, w, cx);
                }
            }))
            .capture_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                let choices = s.choices(menu, cx);
                let n = choices.len();
                match event.keystroke.key.as_str() {
                    "escape" => s.close_menu(true, w, cx),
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
                    s.form.keyboard_active = true;
                    s.form.scroll.scroll_to_item(menu_row_index(menu, &choices, s.form.active));
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let mut choices_list = div()
            .id("draft-menu-options")
            .max_h(px(240.))
            .overflow_y_scroll()
            .track_scroll(&self.form.scroll);
        for (i, choice) in rows.iter().cloned().enumerate() {
            if menu == Menu::Agent && (i == 1 || choice.value == "shell") {
                choices_list = choices_list.child(mac::separator(p.into()));
            }
            let id = if menu == Menu::Agent && choice.value == "group" {
                "draft-agent-group".to_owned()
            } else {
                format!("{}-item-{i}", menu.id())
            };
            let selected = choice.selected;
            let text = choice.label.clone();
            let suffix = choice.suffix.clone();
            let glyph = (menu == Menu::Agent).then(|| tile(&choice.value, 16., &p));
            let active = self.form.keyboard_active && i == self.form.active;
            choices_list = choices_list.child(
                mac::menu_choice_row(
                    SharedString::from(id.clone()),
                    text.clone(),
                    p.into(),
                    selected,
                    active,
                    false,
                )
                    .accessibility_id(id)
                    .role(Role::ListBoxOption)
                    .aria_label(text.clone())
                    .focusable(false)
                    .when_some(glyph, |el, t| el.child(t))
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .when_some(suffix, |el, s| {
                        el.child(mac::shortcut(s, p.into(), active))
                    })
                    .on_mouse_move(cx.listener(move |s, _, _, cx| {
                        if s.form.active != i || s.form.keyboard_active {
                            s.form.active = i;
                            s.form.keyboard_active = false;
                            cx.notify();
                        }
                    }))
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
        let label = rows
            .iter()
            .filter(|r| r.selected)
            .map(|r| r.label.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        let missing = label.is_empty();
        let unavailable_branch = menu == Menu::Branch && self.selected_branch_is_missing(cx);
        let label = if missing { placeholder } else { label.as_str() };
        let pinned = self.group_source.is_some() && menu != Menu::Agent;
        let enabled = !self.busy && !pinned && self.pending_created.is_none() && !rows.is_empty();
        let focus = self
            .form
            .triggers
            .entry(menu)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let open = self.form.menu == Some(menu);
        let menu_trigger = self.form.menu_triggers.entry(menu).or_default().clone();
        let control = button(menu.id(), label, p, enabled)
            .track_focus(&focus)
            .bg(p.soft)
            .max_w(px(170.))
            .when(
                (missing && matches!(menu, Menu::Project | Menu::Agent)) || unavailable_branch,
                |el| el.border_1().border_color(p.warning),
            )
            .when(missing && menu == Menu::Agent, |el| {
                el.focus_visible(move |style| mac::focus_ring(style.border_color(gpui_kit::transparent_black()), p.into()))
            })
            .child(
                if menu == Menu::Agent && !missing {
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
                    s.form.keyboard_active = false;
                    s.form.scroll = ScrollHandle::new();
                    s.form.scroll.scroll_to_item(menu_row_index(menu, &s.choices(menu, cx), s.form.active));
                    s.form.model_open = false;
                    s.close_group_layers(w, cx);
                    s.form.menu = Some(menu);
                    s.form
                        .menu_focus
                        .get_or_insert_with(|| cx.focus_handle())
                        .focus(w, cx);
                    cx.notify();
                }))
            });
        let popup = open.then(|| self.menu_list(menu, &rows, cx));
        let menu_bounds = menu_trigger.bounds();
        div()
            .flex_none()
            .relative()
            .child(menu_trigger.track(mac::menu_trigger(control, open)))
            .when_some(popup.zip(menu_bounds), |el, (list, bounds)| {
                el.child(deferred(
                    mac::menu_below(bounds, mac::MenuAlignment::Leading)
                        .child(list),
                ))
            })
            .into_any_element()
    }

    fn submit(&mut self, send: bool, _w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.form.menu.is_some() || self.form.model_open {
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
            self.submit_group(send, cx);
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

impl model_menu::Host for NewSession {
    const TRIGGER_ID: &'static str = "draft-model";

    fn source<'a>(&'a self, cx: &'a App) -> model_menu::Source<'a> {
        let (rows, provider) = self.member_rows().unwrap_or_else(|| {
            (self.options.rows(), self.preferred_provider.as_deref().unwrap_or(""))
        });
        model_menu::Source::new(
            rows,
            provider,
            self.store.read(cx),
            self.p,
            self.zh,
        )
    }

    fn menu(&self) -> &model_menu::State {
        &self.form.model_menu
    }
    fn menu_mut(&mut self) -> &mut model_menu::State {
        &mut self.form.model_menu
    }
    fn is_open(&self) -> bool {
        self.form.model_open || self.group_member().is_some()
    }
    fn set_open(&mut self, open: bool) {
        self.form.model_open = open;
        if open {
            self.form.menu = None;
        }
    }
    fn choose(&mut self, id: String, value: String, cx: &mut Context<Self>) {
        if !self.busy && self.pending_created.is_none() {
            if self.group_mode() {
                self.select_member_option(&id, &value, cx);
            } else {
                self.select_draft_option(&id, &value, cx);
            }
        }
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
            if provider == "group" {
                self.enter_group(window, cx);
            } else {
                self.select_provider(provider, cx);
            }
        }
        if self.group_mode() {
            self.refresh_group_checks(cx);
            self.seed_group_members(window, cx);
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
        let ready = if group { self.group_ready(cx) } else { provider == "shell"
            || self
                .store
                .read(cx)
                .providers
                .iter()
                .any(|c| c.id == provider && availability(c, zh).1 == "ready") };
        let enabled = self.project.is_some() && !self.selected_branch_is_missing(cx)
            && ready && !self.busy && !(chat && self.options.reconciling_choices());
        // An unknown receipt may already represent an admitted turn. Preserve the
        // draft and direct the user through the blank chat instead of submitting it
        // again under a fresh identity.
        let can_send = enabled
            && (chat || group)
            && !self.initial_send_uncertain
            && !draft.read(cx).value().trim().is_empty();
        let focused = window.last_input_was_keyboard()
            && draft.read(cx).focus_handle(cx).is_focused(window);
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
        let mut actions = div()
            .relative()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.));
        if chat {
            model_menu::sync_search(self, window, cx);
            let reason = self.options.unavailable_reason(zh).unwrap_or_default();
            let editable = !self.busy && self.pending_created.is_none();
            let entity = cx.entity().downgrade();
            let compact = self.form.compact_model;
            actions = actions
                .child(
                    canvas(
                        move |bounds, _, cx| {
                            let measured = model_menu::compact(f32::from(bounds.size.width));
                            if measured != compact {
                                cx.defer(move |cx| {
                                    let _ = entity.update(cx, |s, cx| {
                                        s.form.compact_model = measured;
                                        cx.notify();
                                    });
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .child(model_menu::trigger(self, editable, &reason, compact, cx));
            if self.form.model_open && let Some(bounds) = self.form.model_menu.bounds() {
                actions = actions.child(deferred(
                    threadterm_mac::menu_below(bounds, threadterm_mac::MenuAlignment::Leading)
                        .child(model_menu::render(self, window, cx)),
                ));
            }
        }
        let blank = if group {
            self.t("只建群聊", "Create group only")
        } else if terminal {
            self.t("打开终端", "Open terminal")
        } else {
            self.t("打开空白聊天", "Open blank chat")
        };
        let send = if group { self.t("发送并开始", "Send and start") } else { self.t("发送并开始 ⏎", "Send and start ⏎") };
        if group {
            actions = actions.child(div().text_size(px(12.)).text_color(p.muted)
                .child(self.t("不 @ 时发给全部成员", "Without @, send to all members")));
        }
        let blank_id = if group { "group-create-only" } else { "draft-open-blank" };
        let send_id = if group { "group-create-send" } else { "draft-send-start" };
        actions = actions.child(div().flex_1()).child(
            button(blank_id, blank, p, enabled)
                .when(group, |button| button.h(px(mac::FIELD_HEIGHT)))
                .child(blank)
                .when(enabled, |b| {
                    b.on_click(cx.listener(|s, _, w, cx| s.submit(false, w, cx)))
                }),
        );
        if chat || group {
            actions = actions.child(
                button(send_id, send, p, can_send)
                    .when(group, |button| button.h(px(mac::FIELD_HEIGHT)))
                    .child(send)
                    .when(group, |button| button.child(icon("arrow-up", 14., p.on_accent)))
                    .when(can_send, |b| {
                        b.on_click(cx.listener(|s, _, w, cx| s.submit(true, w, cx)))
                    }),
            );
        }
        let existing = self.t("打开已有会话", "Open an existing session");
        let shell = self.shell.clone();
        let close = self.shell.clone();
        let embedded = self.form.embedded;
        let title = if group { self.t("新群聊", "New group chat") } else { self.t("新会话", "New session") };
        let group_members = group.then(|| self.render_group_members(window, cx));
        // 单聊 | 群聊 beside the title: a group chat starts here without opening the agent menu. A draft converting an
        // existing session (group_source) stays a group.
        let mode_switch = self.group_source.is_none().then(|| {
            let editable = !self.busy && self.pending_created.is_none();
            let tokens: mac::Tokens = p.into();
            let segment = |id: &'static str, label: &'static str, selected: bool| {
                mac::segment(id, label, tokens, selected)
                    .accessibility_id(id)
                    .disabled(!editable)
                    .tab_stop(editable)
                    .px(px(10.))
            };
            mac::segment_track(tokens)
                .flex_none()
                .child(segment("draft-mode-solo", self.t("单聊", "Single"), !group).when(group && editable, |b| {
                    b.on_click(cx.listener(|s, _, _, cx| s.leave_group(cx)))
                }))
                .child(segment("draft-mode-group", self.t("群聊", "Group"), group).when(!group && editable, |b| {
                    b.on_click(cx.listener(|s, _, w, cx| {
                        s.form.seeded = Some("group".into());
                        s.enter_group(w, cx);
                        cx.notify();
                    }))
                }))
        });
        let card = if embedded {
            div().id("new-session-form")
        } else {
            mac::dialog("new-session-form", title.to_owned(), p.into())
        }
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
                .px(px(20.))
                .py(px(18.))
                .max_h((window.viewport_size().height - px(mac::SHEET_TOP + 12.)).max(px(1.)))
                .overflow_y_scroll()
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(if embedded { 18. } else { 15. }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when_some(mode_switch, |bar, switch| bar.child(switch))
                    .when(!embedded, |bar| {
                        bar.child(
                            mac::icon_button(
                                "new-session-close",
                                self.t("关闭", "Close").to_owned(),
                                p.into(),
                                icon("x", 14., p.muted),
                            )
                                .accessibility_id("new-session-close")
                                .on_click(move |_, _, cx| {
                                    let _ = close.update(cx, |s, cx| s.close_picker(cx));
                                }),
                        )
                    }),
            )
            .child(location)
            .child(
                mac::draft_composer(p.into(), p.composer, focused)
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(14.))
                    .py(px(12.))
                    .when_some(group_members, |el, members| el.child(members)
                        .child(div().h(px(1.)).bg(p.border)))
                    .child(
                        div().min_h(px(96.)).child(
                            Textarea::new(&draft)
                                .appearance(false)
                                .bordered(false)
                                .disabled(self.busy || self.pending_created.is_some())
                                .accessibility_id("new-session-message"),
                        ),
                    )
                    .child(actions),
            )
            .when_some(self.error.clone(), |el, err| {
                el.child(div().text_size(px(12.)).text_color(p.danger).child(err))
            })
            .when(!group, |card| card.child(
                div().flex().child(
                    // A link (standard §3): muted, text colour and underline under the pointer.
                    button("draft-open-existing", existing, p, true)
                        .role(Role::Link)
                        .bg(gpui_kit::transparent_black())
                        .text_color(p.muted)
                        .hover(move |link| link.bg(gpui_kit::transparent_black()).text_color(p.text).underline())
                        .child(existing)
                        .on_click(move |_, w, cx| {
                            let _ = shell.update(cx, |s, cx| s.pick_session(w, cx));
                        }),
                ),
            ));
        card.into_any_element()
    }
}

//! The compact model + thinking picker used by the composer chip.

use super::{ChatView, MODEL_MENU, UiOption};
use crate::icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const SEARCH_THRESHOLD: usize = 8;

#[derive(Default)]
pub(super) struct State {
    search: Option<Entity<InputState>>,
    _search_subscription: Option<Subscription>,
    active: usize,
    scroll: ScrollHandle,
}

impl State {
    fn query(&self, cx: &App) -> String {
        self.search
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
            .unwrap_or_default()
    }
}

impl ChatView {
    pub(super) fn toggle_model_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.choosing.as_deref() == Some(MODEL_MENU) {
            self.choosing = None;
            self.model_menu = State::default();
            cx.notify();
            return;
        }

        self.model_chip_focus.focus(window, cx);
        self.choosing = Some(MODEL_MENU.to_owned());
        self.model_menu = State::default();
        let model_choices = super::options::partition(&self.ui.options)
            .model
            .map(|at| self.ui.options[at].choices.len())
            .unwrap_or_default();
        if model_choices >= SEARCH_THRESHOLD {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder(if self.zh {
                    "搜索模型…"
                } else {
                    "Search models…"
                })
            });
            input.update(cx, |input, cx| input.focus(window, cx));
            let subscription =
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.model_menu.active = 0;
                        this.model_menu.scroll.scroll_to_item(0);
                        cx.notify();
                    }
                });
            self.model_menu.search = Some(input);
            self.model_menu._search_subscription = Some(subscription);
        }
        cx.notify();
    }

    pub(super) fn model_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.choosing.as_deref() != Some(MODEL_MENU) {
            return false;
        }
        let choices = self.visible_model_choices(cx);
        let count = choices.len();
        match event.keystroke.key.as_str() {
            "escape" => {
                self.choosing = None;
                self.model_menu = State::default();
                window.focus(&self.model_chip_focus, cx);
            }
            "up" | "down" if count > 0 => {
                self.model_menu.active = if event.keystroke.key == "up" {
                    (self.model_menu.active + count - 1) % count
                } else {
                    (self.model_menu.active + 1) % count
                };
                self.model_menu
                    .scroll
                    .scroll_to_item(self.model_menu.active);
            }
            "home" if count > 0 => {
                self.model_menu.active = 0;
                self.model_menu.scroll.scroll_to_item(0);
            }
            "end" if count > 0 => {
                self.model_menu.active = count - 1;
                self.model_menu.scroll.scroll_to_item(count - 1);
            }
            "enter" if count > 0 => {
                let (option, value) = &choices[self.model_menu.active % count];
                self.set_option(option.clone(), value.clone(), cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn render_model_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let groups = super::options::partition(&self.ui.options);
        let model = groups.model.map(|at| &self.ui.options[at]);
        let thinking = groups.thinking.map(|at| &self.ui.options[at]);
        let (p, zh, query) = (self.p, self.zh, self.model_menu.query(cx));
        let query = query.to_lowercase();
        let visible = model.map(|option| option.choices.iter()
            .filter(|(value,name)| matches_model(option,value,name,&query,zh))
            .collect::<Vec<_>>()).unwrap_or_default();

        let mut menu = div()
            .p(px(4.))
            .rounded(px(10.))
            .bg(p.raised)
            .border_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .shadow_lg()
            .occlude()
            .id("model-menu")
            .accessibility_id("model-menu")
            .role(Role::Group)
            .w(px(230.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.model_menu_key(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.choosing = None;
                this.model_menu = State::default();
                cx.notify();
            }));

        if let Some(input) = &self.model_menu.search {
            menu = menu.child(
                div()
                    .mx(px(2.))
                    .mt(px(2.))
                    .mb(px(4.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.bg)
                    .child(
                        Input::new(input)
                            .appearance(false)
                            .accessibility_id("model-search")
                            .aria_label(if zh { "搜索模型" } else { "Search models" }),
                    ),
            );
        }
        if let Some(thinking) = thinking {
            menu = menu.child(section_title(super::options::title(thinking, zh), p));
            // Effort is a bounded choice, so use a compact segmented row rather
            // than making it look like another scrollable model list.
            menu =
                menu.child(
                    div()
                        .mx(px(6.))
                        .mb(px(6.))
                        .h(px(30.))
                        .rounded(px(7.))
                        .bg(p.soft)
                        .flex()
                        .items_center()
                        .children(thinking.choices.iter().enumerate().map(
                            |(at, (value, name))| {
                                let (option_id, value_set) = (thinking.id.clone(), value.clone());
                                let selected = value == &thinking.value;
                                div()
                                    .id(SharedString::from(format!("effort-choice-{value}")))
                                    .accessibility_id(format!("effort-choice-{value}"))
                                    .focusable()
                                    .tab_stop(true)
                                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                                    .role(Role::Button)
                                    .aria_label(super::options::choice_text(
                                        thinking, value, name, zh,
                                    ))
                                    .flex_1()
                                    .h(px(26.))
                                    .mx(px(2.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.5))
                                    .when(selected, |s| s.bg(p.raised).text_color(p.primary))
                                    .when(
                                        !selected && at + visible.len() == self.model_menu.active,
                                        |s| s.bg(p.fill_hover),
                                    )
                                    .when(!selected, |s| {
                                        s.text_color(p.muted).hover(move |s| s.bg(p.fill_hover))
                                    })
                                    .cursor_pointer()
                                    .active(move |s| s.bg(p.fill_selected))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_option(option_id.clone(), value_set.clone(), cx)
                                    }))
                                    .child(super::options::choice_text(thinking, value, name, zh))
                            },
                        )),
                );
        }
        if let Some(model) = model {
            if self.model_menu.search.is_none() {
                menu = menu.child(section_title(super::options::title(model, zh), p));
            }
            let mut model_rows = div()
                .id("model-choice-list")
                .max_h(px(150.))
                .overflow_y_scroll()
                .track_scroll(&self.model_menu.scroll)
                .flex()
                .flex_col();
            if visible.is_empty() {
                model_rows = model_rows.child(
                    div()
                        .px(px(10.))
                        .py(px(8.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(if zh {
                            "未找到模型"
                        } else {
                            "No models found"
                        }),
                );
            } else {
                model_rows =
                    model_rows.children(visible.iter().enumerate().map(|(at, (value, name))| {
                        model_choice(model, value, name, zh, p, at == self.model_menu.active, cx)
                    }));
            }
            menu = menu.child(model_rows);
        }
        // Keep non-security provider controls discoverable without restoring a
        // row of unrelated composer chips. Permission-related controls live in
        // the neighbouring 权限 popover.
        for at in groups.extras {
            let option = &self.ui.options[at];
            if super::options::is_permission(option) {
                continue;
            }
            menu = menu.child(section_title(super::options::title(option, zh), p));
            menu = menu.children(
                option
                    .choices
                    .iter()
                    .map(|(value, name)| model_choice(option, value, name, zh, p, false, cx)),
            );
        }
        Some(
            menu.with_animation(
                "model-menu-enter",
                Animation::new(std::time::Duration::from_millis(120)),
                |el, v| el.opacity(v),
            )
            .into_any_element(),
        )
    }
}

impl ChatView {
    /// The keyboard order mirrors only rows currently rendered after model search,
    /// followed by the visible effort segments.
    fn visible_model_choices(&self, cx: &App) -> Vec<(String, String)> {
        let groups = super::options::partition(&self.ui.options);
        let query = self.model_menu.query(cx).to_lowercase();
        let mut choices = Vec::new();
        if let Some(model) = groups.model.map(|at| &self.ui.options[at]) {
            choices.extend(
                model
                    .choices
                    .iter()
                    .filter(|(value, name)| matches_model(model, value, name, &query, self.zh))
                    .map(|(value, _)| (model.id.clone(), value.clone())),
            );
        }
        if let Some(thinking) = groups.thinking.map(|at| &self.ui.options[at]) {
            choices.extend(
                thinking
                    .choices
                    .iter()
                    .map(|(value, _)| (thinking.id.clone(), value.clone())),
            );
        }
        choices
    }
}

fn matches_model(option: &UiOption, value: &str, name: &str, query: &str, zh: bool) -> bool {
    query.is_empty()
        || value.to_lowercase().contains(query)
        || name.to_lowercase().contains(query)
        || super::options::choice_text(option, value, name, zh)
            .to_lowercase()
            .contains(query)
}

fn section_title(label: String, p: crate::palette::Palette) -> Div {
    div()
        .px(px(10.))
        .pt(px(6.))
        .pb(px(3.))
        .text_size(px(11.))
        .text_color(p.muted)
        .child(label)
}

fn model_choice(
    option: &UiOption,
    value: &str,
    name: &str,
    zh: bool,
    p: crate::palette::Palette,
    active: bool,
    cx: &mut Context<ChatView>,
) -> Stateful<Div> {
    let (option_id, value_set) = (option.id.clone(), value.to_owned());
    let selected = value == option.value;
    div()
        .id(SharedString::from(format!(
            "model-choice-{}-{value}",
            option.id
        )))
        .accessibility_id(format!("model-choice-{}-{value}", option.id))
        .focusable()
        .tab_stop(true)
        .focus_visible(move |s| s.border_2().border_color(p.primary))
        .h(px(24.))
        .flex_none()
        .px(px(10.))
        .rounded(px(6.))
        .flex()
        .gap(px(8.))
        .items_center()
        .when(selected, |s| s.bg(p.primary.opacity(0.12)))
        .when(active && !selected, |s| s.bg(p.fill_hover))
        .child(
            div()
                .w(px(14.))
                .flex_none()
                .when(selected, |s| s.child(icon("check", 12., p.primary))),
        )
        .cursor_pointer()
        .hover(move |s| s.bg(p.fill_hover))
        .active(move |s| s.bg(p.fill_selected))
        .role(Role::Button)
        .aria_label(super::options::choice_text(option, value, name, zh))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_option(option_id.clone(), value_set.clone(), cx)
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(p.text)
                .child(super::options::choice_text(option, value, name, zh)),
        )
        .when(option.recommended.as_deref() == Some(value), |s| {
            s.child(
                div()
                    .px(px(6.))
                    .rounded_full()
                    .text_size(px(10.5))
                    .text_color(p.primary)
                    .bg(p.primary.opacity(0.1))
                    .child(if zh { "推荐" } else { "Recommended" }),
            )
        })
}

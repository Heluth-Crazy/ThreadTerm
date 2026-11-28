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
}

impl State {
    fn query(&self, cx: &App) -> String {
        self.search.as_ref().map(|input| input.read(cx).value().to_string()).unwrap_or_default()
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

        self.choosing = Some(MODEL_MENU.to_owned());
        self.model_menu = State::default();
        let model_choices =
            super::options::partition(&self.ui.options).model.map(|at| self.ui.options[at].choices.len()).unwrap_or_default();
        if model_choices >= SEARCH_THRESHOLD {
            let input = cx
                .new(|cx| InputState::new(window, cx).placeholder(if self.zh { "搜索模型…" } else { "Search models…" }));
            input.update(cx, |input, cx| input.focus(window, cx));
            let subscription = cx.subscribe_in(&input, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.model_menu.search = Some(input);
            self.model_menu._search_subscription = Some(subscription);
        }
        cx.notify();
    }

    pub(super) fn model_menu_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.choosing.as_deref() != Some(MODEL_MENU) || event.keystroke.key != "escape" {
            return false;
        }
        self.choosing = None;
        self.model_menu = State::default();
        cx.notify();
        true
    }

    pub(super) fn render_model_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let groups = super::options::partition(&self.ui.options);
        let model = groups.model.map(|at| &self.ui.options[at])?;
        let thinking = groups.thinking.map(|at| &self.ui.options[at]);
        let (p, zh, query) = (self.p, self.zh, self.model_menu.query(cx));
        let query = query.to_lowercase();
        let visible: Vec<_> =
            model.choices.iter().filter(|(value, name)| matches_model(model, value, name, &query, zh)).collect();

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
            .max_h(px(300.))
            .overflow_y_scroll()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.model_menu_key(event, cx) {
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
                    .child(Input::new(input).appearance(false).accessibility_id("model-search").aria_label(if zh {
                        "搜索模型"
                    } else {
                        "Search models"
                    })),
            );
        }
        if self.model_menu.search.is_none() {
            menu = menu.child(section_title(super::options::title(model, zh), p));
        }
        if visible.is_empty() {
            menu = menu.child(div().px(px(10.)).py(px(8.)).text_size(px(12.)).text_color(p.muted).child(if zh {
                "未找到模型"
            } else {
                "No models found"
            }));
        } else {
            menu = menu.children(visible.into_iter().map(|(value, name)| model_choice(model, value, name, zh, p, cx)));
        }
        if let Some(thinking) = thinking {
            menu = menu.child(section_title(super::options::title(thinking, zh), p));
            menu = menu.children(thinking.choices.iter().map(|(value, name)| model_choice(thinking, value, name, zh, p, cx)));
        }
        Some(menu.into_any_element())
    }
}

fn matches_model(option: &UiOption, value: &str, name: &str, query: &str, zh: bool) -> bool {
    query.is_empty()
        || value.to_lowercase().contains(query)
        || name.to_lowercase().contains(query)
        || super::options::choice_text(option, value, name, zh).to_lowercase().contains(query)
}

fn section_title(label: String, p: crate::palette::Palette) -> Div {
    div().px(px(10.)).pt(px(6.)).pb(px(3.)).text_size(px(11.)).text_color(p.muted).child(label)
}

fn model_choice(
    option: &UiOption,
    value: &str,
    name: &str,
    zh: bool,
    p: crate::palette::Palette,
    cx: &mut Context<ChatView>,
) -> Stateful<Div> {
    let (option_id, value_set) = (option.id.clone(), value.to_owned());
    let selected = value == option.value;
    div()
        .id(SharedString::from(format!("model-choice-{}-{value}", option.id)))
        .h(px(24.))
        .flex_none()
        .px(px(10.))
        .rounded(px(6.))
        .flex()
        .gap(px(8.))
        .items_center()
        .when(selected, |s| s.bg(p.primary.opacity(0.12)))
        .child(div().w(px(14.)).flex_none().when(selected, |s| s.child(icon("check", 12., p.primary))))
        .cursor_pointer()
        .hover(move |s| s.bg(p.fill_hover))
        .role(Role::Button)
        .aria_label(super::options::choice_text(option, value, name, zh))
        .on_click(cx.listener(move |this, _, _, cx| this.set_option(option_id.clone(), value_set.clone(), cx)))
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

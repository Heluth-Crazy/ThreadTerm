//! One catalogue drives the visible rows, keyboard order and runtime requests.
use super::{ChatView, MODEL_MENU, UiOption, chat_icon as icon, options}; // ux2-icons
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Page {
    #[default]
    Main,
    Permissions,
    More,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Action {
    Set(String, String),
    Open(Page),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Models,
    Segmented,
    Radio,
    Footer,
}

struct Row {
    id: String,
    title: String,
    summary: String,
    action: Action,
    glyph: Option<&'static str>,
    selected: bool,
    recommended: bool,
    switch: Option<bool>,
}

struct Section {
    title: String,
    layout: Layout,
    rows: Vec<Row>,
}

fn tr(zh: bool, chinese: &'static str, english: &'static str) -> &'static str {
    if zh { chinese } else { english }
}

fn choice(option: &UiOption, value: &str, name: &str, zh: bool) -> Row {
    Row {
        id: format!("model-choice-{}-{value}", option.id),
        title: options::choice_text(option, value, name, zh),
        summary: String::new(),
        action: Action::Set(option.id.clone(), value.to_owned()),
        glyph: None,
        selected: option.value == value,
        recommended: option.recommended.as_deref() == Some(value),
        switch: None,
    }
}

fn option_section(option: &UiOption, zh: bool, segment: bool) -> Section {
    let rows: Vec<_> = option
        .choices
        .iter()
        .map(|(v, n)| choice(option, v, n, zh))
        .collect();
    let compact =
        segment && rows.len() <= 5 && rows.iter().all(|row| row.title.chars().count() <= 8);
    Section {
        title: options::title(option, zh),
        layout: if compact {
            Layout::Segmented
        } else {
            Layout::Radio
        },
        rows,
    }
}

fn switch_row(option: &UiOption, id: String, glyph: Option<&'static str>, zh: bool) -> Row {
    let next = option
        .choices
        .iter()
        .find(|(value, _)| value != &option.value);
    Row {
        id,
        title: options::title(option, zh),
        summary: options::chip_text(option, zh),
        action: Action::Set(
            option.id.clone(),
            next.map_or(&option.value, |(v, _)| v).clone(),
        ),
        glyph,
        selected: false,
        recommended: false,
        switch: Some(matches!(
            option.value.to_ascii_lowercase().as_str(),
            "true" | "on" | "fast" | "priority"
        )),
    }
}

fn link(page: Page, id: &str, title: &str, glyph: &'static str, summary: String) -> Row {
    Row {
        id: id.into(),
        title: title.into(),
        summary,
        action: Action::Open(page),
        glyph: Some(glyph),
        selected: false,
        recommended: false,
        switch: None,
    }
}

fn catalogue(
    options: &[UiOption],
    page: Page,
    query: &str,
    provider: &str,
    zh: bool,
) -> Vec<Section> {
    let groups = options::partition(options);
    let permissions: Vec<_> = options
        .iter()
        .filter(|o| options::is_permission(o))
        .collect();
    let mut more = Vec::new();
    let mut fast = None;
    for (i, option) in options.iter().enumerate() {
        if Some(i) == groups.model || Some(i) == groups.thinking || options::is_permission(option) {
            continue;
        }
        if options::is_fast(option) && fast.is_none() {
            fast = Some(option);
        } else {
            more.push(option);
        }
    }
    if page != Page::Main {
        let selected = if page == Page::Permissions {
            permissions
        } else {
            more
        };
        return selected
            .into_iter()
            .map(|o| {
                if options::is_boolean(o) && o.choices.len() == 2 {
                    Section {
                        title: String::new(),
                        layout: Layout::Footer,
                        rows: vec![switch_row(o, format!("model-toggle-{}", o.id), None, zh)],
                    }
                } else {
                    option_section(o, zh, false)
                }
            })
            .collect();
    }
    let mut sections: Vec<Section> = Vec::new();
    if let Some(model) = groups.model.map(|i| &options[i]) {
        let query = query.trim().to_lowercase();
        for (value, name) in &model.choices {
            let group = model
                .choice_groups
                .get(value)
                .map(String::as_str)
                .unwrap_or(provider);
            if !query.is_empty()
                && ![value.as_str(), name, group]
                    .iter()
                    .any(|v| v.to_lowercase().contains(&query))
            {
                continue;
            }
            let at = sections
                .iter()
                .position(|s| s.title == group)
                .unwrap_or_else(|| {
                    sections.push(Section {
                        title: group.into(),
                        layout: Layout::Models,
                        rows: vec![],
                    });
                    sections.len() - 1
                });
            sections[at].rows.push(choice(model, value, name, zh));
        }
        if sections.is_empty() {
            sections.push(Section {
                title: String::new(),
                layout: Layout::Models,
                rows: vec![],
            });
        }
    }
    if let Some(i) = groups.thinking {
        sections.push(option_section(&options[i], zh, true));
    }
    let mut footer = Vec::new();
    if let Some(option) = fast {
        if option.choices.len() == 2 {
            footer.push(switch_row(
                option,
                "model-menu-fast".into(),
                Some("zap"),
                zh,
            ));
        } else {
            sections.push(option_section(option, zh, true));
        }
    }
    if !permissions.is_empty() {
        let summary = permissions
            .iter()
            .take(2)
            .map(|o| options::chip_text(o, zh))
            .collect::<Vec<_>>()
            .join(" · ");
        footer.push(link(
            Page::Permissions,
            "model-menu-permissions",
            tr(zh, "权限", "Permissions"),
            "shield",
            summary,
        ));
    }
    if !more.is_empty() {
        footer.push(link(
            Page::More,
            "model-menu-more",
            tr(zh, "更多选项", "More options"),
            "sliders-horizontal",
            String::new(),
        ));
    }
    if !footer.is_empty() {
        sections.push(Section {
            title: String::new(),
            layout: Layout::Footer,
            rows: footer,
        });
    }
    sections
}

#[derive(Default)]
pub(super) struct State {
    search: Option<Entity<InputState>>,
    subscription: Option<Subscription>,
    page: Page,
    active: Option<String>,
    scroll: ScrollHandle,
    applying: Option<String>,
    failure: Option<String>,
}
impl State {
    pub(super) fn applying(&mut self, label: String) {
        self.applying = Some(label);
        self.failure = None;
    }
    pub(super) fn is_applying(&self) -> bool {
        self.applying.is_some()
    }
    pub(super) fn applied(&mut self) {
        self.applying = None;
    }
    pub(super) fn failed(&mut self, reason: String) {
        self.applying = None;
        self.failure = Some(reason);
    }
}

impl ChatView {
    fn model_sections(&self, cx: &App) -> Vec<Section> {
        let store = self.store.read(cx);
        let provider = store
            .session(&self.session_id)
            .map(|s| s.provider.as_str())
            .unwrap_or("");
        let name = store
            .providers
            .iter()
            .find(|p| p.id == provider)
            .map(|p| p.name.as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or(provider);
        let query = self
            .model_menu
            .search
            .as_ref()
            .map(|editor| editor.read(cx).value())
            .unwrap_or_default();
        catalogue(
            &self.ui.options,
            self.model_menu.page,
            query.as_ref(),
            name,
            self.zh,
        )
    }

    pub(super) fn toggle_model_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model_chip_focus.focus(window, cx);
        if self.choosing.as_deref() == Some(MODEL_MENU) {
            self.choosing = None;
        } else {
            self.choosing = Some(MODEL_MENU.into());
            self.model_menu.page = if self.connection != "ready" && self.repair_permissions() {
                Page::Permissions
            } else {
                Page::Main
            };
            self.model_menu.active = None;
            self.model_menu.failure = None;
            self.model_menu.search = None;
            self.model_menu.subscription = None;
            self.sync_model_search(window, cx);
            if let Some(input) = &self.model_menu.search {
                input.update(cx, |editor, cx| editor.focus(window, cx));
            }
        }
        cx.notify();
    }

    pub(super) fn sync_model_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.choosing.as_deref() != Some(MODEL_MENU) {
            return;
        }
        if self.connection != "ready" && self.repair_permissions() {
            self.model_menu.page = Page::Permissions;
        }
        let offered = self.model_menu.page == Page::Main
            && options::partition(&self.ui.options)
                .model
                .is_some_and(|i| self.ui.options[i].choices.len() >= 8);
        if offered && self.model_menu.search.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder(tr(self.zh, "搜索模型…", "Search models…"))
            });
            self.model_menu.subscription =
                Some(cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.model_menu.active = None;
                        this.model_menu.scroll.scroll_to_item(0);
                        cx.notify();
                    }
                }));
            self.model_menu.search = Some(input);
        } else if !offered {
            if self
                .model_menu
                .search
                .as_ref()
                .is_some_and(|s| s.read(cx).focus_handle(cx).is_focused(window))
            {
                self.model_chip_focus.focus(window, cx);
            }
            self.model_menu.subscription = None;
            self.model_menu.search = None;
        }
    }

    fn model_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Set(id, value) => self.set_option(id, value, cx),
            Action::Open(page) => {
                self.model_menu.page = page;
                self.model_menu.active = None;
                self.model_menu.scroll.scroll_to_item(0);
                self.model_chip_focus.focus(window, cx);
                cx.notify();
            }
        }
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
        let search = self.model_menu.search.clone();
        if let Some(input) = &search
            && input.read(cx).focus_handle(cx).is_focused(window)
            && input.update(cx, |s, cx| s.marked_text_range(window, cx).is_some())
        {
            return false;
        }
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            if self.model_menu.page == Page::Main
                || (self.connection != "ready" && self.repair_permissions())
            {
                self.choosing = None;
            } else {
                self.model_menu.page = Page::Main;
                self.model_menu.active = None;
            }
            self.model_chip_focus.focus(window, cx);
            cx.notify();
            window.prevent_default();
            return true;
        }
        if !matches!(
            key,
            "tab" | "up" | "down" | "home" | "end" | "enter" | "space"
        ) {
            return false;
        }
        let sections = self.model_sections(cx);
        let rows: Vec<_> = sections.iter().flat_map(|s| &s.rows).collect();
        if rows.is_empty() {
            return false;
        }
        let at = self
            .model_menu
            .active
            .as_ref()
            .and_then(|id| rows.iter().position(|r| &r.id == id));
        let search_focused = search
            .as_ref()
            .is_some_and(|s| s.read(cx).focus_handle(cx).is_focused(window));
        let index = match key {
            "home" => 0,
            "end" => rows.len() - 1,
            "down" => at.map_or(0, |i| (i + 1) % rows.len()),
            "up" => at.map_or(rows.len() - 1, |i| (i + rows.len() - 1) % rows.len()),
            "enter" | "space" => {
                if event.is_held {
                    return true;
                }
                if key == "space" && search_focused {
                    return false;
                }
                let Some(row) = rows.get(at.unwrap_or(0)) else {
                    return false;
                };
                // Search with no matches cannot select an unrelated footer option.
                if search_focused
                    && at.is_none()
                    && !sections
                        .iter()
                        .any(|s| s.layout == Layout::Models && !s.rows.is_empty())
                {
                    return true;
                }
                self.model_action(row.action.clone(), window, cx);
                window.prevent_default();
                return true;
            }
            "tab" => {
                let mut starts = Vec::new();
                let mut start = 0;
                for section in &sections {
                    if !section.rows.is_empty() {
                        starts.push(start);
                    }
                    start += section.rows.len();
                }
                let backwards = event.keystroke.modifiers.shift;
                let candidate = match at {
                    Some(current) if backwards => {
                        starts.iter().rev().find(|i| **i < current).copied()
                    }
                    Some(current) => starts.iter().find(|i| **i > current).copied(),
                    None if backwards => starts.last().copied(),
                    None => Some(0),
                };
                if candidate.is_none()
                    && self.model_menu.page == Page::Main
                    && let Some(input) = search
                {
                    self.model_menu.active = None;
                    input.update(cx, |s, cx| s.focus(window, cx));
                    cx.notify();
                    window.prevent_default();
                    return true;
                }
                candidate.unwrap_or_else(|| {
                    if backwards {
                        *starts.last().unwrap()
                    } else {
                        0
                    }
                })
            }
            _ => return false,
        };
        self.model_menu.active = Some(rows[index].id.clone());
        if key == "tab" || !search_focused {
            self.model_chip_focus.focus(window, cx);
        }
        // The models and secondary options are direct children of their scrolling list,
        // including headings. Use that child index, not the flat keyboard index.
        let mut child = 0;
        for section in &sections {
            if !section.title.is_empty() {
                child += 1;
            }
            for row in &section.rows {
                if row.id == rows[index].id {
                    self.model_menu.scroll.scroll_to_item(child);
                    window.prevent_default();
                    cx.notify();
                    return true;
                }
                child += 1;
            }
        }
        true
    }

    pub(super) fn render_model_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (p, zh) = (self.p, self.zh);
        let page = self.model_menu.page;
        let sections = self.model_sections(cx);
        let composing = self.model_menu.search.as_ref().is_some_and(|s|
            s.read(cx).focus_handle(cx).is_focused(window)
                && s.update(cx, |input, cx| input.marked_text_range(window, cx).is_some()));
        let mut menu = div()
            .id("model-menu")
            .when(!composing, |el| el.key_context("ChatModelKeys"))
            .accessibility_id("model-menu")
            .role(Role::Group)
            .w(px(300.))
            .max_w_full()
            .max_h(px(390.))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .rounded(px(10.))
            .bg(p.raised)
            .border_1()
            .border_color(p.border)
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                if this.model_menu_key(e, w, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.choosing = None;
                cx.notify();
            }));
        if page != Page::Main && !(self.connection != "ready" && self.repair_permissions()) {
            menu = menu.child(
                div()
                    .id("model-menu-back")
                    .accessibility_id("model-menu-back")
                    .role(Role::Button)
                    .aria_label(tr(zh, "返回会话选项", "Back to session options"))
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .text_size(px(12.))
                    .child(icon("arrow-left", 14., p.muted))
                    .child(tr(zh, "返回会话选项", "Back to session options"))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.model_action(Action::Open(Page::Main), w, cx)
                    })),
            );
        } else if let Some(input) = &self.model_menu.search {
            menu = menu.child(
                div()
                    .flex_none()
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .rounded(px(6.))
                    .bg(p.bg)
                    .border_1()
                    .border_color(p.border)
                    .child(icon("search", 14., p.muted).relative().top(px(0.5)))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(input)
                                .appearance(false)
                                .accessibility_id("model-search")
                                .aria_label(tr(zh, "搜索模型", "Search models")),
                        ),
                    ),
            );
        }
        let mut list = div()
            .id("model-menu-list")
            .accessibility_id("model-menu-list")
            .role(Role::Group)
            .min_h_0()
            .max_h(px(if page == Page::Main { 190. } else { 315. }))
            .track_scroll(&self.model_menu.scroll)
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let mut bottom = div().flex_none().flex().flex_col();
        for section in &sections {
            let scrolls =
                page != Page::Main || matches!(section.layout, Layout::Models | Layout::Radio);
            let mut children = Vec::<AnyElement>::new();
            if !section.title.is_empty() {
                children.push(
                    div()
                        .flex_none()
                        .px(px(8.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(section.title.clone())
                        .into_any_element(),
                );
            }
            if section.rows.is_empty() {
                children.push(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(tr(zh, "未找到模型", "No models found"))
                        .into_any_element(),
                );
            }
            let entries: Vec<_> = section
                .rows
                .iter()
                .map(|row| self.model_row(row, section.layout, cx))
                .collect();
            if section.layout == Layout::Segmented {
                children.push(
                    div()
                        .h(px(30.))
                        .p(px(2.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .bg(p.soft)
                        .children(entries)
                        .into_any_element(),
                );
            } else {
                children.extend(entries);
            }
            if scrolls {
                list = list.children(children);
            } else {
                bottom = bottom.child(
                    div()
                        .border_t_1()
                        .border_color(p.border)
                        .mt(px(2.))
                        .pt(px(2.))
                        .children(children),
                );
            }
        }
        menu = menu.child(list).child(bottom);
        if let Some(value) = &self.model_menu.applying {
            let status = format!("{} {value}", tr(zh, "正在应用…", "Applying…"));
            menu = menu.child(
                div()
                    .id("model-menu-status")
                    .accessibility_id("model-menu-status")
                    .role(Role::Status)
                    .aria_label(status.clone())
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(status),
            );
        } else if let Some(error) = &self.model_menu.failure {
            let message = format!(
                "{}{}",
                tr(zh, "未能应用更改：", "Could not apply change: "),
                error
            );
            menu = menu.child(
                div()
                    .id("model-menu-error")
                    .accessibility_id("model-menu-error")
                    .role(Role::Alert)
                    .aria_label(message.clone())
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(p.danger)
                    .child(message),
            );
        }
        Some(menu.into_any_element())
    }

    fn model_row(&self, row: &Row, layout: Layout, cx: &mut Context<Self>) -> AnyElement {
        let (p, zh) = (self.p, self.zh);
        let action = row.action.clone();
        let compact = layout == Layout::Segmented;
        let id = row.id.clone();
        let active = self.model_menu.active.as_ref() == Some(&id);
        let provider = self
            .store
            .read(cx)
            .session(&self.session_id)
            .map(|s| s.provider.clone())
            .unwrap_or_default();
        let mut el = div()
            .id(SharedString::from(id.clone()))
            .accessibility_id(id.clone())
            .role(Role::Button)
            .aria_label(format!("{} {}", row.title, row.summary).trim().to_owned())
            .track_focus(&self.control_focus(&id, cx))
            .min_w_0()
            .rounded(px(5.))
            .flex()
            .items_center()
            .gap(px(9.))
            .text_size(px(12.))
            .text_color(p.text)
            .when(compact, |s| s.flex_1().h(px(26.)).justify_center())
            .when(!compact, |s| s.flex_none().h(px(30.)).px(px(8.)))
            .when(active, |s| s.bg(p.fill_selected))
            .when(compact && row.selected, |s| {
                s.bg(p.raised).text_color(p.primary)
            })
            .hover(move |s| s.bg(p.fill_hover))
            .focus_visible(move |s| s.border_1().border_color(p.primary))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, w, cx| {
                this.model_menu.active = Some(id.clone());
                this.model_action(action.clone(), w, cx);
            }));
        if layout == Layout::Models {
            el = el.child(div().size(px(14.)).flex_none().relative().top(super::model_icon_offset(&row.title))
                .child(crate::tile(&provider, 14., &p)));
        }
        if let Some(glyph) = row.glyph {
            el = el.child(icon(glyph, 14., p.muted));
        }
        el = el.child(
            div()
                .min_w_0()
                .truncate()
                .when(!compact, |s| s.flex_1())
                .child(row.title.clone()),
        );
        if row.recommended {
            el = el.child(
                div()
                    .rounded_full()
                    .px(px(5.))
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .bg(p.soft)
                    .child(tr(zh, "推荐", "Recommended")),
            );
        }
        if !row.summary.is_empty() {
            el = el.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(row.summary.clone()),
            );
        }
        if let Some(on) = row.switch {
            el = el
                .role(Role::Switch)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .child(
                    div()
                        .w(px(24.))
                        .h(px(14.))
                        .p(px(2.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .when(on, |s| s.justify_end())
                        .bg(if on { p.primary } else { p.faint })
                        .child(div().size(px(10.)).rounded_full().bg(p.on_accent)),
                );
        } else if matches!(row.action, Action::Open(_)) {
            el = el.child(icon("chevron-right", 14., p.muted));
        } else {
            el = el.role(Role::RadioButton).aria_toggled(if row.selected {
                Toggled::True
            } else {
                Toggled::False
            });
            if row.selected && !compact {
                el = el.child(icon("check", 14., p.primary).relative().top(super::model_icon_offset(&row.title)));
            }
        }
        el.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, Page, catalogue};
    use serde_json::json;
    #[test]
    fn interleaved_groups_keep_a_single_stable_visual_and_keyboard_order() {
        let ui = super::super::Ui::parse(&json!({"options":[{"id":"model","value":"a","choices":[
            {"value":"a","name":"A","group":"Other"},{"value":"b","name":"B"},{"value":"c","name":"C","group":"Other"}
        ]}]}));
        let rows = catalogue(&ui.options, Page::Main, "", "Codex", true);
        assert_eq!(
            rows.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(),
            ["Other", "Codex"]
        );
        assert_eq!(
            rows[0]
                .rows
                .iter()
                .map(|r| r.title.as_str())
                .collect::<Vec<_>>(),
            ["A", "C"]
        );
        assert_eq!(rows[1].rows[0].title, "B");
    }
    #[test]
    fn settings_only_catalogue_and_long_effort_stay_reachable() {
        let ui = super::super::Ui::parse(&json!({"options":[
            {"id":"steering","name":"Steering mode","choices":[{"value":"all"}]},
            {"id":"reviewer","choices":[{"value":"user"}]},
            {"id":"reasoning_effort","choices":[{"value":"custom","name":"Custom provider effort"}]}
        ]}));
        let main = catalogue(&ui.options, Page::Main, "", "Pi", false);
        assert!(main.iter().any(|s| s.layout == Layout::Radio));
        assert_eq!(
            catalogue(&ui.options, Page::More, "", "Pi", false)[0].title,
            "Steering mode"
        );
        assert_eq!(
            catalogue(&ui.options, Page::Permissions, "", "Pi", false)[0].title,
            "Approval reviewer"
        );
    }
    #[test]
    fn provider_speed_mode_does_not_appear_among_permissions() {
        let ui = super::super::Ui::parse(&json!({"options":[
            {"id":"fast-mode","category":"mode","value":"off","choices":[{"value":"off"},{"value":"on"}]},
            {"id":"steering","category":"mode","choices":[{"value":"all"}]}
        ]}));
        let main = catalogue(&ui.options, Page::Main, "", "Pi", true);
        assert_eq!(main[0].rows[0].id, "model-menu-fast");
        assert_eq!(main[0].rows[0].switch, Some(false));
        assert_eq!(main[0].rows[1].id, "model-menu-more");
        assert!(catalogue(&ui.options, Page::Permissions, "", "Pi", true).is_empty());
    }
}

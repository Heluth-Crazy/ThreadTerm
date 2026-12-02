//! One catalogue drives the visible rows, keyboard order and runtime requests.
use super::{ChatView, MODEL_MENU, UiOption, options};
use crate::{icon, palette::Palette, store::Store};
use gpui_kit::base::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::OnceCell;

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

pub(super) fn tr(zh: bool, chinese: &'static str, english: &'static str) -> &'static str {
    if zh { chinese } else { english }
}

fn choice(option: &UiOption, value: &str, name: &str, zh: bool) -> Row {
    Row {
        id: format!("model-choice-{}-{value}", option.id),
        title: options::choice_text(option, value, name, zh),
        summary: option
            .choice_descriptions
            .get(value)
            .cloned()
            .unwrap_or_default(),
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
pub(crate) struct State {
    focus: OnceCell<FocusHandle>,
    trigger_bounds: threadterm_mac::MenuTrigger,
    search: Option<Entity<InputState>>,
    subscription: Option<Subscription>,
    page: Page,
    active: Option<String>,
    scroll: ScrollHandle,
    applying: Option<String>,
    failure: Option<String>,
    embedded_models: bool,
}
impl State {
    fn focus(&self, cx: &App) -> &FocusHandle {
        self.focus.get_or_init(|| cx.focus_handle().tab_stop(true))
    }

    pub(crate) fn embedded(open_models: bool) -> Self {
        Self { embedded_models: open_models, ..Self::default() }
    }

    pub(crate) fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.trigger_bounds.bounds()
    }

    pub(crate) fn applying(&mut self, label: String) {
        self.applying = Some(label);
        self.failure = None;
    }
    pub(crate) fn is_applying(&self) -> bool {
        self.applying.is_some()
    }
    pub(crate) fn applied(&mut self) {
        self.applying = None;
    }
    pub(crate) fn failed(&mut self, reason: String) {
        self.applying = None;
        self.failure = Some(reason);
    }
}

/// Only the catalogue and the destination of an edit differ between draft and live chat.
pub(crate) struct Source<'a> {
    rows: &'a [UiOption],
    provider: &'a str,
    name: &'a str,
    palette: Palette,
    zh: bool,
    repair: bool,
}

impl<'a> Source<'a> {
    pub(crate) fn new(
        rows: &'a [UiOption],
        provider: &'a str,
        store: &'a Store,
        palette: Palette,
        zh: bool,
    ) -> Self {
        let name = store
            .providers
            .iter()
            .find(|p| p.id == provider && !p.name.is_empty())
            .map_or(provider, |p| p.name.as_str());
        Self {
            rows,
            provider,
            name,
            palette,
            zh,
            repair: false,
        }
    }
}

pub(crate) trait Host: Sized + 'static {
    const TRIGGER_ID: &'static str;
    fn source<'a>(&'a self, cx: &'a App) -> Source<'a>;
    fn menu(&self) -> &State;
    fn menu_mut(&mut self) -> &mut State;
    fn is_open(&self) -> bool;
    fn set_open(&mut self, open: bool);
    fn choose(&mut self, id: String, value: String, cx: &mut Context<Self>);
}

impl Host for ChatView {
    const TRIGGER_ID: &'static str = "option-model";

    fn source<'a>(&'a self, cx: &'a App) -> Source<'a> {
        let store = self.store.read(cx);
        let provider = store
            .session(&self.session_id)
            .map_or("", |s| s.provider.as_str());
        let mut source = Source::new(&self.ui.options, provider, store, self.p, self.zh);
        source.repair = self.connection != "ready" && self.repair_permissions();
        source
    }
    fn menu(&self) -> &State {
        &self.model_menu
    }
    fn menu_mut(&mut self) -> &mut State {
        &mut self.model_menu
    }
    fn is_open(&self) -> bool {
        self.choosing.as_deref() == Some(MODEL_MENU)
    }
    fn set_open(&mut self, open: bool) {
        self.choosing = open.then(|| MODEL_MENU.into());
    }
    fn choose(&mut self, id: String, value: String, cx: &mut Context<Self>) {
        self.set_option(id, value, cx);
    }
}

fn sections(host: &impl Host, cx: &App) -> Vec<Section> {
    let source = host.source(cx);
    let query = host
        .menu()
        .search
        .as_ref()
        .map(|s| s.read(cx).value())
        .unwrap_or_default();
    catalogue(
        source.rows,
        host.menu().page,
        query.as_ref(),
        source.name,
        source.zh,
    )
}

pub(crate) fn compact(strip_width: f32) -> bool {
    strip_width > 0. && strip_width < 540.
}

fn labels(rows: &[UiOption], zh: bool) -> (String, Option<String>, Vec<String>) {
    let groups = options::partition(rows);
    let model = groups
        .model
        .map(|i| options::chip_text(&rows[i], zh))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tr(zh, "默认模型", "Default model").into());
    let effort = groups
        .thinking
        .map(|i| options::thinking_text(&rows[i], zh))
        .filter(|s| !s.is_empty());
    let permissions = rows
        .iter()
        .filter(|row| options::relaxed_permission(row))
        .map(|row| {
            format!(
                "{} · {}",
                options::title(row, zh),
                options::chip_text(row, zh)
            )
        })
        .collect();
    (model, effort, permissions)
}

pub(crate) fn trigger<H: Host>(
    host: &H,
    enabled: bool,
    reason: &str,
    compact: bool,
    cx: &mut Context<H>,
) -> AnyElement {
    let source = host.source(cx);
    let (p, zh) = (source.palette, source.zh);
    let (model, effort, permissions) = labels(source.rows, zh);
    let label = effort
        .as_ref()
        .map_or_else(|| model.clone(), |e| format!("{model} · {e}"));
    let offset = super::model_icon_offset(&label, 0.5);
    let scope = if source.repair {
        tr(zh, "修复权限", "Repair permissions")
    } else {
        tr(zh, "会话选项", "Session options")
    };
    let mut description = format!("{scope} · {label}");
    for detail in &permissions {
        description.push_str(" · ");
        description.push_str(detail);
    }
    let available = !source.rows.is_empty();
    let enabled = enabled && available;
    let reason = if reason.is_empty() && !available {
        tr(
            zh,
            "此智能体当前没有提供可调整的选项",
            "This agent has no options available",
        )
    } else {
        reason
    };
    let tooltip = if reason.is_empty() || enabled {
        description.clone()
    } else {
        format!("{description} — {reason}")
    };
    let open = host.is_open();
    let provider = source.provider.to_owned();
    let shield = source.repair || !permissions.is_empty();
    let control = threadterm_mac::style_button(
        Button::new(H::TRIGGER_ID),
        p.into(),
        threadterm_mac::ButtonKind::Ghost,
    )
        .when(open, |el| el.key_context("ChatModelKeys"))
        .track_focus(host.menu().focus(cx))
        .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
            if key(this, event, w, cx) {
                w.prevent_default();
                cx.stop_propagation();
            }
        }))
        .accessibility_id(H::TRIGGER_ID)
        .role(Role::Button)
        .accessibility_label(description)
        .aria_expanded(open)
        .h(px(28.))
        .flex()
        .items_center()
        .min_w_0()
        .max_w_full()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(p.muted)
        .when(open, |s| s.bg(p.fill_selected))
        .disabled(!enabled)
        .styles(|s| s.disabled(|s| s.opacity(0.45)))
        .when(!open, |s| {
            s.tooltip(move |w, cx| crate::tooltip(tooltip.clone(), w, cx))
        })
        .when(enabled, |s| {
            s.cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
                .active(move |s| s.bg(p.fill_selected))
                .on_click(cx.listener(|this, _, w, cx| toggle(this, w, cx)))
        })
        .when(!compact && !provider.is_empty(), |s| {
            s.child(
                div()
                    .size(px(14.))
                    .flex_none()
                    .relative()
                    .top(offset)
                    .child(crate::tile(&provider, 14., &p)),
            )
        })
        .child(
            div()
                .min_w_0()
                .flex()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text)
                .child(div().min_w_0().truncate().child(model))
                .when_some(effort, |s, e| {
                    s.child(div().flex_none().child(format!(" · {e}")))
                }),
        )
        .when(shield, |s| {
            s.child(
                icon("shield", 14., p.warning)
                    .flex_none()
                    .relative()
                    .top(offset),
            )
        })
        .child(
            icon("chevron-down", 10., p.faint)
                .flex_none()
                .relative()
                .top(offset),
        );
    host.menu()
        .trigger_bounds
        .track(threadterm_mac::menu_trigger(control, open))
        .min_w_0()
        .max_w(px(260.))
        .flex()
        .into_any_element()
}

fn toggle<H: Host>(host: &mut H, window: &mut Window, cx: &mut Context<H>) {
    host.menu().focus(cx).focus(window, cx);
    if host.is_open() {
        host.set_open(false);
    } else {
        host.set_open(true);
        host.menu_mut().page = if host.source(cx).repair {
            Page::Permissions
        } else {
            Page::Main
        };
        host.menu_mut().active = None;
        host.menu_mut().failure = None;
        host.menu_mut().search = None;
        host.menu_mut().subscription = None;
        sync_search(host, window, cx);
        if let Some(input) = &host.menu().search {
            input.update(cx, |editor, cx| editor.focus(window, cx));
        }
    }
    cx.notify();
}

pub(crate) fn sync_search<H: Host>(host: &mut H, window: &mut Window, cx: &mut Context<H>) {
    if !host.is_open() {
        return;
    }
    if host.source(cx).repair {
        host.menu_mut().page = Page::Permissions;
    }
    let source = host.source(cx);
    let zh = source.zh;
    let offered = host.menu().page == Page::Main
        && options::partition(source.rows)
            .model
            .is_some_and(|i| source.rows[i].choices.len() >= 8);
    if offered && host.menu().search.is_none() {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr(zh, "搜索模型…", "Search models…"))
        });
        host.menu_mut().subscription =
            Some(cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.menu_mut().active = None;
                    this.menu().scroll.scroll_to_item(0);
                    cx.notify();
                }
            }));
        host.menu_mut().search = Some(input);
    } else if !offered {
        if host
            .menu()
            .search
            .as_ref()
            .is_some_and(|s| s.read(cx).focus_handle(cx).is_focused(window))
        {
            host.menu().focus(cx).focus(window, cx);
        }
        host.menu_mut().subscription = None;
        host.menu_mut().search = None;
    }
}

fn apply<H: Host>(host: &mut H, action: Action, window: &mut Window, cx: &mut Context<H>) {
    match action {
        Action::Set(id, value) => host.choose(id, value, cx),
        Action::Open(page) => {
            host.menu_mut().page = page;
            host.menu_mut().active = None;
            host.menu().scroll.scroll_to_item(0);
            host.menu().focus(cx).focus(window, cx);
            cx.notify();
        }
    }
}

pub(crate) fn key<H: Host>(
    host: &mut H,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<H>,
) -> bool {
    if !host.is_open() {
        return false;
    }
    let search = host.menu().search.clone();
    if let Some(input) = &search
        && input.read(cx).focus_handle(cx).is_focused(window)
        && input.update(cx, |s, cx| s.marked_text_range(window, cx).is_some())
    {
        return false;
    }
    let key = event.keystroke.key.as_str();
    if key == "escape" {
        if host.menu().page == Page::Main || host.source(cx).repair {
            host.set_open(false);
        } else {
            host.menu_mut().page = Page::Main;
            host.menu_mut().active = None;
        }
        host.menu().focus(cx).focus(window, cx);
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
    let sections = sections(host, cx);
    let rows: Vec<_> = sections.iter().flat_map(|s| &s.rows).collect();
    if rows.is_empty() {
        return false;
    }
    let at = host
        .menu()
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
            apply(host, row.action.clone(), window, cx);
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
                Some(current) if backwards => starts.iter().rev().find(|i| **i < current).copied(),
                Some(current) => starts.iter().find(|i| **i > current).copied(),
                None if backwards => starts.last().copied(),
                None => Some(0),
            };
            if candidate.is_none()
                && host.menu().page == Page::Main
                && let Some(input) = search
            {
                host.menu_mut().active = None;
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
    host.menu_mut().active = Some(rows[index].id.clone());
    if key == "tab" || !search_focused {
        host.menu().focus(cx).focus(window, cx);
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
                host.menu().scroll.scroll_to_item(child);
                window.prevent_default();
                cx.notify();
                return true;
            }
            child += 1;
        }
    }
    true
}

pub(crate) fn render<H: Host>(host: &H, window: &mut Window, cx: &mut Context<H>) -> AnyElement {
    render_options(host, window, cx, false, true)
}

/// The member panel uses the same catalogue and rows with native tab stops.
pub(crate) fn render_embedded<H: Host>(
    host: &H, window: &mut Window, cx: &mut Context<H>, enabled: bool,
) -> AnyElement {
    render_options(host, window, cx, true, enabled)
}

pub(crate) fn embedded_key<H: Host>(
    host: &mut H, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<H>,
) -> bool {
    if event.keystroke.key != "escape" {
        return false;
    }
    if host.menu().page != Page::Main {
        apply(host, Action::Open(Page::Main), window, cx);
    } else if host.menu().embedded_models
        && options::partition(host.source(cx).rows).model.is_some()
    {
        host.menu_mut().embedded_models = false;
        host.menu().focus(cx).focus(window, cx);
        cx.notify();
    } else {
        return false;
    }
    window.prevent_default();
    true
}

fn render_options<H: Host>(
    host: &H, window: &mut Window, cx: &mut Context<H>, embedded: bool, enabled: bool,
) -> AnyElement {
    let source = host.source(cx);
    let (p, zh) = (source.palette, source.zh);
    let repair = source.repair;
    let embedded_model_label = (embedded && host.menu().page == Page::Main)
        .then(|| options::partition(source.rows).model.map(|index| options::chip_text(&source.rows[index], zh)))
        .flatten();
    let max_height = if embedded {
        (window.viewport_size().height * 0.45).min(px(375.))
    } else if let Some(trigger) = host.menu().bounds() {
        // Keep the trigger and the gap clear when neither side fits the full menu.
        let space = trigger.top().max(window.viewport_size().height - trigger.bottom());
        (space - px(12.)).clamp(px(0.), px(390.))
    } else {
        return div().into_any_element();
    };
    let page = host.menu().page;
    let show_models = !embedded || host.menu().embedded_models;
    let sections = sections(host, cx);
    let composing = host.menu().search.as_ref().is_some_and(|s| {
        s.read(cx).focus_handle(cx).is_focused(window)
            && s.update(cx, |input, cx| {
                input.marked_text_range(window, cx).is_some()
            })
    });
    let mut menu = if embedded {
        div().id("group-member-options")
            .accessibility_id("group-member-options")
            .role(Role::Group)
            .flex().flex_col().min_h_0().max_h(max_height).overflow_y_scroll()
    } else {
        threadterm_mac::menu(p.into()).id("model-menu")
            .when(!composing, |el| el.key_context("ChatModelKeys"))
            .accessibility_id("model-menu")
            .role(Role::Group)
            .w(px(300.))
            .max_w_full()
            .max_h(max_height)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                if key(this, e, w, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if this.menu().bounds().is_some_and(|bounds| bounds.contains(&event.position)) {
                    return;
                }
                this.set_open(false);
                cx.notify();
            }))
    }.gap(px(3.));
    if let Some(current) = embedded_model_label {
        menu = menu.child(
            threadterm_mac::menu_item("group-member-model", tr(zh, "模型", "Model"), p.into(), false, !enabled)
                .accessibility_id("group-member-model")
                .track_focus(host.menu().focus(cx))
                .tab_stop(enabled)
                .child(div().flex_1().child(tr(zh, "模型", "Model")))
                .child(div().text_color(p.muted).child(current))
                .on_click(cx.listener(|host, _, _, cx| {
                    host.menu_mut().embedded_models = !host.menu().embedded_models;
                    cx.notify();
                })),
        );
    }
    if page != Page::Main && !repair {
        menu = menu.child(
            threadterm_mac::menu_item("model-menu-back", tr(zh, "返回会话选项", "Back to session options"), p.into(), false, false)
                .accessibility_id("model-menu-back")
                .when(embedded, |row| row.track_focus(host.menu().focus(cx)).tab_stop(true))
                .child(threadterm_mac::menu_ink(icon("arrow-left", 14., p.muted), p.muted, false))
                .child(tr(zh, "返回会话选项", "Back to session options"))
                .on_click(
                    cx.listener(|this, _, w, cx| apply(this, Action::Open(Page::Main), w, cx)),
                ),
        );
    } else if show_models && enabled && let Some(input) = &host.menu().search {
        menu = menu.child(
            threadterm_mac::field(p.into()).flex_none().gap(px(9.))
                .when(window.last_input_was_keyboard() && input.read(cx).focus_handle(cx).is_focused(window),
                    |frame| threadterm_mac::focus_ring(frame, p.into()))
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
        .track_scroll(&host.menu().scroll)
        .overflow_y_scroll()
        .flex()
        .flex_col();
    let mut bottom = div().flex_none().flex().flex_col();
    let mut inserted_list = false;
    for section in &sections {
        if section.layout == Layout::Models && !show_models {
            continue;
        }
        let scrolls =
            page != Page::Main || matches!(section.layout, Layout::Models | Layout::Radio);
        let mut children = Vec::<AnyElement>::new();
        let inline = embedded && section.layout == Layout::Segmented;
        if !section.title.is_empty() && !inline {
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
            .map(|row| model_row(host, row, section.layout, embedded, enabled, cx))
            .collect();
        if section.layout == Layout::Segmented {
            let track = threadterm_mac::segment_track(p.into()).children(entries);
            children.push(if inline {
                div().flex().items_center().gap(px(8.))
                    .child(div().w(px(68.)).flex_none().text_size(px(12.)).text_color(p.muted).child(section.title.clone()))
                    .child(track.flex_1().min_w_0())
                    .into_any_element()
            } else {
                track.into_any_element()
            });
        } else {
            children.extend(entries);
        }
        if embedded && section.layout != Layout::Models {
            if !inserted_list && show_models && page == Page::Main {
                menu = menu.child(list);
                list = div().id("empty-model-options");
                inserted_list = true;
            }
            menu = menu.children(children);
        } else if scrolls {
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
    if !inserted_list && (!embedded || show_models && page == Page::Main) {
        menu = menu.child(list);
    }
    if !embedded {
        menu = menu.child(bottom);
    }
    if let Some(value) = &host.menu().applying {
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
    } else if let Some(error) = &host.menu().failure {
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
    menu.into_any_element()
}

fn model_row<H: Host>(
    host: &H, row: &Row, layout: Layout, embedded: bool, enabled: bool, cx: &mut Context<H>,
) -> AnyElement {
    let source = host.source(cx);
    let (p, zh) = (source.palette, source.zh);
    let action = row.action.clone();
    let compact = layout == Layout::Segmented;
    let id = row.id.clone();
    let active = !embedded && host.menu().active.as_ref() == Some(&id);
    let provider = source.provider.to_owned();
    let summary_tip = row.summary.clone();
    let icon_offset =
        super::model_icon_offset(&row.title, if layout == Layout::Models { 1.5 } else { 0.5 });
    let mut el = threadterm_mac::menu_item(SharedString::from(id.clone()),
        format!("{} {}", row.title, row.summary).trim().to_owned(), p.into(), active, !enabled)
        .accessibility_id(id.clone()).role(Role::Button).min_w_0()
        .when(embedded, |entry| entry.tab_stop(enabled))
        .when(!summary_tip.is_empty(), |el| {
            el.tooltip(move |window, cx| crate::tooltip(summary_tip.clone(), window, cx))
        })
        .when(compact, |s| s.flex_1().px(px(4.)).rounded(px(threadterm_mac::radius::SEGMENT)).justify_center())
        .when(compact && row.selected && !active, |s| s.bg(p.control).text_color(p.primary))
        .on_click(cx.listener(move |this, _, w, cx| {
            this.menu_mut().active = Some(id.clone());
            apply(this, action.clone(), w, cx);
        }));
    if layout == Layout::Models {
        el = el.child(
            div()
                .size(px(14.))
                .flex_none()
                .relative()
                .top(icon_offset)
                .child(crate::tile(&provider, 14., &p)),
        );
    }
    if let Some(glyph) = row.glyph {
        el = el.child(threadterm_mac::menu_ink(icon(glyph, 14., p.muted), p.muted, active));
    }
    el = el.child(
        div()
            .min_w_0()
            .truncate()
            .when(!compact, |s| s.flex_1())
            .child(row.title.clone()),
    );
    if row.recommended && layout == Layout::Models {
        el = el.child(
            threadterm_mac::menu_ink(div(), p.muted, active)
                .rounded_full()
                .px(px(5.))
                .text_size(px(11.))
                .bg(p.soft)
                .child(tr(zh, "推荐", "Recommended")),
        );
    }
    if !compact && !row.summary.is_empty() {
        el = el.child(
            threadterm_mac::menu_ink(div(), p.muted, active)
                .min_w_0().truncate().text_size(px(11.))
                .child(row.summary.clone()),
        );
    }
    if let Some(on) = row.switch {
        el = el
            .role(Role::Switch)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .child(threadterm_mac::switch(p.into(), on));
    } else if matches!(row.action, Action::Open(_)) {
        if !embedded {
            el = el.child(threadterm_mac::menu_ink(icon("chevron-right", 14., p.muted), p.muted, active));
        }
    } else {
        el = el.role(Role::RadioButton).aria_toggled(if row.selected {
            Toggled::True
        } else {
            Toggled::False
        });
        if row.selected && !compact {
            el = el.child(
                threadterm_mac::menu_ink(icon("check", 14., p.primary), p.primary, active)
                    .relative()
                    .top(icon_offset),
            );
        }
    }
    el.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Layout, Page, catalogue};
    use serde_json::json;
    #[test]
    fn trigger_preserves_default_effort_and_relaxed_permission_labels() {
        let rows = super::UiOption::parse_rows(&json!({"options":[
            {"id":"effort","value":"high","choices":[{"value":"high"}]},
            {"id":"sandbox","value":"danger-full-access","choices":[{"value":"danger-full-access"}]},
            {"id":"fast","value":"on","choices":[{"value":"off"},{"value":"on"}]}
        ]}));
        assert_eq!(
            super::labels(&rows, true),
            (
                "默认模型".into(),
                Some("高".into()),
                vec!["沙箱 · 完全访问".into()]
            )
        );
        assert_eq!(
            super::labels(&[], false),
            ("Default model".into(), None, vec![])
        );
    }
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

    #[test]
    fn speed_with_three_tiers_is_segmented_and_keeps_its_tip() {
        let ui = super::super::Ui::parse(&json!({"options":[{
            "id":"speed","name":"Speed","category":"speed","value":"ultrafast",
            "choices":[
                {"value":"default","name":"Standard"},
                {"value":"priority","name":"Fast","description":"2x speed"},
                {"value":"ultrafast","name":"Ultrafast","description":"Fastest"}
            ]
        }]}));
        let sections = catalogue(&ui.options, Page::Main, "", "Codex", true);
        assert!(sections[0].layout == Layout::Segmented);
        assert_eq!(sections[0].title, "速度");
        assert_eq!(sections[0].rows[1].title, "快速");
        assert_eq!(sections[0].rows[1].summary, "2x speed");
        assert_eq!(sections[0].rows[2].title, "极速");
    }
}

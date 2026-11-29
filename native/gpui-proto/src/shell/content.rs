//! The right-hand content pane belongs to the selected session. Resizing changes a
//! proportion, so restoring a session at a different window size still fits both panes.
use super::*;
use gpui_kit::base::Button;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    File { path: String },
    Diff { path: String, scope: String },
    Browser,
    Details,
}

impl Content {
    fn label(&self, zh: bool) -> String {
        match self {
            Self::File { path } | Self::Diff { path, .. } => {
                path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()
            }
            Self::Browser => if zh { "预览" } else { "Preview" }.into(),
            Self::Details => if zh {
                "会话详情"
            } else {
                "Session details"
            }
            .into(),
        }
    }

    fn glyph(&self) -> &'static str {
        match self {
            Self::File { .. } => "file",
            Self::Diff { .. } => "git-branch",
            Self::Browser => "globe",
            Self::Details => "info",
        }
    }
}

#[derive(Default)]
struct SessionContent {
    items: Vec<Content>,
    current: Option<usize>,
    ratio: Option<f32>,
    default_ratio: f32,
    editor: Option<(Entity<Workbench>, Subscription)>,
    document: Option<Content>,
    tabs_scroll: ScrollHandle,
    external_files: HashMap<String, String>,
    before_details: Option<Content>,
    details_return_focus: Option<WeakFocusHandle>,
}

impl SessionContent {
    fn select(&mut self, item: Content) {
        if self.items.is_empty() {
            self.default_ratio = if item == Content::Browser { 0.5 } else { 0.45 };
        }
        let index = self
            .items
            .iter()
            .position(|entry| entry == &item)
            .unwrap_or_else(|| {
                self.items.push(item);
                self.items.len() - 1
            });
        self.current = Some(index);
        self.tabs_scroll.scroll_to_item(index);
    }

    fn select_details(&mut self, return_focus: Option<WeakFocusHandle>) {
        if self.selected() != Some(&Content::Details) {
            self.before_details = self.selected().cloned();
            self.details_return_focus = return_focus;
        }
        self.select(Content::Details);
    }

    fn close_details(&mut self) -> (Option<Content>, Option<WeakFocusHandle>) {
        let previous = self.before_details.take();
        let focus = self.details_return_focus.take();
        self.remove(&Content::Details);
        if let Some(previous) = previous.clone()
            && self.items.contains(&previous)
        {
            self.select(previous);
        }
        (previous, focus)
    }

    fn remove(&mut self, item: &Content) {
        let Some(index) = self.items.iter().position(|entry| entry == item) else {
            return;
        };
        self.items.remove(index);
        self.current = self.current.and_then(|selected| {
            (!self.items.is_empty()).then(|| {
                if selected > index {
                    selected - 1
                } else {
                    selected.min(self.items.len() - 1)
                }
            })
        });
        if let Some(index) = self.current {
            self.tabs_scroll.scroll_to_item(index);
        }
    }

    fn selected(&self) -> Option<&Content> {
        self.current.and_then(|index| self.items.get(index))
    }
}

pub(super) struct ContentState {
    sessions: HashMap<String, SessionContent>,
    divider: FocusHandle,
    menu_button: FocusHandle,
    menu: FocusHandle,
    add_button: FocusHandle,
    add_menu: FocusHandle,
    active_tab: FocusHandle,
    pub(super) menu_open: bool,
    menu_is_add: bool,
    menu_index: usize,
    pub(super) drag: Option<(f32, f32)>,
    opened: Option<Instant>,
    dismissed: Option<(Content, Instant)>,
}

impl ContentState {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            sessions: HashMap::new(),
            divider: cx.focus_handle(),
            menu_button: cx.focus_handle(),
            menu: cx.focus_handle(),
            add_button: cx.focus_handle(),
            add_menu: cx.focus_handle(),
            active_tab: cx.focus_handle(),
            menu_open: false,
            menu_is_add: false,
            menu_index: 0,
            drag: None,
            opened: None,
            dismissed: None,
        }
    }

    pub(super) fn editors(&self) -> impl Iterator<Item = Entity<Workbench>> + use<'_> {
        self.sessions
            .values()
            .filter_map(|state| state.editor.as_ref().map(|(editor, _)| editor.clone()))
    }

    pub(super) fn retain(&mut self, known: &HashSet<String>) {
        self.sessions.retain(|id, _| known.contains(id));
    }

    pub(super) fn finish_transition(&mut self) {
        self.dismissed = None;
        self.opened = None;
        self.menu_open = false;
        self.menu_is_add = false;
        self.drag = None;
    }

    pub(super) fn closing(&self) -> bool {
        self.dismissed.is_some()
    }
}

fn bounded_extent(ratio: f32, available: f32, stacked: bool) -> f32 {
    let minimum = (if stacked { 160_f32 } else { 360_f32 }).min(available / 2.);
    (ratio * available).clamp(minimum, available - minimum)
}

fn pane_button(id: impl Into<ElementId>, label: String, p: Palette) -> Button {
    Button::new(id)
        .accessibility_label(label)
        .h(px(26.))
        .px(px(6.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .cursor_pointer()
        .hover(move |s| s.bg(p.fill_hover))
        .active(move |s| s.bg(p.fill_selected))
        .focus_visible(move |s| s.border_2().border_color(p.primary))
}

impl Shell {
    fn session_content(&self) -> Option<&SessionContent> {
        self.content.sessions.get(self.active.as_ref()?)
    }

    pub(super) fn single_browser(&self) -> bool {
        self.session_content()
            .is_some_and(|s| s.items.as_slice() == [Content::Browser])
    }

    pub(super) fn selected_content(&self) -> Option<&Content> {
        self.session_content()?.selected()
    }

    fn content_label(&self, content: &Content) -> String {
        if content != &Content::Details {
            return content.label(self.zh);
        }
        let name = self
            .active
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
            .map(|session| session.title.as_str())
            .unwrap_or_default();
        if self.zh {
            format!("会话详情 · {name}")
        } else {
            format!("Session details · {name}")
        }
    }

    /// The fixed browser entry used beside an open content tab strip or the closed-pane tab bar.
    pub(super) fn render_content_add_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        div()
            .id("content-add-anchor")
            .relative()
            .flex_none()
            .child(
                pane_button(
                    "content-add",
                    if zh {
                        "打开浏览器…（Ctrl+Alt+/）"
                    } else {
                        "Open browser… (Ctrl+Alt+/)"
                    }
                    .into(),
                    p,
                )
                .accessibility_id("content-add")
                .track_focus(&self.content.add_button)
                .child(icon("plus", 14., p.muted))
                .on_click(cx.listener(|s, _, w, cx| {
                    s.content.menu_open = !s.content.menu_open || !s.content.menu_is_add;
                    s.content.menu_is_add = true;
                    if s.content.menu_open {
                        s.content.add_menu.focus(w, cx);
                    }
                    cx.notify();
                })),
            )
            .when(self.content.menu_open && self.content.menu_is_add, |el| {
                el.child(self.content_add_menu(cx))
            })
            .into_any_element()
    }

    fn content_add_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let label = if self.zh {
            "打开浏览器…"
        } else {
            "Open browser…"
        };
        deferred(
            div()
                .id("content-add-menu")
                .accessibility_id("content-add-menu")
                .role(Role::Menu)
                .track_focus(&self.content.add_menu)
                .absolute()
                .right_0()
                .top(px(32.))
                .w(px(210.))
                .p(px(4.))
                .bg(p.raised)
                .rounded(px(8.))
                .border_1()
                .border_color(p.border)
                .shadow_md()
                .occlude()
                .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                    s.content.menu_open = false;
                    cx.notify();
                }))
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                    match e.keystroke.key.as_str() {
                        "escape" => {
                            s.content.menu_open = false;
                            s.content.add_button.focus(w, cx);
                        }
                        "enter" | "space" => {
                            s.content.menu_open = false;
                            s.open_session_browser(w, cx);
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(
                    pane_button("content-open-browser", label.into(), p)
                        .accessibility_id("content-open-browser")
                        .role(Role::MenuItem)
                        .justify_start()
                        .child(icon("globe", 14., p.muted))
                        .child(div().flex_1().child(label))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.faint)
                                .child("Ctrl+Alt+/"),
                        )
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.content.menu_open = false;
                            s.open_session_browser(w, cx);
                        })),
                )
                .with_animation(
                    "content-add-menu-fade",
                    Animation::new(Duration::from_millis(120)),
                    |el, progress| el.opacity(progress),
                ),
        )
        .into_any_element()
    }

    pub fn open_content(&mut self, content: Content, window: &mut Window, cx: &mut Context<Self>) {
        self.open_content_at(content, None, window, cx);
    }

    /// Opens this session's unique details tab and restores the supplied source focus when it closes.
    pub(super) fn open_session_details(
        &mut self,
        return_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_content_at_with_focus(
            Content::Details,
            None,
            return_focus.map(|handle| handle.downgrade()),
            window,
            cx,
        );
    }

    fn open_content_at(
        &mut self,
        content: Content,
        location: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_content_at_with_focus(content, location, None, window, cx);
    }

    fn open_content_at_with_focus(
        &mut self,
        content: Content,
        location: Option<(u32, u32)>,
        return_focus: Option<WeakFocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active.clone() else {
            return;
        };
        if self.page != Page::Session || self.catalogue_scope.is_some() {
            return;
        }
        if matches!(content, Content::Details)
            && self.sessions.iter().all(|session| session.id != id)
        {
            return;
        }
        self.sidebar_views.selected = super::SidebarView::Sessions; // ux2-b: file selections replace the tool fallback
        let opening = self.selected_content().is_none();
        self.content.dismissed = None;
        self.content.menu_open = false;
        self.runs.panel_scope = None;
        let state = self.content.sessions.entry(id).or_default();
        if content == Content::Details {
            state.select_details(
                return_focus.or_else(|| window.focused(cx).map(|handle| handle.downgrade())),
            );
        } else {
            state.select(content);
        }
        if opening {
            self.content.opened = Some(Instant::now());
        }
        self.activate_content(location, window, cx);
    }

    pub(super) fn open_document_at(
        &mut self,
        path: String,
        location: Option<(u32, u32)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_content_at(Content::File { path }, location, w, cx);
    }

    /// The sidebar file list can pin a document as it opens it. The content
    /// editor is the authoritative workbench for the right-hand tab, while
    /// the ordinary workspace workbench might not exist at all.
    pub(super) fn pin_content_document(&mut self, path: String, cx: &mut Context<Self>) {
        let editor = self
            .active
            .as_ref()
            .and_then(|id| self.content.sessions.get(id))
            .and_then(|state| state.editor.as_ref().map(|(editor, _)| editor.clone()));
        if let Some(editor) = editor {
            editor.update(cx, |editor, cx| editor.pin_document_if_unpinned(path, cx));
        }
    }

    pub(super) fn open_external_document(
        &mut self,
        path: String,
        external_id: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active.clone() else {
            return;
        };
        self.content
            .sessions
            .entry(id)
            .or_default()
            .external_files
            .insert(path.clone(), external_id);
        self.open_content(Content::File { path }, w, cx);
    }

    fn activate_content(
        &mut self,
        location: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = self.selected_content().cloned();
        self.details_open = item == Some(Content::Details);
        self.browser_open = item == Some(Content::Browser);
        match item {
            Some(Content::Browser) => {
                self.sync_browser_scope(window, cx);
                self.ensure_browser(window, cx);
            }
            Some(Content::Details) => {
                if let Some(id) = self.active.clone() {
                    self.load_documents(&id, cx);
                }
            }
            Some(doc) => {
                self.load_content_document(doc, location, window, cx);
            }
            None => {}
        }
        cx.notify();
    }

    fn load_content_document(
        &mut self,
        doc: Content,
        location: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active.clone() else {
            return;
        };
        let Some(scope) = self.panel_scope(cx) else {
            return;
        };
        let view = self
            .content
            .sessions
            .get(&id)
            .and_then(|state| state.editor.as_ref().map(|(editor, _)| editor.clone()));
        let wb = if let Some(wb) = view.filter(|wb| wb.read(cx).scope() == &scope) {
            if self.content.sessions[&id].document.as_ref() == Some(&doc) && location.is_none() {
                return;
            }
            wb
        } else {
            let Some((wb, sub)) = self.create_workbench(scope.clone(), window, cx) else {
                return;
            };
            let root = self
                .projects
                .iter()
                .find(|p| p.id == scope.project_id)
                .map(|p| p.path.clone().into());
            let members = self
                .sessions
                .iter()
                .filter(|s| {
                    s.project_id.as_ref() == Some(&scope.project_id)
                        && s.worktree_path == scope.worktree_path
                })
                .map(|s| s.id.clone())
                .chain(std::iter::once(id.clone()))
                .collect::<Vec<_>>();
            wb.update(cx, |wb, cx| {
                wb.set_project_root(root);
                wb.set_host_sessions(
                    &self.sessions,
                    &members,
                    Some(id.clone()),
                    &self.store.read(cx).providers.clone(),
                    cx,
                );
                wb.set_sessions(members, Some(id.clone()), cx);
            });
            self.content.sessions.entry(id.clone()).or_default().editor = Some((wb.clone(), sub));
            wb
        };
        wb.update(cx, |wb, cx| match &doc {
            Content::File { path } => match self.content.sessions[&id].external_files.get(path) {
                Some(external_id) => wb.open_external_id(external_id.clone(), path.clone(), cx),
                None => wb.open_file(path.clone(), location, cx),
            },
            Content::Diff { path, scope } => wb.open_content_diff(path.clone(), scope, cx),
            _ => {}
        });
        self.content.sessions.entry(id).or_default().document = Some(doc);
    }

    pub(super) fn close_content_item(
        &mut self,
        item: &Content,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .active
            .as_ref()
            .and_then(|id| self.content.sessions.get_mut(id))
        else {
            return;
        };
        if !state.items.contains(item) {
            return;
        }
        let was_active = state.selected() == Some(item);
        let (restored_content, return_focus) = if item == &Content::Details {
            state.close_details()
        } else {
            state.remove(item);
            (None, None)
        };
        let empty = state.items.is_empty();
        self.content.menu_open = false;
        if empty {
            self.content.opened = None;
            self.content.dismissed = Some((item.clone(), Instant::now()));
            self.focus_session(window, cx);
        }
        if was_active {
            self.activate_content(None, window, cx);
            if item == &Content::Details {
                if restored_content == Some(Content::Browser) {
                    if let Some((browser, _)) = &self.browser {
                        browser.update(cx, |browser, cx| browser.focus_current(window, cx));
                    }
                } else if let Some(focus) = return_focus.and_then(|handle| handle.upgrade()) {
                    focus.focus(window, cx);
                } else if !empty {
                    self.content.active_tab.focus(window, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn content_extent(&self, available: f32, stacked: bool) -> f32 {
        let ratio = self
            .session_content()
            .map(|s| s.ratio.unwrap_or(s.default_ratio))
            .filter(|r| *r > 0.)
            .unwrap_or(0.5);
        bounded_extent(ratio, available, stacked)
    }

    fn set_content_ratio(&mut self, ratio: f32, cx: &mut Context<Self>) {
        if let Some(id) = self.active.clone() {
            self.content.sessions.entry(id).or_default().ratio = Some(ratio);
        }
        cx.notify();
    }

    fn apply_preset(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.content.menu_open = false;
        self.content.menu_is_add = false;
        self.content.menu_button.focus(w, cx);
        self.set_content_ratio([0.5, 0.63, 0.37][index], cx);
    }

    pub(super) fn content_divider(
        &self,
        extent: f32,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let width = self.content_extent(extent, stacked);
        let ring = self.p.primary;
        let handle = self.content.divider.clone();
        div()
            .id("content-divider")
            .accessibility_id("content-divider")
            .role(Role::Splitter)
            .aria_label(if self.zh {
                "调整内容窗格"
            } else {
                "Resize content pane"
            })
            .aria_orientation(if stacked {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            })
            .aria_value(format!("{:.0}%", width / extent * 100.))
            .track_focus(&handle)
            .tab_stop(true)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .rounded_full()
                    .bg(self.p.border)
                    .when(stacked, |mark| mark.h(px(2.)).w(px(28.)))
                    .when(!stacked, |mark| mark.w(px(2.)).h(px(28.))),
            )
            .absolute()
            .when(stacked, |edge| {
                edge.left_0()
                    .right_0()
                    .top(px(-4.))
                    .h(px(8.))
                    .cursor(CursorStyle::ResizeUpDown)
            })
            .when(!stacked, |edge| {
                edge.top_0()
                    .bottom_0()
                    .left(px(-4.))
                    .w(px(8.))
                    .cursor(CursorStyle::ResizeLeftRight)
            })
            .hover(move |s| s.bg(ring.opacity(0.35)))
            .active(move |s| s.bg(ring.opacity(0.55)))
            .focus_visible(move |s| s.border_2().border_color(ring))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    handle.focus(w, cx);
                    if e.click_count == 2 {
                        s.content.drag = None;
                        s.set_content_ratio(0.5, cx);
                    } else {
                        s.content.drag = Some((
                            f32::from(if stacked { e.position.y } else { e.position.x }),
                            width,
                        ));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                let ratio = match e.keystroke.key.as_str() {
                    "home" => 0.5,
                    "up" if stacked => (width + 16.) / extent,
                    "down" if stacked => (width - 16.) / extent,
                    "left" if !stacked => (width + 16.) / extent,
                    "right" if !stacked => (width - 16.) / extent,
                    _ => return,
                };
                s.set_content_ratio(bounded_extent(ratio, extent, stacked) / extent, cx);
                cx.stop_propagation();
            }))
    }

    pub(super) fn track_content_drag(
        &self,
        root: Div,
        extent: f32,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        root.on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
            if let Some((origin, width)) = s.content.drag {
                if e.pressed_button != Some(MouseButton::Left) {
                    s.content.drag = None;
                } else {
                    let current = f32::from(if stacked { e.position.y } else { e.position.x });
                    s.set_content_ratio(
                        bounded_extent((width + origin - current) / extent, extent, stacked)
                            / extent,
                        cx,
                    );
                }
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|s, _, _, cx| {
                if s.content.drag.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .on_mouse_exit(cx.listener(|s, _, _, cx| {
            if s.content.drag.take().is_some() {
                cx.notify();
            }
        }))
    }

    fn content_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let labels = if self.zh {
            ["均分", "内容优先", "聊天优先"]
        } else {
            ["Equal split", "Wider content", "Wider chat"]
        };
        let mut menu = div()
            .id("content-presets")
            .accessibility_id("content-presets")
            .role(Role::Menu)
            .track_focus(&self.content.menu)
            .absolute()
            .right(px(6.))
            .top(px(32.))
            .w(px(148.))
            .p(px(4.))
            .flex()
            .flex_col()
            .bg(p.raised)
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .shadow_md()
            .occlude()
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                s.content.menu_open = false;
                cx.notify();
            }))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                match e.keystroke.key.as_str() {
                    "escape" => {
                        s.content.menu_open = false;
                        s.content.menu_button.focus(w, cx);
                    }
                    "up" => s.content.menu_index = (s.content.menu_index + 2) % 3,
                    "down" => s.content.menu_index = (s.content.menu_index + 1) % 3,
                    "enter" | "space" => s.apply_preset(s.content.menu_index, w, cx),
                    _ => return,
                }
                cx.notify();
                cx.stop_propagation();
            }));
        for (i, label) in labels.into_iter().enumerate() {
            menu = menu.child(
                pane_button(("pane-preset", i), label.into(), p)
                    .accessibility_id(format!("pane-preset-{i}"))
                    .role(Role::MenuItem)
                    .justify_start()
                    .when(i == self.content.menu_index, |r| r.bg(p.fill_selected))
                    .child(label)
                    .on_click(cx.listener(move |s, _, w, cx| s.apply_preset(i, w, cx))),
            );
        }
        deferred(menu.with_animation(
            "content-menu-fade",
            Animation::new(Duration::from_millis(120)),
            |el, progress| el.opacity(progress),
        ))
        .into_any_element()
    }

    pub(super) fn render_content(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut opacity = 1.;
        if let Some((_, start)) = &self.content.dismissed {
            opacity = 1. - (start.elapsed().as_secs_f32() / 0.085).min(1.);
            if opacity == 0. {
                self.content.dismissed = None;
                return None;
            }
            w.request_animation_frame();
        } else if let Some(start) = self.content.opened {
            opacity = (start.elapsed().as_secs_f32() / 0.15).min(1.);
            if opacity < 1. {
                w.request_animation_frame();
            } else {
                self.content.opened = None;
            }
        }
        let item = self
            .selected_content()
            .cloned()
            .or_else(|| self.content.dismissed.as_ref().map(|(i, _)| i.clone()))?;
        let p = self.p;
        let zh = self.zh;
        let body = match &item {
            Content::Browser => self
                .browser
                .as_ref()
                .map(|(view, _)| view.clone().into_any_element()),
            Content::Details => self.render_details(w, cx),
            _ if self.panel_scope(cx).is_none() => Some(self.folder_prompt(cx)),
            _ => {
                if !self.content.closing() {
                    self.load_content_document(item.clone(), None, w, cx);
                }
                self.session_content()
                    .and_then(|state| state.editor.as_ref())
                    .map(|(editor, _)| editor.update(cx, |wb, cx| wb.content_body(w, cx)))
            }
        }
        .unwrap_or_else(|| {
            div()
                .p(px(12.))
                .text_color(p.muted)
                .child(if self.content.closing() {
                    ""
                } else if zh {
                    "正在连接…"
                } else {
                    "Connecting…"
                })
                .into_any_element()
        });
        let state = self.session_content()?;
        let items = &state.items;
        let mut tabs = div()
            .id("content-tabs")
            .accessibility_id("content-tabs")
            .role(Role::TabList)
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&state.tabs_scroll)
            .flex()
            .items_center()
            .gap(px(2.))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                let Some(state) = s.session_content() else {
                    return;
                };
                let Some(index) = state.current else { return };
                let len = state.items.len();
                let next = match e.keystroke.key.as_str() {
                    "left" => (index + len - 1) % len,
                    "right" => (index + 1) % len,
                    "home" => 0,
                    "end" => len - 1,
                    _ => return,
                };
                let item = state.items[next].clone();
                s.open_content(item, w, cx);
                s.content.active_tab.focus(w, cx);
                cx.stop_propagation();
            }));
        if items.len() > 1 || item == Content::Details {
            for (index, entry) in items.iter().enumerate() {
                let select = entry.clone();
                let label = self.content_label(entry);
                tabs = tabs.child(
                    pane_button(("content-tab", index), label.clone(), p)
                        .accessibility_id(format!("content-tab-{index}"))
                        .role(Role::Tab)
                        .aria_selected(entry == &item)
                        .flex_none()
                        .max_w(px(180.))
                        .tab_stop(entry == &item)
                        .when(entry == &item, |b| {
                            b.bg(p.control).track_focus(&self.content.active_tab)
                        })
                        .child(icon(entry.glyph(), 13., p.muted))
                        .child(div().truncate().child(label))
                        .on_click(
                            cx.listener(move |s, _, w, cx| s.open_content(select.clone(), w, cx)),
                        ),
                );
            }
        } else {
            tabs = tabs
                .child(icon(item.glyph(), 14., p.muted))
                .child(div().truncate().child(self.content_label(&item)));
        }
        let standalone = items.len() <= 1 && item == Content::Browser;
        let close = item.clone();
        let bar = div()
            .flex_none()
            .gap(px(2.))
            .flex()
            .items_center()
            .when(standalone, |bar| {
                bar.absolute().right(px(4.)).top_0().h(px(42.))
            })
            .when(!standalone, |bar| {
                bar.h(px(32.))
                    .px(px(8.))
                    .bg(p.tabbar)
                    .border_b_1()
                    .border_color(p.border)
                    .child(tabs)
            })
            .child(self.render_content_add_button(cx))
            .child(
                pane_button(
                    "content-menu",
                    if zh {
                        "窗格比例"
                    } else {
                        "Pane proportions"
                    }
                    .into(),
                    p,
                )
                .accessibility_id("content-menu")
                .track_focus(&self.content.menu_button)
                .child(icon("ellipsis", 14., p.muted))
                .on_click(cx.listener(|s, _, w, cx| {
                    s.content.menu_open = !s.content.menu_open || s.content.menu_is_add;
                    s.content.menu_is_add = false;
                    if s.content.menu_open {
                        s.content.menu_index = 0;
                        s.content.menu.focus(w, cx);
                    }
                    cx.notify();
                })),
            )
            .child(
                pane_button(
                    "content-close",
                    if zh {
                        "关闭当前内容"
                    } else {
                        "Close current item"
                    }
                    .into(),
                    p,
                )
                .accessibility_id("content-close")
                .child(icon("x", 14., p.muted))
                .on_click(cx.listener(move |s, _, w, cx| s.close_content_item(&close, w, cx))),
            );
        Some(
            div()
                .id("content-pane")
                .accessibility_id("content-pane")
                .role(Role::Pane)
                .size_full()
                .overflow_hidden()
                .bg(p.editor)
                .border_l_1()
                .border_color(p.border)
                .child(
                    div()
                        .relative()
                        .left(px(14. * (1. - opacity)))
                        .opacity(opacity)
                        .size_full()
                        .flex()
                        .flex_col()
                        .text_size(px(12.))
                        .children(if standalone {
                            vec![
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(body)
                                    .into_any_element(),
                                bar.into_any_element(),
                            ]
                        } else {
                            vec![
                                bar.into_any_element(),
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(body)
                                    .into_any_element(),
                            ]
                        })
                        .when(self.content.menu_open && !self.content.menu_is_add, |el| {
                            el.child(self.content_menu(cx))
                        }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Content, SessionContent, bounded_extent};

    #[test]
    fn split_ratios_fit_both_sides_and_use_wide_displays() {
        assert_eq!(bounded_extent(0.63, 2000., false), 1260.);
        assert_eq!(bounded_extent(0.63, 740., false), 380.);
        assert_eq!(bounded_extent(0.1, 1000., false), 360.);
        assert_eq!(bounded_extent(0.5, 600., true), 300.);
    }

    #[test]
    fn content_selection_and_saved_ratio_belong_to_the_session() {
        let file = Content::File {
            path: "src/main.rs".into(),
        };
        let mut pane = SessionContent::default();
        pane.select(file.clone());
        assert_eq!(pane.default_ratio, 0.45);
        pane.ratio = Some(0.62);
        pane.select(Content::Browser);
        pane.select(file.clone());
        assert_eq!(pane.items.len(), 2);
        pane.remove(&Content::Browser);
        assert_eq!(pane.selected(), Some(&file));
        pane.remove(&file);
        assert_eq!(pane.selected(), None);
        pane.select(Content::Browser);
        assert_eq!(pane.ratio, Some(0.62));
        let mut other = SessionContent::default();
        other.select(Content::Browser);
        assert_eq!(other.default_ratio, 0.5);
        assert_eq!(other.ratio, None);
    }

    #[test]
    fn details_are_unique_and_restore_the_previous_content() {
        let file = Content::File {
            path: "src/main.rs".into(),
        };
        let mut pane = SessionContent::default();
        pane.select(file.clone());
        pane.select_details(None);
        pane.select_details(None);
        assert_eq!(
            pane.items
                .iter()
                .filter(|item| *item == &Content::Details)
                .count(),
            1
        );
        assert_eq!(pane.selected(), Some(&Content::Details));
        let (previous, _) = pane.close_details();
        assert_eq!(previous, Some(file.clone()));
        assert_eq!(pane.selected(), Some(&file));
    }
}

use super::*;

fn pending_status_word(kinds: impl IntoIterator<Item = String>, acceptance_pending: bool) -> Option<crate::widgets_status::StatusWord> {
    let mut chosen = acceptance_pending.then_some(crate::widgets_status::StatusWord::Accept);
    for kind in kinds {
        let next = match kind.as_str() {
            "approval" => crate::widgets_status::StatusWord::Approve,
            "waiting" | "input" | "question" => crate::widgets_status::StatusWord::Answer,
            "error" | "failed" | "interrupted" => crate::widgets_status::StatusWord::Error,
            "completed" | "accept" => crate::widgets_status::StatusWord::Accept,
            _ => continue,
        };
        let priority = |word| match word {
            crate::widgets_status::StatusWord::Approve => 4,
            crate::widgets_status::StatusWord::Answer => 3,
            crate::widgets_status::StatusWord::Error => 2,
            crate::widgets_status::StatusWord::Accept => 1,
        };
        if chosen.map_or(true, |current| priority(next) > priority(current)) {
            chosen = Some(next);
        }
    }
    chosen
}

/// Per-window workspace pane controls. Pane content remains owned by the shell,
/// so this lightweight state never renders one chat or terminal entity twice.
#[derive(Default)]
pub(super) struct Panes {
    pub(super) menu: Option<Point<Pixels>>,
    tab_scroll: ScrollHandle,
    active_tab_focus: Option<FocusHandle>,
    menu_focus: Option<FocusHandle>,
    primary_menu_focus: Option<FocusHandle>,
    secondary_menu_focus: Option<FocusHandle>,
    menu_return: PaneFocus,
    pub(super) split: Option<Split>,
    pub(super) secondary: Option<String>,
    focus: PaneFocus,
    fullscreen: Option<PaneFocus>,
    popouts: HashMap<String, usize>,
    popout_observers: Vec<Subscription>,
}

#[cfg(test)]
mod tests {
    use super::{PaneFocus, Panes, Split, pending_status_word};
    use crate::widgets_status::StatusWord;

    #[test]
    fn inbox_status_words_prioritize_actionable_decisions() {
        assert_eq!(
            pending_status_word(["completed".to_owned(), "failed".to_owned()], false),
            Some(StatusWord::Error)
        );
        assert_eq!(
            pending_status_word(["waiting".to_owned(), "approval".to_owned()], true),
            Some(StatusWord::Approve)
        );
        assert_eq!(
            pending_status_word(std::iter::empty(), true),
            Some(StatusWord::Accept)
        );
    }

    #[test]
    fn activating_secondary_swaps_panes_without_collapsing_split() {
        let mut panes = Panes {
            split: Some(Split::Horizontal),
            secondary: Some("secondary".into()),
            focus: PaneFocus::Secondary,
            ..Default::default()
        };

        panes.activate(Some("primary"), "secondary");

        assert_eq!(panes.secondary.as_deref(), Some("primary"));
        assert_eq!(panes.split, Some(Split::Horizontal));
        assert_eq!(panes.focus, PaneFocus::Primary);
    }

    #[test]
    fn activating_an_unrelated_tab_preserves_secondary_pane() {
        let mut panes = Panes {
            split: Some(Split::Vertical),
            secondary: Some("secondary".into()),
            focus: PaneFocus::Secondary,
            ..Default::default()
        };

        panes.activate(Some("primary"), "third");

        assert_eq!(panes.secondary.as_deref(), Some("secondary"));
        assert_eq!(panes.split, Some(Split::Vertical));
        assert_eq!(panes.focus, PaneFocus::Primary);
    }

    #[test]
    fn activating_secondary_without_a_primary_cannot_leave_a_duplicate_pane() {
        let mut panes = Panes {
            split: Some(Split::Horizontal),
            secondary: Some("secondary".into()),
            focus: PaneFocus::Secondary,
            ..Default::default()
        };

        panes.activate(None, "secondary");

        assert_eq!(panes.secondary, None);
        assert_eq!(panes.split, None);
        assert_eq!(panes.focus, PaneFocus::Primary);
    }

    #[test]
    fn closing_either_visible_pane_clears_split_state() {
        for (closed, active) in [("secondary", Some("primary")), ("primary", Some("primary"))] {
            let mut panes = Panes {
                split: Some(Split::Horizontal),
                secondary: Some("secondary".into()),
                focus: PaneFocus::Secondary,
                fullscreen: Some(PaneFocus::Secondary),
                ..Default::default()
            };

            panes.closed(closed, active);

            assert_eq!(panes.secondary, None);
            assert_eq!(panes.split, None);
            assert_eq!(panes.focus, PaneFocus::Primary);
            assert_eq!(panes.fullscreen, None);
        }
    }

    #[test]
    fn closing_a_background_tab_preserves_both_visible_panes() {
        let mut panes = Panes {
            split: Some(Split::Vertical),
            secondary: Some("secondary".into()),
            focus: PaneFocus::Secondary,
            ..Default::default()
        };

        panes.closed("background", Some("primary"));

        assert_eq!(panes.secondary.as_deref(), Some("secondary"));
        assert_eq!(panes.split, Some(Split::Vertical));
        assert_eq!(panes.focus, PaneFocus::Secondary);
    }

    #[test]
    fn popout_visibility_is_reference_counted() {
        let mut panes = Panes::default();

        panes.popout_opened("session");
        panes.popout_opened("session");
        panes.popout_closed("session");
        assert!(panes.has_popout("session"));

        panes.popout_closed("session");
        assert!(!panes.has_popout("session"));
    }

    #[test]
    fn closing_a_pane_does_not_drop_its_live_popout_reference() {
        let mut panes = Panes {
            split: Some(Split::Horizontal),
            secondary: Some("secondary".into()),
            focus: PaneFocus::Secondary,
            ..Default::default()
        };
        panes.popout_opened("secondary");

        panes.closed("secondary", Some("primary"));

        assert_eq!(panes.secondary, None);
        assert_eq!(panes.split, None);
        assert!(panes.has_popout("secondary"));
        panes.popout_closed("secondary");
        assert!(!panes.has_popout("secondary"));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Split {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PaneFocus {
    #[default]
    Primary,
    Secondary,
}

impl Panes {
    pub(super) fn leave_fullscreen(&mut self) {
        self.fullscreen = None;
    }
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            active_tab_focus: Some(cx.focus_handle()),
            menu_focus: Some(cx.focus_handle()),
            primary_menu_focus: Some(cx.focus_handle()),
            secondary_menu_focus: Some(cx.focus_handle()),
            ..Default::default()
        }
    }

    pub(super) fn covered(&self) -> bool {
        self.menu.is_some()
    }

    fn activate(&mut self, previous: Option<&str>, next: &str) {
        if self.secondary.as_deref() == Some(next) {
            self.secondary = previous.filter(|id| *id != next).map(ToOwned::to_owned);
            if self.secondary.is_none() {
                self.split = None;
            }
        }
        self.focus = PaneFocus::Primary;
    }

    fn closed(&mut self, id: &str, active: Option<&str>) {
        if self.secondary.as_deref() == Some(id) || active == Some(id) {
            self.secondary = None;
            self.split = None;
            self.focus = PaneFocus::Primary;
            self.fullscreen = None;
        }
    }

    fn has_popout(&self, id: &str) -> bool {
        self.popouts.get(id).copied().unwrap_or_default() > 0
    }

    fn popout_opened(&mut self, id: &str) {
        *self.popouts.entry(id.to_owned()).or_default() += 1;
    }

    fn popout_closed(&mut self, id: &str) {
        let Some(count) = self.popouts.get_mut(id) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.popouts.remove(id);
        }
    }
}

impl Shell {
    /// Keeps a split stable when its secondary session is activated through any
    /// navigation route: the old primary simply trades places with it.
    pub(super) fn prepare_workspace_activation(&mut self, next: &str) {
        self.panes.activate(self.active.as_deref(), next);
        if let Some(index) = self.tabs.iter().position(|tab| tab == next) {
            self.panes.tab_scroll.scroll_to_item(index);
        }
    }

    /// Both displayed panes remain visible lease holders.
    pub(super) fn pane_keeps_visible(&self, id: &str) -> bool {
        self.panes.secondary.as_deref() == Some(id) || self.panes.has_popout(id)
    }

    /// Called by the central close path, including sidebar and context actions.
    pub(super) fn workspace_tab_closed(&mut self, id: &str) {
        self.panes.closed(id, self.active.as_deref());
    }

    /// A tab only hides a live session. Surface that consequence once per session.
    pub(super) fn note_background_session_hint(&mut self, id: &str, cx: &mut Context<Self>) {
        let still_running = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .is_some_and(|session| {
                !session.read_only && !session.released && matches!(
                    session.status.as_str(),
                    "starting" | "running" | "waiting" | "idle"
                )
            });
        if still_running && !self.tab_close_hint_seen {
            self.tab_close_hint_seen = true;
            self.show_notice(
                if self.zh {
                    "会话仍在后台运行"
                } else {
                    "Session is still running in the background"
                }
                .into(),
                true,
                cx,
            );
        }
    }

    fn focused_session_id(&self) -> Option<&str> {
        match self.panes.focus {
            PaneFocus::Secondary => self.panes.secondary.as_deref(),
            PaneFocus::Primary => self.active.as_deref(),
        }
    }

    fn select_secondary(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.active.as_deref() == Some(id.as_str()) {
            return;
        }
        if let Some(previous) = self.panes.secondary.replace(id.clone())
            && previous != id
            && !self.panes.has_popout(&previous)
        {
            self.store
                .update(cx, |store, _| store.set_visible(&previous, false));
        }
        if !self.tabs.contains(&id) {
            self.tabs.push(id.clone());
        }
        self.ensure_session_view(&id, window, cx);
        self.store
            .update(cx, |store, _| store.set_visible(&id, true));
        self.panes.focus = PaneFocus::Secondary;
        self.panes.fullscreen = None;
        cx.notify();
    }

    fn dismiss_secondary(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.panes.secondary.take() {
            if !self.panes.has_popout(&id) {
                self.store
                    .update(cx, |store, _| store.set_visible(&id, false));
            }
        }
        self.panes.split = None;
        self.panes.focus = PaneFocus::Primary;
        self.panes.fullscreen = None;
        self.fullscreen = false;
    }

    pub(super) fn tab_bar(&self, room: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let overview = self
            .active_chat()
            .filter(|_| self.page == Page::Session)
            .and_then(|view| view.update(cx, |view, cx| view.header_overview(cx)));
        // The width each tab would get: the bar less its padding, ＋ and the overview chip.
        let count = self.tabs.len().max(1) as f32;
        let narrow = (room - 24. - 36. - if overview.is_some() { 120. } else { 0. }) / count < 110.;
        let tabs: Vec<AnyElement> = self
            .tabs
            .iter()
            .filter_map(|id| {
                if let Some(room) = self.rooms.get(id) {
                    return Some((id, room.read(cx).title.clone(), None, None, false));
                }
                let session = self.sessions.iter().find(|s| &s.id == id)?;
                let provider = if session.mode == "terminal" {
                    session
                        .terminal_agent
                        .clone()
                        .unwrap_or_else(|| "shell".into())
                } else {
                    session.provider.clone()
                };
                let store = self.store.read(cx);
                let inbox_status = pending_status_word(
                    store.inbox_items.iter().filter(|item| {
                        item.session_id == session.id && store.needs_attention(item)
                    }).map(|item| item.kind.clone()),
                    store.has_pending_acceptance_for(&session.id),
                );
                let status_word = inbox_status.or_else(|| match crate::sidebar::activity_state(session) {
                    "awaiting_approval" => Some(crate::widgets_status::StatusWord::Approve),
                    "awaiting_input" | "awaiting_user" => Some(crate::widgets_status::StatusWord::Answer),
                    _ if matches!(session.status.as_str(), "failed" | "error") => Some(crate::widgets_status::StatusWord::Error),
                    _ => None,
                });
                let running = status_word.is_none() && crate::sidebar::attention(session) == "running";
                Some((id, session.title.clone(), Some(provider), status_word, running))
            })
            .map(|(id, title, provider, status_word, running)| {
                let active = self.active.as_deref() == Some(id.as_str());
                let divider = !active
                    && self
                        .tabs
                        .iter()
                        .position(|tab| tab == id)
                        .and_then(|index| self.tabs.get(index + 1))
                        .is_some_and(|next| self.active.as_deref() != Some(next.as_str()));
                let (open, context, keyboard_context, keyboard_open, close) =
                    (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
                div()
                    .id(SharedString::from(format!("tab-{}", id)))
                    .accessibility_id(format!("workspace-tab-{id}"))
                    .role(Role::Tab)
                    .aria_selected(active)
                    .aria_label(title.clone())
                    .focusable()
                    .tab_stop(active)
                    .when_some(self.panes.active_tab_focus.as_ref().filter(|_| active), |tab, focus| tab.track_focus(focus))
                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                    .group("tab")
                    .h(px(if active { 33. } else { 32. }))
                    .when(!active, |tab| tab.mb(px(1.)))
                    .w(px(if active { 200. } else if narrow { 106. } else { 153. }))
                    .flex_shrink(1.)
                    .min_w(px(if active { 120. } else if status_word.is_some() { 146. } else { 106. }))
                    .pl(px(9.))
                    .rounded_t(px(8.))
                    .relative()
                    .when(active, |this| this.bg(p.bg))
                    .when(!active, |this| this.hover(move |s| s.bg(p.fill_hover)))
                    .active(move |s| s.bg(p.fill_selected))
                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_session(open.clone(), window, cx)
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        let next = match event.keystroke.key.as_str() {
                            "enter" if event.keystroke.modifiers == Modifiers::alt() && this.sessions.iter().any(|s| s.id == keyboard_open) => {
                                let opener = window.focused(cx);
                                this.open_session(keyboard_open.clone(), window, cx);
                                this.open_session_details(opener, window, cx);
                                cx.stop_propagation();
                                return;
                            }
                            "enter" | "space" => Some(keyboard_open.clone()),
                            "left" | "up" => this.tabs.iter().position(|tab| tab == &keyboard_open)
                                .and_then(|index| index.checked_sub(1)).and_then(|index| this.tabs.get(index)).cloned(),
                            "right" | "down" => this.tabs.iter().position(|tab| tab == &keyboard_open)
                                .and_then(|index| this.tabs.get(index + 1)).cloned(),
                            "home" => this.tabs.first().cloned(),
                            "end" => this.tabs.last().cloned(),
                            "f10" if event.keystroke.modifiers.shift => {
                                this.open_session_menu(&keyboard_context, point(px(16.), px(64.)), cx);
                                cx.stop_propagation();
                                return;
                            }
                            _ => return,
                        };
                        if let Some(next) = next {
                            this.open_session(next, window, cx);
                            if let Some(handle) = &this.panes.active_tab_focus { handle.focus(window, cx); }
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.open_session_menu(&context, event.position, cx);
                        }),
                    )
                    .child(provider.map_or_else(
                        || icon("users", 16., p.muted).into_any_element(),
                        |p_id| {
                            crate::settings::terminal_icons::mark(
                                &p_id,
                                16.,
                                p,
                                &self.store.read(cx).settings,
                            )
                            .into_any_element()
                        },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if active { p.text } else { p.muted })
                            .child(SharedString::from(if narrow && !active {
                                title.chars().take(4).collect::<String>()
                            } else {
                                title
                            })),
                    )
                    .when_some(status_word, |tab, kind| {
                        tab.child(crate::widgets_status::status_word(kind, self.zh, p))
                    })
                    .when(running, |tab| tab.child(crate::widgets_status::quiet_spinner(format!("tab-running-{id}"), p)))
                    .child(
                        gpui_kit::base::Button::new(SharedString::from(format!("close-{}", id)))
                            .accessibility_id(format!("workspace-tab-close-{id}"))
                            .role(Role::Button)
                            .accessibility_label(if self.zh {
                                "关闭标签（会话继续运行）"
                            } else {
                                "Close tab (session continues running)"
                            })
                            .tooltip({
                                let label = if self.zh {
                                    "关闭标签（会话继续运行）"
                                } else {
                                    "Close tab (session continues running)"
                                };
                                move |window, cx| crate::tooltip(label, window, cx)
                            })
                            .flex_none()
                            .size(px(28.))
                            .mr(px(2.))
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(p.fill_selected))
                            .active(move |s| s.bg(p.soft))
                            .focus_visible(move |s| s.border_2().border_color(p.primary))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(&close, window, cx);
                            }))
                            .child(icon("x", 12., p.muted)),
                    )
                    // GPUI has no CSS masks. A pane-coloured square with a tabbar-coloured circle
                    // cut into its upper corner gives the same concave shoulder silhouette.
                    .when(active, |tab| {
                        tab.child(
                            div()
                                .absolute()
                                .left(px(-8.))
                                .bottom(px(0.))
                                .w(px(8.))
                                .h(px(9.))
                                .bg(p.bg)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(-8.))
                                        .top(px(-8.))
                                        .size(px(16.))
                                        .rounded_full()
                                        .bg(p.tabbar),
                                ),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(-8.))
                                .bottom(px(0.))
                                .w(px(8.))
                                .h(px(9.))
                                .bg(p.bg)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(-8.))
                                        .top(px(-8.))
                                        .size(px(16.))
                                        .rounded_full()
                                        .bg(p.tabbar),
                                ),
                        )
                    })
                    .when(divider, |tab| {
                        tab.child(
                            div()
                                .absolute()
                                .right(px(0.))
                                .top(px(8.))
                                .bottom(px(8.))
                                .w(px(1.))
                                .bg(p.border),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .id("workspace-tabs")
            .h(px(SESSION_TAB_BAR_HEIGHT))
            .flex_none()
            .bg(p.tabbar)
            .pl(px(20.))
            .pr(px(8.))
            .flex()
            .items_end()
            .gap(px(0.))
            .child(
                div()
                    .id("workspace-tab-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.panes.tab_scroll)
                    .flex()
                    .items_end()
                    .children(tabs),
            )
            .child(
                div()
                    .id("new-tab")
                    .accessibility_id("new-tab")
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    .aria_label(if self.zh {
                        "新建会话"
                    } else {
                        "New session"
                    })
                    .tooltip({
                        let text = if self.zh {
                            "新建会话"
                        } else {
                            "New session"
                        };
                        move |window, cx| crate::tooltip(text, window, cx)
                    })
                    .flex_none()
                    .size(px(28.))
                    .ml(px(15.))
                    .mb(px(3.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .active(move |s| s.bg(p.fill_selected))
                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.new_session_in_scope(window, cx)),
                    )
                    .child(icon("plus", 15., p.muted)),
            )
            .child(div().flex_1())
            // A narrow chat's overview chip (`ChatOverview.tsx` puts it in the header there).
            .when_some(overview, |this, overview| {
                this.child(
                    div()
                        .flex_none()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .child(overview),
                )
            })
            .when(self.selected_content().is_none(), |bar| bar.child(self.render_content_add_button(cx)))
            .child(
                tip(
                    icon_button("workspace-actions", "ellipsis", &p),
                    if self.zh {
                        "窗格操作"
                    } else {
                        "Pane actions"
                    },
                )
                .mb(px(3.))
                .accessibility_id("workspace-actions")
                .role(Role::Button)
                .aria_label(if self.zh {
                    "窗格操作"
                } else {
                    "Pane actions"
                })
                .map(|button| self.workspace_menu_button(button, None, cx)),
            )
    }

    fn workspace_menu_button(
        &self,
        button: Stateful<Div>,
        focus: Option<PaneFocus>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let bounds = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
        let measured = bounds.clone();
        let pressed = self.p.fill_selected;
        let button_focus = match focus {
            Some(PaneFocus::Secondary) => self.panes.secondary_menu_focus.clone(),
            _ => self.panes.primary_menu_focus.clone(),
        };
        button
            .tab_stop(true)
            .active(move |button| button.bg(pressed))
            .when_some(button_focus, |button, focus| button.track_focus(&focus))
            .relative()
            .child(
                canvas(move |at, _, _| measured.set(Some(at)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if let Some(focus) = focus {
                    this.panes.focus = focus;
                }
                this.panes.menu_return = focus.unwrap_or(PaneFocus::Primary);
                this.panes.menu = this
                    .panes
                    .menu
                    .is_none()
                    .then(|| bounds.get().map_or(event.position(), |at| at.origin));
                if this.panes.menu.is_some() {
                    if let Some(menu_focus) = &this.panes.menu_focus {
                        menu_focus.focus(window, cx);
                    }
                }
                cx.notify();
            }))
    }

    pub(super) fn render_workspace_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let at = self.panes.menu?;
        let p = self.p;
        let zh = self.zh;
        let focused = self.focused_session_id().map(ToOwned::to_owned);
        let focused_session = focused
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|session| &session.id == id));
        let focused_room = focused
            .as_ref()
            .is_some_and(|id| self.rooms.contains_key(id));
        let can_pop_out = focused_room || focused_session.is_some_and(|session| !session.read_only);
        let can_fork = focused_session.is_some_and(|session| {
            session.mode == "chat"
                && !session.read_only
                && !matches!(session.status.as_str(), "starting" | "running" | "waiting")
        });
        let item = |id: &'static str,
                    glyph: &'static str,
                    text: &'static str,
                    icon_color: Hsla,
                    text_color: Hsla| {
            div()
                .id(id)
                .accessibility_id(id)
                .role(Role::MenuItem)
                .aria_label(text)
                .h(px(30.))
                .px(px(9.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(text_color)
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .active(move |row| row.bg(p.fill_selected))
                .focus_visible(move |row| row.border_2().border_color(p.primary))
                .child(icon(glyph, 14., icon_color))
                .child(text)
        };
        Some(
            div()
                .id("workspace-menu-scrim")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.panes.menu = None;
                        cx.notify();
                    }),
                )
                .child(deferred(
                    anchored()
                        .position(point(window.viewport_size().width - px(8.), at.y))
                        .anchor(Anchor::TopRight)
                        .snap_to_window_with_margin(px(8.))
                        .child(
                            div()
                                .id("workspace-menu")
                                .accessibility_id("workspace-menu")
                                .role(Role::Menu)
                                .aria_label(if zh {
                                    "窗格操作"
                                } else {
                                    "Pane actions"
                                })
                                .when_some(self.panes.menu_focus.clone(), |menu, focus| menu.track_focus(&focus))
                                .w(px(280.))
                                .max_w(window.viewport_size().width - px(16.))
                                .max_h(window.viewport_size().height - px(16.))
                                .overflow_y_scroll()
                                .p(px(4.))
                                .rounded(px(10.))
                                .bg(p.raised)
                                .border_1()
                                .border_color(p.border)
                                .shadow(vec![BoxShadow {
                                    color: hsla(0., 0., 0., 0.25),
                                    offset: point(px(0.), px(8.)),
                                    blur_radius: px(24.),
                                    spread_radius: px(0.),
                                    inset: false,
                                }])
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                                    match event.keystroke.key.as_str() {
                                        "escape" => {
                                            this.panes.menu = None;
                                            let opener = match this.panes.menu_return {
                                                PaneFocus::Primary => this.panes.primary_menu_focus.as_ref(),
                                                PaneFocus::Secondary => this.panes.secondary_menu_focus.as_ref(),
                                            };
                                            if let Some(opener) = opener {
                                                opener.focus(window, cx);
                                            }
                                        }
                                        "down" => window.focus_next(cx),
                                        "up" => window.focus_prev(cx),
                                        "home" => {
                                            if let Some(focus) = &this.panes.menu_focus {
                                                focus.focus(window, cx);
                                                window.focus_next(cx);
                                            }
                                        }
                                        "end" => { window.focus_prev(cx); }
                                        _ => return,
                                    }
                                    cx.notify();
                                    cx.stop_propagation();
                                }))
                                .child(
                                    item(
                                        "workspace-fullscreen",
                                        "panel-right",
                                        if zh {
                                            "全屏窗格"
                                        } else {
                                            "Fullscreen pane"
                                        },
                                        hsla(0., 0., 1., 1.),
                                        hsla(0., 0., 1., 1.),
                                    )
                                    .bg(p.primary)
                                    .hover(move |row| row.bg(p.primary))
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            if this.fullscreen {
                                                this.fullscreen = false;
                                                this.panes.fullscreen = None;
                                            } else {
                                                this.panes.fullscreen = Some(this.panes.focus);
                                                this.fullscreen = true;
                                            }
                                            this.panes.menu = None;
                                            // The menu's opener disappears in fullscreen.
                                            // Give Escape a live focus target in the new layout.
                                            this.overlay_visible = false;
                                            this.previous_focus = None;
                                            this.focus.focus(window, cx);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    item(
                                        "workspace-split-horizontal",
                                        "columns-2",
                                        if zh { "左右拆分" } else { "Split right" },
                                        p.muted,
                                        p.text,
                                    )
                                    .hover(move |row| row.bg(p.fill_hover))
                                    .when(self.panes.split.is_some(), |row| row.opacity(0.4))
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if this.panes.split.is_some() {
                                                return;
                                            }
                                            this.panes.split = Some(Split::Horizontal);
                                            this.panes.focus = if this.panes.secondary.is_some() {
                                                PaneFocus::Secondary
                                            } else {
                                                PaneFocus::Primary
                                            };
                                            this.panes.menu = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    item(
                                        "workspace-split-vertical",
                                        "rows-2",
                                        if zh { "上下拆分" } else { "Split down" },
                                        p.muted,
                                        p.text,
                                    )
                                    .hover(move |row| row.bg(p.fill_hover))
                                    .when(self.panes.split.is_some(), |row| row.opacity(0.4))
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if this.panes.split.is_some() {
                                                return;
                                            }
                                            this.panes.split = Some(Split::Vertical);
                                            this.panes.focus = if this.panes.secondary.is_some() {
                                                PaneFocus::Secondary
                                            } else {
                                                PaneFocus::Primary
                                            };
                                            this.panes.menu = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .when(can_pop_out, |menu| {
                                    menu.child(
                                        item(
                                            "workspace-popout",
                                            "picture-in-picture",
                                            if zh {
                                                "弹出为浮窗"
                                            } else {
                                                "Open floating window"
                                            },
                                            p.muted,
                                            p.text,
                                        )
                                        .hover(move |row| row.bg(p.fill_hover))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.pop_out_session(cx);
                                            }),
                                        ),
                                    )
                                })
                                .child(
                                    item(
                                        "workspace-close-pane",
                                        "x",
                                        if zh { "关闭窗格" } else { "Close pane" },
                                        p.faint,
                                        p.faint,
                                    )
                                    .hover(move |row| row.bg(p.fill_hover))
                                    .when(self.panes.split.is_none(), |row| row.opacity(0.4))
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            if this.panes.split.is_none() {
                                                return;
                                            }
                                            if this.panes.focus == PaneFocus::Secondary {
                                                this.dismiss_secondary(cx);
                                            } else if let Some(promote) =
                                                this.panes.secondary.take()
                                            {
                                                this.panes.split = None;
                                                this.panes.focus = PaneFocus::Primary;
                                                this.panes.fullscreen = None;
                                                this.fullscreen = false;
                                                this.open_session(promote, window, cx);
                                            } else {
                                                this.dismiss_secondary(cx);
                                            }
                                            this.panes.menu = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .when(can_fork, |menu| {
                                    menu.child(
                                        div()
                                            .mt(px(2.))
                                            .pt(px(4.))
                                            .border_t_1()
                                            .border_color(p.border)
                                            .child(
                                                div()
                                                    .id("workspace-fork-session")
                                                    .accessibility_id("workspace-fork-session")
                                                    .role(Role::Button)
                                                    .aria_label(if zh {
                                                        "分叉会话"
                                                    } else {
                                                        "Fork session"
                                                    })
                                                    .h(px(24.))
                                                    .w_full()
                                                    .rounded(px(6.))
                                                    .border_1()
                                                    .border_color(p.border)
                                                    .bg(p.control)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(12.))
                                                    .cursor_pointer()
                                                    .focusable()
                                                    .tab_stop(true)
                                                    .hover(move |row| row.bg(p.fill_hover))
                                                    .active(move |row| row.bg(p.fill_selected))
                                                    .focus_visible(move |row| {
                                                        row.border_2().border_color(p.primary)
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.fork_focused_session(cx)
                                                    }))
                                                    .child(if zh {
                                                        "分叉会话"
                                                    } else {
                                                        "Fork session"
                                                    }),
                                            ),
                                    )
                                })
                                .with_animation(
                                    "workspace-menu-fade",
                                    Animation::new(std::time::Duration::from_millis(120)),
                                    |menu, progress| menu.opacity(progress),
                                ),
                        ),
                ))
                .into_any_element(),
        )
    }

    fn pop_out_session(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.focused_session_id().map(ToOwned::to_owned) else {
            return;
        };
        self.panes.menu = None;
        let options = Options {
            detached: true,
            session: Some(id.clone()),
            ..Default::default()
        };
        let store = self.store.clone();
        let palette = self.p;
        let opened = crate::open_shell_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1100.), px(760.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("ThreadTerm".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                window_background: WindowBackgroundAppearance::Opaque,
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| Shell::new(palette, store, Vec::new(), options, window, cx))
            },
        );
        match opened {
            Ok(handle) => {
                let popped_window = handle.window_id();
                let popped_session = id.clone();
                let shell = cx.weak_entity();
                self.panes.popout_opened(&id);
                let observer = cx.on_window_closed(move |cx, closed_window| {
                    if closed_window != popped_window {
                        return;
                    }
                    let _ = shell.update(cx, |this, cx| {
                        this.panes.popout_closed(&popped_session);
                        let still_visible = this.active.as_deref() == Some(popped_session.as_str())
                            || this.panes.secondary.as_deref() == Some(popped_session.as_str())
                            || this.panes.has_popout(&popped_session);
                        if !still_visible {
                            this.store
                                .update(cx, |store, _| store.set_visible(&popped_session, false));
                        }
                        cx.notify();
                    });
                });
                self.panes.popout_observers.push(observer);
            }
            Err(error) => self.show_issue(error.to_string(), cx),
        }
        cx.notify();
    }

    fn fork_focused_session(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.focused_session_id().map(ToOwned::to_owned) else {
            return;
        };
        let Some(epoch) = self.store.read(cx).epoch(&id) else {
            self.show_issue(
                if self.zh {
                    "会话控制权尚未就绪，无法分叉。"
                } else {
                    "Session control is not ready; unable to fork."
                }
                .to_owned(),
                cx,
            );
            return;
        };
        self.panes.menu = None;
        let visit = self.draft_visit; // ux-w3: a late fork stays a notification after navigation.
        let request = self.store.read(cx).request(
            "chat.fork",
            serde_json::json!({
                "sessionId": id,
                "itemId": null,
                "operationId": crate::store::operation_id(),
                "leaseEpoch": epoch,
            }),
        );
        let store = self.store.clone();
        cx.spawn(async move |this, cx| match request.await {
            Ok(result) => {
                store.update(cx, |store, cx| store.reload_soon(cx));
                let child = result
                    .get("session")
                    .and_then(|session| serde_json::from_value::<Session>(session.clone()).ok());
                let _ = this.update(cx, |this, cx| {
                    if let Some(child) = child {
                        let id = child.id.clone();
                        if !this.sessions.iter().any(|session| session.id == id) {
                            this.sessions.push(child);
                        }
                        if this.draft_visit == visit && this.page == Page::Session && !this.covered() {
                            this.pending_open = Some(id);
                        } else {
                            this.created_notices.push((id, None));
                        }
                    }
                    cx.notify();
                });
            }
            Err(error) => {
                let _ = this.update(cx, |this, cx| {
                    this.show_issue(error.message, cx);
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn workspace_body(
        &self,
        primary: AnyElement,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        // `visible_room` historically assumed a single active surface. A room
        // hosted in the secondary pane must continue polling and refreshing,
        // including after the two panes trade places through tab activation.
        // Reconcile here because every path that changes pane topology renders
        // the workspace, while the group catalogue itself remains single-pane.
        for (id, room) in &self.rooms {
            let visible = self.active.as_deref() == Some(id.as_str())
                || self.panes.secondary.as_deref() == Some(id.as_str());
            if room.read(cx).is_visible() != visible {
                room.update(cx, |room, cx| room.set_visible(visible, cx));
            }
        }
        let secondary_id = self
            .panes
            .secondary
            .as_ref()
            .filter(|id| self.active.as_deref() != Some(id.as_str()));
        let secondary_view = secondary_id.and_then(|id| {
            self.views
                .get(id)
                .cloned()
                .map(|view| view.into_any_element())
                .or_else(|| {
                    self.terminals
                        .get(id)
                        .map(|(view, _)| view.clone().into_any_element())
                })
                .or_else(|| {
                    self.rooms
                        .get(id)
                        .cloned()
                        .map(|room| room.into_any_element())
                })
        });
        if self.fullscreen {
            if self.panes.fullscreen == Some(PaneFocus::Secondary)
                && let Some(view) = secondary_view
            {
                return div()
                    .id("workspace-secondary-pane")
                    .accessibility_id("workspace-secondary-pane")
                    .role(Role::Pane)
                    .aria_label(if self.zh {
                        "次要窗格"
                    } else {
                        "Secondary pane"
                    })
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .child(view)
                    .into_any_element();
            }
            return div()
                .id("workspace-primary-pane")
                .accessibility_id("workspace-primary-pane")
                .role(Role::Pane)
                .aria_label(if self.zh {
                    "主要窗格"
                } else {
                    "Primary pane"
                })
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(primary)
                .into_any_element();
        }
        let Some(split) = self.panes.split else {
            return div()
                .id("workspace-primary-pane")
                .accessibility_id("workspace-primary-pane")
                .role(Role::Pane)
                .aria_label(if self.zh {
                    "主要窗格"
                } else {
                    "Primary pane"
                })
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(primary)
                .into_any_element();
        };
        let mut candidates: Vec<(String, String)> = self
            .sessions
            .iter()
            .filter(|session| {
                !session.archived && self.active.as_deref() != Some(session.id.as_str())
            })
            .map(|session| (session.id.clone(), session.title.clone()))
            .collect();
        for (id, room) in &self.rooms {
            if self.active.as_deref() != Some(id.as_str())
                && !candidates.iter().any(|(candidate, _)| candidate == id)
            {
                candidates.push((id.clone(), room.read(cx).title.clone()));
            }
        }
        candidates.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        let choices: Vec<AnyElement> = candidates
            .into_iter()
            .map(|(id, label)| {
                div()
                    .id(SharedString::from(format!("secondary-pane-{id}")))
                    .accessibility_id(format!("secondary-pane-{id}"))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |row| row.bg(p.fill_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_secondary(id.clone(), window, cx);
                    }))
                    .child(label)
                    .into_any_element()
            })
            .collect();
        let secondary_title = secondary_id
            .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
            .map(|session| session.title.clone())
            .or_else(|| {
                secondary_id
                    .and_then(|id| self.rooms.get(id))
                    .map(|room| room.read(cx).title.clone())
            });
        let secondary = div()
            .id("workspace-secondary-pane")
            .accessibility_id("workspace-secondary-pane")
            .role(Role::Pane)
            .aria_label(if self.zh {
                "次要窗格"
            } else {
                "Secondary pane"
            })
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(p.bg)
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.panes.focus = PaneFocus::Secondary;
                    cx.notify();
                }),
            )
            .when_some(secondary_view, |panel, view| {
                panel
                    .child(
                        div()
                            .h(px(43.))
                            .flex_none()
                            .px(px(20.))
                            .bg(p.tabbar)
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(icon("message-square", 16., p.muted))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(secondary_title.unwrap_or_default()),
                            )
                            .child(
                                tip(
                                    icon_button("secondary-workspace-actions", "ellipsis", &p),
                                    if self.zh {
                                        "窗格操作"
                                    } else {
                                        "Pane actions"
                                    },
                                )
                                .accessibility_id("secondary-workspace-actions")
                                .role(Role::Button)
                                .aria_label(if self.zh {
                                    "次要窗格操作"
                                } else {
                                    "Secondary pane actions"
                                })
                                .map(|button| {
                                    self.workspace_menu_button(
                                        button,
                                        Some(PaneFocus::Secondary),
                                        cx,
                                    )
                                }),
                            ),
                    )
                    .child(div().flex_1().min_h_0().child(view))
            })
            .when(self.panes.secondary.is_none(), |panel| {
                panel.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .p(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(if self.zh {
                                    "选择另一个会话"
                                } else {
                                    "Choose another session"
                                }),
                        )
                        .children(choices)
                        .when(
                            self.sessions.len() <= 1 && self.rooms.len() <= 1,
                            |picker| {
                                picker.child(
                                    div()
                                        .pt(px(6.))
                                        .text_size(px(11.))
                                        .text_color(p.faint)
                                        .child(if self.zh {
                                            "创建另一个会话后即可在此打开。"
                                        } else {
                                            "Create another session to open it here."
                                        }),
                                )
                            },
                        ),
                )
            });
        div()
            .size_full()
            .flex()
            .min_w_0()
            .min_h_0()
            .when(split == Split::Vertical, |pane| pane.flex_col())
            .child(
                div()
                    .id("workspace-primary-pane")
                    .accessibility_id("workspace-primary-pane")
                    .role(Role::Pane)
                    .aria_label(if self.zh {
                        "主要窗格"
                    } else {
                        "Primary pane"
                    })
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.panes.focus = PaneFocus::Primary;
                            cx.notify();
                        }),
                    )
                    .child(primary),
            )
            .child(
                div()
                    .when(split == Split::Horizontal, |rule| rule.w(px(1.)))
                    .when(split == Split::Vertical, |rule| rule.h(px(1.)))
                    .bg(p.border),
            )
            .child(secondary)
            .into_any_element()
    }
}

use super::*;

/// Per-window workspace pane controls. Pane content remains owned by the shell,
/// so this lightweight state never renders one chat or terminal entity twice.
#[derive(Default)]
pub(super) struct Panes {
    pub(super) menu: Option<Point<Pixels>>,
    pub(super) tab_menu: Option<(String, Point<Pixels>)>,
    pub(super) split: Option<Split>,
    pub(super) secondary: Option<String>,
    focus: PaneFocus,
    fullscreen: Option<PaneFocus>,
    pub(super) stop_confirm: Option<String>,
    popouts: HashMap<String, usize>,
    popout_observers: Vec<Subscription>,
}

#[cfg(test)]
mod tests {
    use super::{PaneFocus, Panes, Split};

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
    pub(super) fn covered(&self) -> bool {
        self.menu.is_some() || self.tab_menu.is_some()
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
    }

    /// Both displayed panes remain visible lease holders.
    pub(super) fn pane_keeps_visible(&self, id: &str) -> bool {
        self.panes.secondary.as_deref() == Some(id) || self.panes.has_popout(id)
    }

    /// Called by the central close path, including sidebar and context actions.
    pub(super) fn workspace_tab_closed(&mut self, id: &str) {
        self.panes.closed(id, self.active.as_deref());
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
        let workbench = self.workspace_workbench(cx);
        let file_active = !self.content_file && workbench.as_ref().is_some_and(|wb| wb.read(cx).file_is_active()); // ux-stub (W2)
        let count = self.tabs.len().max(1) as f32;
        let narrow = (room - 24. - 36. - if overview.is_some() { 120. } else { 0. }) / count < 110.;
        let tabs: Vec<AnyElement> = self
            .tabs
            .iter()
            .filter_map(|id| {
                if let Some(room) = self.rooms.get(id) {
                    return Some((id, room.read(cx).title.clone(), None));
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
                Some((id, session.title.clone(), Some(provider)))
            })
            .map(|(id, title, provider)| {
                let active = !file_active && self.active.as_deref() == Some(id.as_str());
                let divider = !active
                    && self
                        .tabs
                        .iter()
                        .position(|tab| tab == id)
                        .and_then(|index| self.tabs.get(index + 1))
                        .is_some_and(|next| self.active.as_deref() != Some(next.as_str()));
                let quiet_close = narrow && !active;
                let (open, context, close, details) = (id.clone(), id.clone(), id.clone(), id.clone());
                div()
                    .id(SharedString::from(format!("tab-{}", id)))
                    .accessibility_id(format!("workspace-tab-{id}"))
                    .role(Role::Tab)
                    .aria_selected(active)
                    .aria_label(title.clone())
                    .focusable()
                    .tab_stop(true)
                    .group("tab")
                    .h(px(if active { 33. } else { 32. }))
                    .when(!active, |tab| tab.mb(px(1.)))
                    // The desktop's three-tab fixture resolves its content-sized
                    // 240px flex bases to ~153px each (23.03). GPUI does not have
                    // the browser's intrinsic flex-item sizing, so use that final
                    // measured slot rather than leaving every tab at 240px.
                    .w(px(153.))
                    .flex_shrink(1.)
                    .min_w(px(if active { 120. } else { 48. }))
                    .pl(px(9.))
                    .rounded_t(px(8.))
                    .relative()
                    .when(active, |this| this.bg(p.bg))
                    .when(!active, |this| this.hover(move |s| s.bg(p.fill_hover)))
                    .focus_visible(move |tab| tab.border_2().border_color(p.primary))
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
                        let key = &event.keystroke;
                        if key.key == "enter"
                            && key.modifiers.alt
                            && !key.modifiers.control
                            && !key.modifiers.shift
                            && this.sessions.iter().any(|session| session.id == details)
                        {
                            this.open_session_details(&details, window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            if this.sessions.iter().any(|session| session.id == context) { // ux-w1
                                this.open_session_menu(&context, event.position, cx);
                            } else {
                                this.panes.tab_menu = Some((context.clone(), event.position));
                                cx.notify();
                            }
                            cx.stop_propagation();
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
                            .child(SharedString::from(title)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("close-{}", id)))
                            .accessibility_id(format!("workspace-tab-close-{id}"))
                            .role(Role::Button)
                            .aria_label(if self.zh { "关闭标签" } else { "Close tab" })
                            .flex_none()
                            .when(quiet_close, |this| {
                                this.invisible().group_hover("tab", |s| s.visible())
                            })
                            .size(px(28.))
                            .mr(px(2.))
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(p.fill_selected))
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
            .h(px(43.))
            .flex_none()
            .overflow_hidden()
            .bg(p.tabbar)
            .pl(px(20.))
            .pr(px(8.))
            .flex()
            .items_end()
            .gap(px(0.))
            .children(tabs)
            .children(workbench.and_then(|wb| wb.update(cx, |wb, cx| wb.workspace_tabs(cx))))
            .child(
                div()
                    .id("new-tab")
                    .accessibility_id("new-tab")
                    .role(Role::Button)
                    .aria_label(if self.zh { "打开会话" } else { "Open session" })
                    .tooltip({
                        let text = if self.zh { "打开会话" } else { "Open session" };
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
                    .on_click(cx.listener(|this, _, window, cx| this.pick_session(window, cx)))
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
            .child(
                tip(
                    icon_button("workspace-actions", "ellipsis", &p),
                    if self.zh {
                        "工作区操作"
                    } else {
                        "Workspace actions"
                    },
                )
                .mb(px(3.))
                .accessibility_id("workspace-actions")
                .role(Role::Button)
                .aria_label(if self.zh {
                    "工作区操作"
                } else {
                    "Workspace actions"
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
        button
            .relative()
            .child(
                canvas(move |at, _, _| measured.set(Some(at)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if let Some(focus) = focus {
                    this.panes.focus = focus;
                }
                this.panes.menu = this
                    .panes
                    .menu
                    .is_none()
                    .then(|| bounds.get().map_or(event.position(), |at| at.origin));
                cx.notify();
            }))
    }

    pub(super) fn render_tab_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (selected, at) = self.panes.tab_menu.clone()?;
        let p = self.p;
        let zh = self.zh;
        let has_others = self.tabs.iter().any(|tab| tab != &selected);
        let action = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .accessibility_id(id)
                .role(Role::MenuItem)
                .aria_label(text)
                .h(px(24.))
                // AppContextMenu reserves the leading icon/check column even for
                // these text-only close commands.
                .pl(px(38.))
                .pr(px(9.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .text_size(px(12.))
                .cursor_pointer()
                .hover(move |row| row.bg(p.fill_hover))
                .child(text)
        };
        Some(
            div()
                .id("tab-menu-scrim")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.panes.tab_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.panes.tab_menu = None;
                        cx.notify();
                    }),
                )
                .child(deferred(
                    anchored()
                        .position(at)
                        .anchor(
                            if at.y + px(82.) > window.viewport_size().height - px(8.)
                                && at.y > px(90.)
                            {
                                Anchor::BottomLeft
                            } else {
                                Anchor::TopLeft
                            },
                        )
                        .snap_to_window_with_margin(px(8.))
                        .child(
                            div()
                                .id("tab-context-menu")
                                .accessibility_id("tab-context-menu")
                                .role(Role::Menu)
                                .aria_label(if zh { "标签操作" } else { "Tab actions" })
                                .w(px(190.))
                                .max_w(window.viewport_size().width - px(16.))
                                .max_h(window.viewport_size().height - px(16.))
                                .overflow_y_scroll()
                                .p(px(4.))
                                .rounded(px(7.))
                                .bg(p.raised)
                                .border_1()
                                .border_color(p.border)
                                .shadow(vec![BoxShadow {
                                    color: hsla(0., 0., 0., 0.2),
                                    offset: point(px(0.), px(5.)),
                                    blur_radius: px(16.),
                                    spread_radius: px(0.),
                                    inset: false,
                                }])
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .child({
                                    let id = selected.clone();
                                    action(
                                        "tab-close-current",
                                        if zh { "关闭当前" } else { "Close" },
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.panes.tab_menu = None;
                                            this.close_tab(&id, window, cx);
                                        },
                                    ))
                                })
                                .child({
                                    let id = selected.clone();
                                    action(
                                        "tab-close-others",
                                        if zh { "关闭其他" } else { "Close others" },
                                    )
                                    .when(!has_others, |row| row.opacity(0.4))
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            let close: Vec<_> = this
                                                .tabs
                                                .iter()
                                                .filter(|tab| *tab != &id)
                                                .cloned()
                                                .collect();
                                            if close.is_empty() {
                                                return;
                                            }
                                            this.panes.tab_menu = None;
                                            for tab in close {
                                                this.close_tab(&tab, window, cx);
                                            }
                                        },
                                    ))
                                })
                                .child(
                                    action(
                                        "tab-close-all",
                                        if zh { "关闭所有" } else { "Close all" },
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            let close = this.tabs.clone();
                                            this.panes.tab_menu = None;
                                            for tab in close {
                                                this.close_tab(&tab, window, cx);
                                            }
                                        },
                                    )),
                                ),
                        ),
                ))
                .into_any_element(),
        )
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
        let focused_running = focused_session.is_some_and(|session| {
            !session.read_only
                && matches!(
                    session.status.as_str(),
                    "starting" | "running" | "idle" | "waiting"
                )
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
                                    "工作区操作"
                                } else {
                                    "Workspace actions"
                                })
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
                                        |this, _, _, cx| {
                                            if this.fullscreen {
                                                this.fullscreen = false;
                                                this.panes.fullscreen = None;
                                            } else {
                                                this.panes.fullscreen = Some(this.panes.focus);
                                                this.fullscreen = true;
                                            }
                                            this.panes.menu = None;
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
                                .when(focused_running, |menu| {
                                    menu.child(
                                        item(
                                            "workspace-stop",
                                            "square",
                                            if self.panes.stop_confirm.as_deref()
                                                == self.focused_session_id()
                                            {
                                                if zh {
                                                    "确认结束会话进程"
                                                } else {
                                                    "Confirm end session process"
                                                }
                                            } else if zh {
                                                "结束会话进程"
                                            } else {
                                                "End session process"
                                            },
                                            rgb(0xff3b30).into(),
                                            rgb(0xff3b30).into(),
                                        )
                                        .hover(move |row| row.bg(p.fill_hover))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                let target = this
                                                    .focused_session_id()
                                                    .map(ToOwned::to_owned);
                                                if this.panes.stop_confirm == target
                                                    && target.is_some()
                                                {
                                                    this.stop_active_session(cx);
                                                } else {
                                                    this.panes.stop_confirm = target;
                                                    cx.notify();
                                                }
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
                                            this.panes.stop_confirm = None;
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
                                                    .hover(move |row| row.bg(p.fill_hover))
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
                                }),
                        ),
                ))
                .into_any_element(),
        )
    }

    fn stop_active_session(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.focused_session_id().map(ToOwned::to_owned) else {
            return;
        };
        self.panes.menu = None;
        self.panes.stop_confirm = None;
        let request = self.store.read(cx).request(
            "session.stop",
            serde_json::json!({
                "sessionId": id,
                "operationId": crate::store::operation_id(),
            }),
        );
        let store = self.store.clone();
        let zh = self.zh;
        cx.spawn(async move |this, cx| {
            let result = request.await;
            store.update(cx, |store, cx| store.reload_soon(cx));
            if let Err(error) = result {
                let _ = this.update(cx, |this, cx| {
                    this.show_issue(
                        if error.message.is_empty() {
                            if zh {
                                "无法结束会话，当前视图已保留。"
                            } else {
                                "Unable to end the session; this view remains open."
                            }
                            .to_owned()
                        } else {
                            error.message
                        },
                        cx,
                    );
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn pop_out_session(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.focused_session_id().map(ToOwned::to_owned) else {
            return;
        };
        self.panes.menu = None;
        self.panes.stop_confirm = None;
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
                window_background: WindowBackgroundAppearance::Transparent,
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
                        this.pending_open = Some(id);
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
                                        "工作区操作"
                                    } else {
                                        "Workspace actions"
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

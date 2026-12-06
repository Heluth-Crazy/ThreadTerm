use super::*;
use threadterm_mac as mac;

/// Per-window workspace pane controls. Pane content remains owned by the shell,
/// so this lightweight state never renders one chat or terminal entity twice.
#[derive(Default)]
pub(super) struct Panes {
    pub(super) menu: Option<Bounds<Pixels>>,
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
    use super::{PaneFocus, Panes, Split};
    use crate::{store::Store, widgets_status::StatusWord};

    #[test]
    fn inbox_status_words_prioritize_actionable_decisions() {
        use serde_json::json;
        use threadterm_client::protocol::Session;
        let parent: Session = serde_json::from_value(json!({
            "id":"p","title":"Parent","mode":"chat","provider":"codex","status":"idle"
        }))
        .unwrap();
        let child = serde_json::from_value(json!({
            "id":"c","title":"Child","mode":"chat","provider":"codex","status":"idle",
            "delegation":{"id":"del","parentSessionId":"p","state":"completed"}
        }))
        .unwrap();
        let mut store = Store::fixture(vec![], vec![parent.clone(), child]);
        store.inbox_items = serde_json::from_value(json!([
            {"id":"exit","sessionId":"p","kind":"error"}
        ]))
        .unwrap();
        assert_eq!(
            StatusWord::for_tab(&parent, &store),
            Some(StatusWord::Error)
        );
        store.inbox_items = serde_json::from_value(json!([
            {"id":"wait","sessionId":"p","kind":"waiting"},
            {"id":"decision","sessionId":"p","kind":"approval"}
        ]))
        .unwrap();
        assert_eq!(
            StatusWord::for_tab(&parent, &store),
            Some(StatusWord::Approve)
        );
        store.inbox_items.clear();
        assert_eq!(
            StatusWord::for_tab(&parent, &store),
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
                !session.read_only
                    && !session.released
                    && matches!(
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

    /// Tab width, the tab scroller's width and the active tab's index among the drawn tabs, for a tab row `room`
    /// wide. The tab row and the picture sheet under it share this geometry.
    fn tab_metrics(&self, room: f32) -> (f32, f32, Option<usize>) {
        let count = self.tabs.len().max(1) as f32;
        let available = (room - 84.).max(0.);
        let tab_width = ((available - 2. * mac::TAB_FOOT) / count).clamp(128., 200.);
        let scroll_width = (count * tab_width + 2. * mac::TAB_FOOT).min(available);
        let active = self
            .tabs
            .iter()
            .filter(|id| self.rooms.contains_key(*id) || self.sessions.iter().any(|s| &s.id == *id))
            .position(|id| self.active.as_deref() == Some(id.as_str()));
        (tab_width, scroll_width, active)
    }

    /// Over a window picture (owner 12-01, Chrome's model; designed with Astra): the chat page, the active tab and its
    /// shoulders are one translucent shape, filled once so no seam doubles the alpha, and a 1 px line just outside it
    /// traces the tab top and both shoulders, fading over 24 px along the page edge — Chrome strokes its active tab
    /// when the tab and the frame are close in contrast. `tab_row` false (no tab row shown): the page alone.
    pub(super) fn picture_sheet(&self, room: f32, tab_row: bool) -> impl IntoElement {
        let (tab_width, scroll_width, active) = self.tab_metrics(room);
        let scroll = self.panes.tab_scroll.clone();
        let (sheet, outline) = picture_sheet_colors(self.p);
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let k = 0.552_284_75;
                let foot = mac::TAB_FOOT;
                let r = mac::radius::TAB;
                let (left_edge, right_edge) = (f32::from(bounds.left()), f32::from(bounds.right()));
                let page_top = f32::from(bounds.top())
                    + if tab_row {
                        super::SESSION_TAB_BAR_HEIGHT
                    } else {
                        0.
                    };
                let bottom = f32::from(bounds.bottom());
                let at = |x: f32, y: f32| point(px(x), px(y));
                // The tab row's scroller starts 20 px in; a tab scrolled out of it leaves the page edge plain.
                let scroll_left = left_edge + 20.;
                let scroll_right = scroll_left + scroll_width;
                let tab = active.filter(|_| tab_row).and_then(|index| {
                    let left = scroll_left
                        + foot
                        + index as f32 * tab_width
                        + f32::from(scroll.offset().x);
                    let right = left + tab_width;
                    (left - foot >= scroll_left - 0.5 && right + foot <= scroll_right + 0.5)
                        .then_some((left, right))
                });
                let tab_top = page_top - 33.;
                let mut shape = PathBuilder::fill();
                shape.move_to(at(left_edge, page_top));
                if let Some((left, right)) = tab {
                    shape.line_to(at(left - foot, page_top));
                    shape.cubic_bezier_to(
                        at(left, page_top - foot),
                        at(left - foot + foot * k, page_top),
                        at(left, page_top - foot + foot * k),
                    );
                    shape.line_to(at(left, tab_top + r));
                    shape.cubic_bezier_to(
                        at(left + r, tab_top),
                        at(left, tab_top + r - r * k),
                        at(left + r - r * k, tab_top),
                    );
                    shape.line_to(at(right - r, tab_top));
                    shape.cubic_bezier_to(
                        at(right, tab_top + r),
                        at(right - r + r * k, tab_top),
                        at(right, tab_top + r - r * k),
                    );
                    shape.line_to(at(right, page_top - foot));
                    shape.cubic_bezier_to(
                        at(right + foot, page_top),
                        at(right, page_top - foot + foot * k),
                        at(right + foot - foot * k, page_top),
                    );
                }
                shape.line_to(at(right_edge, page_top));
                shape.line_to(at(right_edge, bottom));
                shape.line_to(at(left_edge, bottom));
                shape.close();
                if let Ok(shape) = shape.build() {
                    window.paint_path(shape, sheet);
                }
                let Some((left, right)) = tab else { return };
                // The outline sits just outside the shape: half a pixel above and beside the silhouette.
                let (y, top, l, rr) = (page_top - 0.5, tab_top - 0.5, left - 0.5, right + 0.5);
                let mut line = PathBuilder::stroke(px(1.));
                line.move_to(at(left - foot, y));
                line.cubic_bezier_to(
                    at(l, page_top - foot),
                    at(left - foot + foot * k, y),
                    at(l, page_top - foot + foot * k),
                );
                line.line_to(at(l, top + r));
                line.cubic_bezier_to(
                    at(l + r, top),
                    at(l, top + r - r * k),
                    at(l + r - r * k, top),
                );
                line.line_to(at(rr - r, top));
                line.cubic_bezier_to(
                    at(rr, top + r),
                    at(rr - r + r * k, top),
                    at(rr, top + r - r * k),
                );
                line.line_to(at(rr, page_top - foot));
                line.cubic_bezier_to(
                    at(right + foot, y),
                    at(rr, page_top - foot + foot * k),
                    at(right + foot - foot * k, y),
                );
                if let Ok(line) = line.build() {
                    window.paint_path(line, outline);
                }
                let fade = 24.;
                let tail = |x: f32, angle: f32| {
                    fill(
                        Bounds::new(point(px(x), px(page_top - 1.)), size(px(fade), px(1.))),
                        linear_gradient(
                            angle,
                            linear_color_stop(outline, 0.),
                            linear_color_stop(outline.alpha(0.), 1.),
                        ),
                    )
                };
                window.paint_quad(tail(left - foot - fade, 270.));
                window.paint_quad(tail(right + foot, 90.));
            },
        )
        .absolute()
        .inset_0()
    }

    /// `picture`: a window picture shows through the strip (owner 11-30: the opaque strip split the window in three);
    /// the active tab is drawn with its page by `picture_sheet`.
    pub(super) fn tab_bar(&self, room: f32, picture: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let count = self.tabs.len().max(1) as f32;
        let (tab_width, scroll_width, _) = self.tab_metrics(room);
        let available = (room - 84.).max(0.);
        let compact = tab_width < 176.;
        // Over a window picture the folder tabs keep their shape; `picture_sheet` paints the active one with its
        // page, and the others stay clear until hovered.
        let (ink_hover, ink_pressed) = if p.dark {
            (white().opacity(0.08), white().opacity(0.14))
        } else {
            (black().opacity(0.06), black().opacity(0.10))
        };
        let close_label = if self.zh {
            "关闭标签（会话继续运行）"
        } else {
            "Close tab (session continues running)"
        };
        let scroll = self.panes.tab_scroll.clone();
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
                let status_word =
                    crate::widgets_status::StatusWord::for_tab(session, self.store.read(cx));
                let running = status_word.is_none() && crate::sidebar::executing(session);
                Some((
                    id,
                    session.title.clone(),
                    Some(provider),
                    status_word,
                    running,
                ))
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
                let context_open = matches!(
                    self.menu.as_ref(),
                    Some((MenuTarget::Tab(target), _)) if target == id
                );
                let tab_trigger = mac::MenuTrigger::default();
                let tab = div()
                    .id(SharedString::from(format!("tab-{}", id)))
                    .accessibility_id(format!("workspace-tab-{id}"))
                    .role(Role::Tab)
                    .aria_selected(active)
                    .aria_label(title.clone())
                    .focusable()
                    .tab_stop(active)
                    .when_some(self.panes.active_tab_focus.as_ref().filter(|_| active), |tab, focus| tab.track_focus(focus))
                    .focus_visible(move |s| mac::focus_ring(s, t))
                    .tooltip({
                        let full_title = title.clone();
                        let status = status_word.map(|word| word.label(self.zh));
                        move |window, cx| {
                            let tip = status.map_or_else(|| full_title.clone(), |status| format!("{full_title} · {status}"));
                            crate::tooltip(tip, window, cx)
                        }
                    });
                tab_trigger.track(mac::menu_trigger(tab, context_open))
                    .group("tab")
                    .h(px(if active { 33. } else { 32. }))
                    .when(!active, |tab| tab.mb(px(1.)))
                    .w(px(tab_width))
                    .flex_none()
                    .pl(px(8.))
                    .pr(px(3.))
                    .map(|tab| mac::edge_fill(tab, mac::radius::TAB, 0., mac::Edge::Top))
                    .relative()
                    .when(active && !picture, |this| this.bg(p.bg))
                    .when(!active, |this| {
                        this.hover(move |s| s.bg(if picture { ink_hover } else { p.fill_hover }))
                    })
                    .when(!(active && picture), |this| {
                        this.active(move |s| {
                            s.bg(if picture {
                                ink_pressed
                            } else {
                                p.fill_selected
                            })
                        })
                    })
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .line_height(px(18.))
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
                            "enter"
                                if event.keystroke.modifiers == Modifiers::alt()
                                    && this.sessions.iter().any(|s| s.id == keyboard_open) =>
                            {
                                let opener = window.focused(cx);
                                this.open_session(keyboard_open.clone(), window, cx);
                                this.open_session_details(opener, window, cx);
                                cx.stop_propagation();
                                return;
                            }
                            "enter" | "space" => Some(keyboard_open.clone()),
                            "left" | "up" => this
                                .tabs
                                .iter()
                                .position(|tab| tab == &keyboard_open)
                                .and_then(|index| index.checked_sub(1))
                                .and_then(|index| this.tabs.get(index))
                                .cloned(),
                            "right" | "down" => this
                                .tabs
                                .iter()
                                .position(|tab| tab == &keyboard_open)
                                .and_then(|index| this.tabs.get(index + 1))
                                .cloned(),
                            "home" => this.tabs.first().cloned(),
                            "end" => this.tabs.last().cloned(),
                            "f10" if event.keystroke.modifiers.shift => {
                                if let Some(bounds) = tab_trigger.bounds() {
                                    this.open_tab_menu(
                                        &keyboard_context,
                                        mac::MenuPosition::Below(bounds, mac::MenuAlignment::Leading),
                                        cx,
                                    );
                                }
                                cx.stop_propagation();
                                return;
                            }
                            _ => return,
                        };
                        if let Some(next) = next {
                            this.open_session(next, window, cx);
                            if let Some(handle) = &this.panes.active_tab_focus {
                                handle.focus(window, cx);
                            }
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.open_tab_menu(&context, event.position, cx);
                        }),
                    )
                    .child(
                        mac::status_ring(
                            SharedString::from(format!("tab-ring-{id}")),
                            provider.map_or_else(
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
                            ),
                            16.,
                            running.then(|| mac::ring_ink(p.dark, p.running)),
                        )
                        .m(px(-3.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if active {
                                p.text
                            } else {
                                self.chrome_muted.unwrap_or(p.muted)
                            })
                            .child(SharedString::from(title)),
                    )
                    .when_some(status_word.filter(|_| !compact), |tab, kind| {
                        tab.child(crate::widgets_status::status_word(kind, self.zh, p))
                    })
                    .when(status_word.is_some() && compact, |tab| {
                        tab.child(div().flex_none().size(px(5.)).rounded_full().bg(p.primary))
                    })
                    .child(
                        mac::icon_button(
                            SharedString::from(format!("close-{id}")),
                            close_label,
                            t,
                            icon("x", 12., p.muted),
                        )
                        .accessibility_id(format!("workspace-tab-close-{id}"))
                        .size(px(22.))
                        .tab_stop(active)
                        .when(!active, |button| button.invisible().group_hover("tab", |s| s.visible()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab(&close, window, cx);
                        })),
                    )
                    .when(active && !picture, |tab| {
                        tab.child(mac::tab_foot(true, p.bg))
                            .child(mac::tab_foot(false, p.bg))
                    })
                    .when(divider && !picture, |tab| {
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
            .when(!picture, |bar| bar.bg(p.tabbar))
            .pl(px(20.))
            .pr(px(8.))
            .flex()
            .items_end()
            .gap(px(0.))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(scroll_width))
                    .min_w_0()
                    .h_full()
                    .child(div()
                        .id("workspace-tab-scroll")
                        .accessibility_id("workspace-tab-scroll")
                        .role(Role::TabList)
                        .size_full()
                        .px(px(mac::TAB_FOOT))
                        .overflow_x_scroll()
                        .track_scroll(&self.panes.tab_scroll)
                        .flex()
                        .items_end()
                        .children(tabs))
                    // The edge fades are painted in the strip colour, which a picture does not have.
                    .when(!picture && count * tab_width + 2. * mac::TAB_FOOT > available, |strip| {
                        strip.child(canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let offset = scroll.offset().x;
                                let width = px(24.).min(bounds.size.width * 0.5);
                                let mask = |left: Pixels, angle: f32| {
                                    fill(
                                        Bounds::new(point(left, bounds.top()), size(width, bounds.size.height)),
                                        linear_gradient(
                                            angle,
                                            linear_color_stop(p.tabbar, 0.),
                                            linear_color_stop(p.tabbar.alpha(0.), 1.),
                                        ),
                                    )
                                };
                                if offset < -px(0.5) {
                                    window.paint_quad(mask(bounds.left(), 90.));
                                }
                                if offset > -scroll.max_offset().x + px(0.5) {
                                    window.paint_quad(mask(bounds.right() - width, 270.));
                                }
                            },
                        ).absolute().inset_0())
                    }),
            )
            .child(
                mac::icon_button("new-tab", if self.zh { "新建会话" } else { "New session" }, t, icon("plus", 15., p.muted))
                    .accessibility_id("new-tab")
                    .size(px(28.))
                    .ml(px(6.))
                    .mb(px(3.))
                    .on_click(cx.listener(|this, _, window, cx| this.new_session_in_scope(window, cx))),
            )
            .child(div().flex_1())
            // ux2-a: the tool chooser lives in the right panel.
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
        let trigger = mac::MenuTrigger::default();
        let pressed = self.p.fill_selected;
        let button_focus = match focus {
            Some(PaneFocus::Secondary) => self.panes.secondary_menu_focus.clone(),
            _ => self.panes.primary_menu_focus.clone(),
        };
        let owner = focus.unwrap_or(PaneFocus::Primary);
        let button = trigger.track(mac::menu_trigger(
            button,
            self.panes.menu.is_some() && self.panes.menu_return == owner,
        ));
        button
            .tab_stop(true)
            .active(move |button| button.bg(pressed))
            .when_some(button_focus, |button, focus| button.track_focus(&focus))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(focus) = focus {
                    this.panes.focus = focus;
                }
                let was_open = this.panes.menu.is_some() && this.panes.menu_return == owner;
                this.panes.menu_return = owner;
                this.panes.menu = if was_open { None } else { trigger.bounds() };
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
        let item = |id: &'static str, glyph: &'static str, text: &'static str, disabled: bool| {
            mac::menu_item(id, text, p.into(), false, disabled)
                .accessibility_id(id)
                .child(mac::menu_ink(icon(glyph, 14., p.muted), p.muted, false))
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
                    mac::menu_below(at, mac::MenuAlignment::Trailing)
                        .child(
                            mac::menu(p.into())
                                .id("workspace-menu")
                                .accessibility_id("workspace-menu")
                                .role(Role::Menu)
                                .aria_label(if zh { "窗格操作" } else { "Pane actions" })
                                .when_some(self.panes.menu_focus.clone(), |menu, focus| {
                                    menu.track_focus(&focus)
                                })
                                .w(px(280.))
                                .max_w(window.viewport_size().width - px(16.))
                                .max_h(window.viewport_size().height - px(16.))
                                .overflow_y_scroll()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_key_down(cx.listener(
                                    |this, event: &KeyDownEvent, window, cx| {
                                        match event.keystroke.key.as_str() {
                                            "escape" => {
                                                this.panes.menu = None;
                                                let opener = match this.panes.menu_return {
                                                    PaneFocus::Primary => {
                                                        this.panes.primary_menu_focus.as_ref()
                                                    }
                                                    PaneFocus::Secondary => {
                                                        this.panes.secondary_menu_focus.as_ref()
                                                    }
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
                                            "end" => {
                                                window.focus_prev(cx);
                                            }
                                            _ => return,
                                        }
                                        cx.notify();
                                        cx.stop_propagation();
                                    },
                                ))
                                .child(
                                    item(
                                        "workspace-fullscreen",
                                        "panel-right",
                                        if zh {
                                            "全屏窗格"
                                        } else {
                                            "Fullscreen pane"
                                        },
                                        false,
                                    )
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
                                        self.panes.split.is_some(),
                                    )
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
                                        self.panes.split.is_some(),
                                    )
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
                                            false,
                                        )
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
                                        self.panes.split.is_none(),
                                    )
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
                                    menu.child(mac::separator(p.into())).child(
                                        item(
                                            "workspace-fork-session",
                                            "git-branch",
                                            if zh { "分叉会话" } else { "Fork session" },
                                            false,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.fork_focused_session(cx)
                                        })),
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
                        if this.draft_visit == visit
                            && this.page == Page::Session
                            && !this.covered()
                        {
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
                    .tab_stop(true)
                    .flex_none()
                    .h(px(threadterm_mac::BUTTON_HEIGHT))
                    .px(px(8.))
                    .rounded(px(6.))
                    // Text centred in its row, cut with an ellipsis (it was top-aligned and overflowed).
                    .flex()
                    .items_center()
                    .min_w_0()
                    .cursor_pointer()
                    .hover(move |row| row.bg(p.fill_hover))
                    .focus_visible(move |row| threadterm_mac::focus_ring(row, p.into()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_secondary(id.clone(), window, cx);
                    }))
                    .child(div().min_w_0().truncate().child(label))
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
                        .id("secondary-pane-picker")
                        .flex_1()
                        .min_h_0()
                        // A long list scrolls inside the pane (standard §7).
                        .overflow_y_scroll()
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

/// The sheet over a window picture and its outline: page colour 60% light / 50% dark, so the picture still shows in
/// the chat; the outline 22% ink (black in light, white in dark).
fn picture_sheet_colors(p: Palette) -> (Hsla, Hsla) {
    if p.dark {
        (p.bg.opacity(0.5), white().opacity(0.22))
    } else {
        (p.bg.opacity(0.6), black().opacity(0.22))
    }
}

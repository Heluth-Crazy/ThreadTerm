//! The left navigation hosts a compact, immutable review list for turn links. // ux-stub: W1 may replace this host.
use super::*;
use threadterm_client::protocol::ChatTurnReview;
use threadterm_workbench::{TurnReviewSidebar, TurnReviewSidebarEvent};

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum SidebarView {
    Sessions,
    Files,
    Search,
    Git,
}

impl Shell {
    pub fn show_sidebar_view(
        &mut self,
        view: SidebarView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.git_sidebar_visible = view == SidebarView::Git;
        if view == SidebarView::Git {
            self.sidebar_collapsed = false;
            if self.panel_scope(cx).is_none() || self.store.read(cx).client().is_none() {
                self.turn_review_sidebar = None;
            }
        }
        if view == SidebarView::Sessions {
            cx.notify();
            return;
        }
        if view == SidebarView::Git {
            cx.notify();
            return;
        }
        let panel = match view {
            SidebarView::Sessions | SidebarView::Git => unreachable!(),
            SidebarView::Files => WbView::Files,
            SidebarView::Search => WbView::Search,
        };
        if self.panel_view(cx) != Some(panel) && self.unscoped_panel != Some(panel) {
            self.toggle_panel(panel, window, cx);
        }
    }

    /// Mount (or retain) the left-side list for precisely the checkpoint pair
    /// captured by this historical turn.
    pub(crate) fn show_sidebar_turn_range(
        &mut self,
        session: &str,
        range: &ChatTurnReview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.git_sidebar_visible = true;
        let Some(scope) = self.panel_scope(cx) else {
            self.turn_review_sidebar = None;
            cx.notify();
            return true;
        };
        let Some(client) = self.store.read(cx).client() else {
            self.turn_review_sidebar = None;
            cx.notify();
            return true;
        };
        let language = if self.zh {
            WbLanguage::Chinese
        } else {
            WbLanguage::English
        };
        let theme = Self::panel_theme(&self.p);
        if let Some((view, _)) = self.turn_review_sidebar.as_ref()
            && view.read(cx).matches_range(session, &range.from, &range.to)
        {
            view.update(cx, |view, cx| view.set_theme(theme, cx));
            cx.notify();
            return true;
        }
        let session_id = session.to_owned();
        let source_range = range.clone();
        let view = cx.new(|cx| {
            TurnReviewSidebar::new(
                client,
                scope.clone(),
                session_id.clone(),
                source_range.from.clone(),
                source_range.to.clone(),
                language,
                theme,
                cx,
            )
        });
        let source_session = session_id;
        let source_scope = scope;
        let events = cx.subscribe_in(
            &view,
            window,
            move |shell, _, event: &TurnReviewSidebarEvent, window, cx| {
                if shell.active.as_deref() != Some(&source_session)
                    || shell.panel_scope(cx).as_ref() != Some(&source_scope)
                {
                    return;
                }
                let TurnReviewSidebarEvent::OpenDiff { path, from, to } = event;
                shell.open_content(
                    content::Content::Diff {
                        path: path.clone(),
                        scope: format!("checkpoint:{from}:{to}"),
                    },
                    window,
                    cx,
                );
            },
        );
        self.turn_review_sidebar = Some((view, events));
        cx.notify();
        true
    }

    pub(super) fn render_turn_review_sidebar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let body = self
            .turn_review_sidebar
            .as_ref()
            .map(|(view, _)| view.clone().into_any_element())
            .unwrap_or_else(|| {
                div()
                    .p(px(12.))
                    .text_color(p.muted)
                    .child(if self.zh {
                        "正在连接…"
                    } else {
                        "Connecting…"
                    })
                    .into_any_element()
            });
        div()
            .w(px(244.))
            .h_full()
            .flex_none()
            .min_h_0()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .child(div().flex().items_center().h(px(36.)).gap(px(6.)).child(
                div()
                    .id("turn-review-back-sessions")
                    .accessibility_id("turn-review-back-sessions")
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    .h(px(36.))
                    .flex_none()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .hover(move |row| row.bg(p.fill_hover))
                    .active(move |row| row.bg(p.fill_selected))
                    .focus_visible(move |row| row.border_2().border_color(p.primary))
                    .on_key_down(cx.listener(|shell, event: &KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "space" | "enter") {
                            shell.show_sidebar_view(SidebarView::Sessions, window, cx);
                            shell.focus_session(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_click(cx.listener(|shell, _, window, cx| {
                        shell.show_sidebar_view(SidebarView::Sessions, window, cx);
                        shell.focus_session(window, cx);
                    }))
                    .child(icon("chevron-left", 14., p.muted))
                    .child(if self.zh { "会话" } else { "Sessions" }),
            ).child(div().flex_1()).child(div().mr(px(10.)).text_size(px(12.)).text_color(p.muted).child(
                if self.zh { "Git · 本轮" } else { "Git · This turn" }
            )))
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

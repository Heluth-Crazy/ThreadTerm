//! Public entry points for the ux2 right panel.
//!
//! `// ux2-stub` presents legacy workbench entities on the right until A's
//! retained-tab panel replaces this fallback. It never expands the sidebar.
//! // ux2-icons: the fallback close control uses sidebar_modes::sidebar_icon.

use super::{sidebar_views::SidebarView, *};
pub use threadterm_workbench::review::ReviewScope;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Surface {
    Browser { service: Option<u16> },
    Terminal { session_id: Option<String> },
    Files,
    File { path: String, line: Option<u32> },
    Search,
    Review { scope: ReviewScope },
    Details,
}

impl Shell {
    /// ux2-stub. Existing working tools remain reachable during the migration.
    pub fn open_surface(&mut self, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        match surface {
            Surface::Browser { .. } => self.open_session_browser(window, cx),
            Surface::Terminal { session_id } => {
                self.sidebar_views.selected = SidebarView::Sessions;
                if let Some(session_id) = session_id.filter(|id| self.active.as_ref() != Some(id)) {
                    self.open_session(session_id, window, cx);
                }
                self.open_run_menu(window, cx);
            }
            Surface::Files => self.open_right_panel_legacy(SidebarView::Files, window, cx),
            Surface::File { path, line } => {
                self.open_document_at(path, line.map(|line| (line, 1)), window, cx)
            }
            Surface::Search => self.open_right_panel_legacy(SidebarView::Search, window, cx),
            Surface::Review { scope } => {
                self.open_right_panel_legacy(SidebarView::Git, window, cx);
                if let Some(review) = &self.sidebar_views.review {
                    review.update(cx, |review, cx| match scope {
                        ReviewScope::WorkingTree => review.select_working_tree(cx),
                        ReviewScope::ThisSession => review.select_this_session(cx),
                        ReviewScope::ThisTurn => review.select_this_turn(cx),
                    });
                }
            }
            Surface::Details => self.open_session_details(window.focused(cx), window, cx),
        }
    }

    /// ux2-stub. Show the existing workbench entity
    /// in the right half while the retained-tab implementation is unavailable.
    pub(super) fn render_right_panel_fallback(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.sidebar_views.selected;
        if view == SidebarView::Sessions {
            return None;
        }
        let body = self.sidebar_list(cx);
        let p = self.p;
        let label = match (view, self.zh) {
            (SidebarView::Files, true) => "文件",
            (SidebarView::Search, true) => "搜索",
            (SidebarView::Git, true) => "审查",
            (SidebarView::Files, false) => "Files",
            (SidebarView::Search, false) => "Search",
            (SidebarView::Git, false) => "Review",
            (SidebarView::Sessions, _) => unreachable!(),
        };
        let close = div()
            .id("right-panel-fallback-close")
            .accessibility_id("right-panel-fallback-close")
            .role(Role::Button)
            .aria_label(if self.zh {
                "关闭工具"
            } else {
                "Close tool"
            })
            .size(px(24.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |button| button.bg(p.fill_hover))
            .active(move |button| button.bg(p.fill_selected))
            .focusable()
            .tab_stop(true)
            .focus_visible(move |button| button.border_2().border_color(p.primary))
            .on_click(cx.listener(|shell, _, window, cx| {
                shell.sidebar_views.selected = SidebarView::Sessions;
                shell.catalogue_state.tree_focus.focus(window, cx);
                cx.notify();
            }))
            .child(super::sidebar_modes::sidebar_icon("x", 14., p.muted));
        let header = div()
            .h(px(32.))
            .px(px(10.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(p.border)
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label)
            .child(close);
        let panel = div()
            .id("right-panel-fallback")
            .accessibility_id("right-panel-fallback")
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(p.raised)
            .border_l_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().child(body));
        Some(panel.into_any_element())
    }
}

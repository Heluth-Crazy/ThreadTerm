// ux-stub: W1 replaces the sidebar switch. The Git host is usable independently.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarView {
    #[default]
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
        self.sidebar_collapsed = false;
        self.git_sidebar_visible = view == SidebarView::Git;
        if self.git_sidebar_visible {
            self.enter_review(window, cx);
        }
        let panel = match view {
            SidebarView::Files => Some(WbView::Files),
            SidebarView::Search => Some(WbView::Search),
            _ => None,
        };
        if let Some(panel) = panel
            && self.panel_view(cx) != Some(panel)
        {
            self.toggle_panel(panel, window, cx);
        }
        cx.notify();
    }
}

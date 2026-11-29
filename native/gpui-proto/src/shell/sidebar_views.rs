// ux-stub · W1 supplies the sidebar switch, retained views and narrow rail at merge.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SidebarView {
    Sessions,
    Files,
    Search,
    Git,
}

impl Shell {
    pub fn show_sidebar_view(&mut self, view: SidebarView, w: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_collapsed = false;
        let target = match view {
            SidebarView::Sessions => None,
            SidebarView::Files => Some(WbView::Files),
            SidebarView::Search => Some(WbView::Search),
            SidebarView::Git => Some(WbView::SourceControl),
        };
        match target {
            Some(target) if self.panel_view(cx) != Some(target) => self.toggle_panel(target, w, cx),
            None => {
                self.unscoped_panel = None;
                if let Some(panel) = self.wb() {
                    panel.update(cx, |panel, cx| panel.hide(cx));
                }
            }
            _ => {}
        }
        // Git always means the working-tree review surface.  Simply toggling
        // Source Control would preserve a prior branch/history/stash view.
        if view == SidebarView::Git {
            if let Some(panel) = self.wb() {
                panel.update(cx, |panel, cx| panel.show_scm_changes(cx));
            }
        }
        cx.notify();
    }

    pub(super) fn sidebar_surface(&self, w: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.page == Page::Session
            && self.catalogue_scope.is_none()
            && self.panel_view(cx).is_some()
        {
            let panel = if self.unscoped_panel.is_some() {
                Some(self.folder_prompt(cx))
            } else {
                self.wb().map(|wb| self.scoped_workbench(wb, cx))
            };
            if let Some(panel) = panel {
                return div()
                    .w(px(self.catalog_sidebar_width()))
                    .flex_none()
                    .h_full()
                    .child(panel)
                    .into_any_element();
            }
        }
        self.sidebar(w, cx).into_any_element()
    }
}

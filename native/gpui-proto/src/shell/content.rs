//! W2 content-pane interface. // ux-stub
use super::*;

#[allow(dead_code)]
pub enum Content {
    File { path: String },
    Diff { path: String, scope: String },
    Browser,
    Details,
}

impl Shell {
    pub fn open_content(&mut self, content: Content, window: &mut Window, cx: &mut Context<Self>) {
        match content {
            Content::Browser if !self.browser_open => self.toggle_browser(window, cx),
            Content::Details if !self.details_open => self.toggle_details(cx),
            Content::File { path } => {
                if self.panel_view(cx) != Some(WbView::Files) {
                    self.toggle_panel(WbView::Files, window, cx);
                }
                if let Some(panel) = self.workspace_workbench(cx) {
                    panel.update(cx, |p, cx| p.open_file(path, None, cx));
                }
            }
            Content::Diff { path, scope } => {
                if self.panel_view(cx) != Some(WbView::AgentChanges) {
                    self.toggle_panel(WbView::AgentChanges, window, cx);
                }
                if let Some(panel) = self.workspace_workbench(cx) {
                    panel.update(cx, |p, cx| p.open_review_diff_scope(path, &scope, cx));
                }
            }
            _ => {}
        }
    }
}

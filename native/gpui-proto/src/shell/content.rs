// ux-stub: W2 owns the content pane and this interface.
use super::*;

#[allow(dead_code)] // ux-stub: W1/W2 construct the other content variants.
pub enum Content {
    File { path: String },
    Diff { path: String, scope: String },
    Browser,
    Details,
}

impl Shell {
    pub fn open_content(&mut self, content: Content, window: &mut Window, cx: &mut Context<Self>) {
        let view = match &content {
            Content::File { .. } => WbView::Files,
            Content::Diff { .. } => WbView::SourceControl,
            Content::Browser => {
                if !self.browser_open {
                    self.toggle_browser(window, cx);
                }
                if let Some((browser, _)) = &self.browser {
                    browser.update(cx, |view, cx| view.focus_current(window, cx));
                }
                return;
            }
            Content::Details => {
                self.details_open = true;
                cx.notify();
                return;
            }
        };
        if self.panel_view(cx) != Some(view) {
            self.toggle_panel(view, window, cx);
        }
        if let Some(panel) = self.workspace_workbench(cx) {
            panel.update(cx, |panel, cx| match content {
                Content::File { path } => panel.open_file(path, None, cx),
                Content::Diff { path, scope } => panel.open_review_diff(&path, &scope, cx),
                _ => {}
            });
        }
    }
}

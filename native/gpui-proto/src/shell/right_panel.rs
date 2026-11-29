// ux2-stub: A replaces these entry points with the retained panel, overview and drawer.
use super::*;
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
    pub fn open_surface(&mut self, surface: Surface, w: &mut Window, cx: &mut Context<Self>) {
        match surface {
            Surface::Browser { .. } => self.open_session_browser(w, cx),
            Surface::Terminal {
                session_id: Some(id),
            } => self.open_session(id, w, cx),
            Surface::Terminal { session_id: None } => self.open_run_menu(w, cx),
            Surface::File { path, line } => {
                self.open_document_at(path, line.map(|line| (line, 1)), w, cx)
            }
            Surface::Files => self.show_sidebar_view(SidebarView::Files, w, cx),
            Surface::Search => self.show_sidebar_view(SidebarView::Search, w, cx),
            Surface::Review { .. } => self.show_sidebar_view(SidebarView::Git, w, cx),
            Surface::Details => self.open_session_details(w.focused(cx), w, cx),
        }
    }

    pub(super) fn toggle_overview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_surface(Surface::Details, w, cx);
    }

    pub(super) fn toggle_terminal_drawer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_surface(Surface::Terminal { session_id: None }, w, cx);
    }

    pub(super) fn toggle_right_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_surface(Surface::Files, w, cx);
    }
}

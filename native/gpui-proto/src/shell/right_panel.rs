//! ux2-stub: C's transcript routes compile before A's retained right-panel
//! implementation lands. The public interface matches the shared UX2 spec.
use super::*;
pub use threadterm_workbench::review::ReviewScope;
use threadterm_client::protocol::ChatTurnReview;

#[derive(Clone, Debug)]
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
    /// ux2-stub: A replaces these legacy targets with retained panel surfaces.
    pub fn open_surface(&mut self, surface: Surface, w: &mut Window, cx: &mut Context<Self>) {
        match surface {
            Surface::Browser { .. } => self.open_content(Content::Browser, w, cx),
            Surface::File { path, .. } => self.open_content(Content::File { path }, w, cx),
            Surface::Review { .. } => self.show_sidebar_view(SidebarView::Git, w, cx),
            Surface::Details => self.open_session_details(w.focused(cx), w, cx),
            Surface::Terminal { .. } | Surface::Files | Surface::Search => {}
        }
    }

    /// The fallback preserves the exact saved checkpoint pair. A's panel
    /// version applies the same pair without constructing the legacy sidebar.
    pub(super) fn choose_turn_range(&mut self, range: &ChatTurnReview, w: &mut Window, cx: &mut Context<Self>) {
        self.show_sidebar_turn_range(&self.active.clone().unwrap_or_default(), range, w, cx);
    }

}

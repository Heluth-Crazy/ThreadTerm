// ux2-stub: B supplies the retained sidebar modes on integration.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarMode {
    Worktree,
    Sessions,
}

impl Shell {
    pub fn set_sidebar_mode(
        &mut self,
        mode: SidebarMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.catalogue_state.recent = mode == SidebarMode::Sessions;
        self.persist_catalogue_view();
        self.show_sidebar_view(SidebarView::Sessions, window, cx);
    }
}

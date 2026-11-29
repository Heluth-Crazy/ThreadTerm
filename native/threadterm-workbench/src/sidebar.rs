//! Navigation-only projections of the existing explorer and find-in-files entities.
use super::*;
use crate::ui::column;

pub struct FileSelection {
    pub path: String,
    pub location: Option<(u32, u32)>,
    /// A double-click keeps the preview open and asks the content host to pin
    /// the document in session details. It is deliberately an add-only action.
    pub pin: bool,
}
impl EventEmitter<FileSelection> for Workbench {}

/// Search asks its shell host to activate the retained Files view and reveal a
/// path there. It must not mutate the Search entity into a Files entity.
pub struct RevealInFiles {
    pub path: String,
}
impl EventEmitter<RevealInFiles> for Workbench {}

impl Workbench {
    pub fn new_sidebar(
        client: Client,
        scope: Scope,
        view: View,
        lang: Language,
        theme: WorkbenchTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut list = Self::new(client, scope, lang, theme, window, cx);
        list.strip = false;
        list.sidebar_list = true;
        if list.view != view {
            list.select_view(view, cx);
        }
        list
    }

    pub(crate) fn sidebar_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match self.view {
            View::Files => self.files_tree_ui(cx),
            View::Search => self.search_ui(window, cx),
            View::SourceControl => self.parity_scm_ui(cx),
            View::AgentChanges => self.parity_review_ui(cx),
        };
        let mut list = column()
            .size_full()
            .track_focus(&self.sidebar_focus)
            .text_size(px(12.))
            .text_color(self.theme.text);
        if let Some(issue) = &self.issue {
            list = list.child(self.note(issue.clone()).text_color(self.theme.danger));
        }
        list.child(body).into_any_element()
    }

    pub fn reveal_content_location(&mut self, (line, column): (u32, u32), cx: &mut Context<Self>) {
        self.jump = Some(Position::new(
            line.saturating_sub(1),
            column.saturating_sub(1),
        ));
        cx.notify();
    }

    /// Shell shortcut target for retained Files and Search sidebar entities.
    pub fn focus_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view == View::Search {
            self.focus_search(window, cx);
        } else {
            self.sidebar_focus.focus(window, cx);
        }
    }
}

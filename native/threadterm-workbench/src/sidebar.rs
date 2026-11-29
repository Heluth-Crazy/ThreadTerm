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

    // ux-stub (W2): the baseline content host can already display a worktree diff.
    pub fn open_worktree_diff(&mut self, path: String, staged: bool, cx: &mut Context<Self>) {
        self.open_diff(Target::Git(path, staged), cx);
    }

    /// Stable scope decoding shared with the sidebar ReviewView. The working-tree
    /// scope combines index and worktree, staged selects the index, and checkpoints use
    /// review snapshots. Untracked files are handled by the aggregate branch
    /// reader when the runtime provides their working-tree side.
    pub fn open_review_diff(&mut self, path: &str, scope: &str, cx: &mut Context<Self>) {
        let target = if scope == "staged" {
            Target::Git(path.to_owned(), true)
        } else if let Some(checkpoints) = scope.strip_prefix("checkpoint:") {
            let mut ids = checkpoints.splitn(2, ':');
            let from = ids.next().unwrap_or_default();
            if from.is_empty() {
                Target::GitBranch(path.to_owned())
            } else {
                Target::Review {
                    path: path.to_owned(),
                    from: from.to_owned(),
                    to: ids.next().filter(|to| !to.is_empty()).map(str::to_owned),
                }
            }
        } else {
            Target::GitBranch(path.to_owned())
        };
        self.open_diff(target, cx);
    }

    /// Review sidebar's History action enters the existing Source Control history surface.
    pub fn open_review_history(&mut self, cx: &mut Context<Self>) {
        self.view = View::SourceControl;
        self.visible = true;
        self.show_scm_history(cx);
    }

    /// Review sidebar's Sync action delegates to the ordinary pull, push or fetch flow.
    pub fn open_review_sync(&mut self, cx: &mut Context<Self>) {
        self.view = View::SourceControl;
        self.visible = true;
        self.scm.surface = crate::scm_ui::ScmSurface::Changes;
        self.scm.branch_mode = false;
        let (behind, ahead, has_upstream) = self
            .status
            .as_ref()
            .map(|status| (status.behind, status.ahead, status.upstream.is_some()))
            .unwrap_or_default();
        if behind > 0 && has_upstream {
            self.mutation("git.pull", json!({}), cx);
        } else if ahead > 0 && has_upstream {
            self.prepare_push(cx);
        } else {
            self.mutation("git.fetch", json!({}), cx);
        }
    }
}

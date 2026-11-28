use super::*;

#[derive(Default)]
pub(crate) struct CompareState {
    pub base: Option<String>,
    pub committed_only: bool,
}

impl Workbench {
    pub(super) fn select_compare_base(&mut self, base: Option<String>, cx: &mut Context<Self>) {
        if self.scm.compare.base == base {
            return;
        }
        self.scm.compare.base = base;
        self.show_branch_comparison(cx);
    }

    pub(super) fn set_compare_committed_only(
        &mut self,
        committed_only: bool,
        cx: &mut Context<Self>,
    ) {
        if self.scm.compare.committed_only == committed_only {
            return;
        }
        self.scm.compare.committed_only = committed_only;
        self.show_branch_comparison(cx);
    }
}

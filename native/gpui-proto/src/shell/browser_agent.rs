use super::Shell;
use crate::browser::Browser;
use gpui_kit::{Context, Entity};

impl Shell {
    pub(super) fn bind_local_browser_agent(
        &self,
        browser: &Entity<Browser>,
        cx: &mut Context<Self>,
    ) {
        let source = self.active.clone();
        let store = self.store.clone();
        browser.update(cx, |browser, cx| {
            browser.bind_browser_agent(store, source, cx)
        });
    }
}

//! Selection history is independent of the physical order of the tab strip.
use super::*;

#[derive(Default)]
pub(super) struct TabHistory {
    order: Vec<String>,
    cycle: Option<Vec<String>>,
}

impl TabHistory {
    pub(super) fn visit(&mut self, id: &str) {
        self.order.retain(|seen| seen != id);
        self.order.insert(0, id.to_owned());
    }

    pub(super) fn retain(&mut self, tabs: &[String]) {
        self.order.retain(|id| tabs.contains(id));
        if let Some(cycle) = self.cycle.as_mut() {
            cycle.retain(|id| tabs.contains(id));
        }
    }

    pub(super) fn remove(&mut self, id: &str) {
        self.order.retain(|seen| seen != id);
        self.finish_cycle();
    }

    pub(super) fn latest(&self, tabs: &[String]) -> Option<String> {
        self.order
            .iter()
            .find(|s| tabs.contains(s))
            .or_else(|| tabs.last())
            .cloned()
    }

    fn next(&mut self, current: &str, reverse: bool) -> Option<String> {
        let ring = self.cycle.get_or_insert_with(|| self.order.clone());
        let i = ring.iter().position(|id| id == current)?;
        let step = if reverse { ring.len() - 1 } else { 1 };
        ring.get((i + step) % ring.len()).cloned()
    }

    pub(super) fn finish_cycle(&mut self) {
        self.cycle = None;
    }
}

/// GPUI text inputs and editors share the Input context. The PTY consumes key
/// chords itself, including those that happen to match shell shortcuts.
pub(super) fn input_context(contexts: &[KeyContext]) -> bool {
    contexts.iter().any(|context| {
        context.contains("Input") || context.contains("NumberInput") || context.contains("Terminal")
    })
}

// ux-w2 路 shell accelerators leave editor, terminal and WebView key handling intact.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum SessionShortcut {
    Browser,
    Run,
    Restart,
    Stop,
}

pub(super) fn session_shortcut(
    key: &Keystroke,
    control_owns_keys: bool,
) -> Option<SessionShortcut> {
    let m = key.modifiers;
    if control_owns_keys || m.platform || m.function {
        return None;
    }
    match (key.key.as_str(), m.control, m.alt, m.shift) {
        ("/", true, true, false) => Some(SessionShortcut::Browser),
        ("f5", true, false, false) => Some(SessionShortcut::Run),
        ("f5", true, false, true) => Some(SessionShortcut::Restart),
        ("f5", false, false, true) => Some(SessionShortcut::Stop),
        _ => None,
    }
}

impl Shell {
    pub(super) fn browser_design_disabled(&self, cx: &App) -> Option<&'static str> {
        if self.browser_open && let Some((browser, _)) = &self.browser {
            return browser.read(cx).design_disabled_reason();
        }
        if self.active.is_some() && self.annotation_queue.borrow().orphan_notes().next().is_some() {
            return None;
        }
        Some(if self.zh { "请先打开网页" } else { "Open a page first" })
    }

    pub(super) fn toggle_browser_design(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browser_design_disabled(cx).is_some() {
            return;
        }
        if !self.browser_open {
            self.open_session_browser(window, cx);
        }
        if let Some((browser, _)) = &self.browser {
            browser.update(cx, |browser, cx| browser.toggle_design(window, cx));
        }
    }

    pub(super) fn browser_escape_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Browser layers close before the right-panel sheet's Escape fallback.
        if event.keystroke.key == "escape"
            && event.keystroke.modifiers == Modifiers::default()
            && self.browser_open
            && let Some((browser, _)) = &self.browser
            && browser.update(cx, |browser, cx| {
                browser.browser_escape(event.is_held, window, cx)
            })
        {
            cx.stop_propagation();
            return true;
        }
        false
    }

    pub(super) fn entry_shortcut(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = event.keystroke.modifiers;
        if m.control && m.shift && !m.alt && !m.platform
            && event.keystroke.key.eq_ignore_ascii_case("d")
            && self.browser_open
            && !self.browser.as_ref().is_some_and(|(browser, _)| browser.read(cx).page_has_focus())
        {
            if !event.is_held {
                self.toggle_browser_design(window, cx);
            }
            cx.stop_propagation();
            return true;
        }
        if !m.control || m.platform || self.shortcut_belongs_to_control(window, cx) {
            return false;
        }
        match (m.alt, m.shift, event.keystroke.key.as_str()) {
            // ux2-a: layout chords are handled by the shell before content shortcuts.
            (false, false, "b") => self.toggle_sidebar_by_user(),
            (true, false, "/" | "slash") if self.active.is_some() => {
                self.open_session_browser(window, cx);
            }
            (false, false, "k") => self.open_command(window, cx),
            _ => return self.sidebar_shortcut(event, window, cx),
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    pub(super) fn cycle_tab(&mut self, reverse: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self
            .active
            .as_deref()
            .and_then(|current| self.mru.next(current, reverse))
        {
            self.open_session(id, w, cx);
        }
    }

    fn session_focus(&self, cx: &App) -> Option<FocusHandle> {
        let id = self.active.as_ref()?;
        if let Some(chat) = self.views.get(id) {
            return Some(chat.read(cx).return_focus()); // ux-w3
        }
        self.terminals
            .get(id)
            .map(|(view, _)| view.read(cx).focus_handle(cx))
    }

    pub(super) fn should_focus_session(&self, w: &Window, cx: &App) -> bool {
        self.covered()
            || self.overlay_visible
            || self.page != Page::Session
            || self.catalogue_scope.is_some()
            || w.focused(cx).is_none()
            || self.focus.is_focused(w)
            || self.active_chat().is_some_and(|chat| chat.read(cx).contains_focus(w, cx)) // ux-w3
            || self.session_focus(cx).is_some_and(|h| h.is_focused(w))
    }

    pub(super) fn focus_session(&self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = self.active_chat() { // ux-w3
            chat.update(cx, |chat, cx| chat.activate_focus(w, cx));
            return;
        }
        self.session_focus(cx)
            .unwrap_or_else(|| self.focus.clone())
            .focus(w, cx);
    }

    pub(super) fn remember_focus(&mut self, w: &Window, cx: &App) {
        if !self.covered()
            && !self.overlay_visible
            && self.menu.is_none()
            && self.dialog.is_none()
            && let Some(handle) = w.focused(cx)
            && handle != self.focus
        {
            self.previous_focus = Some(handle.downgrade());
        }
    }

    pub(super) fn restore_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.overlay_visible = false;
        let target = self
            .previous_focus
            .take()
            .and_then(|h| h.upgrade())
            .or_else(|| {
                (self.page == Page::Session && self.catalogue_scope.is_none())
                    .then(|| self.session_focus(cx))
                    .flatten()
            })
            .unwrap_or_else(|| self.focus.clone());
        target.focus(w, cx);
        // The dismissal click still belongs to the outgoing overlay's focus tree.
        // Reattach after GPUI has committed the underlying view, unless another
        // field or overlay has already taken focus.
        let visit = self.draft_visit; // ux-w3
        cx.on_next_frame(w, move |s, w, cx| {
            if s.draft_visit == visit && !s.covered() && (w.focused(cx).is_none() || s.focus.is_focused(w)) {
                target.focus(w, cx);
            }
        });
    }

    pub(super) fn update_overlay_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.covered() {
            self.overlay_visible = true;
        } else if self.overlay_visible {
            self.restore_focus(w, cx);
        } else {
            self.remember_focus(w, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{input_context, KeyContext, TabHistory};
    #[test]
    fn text_editor_and_terminal_keep_application_chords() {
        for name in ["Input", "Input mode=editor", "NumberInput", "Terminal"] {
            assert!(input_context(&[KeyContext::parse(name).unwrap()]));
        }
        assert!(!input_context(&[KeyContext::parse("SessionTree").unwrap()]));
        assert!(!input_context(&[]));
    }
    #[test]
    fn shell_entry_shortcuts_yield_to_the_focused_control() {
        use super::{SessionShortcut, session_shortcut};
        for (chord, intent) in [
            ("ctrl-alt-/", SessionShortcut::Browser),
            ("ctrl-f5", SessionShortcut::Run),
            ("ctrl-shift-f5", SessionShortcut::Restart),
            ("shift-f5", SessionShortcut::Stop),
        ] {
            let key = gpui_kit::Keystroke::parse(chord).unwrap();
            assert_eq!(session_shortcut(&key, false), Some(intent));
            assert_eq!(session_shortcut(&key, true), None);
        }
        assert_eq!(
            session_shortcut(&gpui_kit::Keystroke::parse("f5").unwrap(), false),
            None
        );
    }

    #[test]
    fn closing_uses_recency_even_after_closing_an_inactive_tab() {
        let mut history = TabHistory::default();
        for id in ["a", "b", "c", "d", "b", "a"] {
            history.visit(id);
        }
        history.remove("c");
        history.remove("a");
        assert_eq!(
            history.latest(&["b".into(), "d".into()]).as_deref(),
            Some("b")
        );
    }

    #[test]
    fn control_tab_keeps_one_order_until_control_is_released() {
        let mut history = TabHistory::default();
        for id in ["a", "b", "c"] {
            history.visit(id);
        }
        assert_eq!(history.next("c", false).as_deref(), Some("b"));
        history.visit("b");
        assert_eq!(history.next("b", false).as_deref(), Some("a"));
        history.visit("a");
        assert_eq!(history.next("a", true).as_deref(), Some("b"));
        history.visit("b");
        history.finish_cycle();
        assert_eq!(history.next("b", false).as_deref(), Some("a"));
    }
}

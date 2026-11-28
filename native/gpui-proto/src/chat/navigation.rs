use super::{ChatView, Phase};
use gpui_kit::{App, Context, FocusHandle, Focusable as _, WeakFocusHandle, Window};
use std::{cell::RefCell, collections::HashMap};

/// Kept with the transcript's ListState for the lifetime of its tab.
pub(super) struct Navigation {
    pub(super) root: FocusHandle,
    last: Option<FocusHandle>,
    controls: RefCell<HashMap<String, WeakFocusHandle>>,
    awaiting_history: bool,
}

impl Navigation {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            root: cx.focus_handle(),
            last: None,
            controls: Default::default(),
            awaiting_history: false,
        }
    }

    pub(super) fn left(&mut self, blurred: WeakFocusHandle) {
        if let Some(handle) = blurred.upgrade()
            && handle != self.root
        {
            self.last = Some(handle);
        }
        self.awaiting_history = false;
    }
}

impl ChatView {
    /// Read the old dispatch tree before replacing the view. A removed subtree
    /// may no longer have a focus-out path when the next frame is delivered.
    pub(crate) fn remember_chat_focus(&mut self, window: &Window, cx: &App) {
        if let Some(handle) = window.focused(cx)
            && handle != self.navigation.root
            && self.contains_focus(window, cx)
        {
            self.navigation.last = Some(handle);
        }
    }
    /// A virtual row gets the same control back when remounted. Only the
    /// focused control and handles still mounted elsewhere are retained.
    pub(super) fn control_focus(&self, id: &str, cx: &App) -> FocusHandle {
        let mut controls = self.navigation.controls.borrow_mut();
        if let Some(handle) = controls.get(id).and_then(WeakFocusHandle::upgrade) {
            return handle;
        }
        controls.retain(|_, handle| handle.upgrade().is_some());
        let handle = cx.focus_handle().tab_stop(true);
        controls.insert(id.to_owned(), handle.downgrade());
        handle
    }
    pub(crate) fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.navigation.root.contains_focused(window, cx)
    }

    pub(crate) fn return_focus(&self) -> FocusHandle {
        self.navigation
            .last
            .clone()
            .unwrap_or_else(|| self.navigation.root.clone())
    }

    pub(crate) fn activate_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.contains_focus(window, cx) {
            return;
        }
        if let Some(last) = self.navigation.last.clone() {
            last.focus(window, cx);
        } else {
            self.navigation.awaiting_history = matches!(self.phase, Phase::Loading);
            if matches!(self.phase, Phase::Ready) && self.items.is_empty() {
                self.composer.read(cx).focus_handle(cx).focus(window, cx);
            } else {
                self.navigation.root.focus(window, cx);
            }
        }
    }

    /// Only the first snapshot after explicit activation may complete the handoff.
    /// Any intervening move to another control cancels it.
    pub(super) fn finish_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Loading)
            && std::mem::take(&mut self.navigation.awaiting_history)
            && matches!(self.phase, Phase::Ready)
            && self.items.is_empty()
            && self.navigation.root.is_focused(window)
        {
            self.composer.read(cx).focus_handle(cx).focus(window, cx);
        }
    }
}

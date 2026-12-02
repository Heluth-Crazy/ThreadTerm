use super::*;
use crate::browser::design::DraftReceipt;

impl Shell {
    /// Browser handoff is deferred because this method is called from the
    /// browser entity's listener. Updating that entity on this stack would
    /// re-enter GPUI and can freeze the native window.
    pub(super) fn handle_browser_event(
        &mut self,
        browser: &Entity<Browser>,
        event: &BrowserEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            BrowserEvent::DraftBatch {
                batch,
                selected_images,
            } => {
                let queue = self.annotation_queue.clone();
                let shell = cx.entity().downgrade();
                let browser = browser.clone();
                let batch = batch.clone();
                let selected_images = selected_images.clone();
                window.defer(cx, move |window, cx| {
                    // The source can disappear after the event is posted. Read
                    // the current shell state at execution time instead of
                    // holding an old chat entity alive across that transition.
                    let mut receipt = DraftReceipt::SourceGone;
                    let _ = shell.update(cx, |shell, cx| {
                        if let Some(chat) = shell.views.get(&batch.source_session_id).cloned() {
                            let live = queue.borrow().batch_is_live(&batch);
                            receipt = if live {
                                chat.update(cx, |chat, cx| {
                                    chat.try_attach_browser_batch(
                                        &batch,
                                        &selected_images,
                                        window,
                                        cx,
                                    )
                                })
                            } else {
                                DraftReceipt::DraftUnavailable
                            };
                        } else {
                            shell
                                .annotation_queue
                                .borrow_mut()
                                .mark_source_gone(&batch.source_session_id);
                        }
                    });
                    if matches!(receipt, DraftReceipt::Added { .. }) {
                        queue.borrow_mut().clear_added(&receipt);
                    }
                    let _ = browser.update(cx, |browser, cx| {
                        browser.apply_draft_receipt(&batch.batch_id, &receipt, window, cx)
                    });
                });
            }
            BrowserEvent::TabChanged | BrowserEvent::ServersChanged => cx.notify(),
        }
    }
}

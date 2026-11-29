use super::*;

impl Shell {
    /// Routes an embedded-browser event back to the session that opened it.
    /// The origin guard prevents a late WebView2 callback from adding feedback
    /// to the currently selected, different session.
    pub(super) fn handle_browser_event(
        &mut self,
        origin_id: Option<&str>,
        event: &BrowserEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            BrowserEvent::Feedback {
                target,
                comment,
                screenshot,
            } => {
                let Some(session_id) = origin_id else { return };
                let Some(chat) = self.views.get(session_id).cloned() else {
                    return;
                };
                let label = if target.text.trim().is_empty() {
                    &target.selector
                } else {
                    &target.text
                };
                let text = if self.zh {
                    format!(
                        "页面反馈\n地址：{}\n元素：{}\n选择器：{}\n位置：{:.0}×{:.0}，坐标 ({:.0}, {:.0})\n\n{}",
                        target.url,
                        label,
                        target.selector,
                        target.rect.width,
                        target.rect.height,
                        target.rect.x,
                        target.rect.y,
                        comment,
                    )
                } else {
                    format!(
                        "Page feedback\nURL: {}\nElement: {}\nSelector: {}\nRect: {:.0}×{:.0} at ({:.0}, {:.0})\n\n{}",
                        target.url,
                        label,
                        target.selector,
                        target.rect.width,
                        target.rect.height,
                        target.rect.x,
                        target.rect.y,
                        comment,
                    )
                };
                chat.update(cx, |chat, cx| {
                    chat.attach_browser_feedback(text, screenshot.clone(), window, cx)
                });
            }
            BrowserEvent::TabChanged | BrowserEvent::ServersChanged => { // ux2-a: reflect page metadata in its tab.
                cx.notify();
            }
        }
    }
}

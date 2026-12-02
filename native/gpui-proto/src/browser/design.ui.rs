use super::*;
use design::{Annotation, PageTarget, PageTargetKind};
use design_bridge::{Message, PickMode};
use gpui_kit::component::input::{Textarea, TextareaState};
use serde_json::{Value, json};

#[path = "styles.ui.rs"]
mod styles_ui;
#[path = "markup.ui.rs"]
mod markup_ui;

use markup_ui::MarkupEditor;
use styles_ui::StylePanel;

pub(super) struct Design {
    pub(super) queue: Rc<RefCell<AnnotationQueue>>,
    pub(super) open: bool,
    input: Entity<TextareaState>,
    styles: StylePanel,
    markup: Option<MarkupEditor>,
    annotate: FocusHandle,
    page_entry: FocusHandle,
    pending_focus: FocusHandle,
    close_focus: FocusHandle,
    annotate_bounds: Rc<Cell<Bounds<Pixels>>>,
    toolbar_bounds: Rc<Cell<Bounds<Pixels>>>,
    surface_bounds: Rc<Cell<Bounds<Pixels>>>,
    side_card: Rc<Cell<bool>>,
    pane_height: Rc<Cell<Pixels>>,
    surface: Option<Surface>,
    page: Option<PageKey>,
    install_request: Option<u64>,
    pins_request: u64,
    want_pick: bool,
    pick: Option<u64>,
    mode: PickMode,
    request: u64,
    capture: Option<Capture>,
    batch: Option<DraftBatch>,
    sending: bool,
    draft_error: Option<&'static str>,
}

enum Surface {
    Edit(Annotation, bool),
    Pending,
    Choose {
        offered: Vec<String>,
        selected: Vec<String>,
    },
}

struct Capture {
    request: u64,
    started: bool,
    _timeout: Task<()>,
}

struct PendingNote {
    id: String,
    number: u32,
    comment: String,
    source_gone: bool,
}

fn tr(zh: bool, cn: &'static str, en: &'static str) -> &'static str {
    if zh { cn } else { en }
}

impl Design {
    pub(super) fn new(
        queue: Rc<RefCell<AnnotationQueue>>,
        zh: bool,
        window: &mut Window,
        cx: &mut Context<Browser>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 4)
                .placeholder(tr(zh, "说明", "Comment"))
        });
        let page_entry = cx.focus_handle().tab_stop(true);
        cx.on_focus(&page_entry, window, |browser, window, cx| {
            if browser.design.open && browser.open && !browser.covered {
                browser.focus_current(window, cx);
            }
        })
        .detach();
        Self {
            queue,
            input,
            styles: StylePanel::new(window, cx),
            markup: None,
            page_entry,
            annotate: cx.focus_handle(),
            pending_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
            annotate_bounds: Rc::default(),
            toolbar_bounds: Rc::default(),
            surface_bounds: Rc::default(),
            side_card: Default::default(),
            pane_height: Default::default(),
            open: false,
            surface: None,
            page: None,
            install_request: None,
            pins_request: 0,
            want_pick: false,
            pick: None,
            mode: PickMode::Element,
            request: 0,
            capture: None,
            batch: None,
            sending: false,
            draft_error: None,
        }
    }

    fn request(&mut self) -> u64 {
        self.request = self.request.wrapping_add(1);
        self.request
    }

    pub(super) fn has_pending(&self) -> bool {
        self.queue.borrow().orphan_notes().next().is_some()
    }

    fn edit(&self) -> Option<&Annotation> {
        match &self.surface {
            Some(Surface::Edit(note, _)) => Some(note),
            _ => None,
        }
    }

    fn dismiss_batch(&mut self) {
        if let Some(batch) = self.batch.take()
            && !self.sending
        {
            self.queue.borrow_mut().discard_batch(&batch.batch_id);
        }
        self.sending = false;
    }
}

impl Browser {
    /// Current visible top-level document, independent of annotation mode.
    pub(crate) fn current_page_key(&self) -> Option<PageKey> {
        if !self.open || self.covered {
            return None;
        }
        self.page_fence.ready_key()
    }

    /// Synchronous STA access only. Never return a WebView or hold it over an await.
    #[cfg(windows)]
    pub(crate) fn with_current_page<R>(
        &self,
        expected: &PageKey,
        callback: impl FnOnce(&wry::WebView) -> R,
    ) -> Option<R> {
        if self.current_page_key().as_ref() != Some(expected) {
            return None;
        }
        self.page.borrow().as_ref().map(callback)
    }

    /// The listener runs synchronously on the STA for navigation fencing.
    /// Listeners needing GPUI state must schedule a deferred update.
    pub(crate) fn set_page_life_listener(&self, listener: Option<PageLifeListener>) {
        *self.page_fence.listener.borrow_mut() = listener;
    }

    /// Address-bar insertion point for per-page agent access.
    pub(super) fn agent_slot(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(self.render_agent_slot(self.current_page_key(), window, cx))
    }

    pub(super) fn design_chrome_contains(&self, position: Point<Pixels>) -> bool {
        let design = &self.design;
        design.annotate_bounds.get().contains(&position)
            || (design.open && design.toolbar_bounds.get().contains(&position))
            || (design.surface.is_some()
                && design.capture.is_none()
                && design.surface_bounds.get().contains(&position))
    }

    pub(crate) fn page_closed(&mut self, source_gone: bool, cx: &mut Context<Self>) {
        self.end_design(cx);
        let key = self.page_fence.key();
        {
            let mut queue = self.design.queue.borrow_mut();
            queue.mark_document_stale(&key);
            queue.close_tab(&key);
        }
        self.page_fence.invalidate();
        self.page_fence.emit(if source_gone {
            PageLife::SourceGone(key)
        } else {
            PageLife::Closed(key)
        });
    }

    pub(crate) fn design_disabled_reason(&self) -> Option<&'static str> {
        let queue = self.design.queue.borrow();
        let key = self.page_fence.key();
        if self.design.open
            || queue.orphan_notes().next().is_some()
            || queue.page_notes(&queue.pending_page(&key)).next().is_some()
        {
            return None;
        }
        if self.url.as_deref().and_then(web_origin).is_none()
            || self.page_fence.ready_key().is_none()
        {
            Some(tr(self.zh, "请先打开网页", "Open a page first"))
        } else if !self.feedback_enabled || self.page_fence.key().source_session_id.is_empty() {
            Some(tr(
                self.zh,
                "此页没有可接收草稿的会话",
                "No chat draft is available for this page",
            ))
        } else {
            None
        }
    }

    pub(crate) fn toggle_design(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.design.open {
            self.end_design(cx);
            self.take_keyboard();
            self.design.annotate.focus(window, cx);
        } else if self.design_disabled_reason().is_none() {
            self.design.open = true;
            self.design.want_pick = self.feedback_enabled && self.page_fence.ready_key().is_some();
            if self.design.want_pick {
                self.sync_design_script();
                self.focus_current(window, cx);
            } else {
                self.show_pending(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn end_design(&mut self, cx: &mut Context<Self>) {
        if !self.design.open {
            return;
        }
        self.stop_design_interaction(true);
        self.design.open = false;
        self.design.surface = None;
        self.design.draft_error = None;
        self.design.dismiss_batch();
        cx.notify();
    }

    fn send_page_design(&self, key: &PageKey, request: u64, mut message: Value) {
        if self.page_fence.ready_key().as_ref() != Some(key) {
            return;
        }
        message["tabId"] = json!(key.tab_id);
        message["documentGeneration"] = json!(key.document_generation);
        message["requestId"] = json!(request);
        #[cfg(windows)]
        if let Some(view) = self.page.borrow().as_ref() {
            use webview2_windows::core::PCWSTR;
            use wry::WebViewExtWindows as _;
            let encoded: Vec<u16> = message.to_string().encode_utf16().chain([0]).collect();
            let _ = unsafe {
                view.webview()
                    .PostWebMessageAsJson(PCWSTR(encoded.as_ptr()))
            };
        }
    }

    pub(super) fn sync_design_script(&mut self) {
        let Some(key) = self.page_fence.ready_key() else {
            return;
        };
        if self.design.page.as_ref() == Some(&key) {
            if self.design.install_request.is_none() {
                self.sync_pins();
                self.send_pick();
            }
            return;
        }
        self.design.page = Some(key.clone());
        let request = self.design.request();
        self.design.install_request = Some(request);
        let accent = crate::palette::packed(self.p.primary);
        let fore = crate::palette::packed(self.p.on_accent);
        let options = json!({
            "tabId": key.tab_id,
            "documentGeneration": key.document_generation,
            "requestId": request,
            "ink": format!("#{accent:06x}"),
            "fill": format!("#{accent:06x}21"),
            "textColor": format!("#{fore:06x}")
        });
        #[cfg(windows)]
        if let Some(view) = self.page.borrow().as_ref() {
            let script = design_bridge::SCRIPT.replace("STYLE_INSPECTOR", include_str!("styles.js"));
            let _ = view.evaluate_script(&format!("{script}({options})"));
        }
    }

    pub(super) fn invalidate_design_document(
        &mut self,
        key: &PageKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(previous) = self.design.page.take() {
            self.design
                .queue
                .borrow_mut()
                .mark_document_stale(&previous);
        }
        if key.document_generation > 0 {
            let previous = PageKey {
                document_generation: key.document_generation - 1,
                ..key.clone()
            };
            self.design
                .queue
                .borrow_mut()
                .mark_document_stale(&previous);
        }
        self.design.install_request = None;
        self.design.pins_request = 0;
        self.close_design_surface(false, window, cx);
    }

    pub(super) fn sync_pins(&mut self) {
        let Some(key) = self.design.page.clone() else {
            return;
        };
        if self.design.install_request.is_some() || !self.design.open {
            return;
        }
        let pins: Vec<_> = self.design.queue.borrow().page_notes(&key)
            .filter(|note| note.page == key && !note.stale && !note.source_gone)
            .map(|note| json!({
                "id": note.id, "number": note.number, "nodeRef": note.target.node_ref,
                "rect": note.target.rect, "scrollX": note.target.scroll_x, "scrollY": note.target.scroll_y
            })).collect();
        let request = self.design.request();
        self.design.pins_request = request;
        self.send_page_design(&key, request, json!({
            "type": "design.setPins", "pins": pins, "noteLabel": tr(self.zh, "批注", "Annotation")
        }));
    }

    fn send_pick(&mut self) {
        if !self.design.want_pick
            || self.design.install_request.is_some()
            || self.design.pick.is_some()
        {
            return;
        }
        let Some(key) = self.page_fence.ready_key() else {
            return;
        };
        let request = self.design.request();
        self.design.pick = Some(request);
        self.send_page_design(
            &key,
            request,
            json!({"type":"design.start", "mode":self.design.mode}),
        );
    }

    fn stop_design_interaction(&mut self, exit: bool) {
        self.revert_design_styles();
        self.design.markup = None;
        self.design.want_pick = false;
        self.design.pick = None;
        let capture = self.design.capture.take();
        let Some(key) = self.design.page.clone() else {
            return;
        };
        if let Some(capture) = capture {
            self.send_page_design(
                &key,
                capture.request,
                json!({"type":"design.captureVisibility", "hidden":false}),
            );
        }
        let request = self.design.request();
        self.send_page_design(&key, request, json!({
            "type":"design.stop", "exit":exit, "dismissOnPageClick":!exit && self.design.surface.is_some()
        }));
    }

    fn choose_pick(&mut self, mode: PickMode, window: &mut Window, cx: &mut Context<Self>) {
        self.close_design_surface(false, window, cx);
        self.design.mode = mode;
        self.design.want_pick = true;
        self.sync_design_script();
        self.focus_current(window, cx);
        cx.notify();
    }

    fn make_pick(&mut self, key: PageKey, target: PageTarget, cx: &mut Context<Self>) {
        self.design.pick = None;
        self.design.want_pick = false;
        let number = self.design.queue.borrow().next_number();
        self.design.surface = Some(Surface::Edit(
            Annotation {
                id: String::new(),
                number,
                page: key.clone(),
                url: self.url.as_deref().unwrap_or_default().to_owned(),
                target,
                comment: String::new(),
                screenshot: None,
                stale: false,
                source_gone: false,
                style_edits: Vec::new(),
            },
            false,
        ));
        self.stop_design_interaction(false);
        let request = self.design.request();
        let events = self.events.clone();
        let timeout_key = key.clone();
        let timeout = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = events.unbounded_send(PageEvent::DesignScreenshot(
                timeout_key,
                request,
                Err("Screenshot timed out".into()),
            ));
        });
        self.design.capture = Some(Capture {
            request,
            started: false,
            _timeout: timeout,
        });
        self.send_page_design(
            &key,
            request,
            json!({"type":"design.captureVisibility", "hidden":true}),
        );
        cx.notify();
    }

    pub(super) fn on_design_message(
        &mut self,
        source: &str,
        envelope: Envelope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.page_fence.ready_key() else {
            return;
        };
        let source_matches = self
            .url
            .as_deref()
            .zip(url::Url::parse(source).ok())
            .is_some_and(|(url, source)| {
                url::Url::parse(url).is_ok_and(|mut url| {
                    let mut source = source;
                    url.set_fragment(None);
                    source.set_fragment(None);
                    url == source
                })
            });
        if !self.open || !self.design.open || !source_matches || !envelope.matches(&key) {
            return;
        }
        if self.covered
            && !matches!(
                envelope.message,
                Message::Ready | Message::CheckedNodes { .. }
            )
        {
            return;
        }
        let request = envelope.request_id;
        let current_pin_request = request != 0 && request == self.design.pins_request;
        match envelope.message {
            Message::Ready if self.design.install_request == Some(request) => {
                self.design.install_request = None;
                self.sync_pins();
                self.send_pick();
            }
            Message::Picked { target }
                if self.design.pick == Some(request)
                    && design_bridge::bounded(&target)
                    && matches!(
                        (self.design.mode, target.kind),
                        (PickMode::Element, PageTargetKind::Element)
                            | (PickMode::Region, PageTargetKind::Region)
                    ) =>
            {
                self.make_pick(key, target, cx);
            }
            Message::PinActivated { id } if current_pin_request => {
                let note = self.design.queue.borrow().get(&id).cloned();
                if let Some(note) = note
                    && note.page == key
                    && !note.stale
                {
                    self.edit_design_note(note, window, cx);
                }
            }
            Message::CaptureVisibility => {
                if let Some(capture) = self.design.capture.as_mut()
                    && capture.request == request
                    && !capture.started
                {
                    capture.started = true;
                    #[cfg(windows)]
                    if let Some(note) = self.design.edit() {
                        self.with_current_page(&key, |page| {
                            capture::capture_preview(
                                page,
                                &note.target,
                                key.clone(),
                                request,
                                self.events.clone(),
                            );
                        });
                    }
                }
            }
            Message::Cancelled if current_pin_request || self.design.pick == Some(request) => {
                self.design_escape(window, cx);
            }
            Message::CheckedNodes { missing } if current_pin_request && missing.len() <= 512 => {
                let mut queue = self.design.queue.borrow_mut();
                for id in missing {
                    if queue.get(&id).is_some_and(|note| note.page == key) {
                        queue.mark_stale(&id);
                    }
                }
            }
            Message::Styles { node_ref, properties } => {
                self.apply_style_properties(&key, request, &node_ref, properties, cx);
            }
            Message::StyleResult { result } => {
                self.accept_style_result(&key, request, result, cx);
            }
            Message::FocusChrome { backwards } if current_pin_request => {
                self.take_keyboard();
                if backwards {
                    self.design.pending_focus.focus(window, cx);
                } else if self.design.edit().is_some_and(|note| !note.source_gone) {
                    self.design
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .focus(window, cx);
                } else if self.design.surface.is_some() {
                    self.design.close_focus.focus(window, cx);
                } else {
                    self.design.annotate.focus(window, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn on_design_screenshot(
        &mut self,
        key: &PageKey,
        request: u64,
        shot: Result<Shot, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page_fence.ready_key().as_ref() != Some(key)
            || !self.open
            || !self
                .design
                .capture
                .as_ref()
                .is_some_and(|capture| capture.request == request)
        {
            return;
        }
        self.design.capture = None;
        self.send_page_design(
            key,
            request,
            json!({"type":"design.captureVisibility", "hidden":false}),
        );
        if let Some(Surface::Edit(note, failed)) = self.design.surface.as_mut() {
            *failed = shot.is_err();
            note.screenshot = shot.ok();
            self.design
                .input
                .update(cx, |input, cx| input.set_value(String::new(), window, cx));
            if !self.covered {
                self.take_keyboard();
                self.design
                    .input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
            }
        }
        cx.notify();
    }

    fn edit_design_note(&mut self, note: Annotation, window: &mut Window, cx: &mut Context<Self>) {
        self.design.dismiss_batch();
        self.design.input.update(cx, |input, cx| {
            input.set_value(note.comment.clone(), window, cx)
        });
        self.design.surface = Some(Surface::Edit(note, false));
        self.stop_design_interaction(false);
        self.take_keyboard();
        if self.design.edit().is_some_and(|note| note.source_gone) {
            self.design.close_focus.focus(window, cx);
        } else {
            self.design
                .input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_design_surface(&mut self, resume: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.design.surface = None;
        self.design.dismiss_batch();
        self.design.draft_error = None;
        self.stop_design_interaction(false);
        self.design.want_pick = resume && self.feedback_enabled;
        self.send_pick();
        cx.notify();
    }

    pub(crate) fn design_active(&self) -> bool {
        self.design.open
    }

    pub(crate) fn design_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.design.open {
            return false;
        }
        if self.design.markup.is_some() {
            self.cancel_design_markup(window, cx);
        } else if matches!(self.design.surface, Some(Surface::Choose { .. })) {
            self.show_pending(window, cx);
        } else if self.design.surface.is_some() {
            self.close_design_surface(true, window, cx);
            self.take_keyboard();
            self.design.pending_focus.focus(window, cx);
        } else if self.design.want_pick {
            self.stop_design_interaction(false);
            self.take_keyboard();
            self.design.pending_focus.focus(window, cx);
        } else {
            self.toggle_design(window, cx);
        }
        cx.notify();
        true
    }

    fn save_design_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.design.input.update(cx, |input, cx| {
            input.marked_text_range(window, cx).is_some()
        }) {
            return;
        }
        let comment = self.design.input.read(cx).value().trim().to_owned();
        if comment.is_empty() || self.design.capture.is_some() || self.design.styles.is_pending() {
            return;
        }
        if let Some(mut note) = self.design.edit().cloned()
            && !note.source_gone
        {
            note.comment = comment;
            for edit in self.design.styles.edits() {
                if let Some(previous) = note.style_edits.iter_mut().find(|style| style.property == edit.property) {
                    *previous = edit.clone();
                } else {
                    note.style_edits.push(edit.clone());
                }
            }
            self.design.queue.borrow_mut().save(note);
            self.close_design_surface(true, window, cx);
            self.sync_pins();
            self.focus_current(window, cx);
        }
    }

    fn remove_design_note(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.design.queue.borrow_mut().remove(id);
        if self.design.edit().is_some_and(|note| note.id == id) {
            self.show_pending(window, cx);
        }
        self.sync_pins();
        cx.notify();
    }

    fn show_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.design.dismiss_batch();
        self.design.draft_error = None;
        self.design.surface = Some(Surface::Pending);
        self.stop_design_interaction(false);
        self.take_keyboard();
        self.design.close_focus.focus(window, cx);
        cx.notify();
    }

    fn attach_design_batch(&mut self, selected: Option<Vec<String>>, cx: &mut Context<Self>) {
        if self.design.sending {
            return;
        }
        if self.design.batch.is_none() {
            let mut queue = self.design.queue.borrow_mut();
            let page = queue.pending_page(&self.page_fence.key());
            self.design.batch = Some(queue.batch_for_page(&page));
        }
        let Some(batch) = self.design.batch.as_ref() else {
            return;
        };
        if batch.notes.is_empty() {
            return;
        }
        self.design.sending = true;
        self.design.draft_error = None;
        cx.emit(BrowserEvent::DraftBatch {
            batch: batch.clone(),
            selected_images: selected.unwrap_or_else(|| batch.all_shot_note_ids()),
        });
        cx.notify();
    }

    pub(crate) fn apply_draft_receipt(
        &mut self,
        batch_id: &str,
        receipt: &DraftReceipt,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_pins();
        if !self
            .design
            .batch
            .as_ref()
            .is_some_and(|batch| batch.batch_id == batch_id)
        {
            self.design.queue.borrow_mut().discard_batch(batch_id);
            cx.notify();
            return;
        }
        self.design.sending = false;
        match receipt {
            DraftReceipt::Added { .. } => {
                self.close_design_surface(false, window, cx);
                if self.open && !self.covered {
                    self.design.pending_focus.focus(window, cx);
                }
            }
            DraftReceipt::NeedsImageChoice { note_ids } => {
                self.design.surface = Some(Surface::Choose {
                    offered: note_ids.clone(),
                    selected: Vec::new(),
                });
                self.design.close_focus.focus(window, cx);
            }
            DraftReceipt::DraftUnavailable => {
                self.design.draft_error = Some(tr(self.zh, "草稿暂不可用", "Draft is unavailable"));
            }
            DraftReceipt::SourceGone => {
                self.show_pending(window, cx);
                self.design.draft_error = Some(tr(
                    self.zh,
                    "来源会话已关闭",
                    "Source session is unavailable",
                ));
            }
        }
        cx.notify();
    }

    pub(super) fn annotation_button(&self, cx: &mut Context<Self>) -> Button {
        let label = tr(self.zh, "标注", "Annotate");
        let reason = self.design_disabled_reason();
        mac::button(
            "browser-annotate",
            label,
            self.p.into(),
            if self.design.open {
                mac::ButtonKind::Primary
            } else {
                mac::ButtonKind::Ghost
            },
        )
        .track_focus(&self.design.annotate)
        .flex_none()
        .relative()
        .child(track_pointer_bounds(self.design.annotate_bounds.clone()))
        .disabled(reason.is_some())
        .aria_selected(self.design.open)
        .when_some(reason, |button, reason| button.aria_description(reason))
        .on_hover(cx.listener(move |browser, hovered: &bool, _, cx| {
            if let Some(reason) = reason {
                browser.hover_tool(reason, *hovered, cx);
            }
        }))
        .on_click(cx.listener(|browser, _, window, cx| {
            if browser.design_disabled_reason().is_none() {
                browser.toggle_design(window, cx);
            }
        }))
    }

    fn design_notes(&self) -> Vec<PendingNote> {
        let queue = self.design.queue.borrow();
        let page = queue.pending_page(&self.page_fence.key());
        queue
            .page_notes(&page)
            .chain(
                queue
                    .orphan_notes()
                    .filter(|note| note.page.tab_id != page.tab_id),
            )
            .map(|note| PendingNote {
                id: note.id.clone(),
                number: note.number,
                comment: note.comment.chars().take(200).collect(),
                source_gone: note.source_gone,
            })
            .collect()
    }

    pub(super) fn design_toolbar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.design.open {
            return None;
        }
        let tokens = self.p.into();
        let zh = self.zh;
        let pending = self.design_notes().len();
        let label = if zh {
            format!("待加入 {pending}")
        } else {
            format!("Pending {pending}")
        };
        let pick_enabled = self.feedback_enabled && self.page_fence.ready_key().is_some();
        let mode_button = |id, text, mode, cx: &mut Context<Self>| {
            let selected = self.design.want_pick && self.design.mode == mode;
            mac::button(
                id,
                text,
                tokens,
                if selected {
                    mac::ButtonKind::Primary
                } else {
                    mac::ButtonKind::Ghost
                },
            )
            .h(px(26.))
            .flex_none()
            .disabled(!pick_enabled)
            .aria_selected(selected)
            .on_click(
                cx.listener(move |browser, _, window, cx| browser.choose_pick(mode, window, cx)),
            )
        };
        Some(
            div()
                .id("design-toolbar")
                .accessibility_id("design-toolbar")
                .role(Role::Group)
                .aria_label(tr(zh, "标注工具栏", "Annotation toolbar"))
                .relative()
                .child(track_pointer_bounds(self.design.toolbar_bounds.clone()))
                .flex()
                .items_center()
                .h(px(32.))
                .flex_none()
                .px(px(8.))
                .gap(px(4.))
                .border_b_1()
                .border_color(self.p.border)
                .child(mode_button(
                    "design-element",
                    tr(zh, "元素", "Element"),
                    PickMode::Element,
                    cx,
                ))
                .child(mode_button(
                    "design-region",
                    tr(zh, "区域", "Region"),
                    PickMode::Region,
                    cx,
                ))
                .child(
                    mac::button("design-pending", label, tokens, mac::ButtonKind::Ghost)
                        .h(px(26.))
                        .track_focus(&self.design.pending_focus)
                        .aria_expanded(matches!(
                            self.design.surface,
                            Some(Surface::Pending | Surface::Choose { .. })
                        ))
                        .on_click(
                            cx.listener(|browser, _, window, cx| browser.show_pending(window, cx)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(self.p.muted)
                        .truncate()
                        .when(self.design.capture.is_some(), |status| {
                            status.child(tr(zh, "正在获取截图…", "Capturing screenshot…"))
                        }),
                )
                .child(
                    mac::button(
                        "design-done",
                        tr(zh, "完成", "Done"),
                        tokens,
                        mac::ButtonKind::Ghost,
                    )
                    .h(px(26.))
                    .on_click(
                        cx.listener(|browser, _, window, cx| browser.toggle_design(window, cx)),
                    ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn design_surface(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.design.capture.is_some() {
            return None; // Keep the same viewport until CapturePreview settles.
        }
        let zh = self.zh;
        let tokens = self.p.into();
        let close = mac::button(
            "design-cancel",
            tr(zh, "取消", "Cancel"),
            tokens,
            mac::ButtonKind::Default,
        )
        .track_focus(&self.design.close_focus)
        .on_click(cx.listener(|browser, _, window, cx| {
            browser.design_escape(window, cx);
        }));
        let (id, title, content) = if let Some(markup) = self.render_design_markup(cx) {
            ("design-markup-card", tr(zh, "标绘截图", "Mark up screenshot").to_owned(), markup)
        } else {
            match self.design.surface.as_ref()? {
            Surface::Edit(note, failed) => (
                "design-card",
                if zh {
                    format!("批注 #{}", note.number)
                } else {
                    format!("Annotation #{}", note.number)
                },
                self.render_design_note(note, *failed, close, cx),
            ),
            Surface::Pending => (
                "design-pending-list",
                tr(zh, "待加入", "Pending annotations").to_owned(),
                self.render_pending_notes(close, cx),
            ),
            Surface::Choose { offered, selected } => (
                "design-capacity",
                tr(zh, "选择截图", "Choose screenshots").to_owned(),
                self.render_image_choice(offered, selected, close, cx),
            ),
            }
        };
        Some(
            mac::group(tokens)
                .id(id)
                .accessibility_id(id)
                .role(Role::Group)
                .aria_label(title.clone())
                .relative()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(10.))
                .min_h_0()
                .child(track_pointer_bounds(self.design.surface_bounds.clone()))
                .on_mouse_down_out(cx.listener(|browser, event: &MouseDownEvent, window, cx| {
                    if browser.open && !browser.covered
                        && !browser.agent.contains_pointer(event.position)
                    {
                        browser.close_design_surface(true, window, cx);
                    }
                }))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .child(title),
                )
                .children(self.design.draft_error.map(|text| {
                    div()
                        .text_size(px(11.))
                        .text_color(self.p.muted)
                        .child(text)
                }))
                .child(content)
                .into_any_element(),
        )
    }

    fn render_design_note(
        &self,
        note: &Annotation,
        failed: bool,
        close: Button,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let zh = self.zh;
        let tokens = self.p.into();
        let label = if note.target.kind == PageTargetKind::Region {
            tr(zh, "区域", "Region").to_owned()
        } else if note.target.text.is_empty() {
            note.target.selector.clone()
        } else {
            note.target.text.clone()
        };
        let screenshot = if note.screenshot.is_some() {
            tr(zh, "已获取截图", "Screenshot captured")
        } else if failed {
            tr(
                zh,
                "截图失败，可保存文字",
                "Screenshot failed. You can save the note.",
            )
        } else {
            tr(zh, "无截图", "No screenshot")
        };
        let note_id = note.id.clone();
        let comment = note.comment.clone();
        let editable = !note.source_gone;
        let css_open = self.design.styles.is_open();
        div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .min_h_0()
            .capture_key_down(cx.listener(|browser, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "enter" && key.modifiers == Modifiers::control() && !event.is_held {
                    browser.save_design_note(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .line_height(px(17.))
                    .text_size(px(12.))
                    .truncate()
                    .child(label),
            )
            .when(note.stale, |el| {
                el.child(div().text_size(px(11.)).text_color(self.p.muted).child(tr(
                    zh,
                    "原页面",
                    "Previous page",
                )))
            })
            .when(note.source_gone, |el| {
                el.child(div().text_size(px(11.)).text_color(self.p.muted).child(tr(
                    zh,
                    "来源会话已关闭",
                    "Source session is unavailable",
                )))
            })
            .when(!css_open, |el| {
                el.child(div()
                    .text_size(px(11.))
                    .text_color(self.p.muted)
                    .child(screenshot))
            })
            .when(editable, |el| {
                el.child(self.render_design_styles(note, cx))
                    .when(!css_open, |el| el.child(mac::button("design-markup", tr(zh, "标绘截图", "Mark up screenshot"), tokens, mac::ButtonKind::Default)
                        .disabled(note.screenshot.is_none())
                        .when(note.screenshot.is_none(), |button| button.aria_description(
                            tr(zh, "请先获取截图", "Capture a screenshot first")))
                        .on_click(cx.listener(|browser, _, window, cx| browser.open_design_markup(window, cx)))))
                    .child(
                    Textarea::new(&self.design.input)
                        .accessibility_id("design-comment")
                        .aria_label(tr(zh, "说明", "Comment")),
                )
            })
            .when(!editable, |el| {
                el.child(div().text_size(px(12.)).child(note.comment.clone()))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .flex_wrap()
                    .gap(px(6.))
                    .when(!note_id.is_empty(), |row| {
                        row.child(
                            mac::button(
                                "design-delete",
                                tr(zh, "删除", "Delete"),
                                tokens,
                                mac::ButtonKind::Ghost,
                            )
                            .on_click(cx.listener(
                                move |browser, _, window, cx| {
                                    browser.remove_design_note(&note_id, window, cx)
                                },
                            )),
                        )
                    })
                    .child(close)
                    .when(editable, |row| {
                        row.child(
                            mac::button(
                                "design-save",
                                tr(zh, "保存批注", "Save note"),
                                tokens,
                                mac::ButtonKind::Primary,
                            )
                            .disabled(self.design.styles.is_pending())
                            .on_click(cx.listener(
                                |browser, _, window, cx| browser.save_design_note(window, cx),
                            )),
                        )
                    })
                    .when(!editable, |row| {
                        row.child(
                            mac::button(
                                "design-copy",
                                tr(zh, "复制文字", "Copy text"),
                                tokens,
                                mac::ButtonKind::Default,
                            )
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(comment.clone()))
                            }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_pending_notes(&self, close: Button, cx: &mut Context<Self>) -> AnyElement {
        let zh = self.zh;
        let tokens = self.p.into();
        let notes = self.design_notes();
        let count = notes.iter().filter(|note| !note.source_gone).count();
        let empty = notes.is_empty();
        let rows = notes
            .into_iter()
            .map(|note| {
                let id = format!("design-note-{}", note.number);
                let delete_id = format!("design-delete-{}", note.number);
                let name = if note.source_gone {
                    format!(
                        "#{}  {} · {}",
                        note.number,
                        note.comment,
                        tr(zh, "来源会话已关闭", "Source session is unavailable")
                    )
                } else {
                    format!("#{}  {}", note.number, note.comment)
                };
                let note_id = note.id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        mac::style_button(
                            Button::new(SharedString::from(id.clone())),
                            tokens,
                            mac::ButtonKind::Ghost,
                        )
                        .accessibility_id(SharedString::from(id))
                        .accessibility_label(name.clone())
                        .line_height(px(17.))
                        .flex_1()
                        .min_w_0()
                        .justify_start()
                        .child(div().truncate().child(name))
                        .on_click(cx.listener(
                            move |browser, _, window, cx| {
                                let note = browser.design.queue.borrow().get(&note.id).cloned();
                                if let Some(note) = note {
                                    browser.edit_design_note(note, window, cx);
                                }
                            },
                        )),
                    )
                    .child(
                        mac::button(
                            delete_id,
                            tr(zh, "删除", "Delete"),
                            tokens,
                            mac::ButtonKind::Ghost,
                        )
                        .on_click(cx.listener(
                            move |browser, _, window, cx| {
                                browser.remove_design_note(&note_id, window, cx)
                            },
                        )),
                    )
            })
            .collect::<Vec<_>>();
        let label = if zh {
            format!("加入草稿（{count}）")
        } else {
            format!("Add to draft ({count})")
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .min_h_0()
            .when(empty, |el| {
                el.child(
                    div()
                        .text_color(self.p.muted)
                        .child(tr(zh, "尚无批注", "No notes yet")),
                )
            })
            .child(
                div()
                    .id("design-note-rows")
                    .max_h(px(132.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .child(
                div().flex().justify_end().gap(px(6.)).child(close).child(
                    mac::button("design-add-draft", label, tokens, mac::ButtonKind::Primary)
                        .disabled(count == 0 || self.design.sending)
                        .on_click(
                            cx.listener(|browser, _, _, cx| browser.attach_design_batch(None, cx)),
                        ),
                ),
            )
            .into_any_element()
    }

    fn render_image_choice(
        &self,
        offered: &[String],
        selected: &[String],
        close: Button,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = self.p.into();
        let zh = self.zh;
        let queue = self.design.queue.borrow();
        let choices = offered
            .iter()
            .filter_map(|id| {
                let note = queue.get(id)?;
                let id = id.clone();
                let checked = selected.contains(&id);
                let label = if zh {
                    format!("批注 #{} 截图", note.number)
                } else {
                    format!("Annotation #{} screenshot", note.number)
                };
                Some(
                    mac::button(
                        format!("design-choice-{}", note.number),
                        label,
                        tokens,
                        if checked {
                            mac::ButtonKind::Primary
                        } else {
                            mac::ButtonKind::Default
                        },
                    )
                    .aria_selected(checked)
                    .on_click(cx.listener(move |browser, _, _, cx| {
                        if let Some(Surface::Choose { selected, .. }) = &mut browser.design.surface
                        {
                            if checked {
                                selected.retain(|item| *item != id);
                            } else if !selected.contains(&id) {
                                selected.push(id.clone());
                            }
                            cx.notify();
                        }
                    })),
                )
            })
            .collect::<Vec<_>>();
        let chosen = selected.to_vec();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .min_h_0()
            .child(div().text_size(px(12.)).text_color(self.p.muted).child(tr(
                zh,
                "草稿最多容纳 4 张图片，合计 4 MiB。",
                "Your draft can hold up to four images and 4 MiB total.",
            )))
            .child(
                div()
                    .id("design-image-choices")
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .max_h(px(108.))
                    .overflow_y_scroll()
                    .children(choices),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(6.))
                    .child(close)
                    .child(
                        mac::button(
                            "design-text-only",
                            tr(zh, "仅加入文字", "Add text only"),
                            tokens,
                            mac::ButtonKind::Default,
                        )
                        .disabled(self.design.sending)
                        .on_click(cx.listener(|browser, _, _, cx| {
                            browser.attach_design_batch(Some(Vec::new()), cx)
                        })),
                    )
                    .child(
                        mac::button(
                            "design-add-selected",
                            tr(zh, "加入所选截图", "Add selected"),
                            tokens,
                            mac::ButtonKind::Primary,
                        )
                        .disabled(selected.is_empty() || self.design.sending)
                        .on_click(cx.listener(move |browser, _, _, cx| {
                            browser.attach_design_batch(Some(chosen.clone()), cx)
                        })),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn design_layout(
        &self,
        page: AnyElement,
        card: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side_card = self.design.side_card.clone();
        let pane_height = self.design.pane_height.clone();
        let side = side_card.get();
        let browser = cx.entity().downgrade();
        let page = div()
            .id("design-page")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(
                self.design.open && self.page_fence.ready_key().is_some(),
                |element| {
                    element
                        .track_focus(&self.design.page_entry)
                        .role(Role::Group)
                        .aria_label(tr(self.zh, "网页", "Web page"))
                },
            )
            .child(page);
        let layout = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .when(!side, |row| row.flex_col());
        let css_open = self.design.styles.is_open();
        let layout = if let Some(card) = card {
            let card = div()
                .id("design-reserved-card")
                .flex_none()
                .min_h_0()
                .p(px(6.))
                .child(card)
                .when(side, |region| {
                    region.w(px(304.)).border_l_1().border_color(self.p.border)
                })
                .when(!side, |region| {
                    region.w_full().border_b_1().border_color(self.p.border)
                })
                .when(css_open && !side, |region| {
                    region.max_h(relative(0.76)).overflow_y_scroll()
                });
            if side {
                layout.child(page).child(card)
            } else {
                layout.child(card).child(page)
            }
        } else {
            layout.child(page)
        };
        // Use the pane width, not the width of the containing app window.
        let observe = canvas(
            move |bounds, window, cx| {
                let use_side = bounds.size.width >= px(640.);
                let height_changed = pane_height.replace(bounds.size.height) != bounds.size.height;
                if side_card.replace(use_side) != use_side || (css_open && height_changed) {
                    let browser = browser.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = browser.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        layout.child(observe).into_any_element()
    }
}

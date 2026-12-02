use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};

use serde::{Deserialize, Serialize};

use super::design::{PageKey, PageTarget};

pub(super) const SCRIPT: &str = include_str!("design_bridge.js");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum PickMode {
    Element,
    Region,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PageLife {
    NavigationStarting(PageKey),
    DocumentReady(PageKey),
    SameDocumentChanged(PageKey),
    Hidden(PageKey),
    Closed(PageKey),
    SourceGone(PageKey),
}

pub(crate) type PageLifeListener = Rc<dyn Fn(PageLife)>;

/// Shared with WebView2's STA callbacks. Navigation invalidates the page
/// synchronously, even while the GPUI event pump has messages queued.
pub(super) struct PageFence {
    source: String,
    tab: String,
    generation: Cell<u64>,
    location_revision: Arc<AtomicU64>,
    ready: Cell<bool>,
    pub(super) listener: RefCell<Option<PageLifeListener>>,
}

impl PageFence {
    pub(super) fn new(source: String, tab: String) -> Self {
        Self {
            source,
            tab,
            generation: Cell::new(0),
            location_revision: Arc::default(),
            ready: Cell::new(false),
            listener: RefCell::new(None),
        }
    }

    pub(super) fn key(&self) -> PageKey {
        PageKey {
            source_session_id: self.source.clone(),
            tab_id: self.tab.clone(),
            document_generation: self.generation.get(),
        }
    }

    pub(super) fn ready_key(&self) -> Option<PageKey> {
        self.ready.get().then(|| self.key())
    }

    pub(super) fn start(&self) -> PageKey {
        self.invalidate();
        let key = self.key();
        self.emit(PageLife::NavigationStarting(key.clone()));
        key
    }

    pub(super) fn finish(&self) -> PageKey {
        self.ready.set(true);
        let key = self.key();
        self.emit(PageLife::DocumentReady(key.clone()));
        key
    }

    pub(super) fn invalidate(&self) {
        self.ready.set(false);
        self.generation.set(self.generation.get().wrapping_add(1));
        self.advance_location();
    }

    /// Invalidates editor callbacks on location changes without redefining a same-document PageKey.
    pub(super) fn location_revision(&self) -> u64 {
        self.location_revision.load(Ordering::Acquire)
    }

    /// Shares the same location fence with asynchronous agent page operations.
    pub(super) fn location_token(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.location_revision)
    }

    fn advance_location(&self) {
        self.location_revision.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn emit(&self, event: PageLife) {
        let listener = self.listener.borrow().clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Envelope {
    pub(super) tab_id: String,
    pub(super) document_generation: u64,
    pub(super) request_id: u64,
    #[serde(flatten)]
    pub(super) message: Message,
}

impl Envelope {
    pub(super) fn matches(&self, key: &PageKey) -> bool {
        self.tab_id == key.tab_id && self.document_generation == key.document_generation
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub(super) enum Message {
    #[serde(rename = "design.ready")]
    Ready,
    #[serde(rename = "design.picked")]
    Picked {
        #[serde(flatten)]
        target: PageTarget,
    },
    #[serde(rename = "design.pinActivated")]
    PinActivated { id: String },
    #[serde(rename = "design.cancelled")]
    Cancelled,
    #[serde(rename = "design.captureVisibility")]
    CaptureVisibility,
    #[serde(rename = "design.checkedNodes")]
    CheckedNodes { missing: Vec<String> },
    #[serde(rename = "design.styles", rename_all = "camelCase")]
    Styles { node_ref: String, properties: Vec<super::styles::StyleProperty> },
    #[serde(rename = "design.styleResult")]
    StyleResult { #[serde(flatten)] result: super::styles::StyleResult },
    #[serde(rename = "design.reverted", rename_all = "camelCase")]
    Reverted { txn_id: u64 },
    #[serde(rename = "design.focusChrome")]
    FocusChrome { backwards: bool },
}

pub(super) fn bounded(target: &PageTarget) -> bool {
    use super::design::PageTargetKind;

    let rect = &target.rect;
    let viewport = &target.viewport;
    let finite_bound = |value: f64, limit: f64| value.is_finite() && value.abs() <= limit;
    let dimension = |value: f64| value > 0. && finite_bound(value, 65_536.);
    let reference = target
        .node_ref
        .as_ref()
        .is_some_and(|r| !r.is_empty() && r.len() <= 32 && r.bytes().all(|b| b.is_ascii_digit()));
    let kind = match target.kind {
        PageTargetKind::Element => reference,
        PageTargetKind::Region => target.node_ref.is_none(),
    };
    kind && target.selector.len() <= 1024
        && target.text.len() <= 2048
        && dimension(rect.width)
        && dimension(rect.height)
        && dimension(viewport.width)
        && dimension(viewport.height)
        && finite_bound(rect.x, 10_000_000.)
        && finite_bound(rect.y, 10_000_000.)
        && finite_bound(target.scroll_x, 10_000_000.)
        && finite_bound(target.scroll_y, 10_000_000.)
}

#[cfg(windows)]
pub(super) fn connect(
    page: &wry::WebView,
    fence: Rc<PageFence>,
    events: futures::channel::mpsc::UnboundedSender<super::PageEvent>,
) -> webview2_windows::core::Result<()> {
    use super::PageEvent;
    use webview2_com::{
        AcceleratorKeyPressedEventHandler,
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS,
            COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED, COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN,
        },
        FocusChangedEventHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler,
        SourceChangedEventHandler,
        take_pwstr,
    };
    use webview2_windows::core::{BOOL, PWSTR};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
    };
    use wry::WebViewExtWindows as _;

    let core = page.webview();
    let pending = Rc::new(RefCell::new(None::<(u64, String)>));
    let track = pending.clone();
    let gate = fence.clone();
    let tx = events.clone();
    let starting = NavigationStartingEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut id = 0;
        let mut uri = PWSTR::null();
        unsafe {
            args.NavigationId(&mut id)?;
            args.Uri(&mut uri)?;
        }
        let url = take_pwstr(uri);
        let previous = track.replace(Some((id, url.clone())));
        if !previous.is_some_and(|(previous_id, _)| previous_id == id) {
            let key = gate.start();
            let _ = tx.unbounded_send(PageEvent::Started(key, url));
        }
        Ok(())
    }));
    let gate = fence.clone();
    let tx = events.clone();
    let finished = NavigationCompletedEventHandler::create(Box::new(move |core, args| {
        let (Some(core), Some(args)) = (core, args) else {
            return Ok(());
        };
        let mut id = 0;
        unsafe {
            args.NavigationId(&mut id)?;
        }
        if !pending.borrow().as_ref().is_some_and(|(pending_id, _)| *pending_id == id) {
            return Ok(());
        }
        let Some((_, attempted)) = pending.take() else { return Ok(()) };
        let mut success = BOOL(0);
        unsafe {
            args.IsSuccess(&mut success)?;
        }
        let event = if success.as_bool() {
            let mut uri = PWSTR::null();
            unsafe { core.Source(&mut uri)?; }
            PageEvent::Finished(gate.finish(), take_pwstr(uri))
        } else {
            let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
            unsafe { args.WebErrorStatus(&mut status)?; }
            if status == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
                PageEvent::NavigationCanceled(gate.key())
            } else {
                let reason = navigation_failure(status, &attempted);
                PageEvent::NavigationFailed(gate.key(), attempted, reason)
            }
        };
        let _ = tx.unbounded_send(event);
        Ok(())
    }));
    let tx = events.clone();
    let changed = SourceChangedEventHandler::create(Box::new(move |core, args| {
        let (Some(core), Some(args)) = (core, args) else {
            return Ok(());
        };
        let mut new_document = BOOL(0);
        unsafe {
            args.IsNewDocument(&mut new_document)?;
        }
        if !new_document.as_bool()
            && let Some(key) = fence.ready_key()
        {
            let mut uri = PWSTR::null();
            unsafe {
                core.Source(&mut uri)?;
            }
            fence.advance_location();
            fence.emit(PageLife::SameDocumentChanged(key.clone()));
            let _ = tx.unbounded_send(PageEvent::SourceChanged(key, take_pwstr(uri)));
        }
        Ok(())
    }));
    let focus_events = events.clone();
    let focus = FocusChangedEventHandler::create(Box::new(move |_, _| {
        let _ = focus_events.unbounded_send(PageEvent::ChildFocused);
        Ok(())
    }));
    let shortcut = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN;
        let mut key = 0;
        let pressed = |key: u16| unsafe { GetKeyState(i32::from(key)) < 0 };
        unsafe {
            args.KeyEventKind(&mut kind)?;
            args.VirtualKey(&mut key)?;
        }
        if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
            && key == u32::from(b'D')
            && pressed(VK_CONTROL)
            && pressed(VK_SHIFT)
            && !pressed(VK_MENU)
        {
            let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
            unsafe {
                args.PhysicalKeyStatus(&mut status)?;
                args.SetHandled(true)?;
            }
            if !status.WasKeyDown.as_bool() {
                let _ = events.unbounded_send(PageEvent::ToggleDesign);
            }
        }
        Ok(())
    }));
    let mut token = 0;
    unsafe {
        core.add_NavigationStarting(&starting, &mut token)?;
        core.add_NavigationCompleted(&finished, &mut token)?;
        core.add_SourceChanged(&changed, &mut token)?;
        page.controller()
            .add_AcceleratorKeyPressed(&shortcut, &mut token)?;
        let _ = page.controller().add_GotFocus(&focus, &mut token);
    }
    Ok(())
}

#[cfg(windows)]
fn navigation_failure(
    status: webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_ERROR_STATUS,
    address: &str,
) -> super::NavigationFailure {
    use super::NavigationFailure;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;

    let url = url::Url::parse(address).ok();
    match status {
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED => NavigationFailure::NameNotResolved,
        COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE
        | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET
        | COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED => NavigationFailure::CannotConnect,
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT => NavigationFailure::TimedOut,
        _ if url.as_ref().and_then(url::Url::port).is_some_and(|port| {
            matches!(port, 1 | 7 | 9 | 11 | 13 | 15 | 17 | 19..=23 | 25 | 37 | 42..=43 | 53 | 69 | 77 | 79 | 87 | 95 | 101..=104 | 109..=111 | 113 | 115 | 117 | 119 | 123 | 135 | 137 | 139 | 143 | 161 | 179 | 389 | 427 | 465 | 512..=515 | 526 | 530..=532 | 540 | 548 | 554 | 556 | 563 | 587 | 601 | 636 | 989..=990 | 993 | 995 | 1719..=1720 | 1723 | 2049 | 3659 | 4045 | 5060..=5061 | 6000 | 6566 | 6665..=6669 | 6697 | 10080)
        }) => NavigationFailure::BlockedPort,
        COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN | COREWEBVIEW2_WEB_ERROR_STATUS_UNEXPECTED_ERROR
            if url.as_ref().and_then(url::Url::host).is_some_and(|host| match host {
                url::Host::Ipv4(address) => address.is_loopback(),
                url::Host::Ipv6(address) => address.is_loopback(),
                url::Host::Domain(name) => name == "localhost",
            }) => NavigationFailure::CannotConnect,
        _ => NavigationFailure::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn failed_navigations_get_specific_native_reasons() {
        use super::super::NavigationFailure;
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        assert_eq!(navigation_failure(COREWEBVIEW2_WEB_ERROR_STATUS_UNEXPECTED_ERROR, "http://127.0.0.1:1/"), NavigationFailure::BlockedPort);
        assert_eq!(navigation_failure(COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED, "http://threadterm.invalid/"), NavigationFailure::NameNotResolved);
        assert_eq!(navigation_failure(COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT, "http://127.0.0.1:8123/"), NavigationFailure::CannotConnect);
        assert_eq!(navigation_failure(COREWEBVIEW2_WEB_ERROR_STATUS_UNEXPECTED_ERROR, "http://[::1]:8123/"), NavigationFailure::CannotConnect);
        assert_eq!(navigation_failure(COREWEBVIEW2_WEB_ERROR_STATUS_UNEXPECTED_ERROR, "https://example.com/"), NavigationFailure::Other);
    }

    #[test]
    fn navigation_fences_same_url_and_lifecycle_is_synchronous() {
        let fence = PageFence::new("session".into(), "tab".into());
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        *fence.listener.borrow_mut() = Some(Rc::new(move |event| sink.borrow_mut().push(event)));
        let first = fence.finish();
        let first_location = fence.location_revision();
        let second = fence.start();
        assert_ne!(first, second);
        assert_ne!(first_location, fence.location_revision());
        assert_eq!(fence.ready_key(), None);
        assert_eq!(
            events.borrow().last(),
            Some(&PageLife::NavigationStarting(second))
        );
    }

    #[test]
    fn same_document_location_invalidates_editor_work_without_changing_page_identity() {
        let fence = PageFence::new("session".into(), "tab".into());
        let key = fence.finish();
        let location = fence.location_revision();
        fence.advance_location();
        assert_ne!(location, fence.location_revision());
        assert_eq!(fence.ready_key(), Some(key));
    }

    #[test]
    fn message_rejects_wrong_tab_and_generation() {
        let msg: Envelope = serde_json::from_str(
            r#"{"type":"design.ready","tabId":"tab","documentGeneration":7,"requestId":12}"#,
        )
        .unwrap();
        let mut key = PageKey {
            source_session_id: "source".into(),
            tab_id: "tab".into(),
            document_generation: 7,
        };
        assert!(msg.matches(&key));
        key.document_generation += 1;
        assert!(!msg.matches(&key));
        key.document_generation -= 1;
        key.tab_id = "other".into();
        assert!(!msg.matches(&key));
        assert!(
            serde_json::from_str::<Envelope>(
                r#"{"type":"design.save","tabId":"tab","documentGeneration":7,"requestId":12}"#
            )
            .is_err()
        );
    }
}

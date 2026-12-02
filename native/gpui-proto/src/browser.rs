//! 浏览器: web pages in the right panel, shown by WebView2 (the Edge engine Windows ships) through wry.
//!
//! The page is a child window of the main window, so it draws above whatever GPUI paints in its rectangle:
//! - the shell hides it while one of its popovers, menus or dialogs is open (`Shell::covered`);
//! - a click on GPUI takes the keyboard back from it (`Browser::take_keyboard`).
//!
//! It is made for the first page, kept while the panel is closed, and released after the configured inactivity period; the
//! next open loads the page again. Making it runs WebView2's own message loop, so it happens from a timer callback
//! of the main loop ([`outside_app`]), where GPUI is between updates, never inside one.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::base::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use threadterm_mac as mac;

use crate::palette::Palette;

mod agent;
#[cfg(windows)]
mod capture;
pub(crate) mod design;
mod design_bridge;
mod markup;
mod styles;
#[path = "browser/design.ui.rs"]
mod design_ui;

pub(crate) use design::PageKey;
pub(crate) use design_bridge::{PageLife, PageLifeListener};
use design::{AnnotationQueue, DraftBatch, DraftReceipt, Shot};
use design_bridge::{Envelope, PageFence};
use design_ui::Design;

/// How long a closed panel keeps its page (and the 150–250 MB of WebView2 processes behind it).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Preferences {
    pub unload_after_minutes: u32,
    pub link_target: String,
    pub dev_server_offers: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            unload_after_minutes: 10,
            link_target: "builtin".into(),
            dev_server_offers: true,
        }
    }
}
impl Preferences {
    pub fn load(root: Option<&std::path::Path>) -> Self {
        root.and_then(|p| std::fs::read(p.join("browser-preferences.json")).ok())
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default()
    }
    pub fn save(&self, root: Option<&std::path::Path>) -> anyhow::Result<()> {
        use std::io::Write;
        let root = root.ok_or_else(|| anyhow::anyhow!("Browser profile unavailable"))?;
        std::fs::create_dir_all(&root)?;
        let mut file = tempfile::NamedTempFile::new_in(&root)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.persist(root.join("browser-preferences.json"))?;
        Ok(())
    }
}
const RECENT: usize = 8;

const ADDRESS_SHORTCUT_SCRIPT: &str = r#"(() => {
  addEventListener('keydown', event => {
    if (event.isTrusted && event.ctrlKey && !event.shiftKey && !event.altKey && event.key.toLowerCase() === 'l') {
      event.preventDefault(); event.stopPropagation();
      window.ipc && window.ipc.postMessage(JSON.stringify({kind:'threadterm-focus-address'}));
    }
  }, true);
})();"#;

enum PageEvent {
    Ready,
    Failed(String),
    Started(PageKey, String),
    Finished(PageKey, String),
    NavigationFailed(PageKey, String, NavigationFailure),
    NavigationCanceled(PageKey),
    Title(String),
    /// The current WebView2 page's decoded 16 px favicon. A missing or
    /// unsupported favicon deliberately leaves the panel tab on its globe.
    Favicon(u64, Option<Arc<Image>>),
    #[cfg(windows)]
    FaviconChanged,
    /// `window.open` or a `target=_blank` link: shown in the same page.
    Open(String),
    Design { source: String, envelope: Envelope },
    DesignScreenshot(PageKey, u64, Result<Shot, String>),
    ToggleDesign,
    FocusAddress,
    SourceChanged(PageKey, String),
    AgentLife(PageLife),
    ChildFocused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavigationFailure {
    BlockedPort,
    NameNotResolved,
    CannotConnect,
    TimedOut,
    Other,
}

impl NavigationFailure {
    fn summary(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::BlockedPort, true) => "浏览器不允许访问此端口。",
            (Self::BlockedPort, false) => "The browser does not allow access to this port.",
            (Self::NameNotResolved, true) => "找不到此网站的地址。",
            (Self::NameNotResolved, false) => "The site’s address could not be resolved.",
            (Self::CannotConnect, true) => "无法连接到服务器。",
            (Self::CannotConnect, false) => "Could not connect to the server.",
            (Self::TimedOut, true) => "连接超时。",
            (Self::TimedOut, false) => "The connection timed out.",
            (Self::Other, true) => "请检查网址和网络连接。",
            (Self::Other, false) => "Check the address and your network connection.",
        }
    }
}

#[derive(Clone)]
enum PageError {
    Navigation(NavigationFailure),
    Engine(String),
}

/// The ✕ in the toolbar.
pub enum BrowserEvent {
    DraftBatch { batch: DraftBatch, selected_images: Vec<String> },
    ServersChanged,
    /// Browser chrome changed. The panel may refresh its tab title/icon from
    /// the browser entity without writing state back into this view.
    TabChanged,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IssueRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IssueViewport {
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Recent {
    url: String,
    title: String,
}

pub struct Browser {
    p: Palette,
    profile_root: Option<PathBuf>,
    #[cfg(windows)]
    clear_requests: Vec<futures::channel::oneshot::Sender<Result<(), String>>>,
    zh: bool,
    address: Entity<InputState>,
    design: Design,
    agent: agent::BrowserAgent,
    page_fence: Rc<PageFence>,
    /// Text for the address field, applied while drawing (setting it needs the window); the placeholder after a
    /// language change, likewise.
    address_text: Option<String>,
    address_hovered: bool,
    address_hover_transition: usize,
    relabel: bool,
    #[cfg(windows)]
    page: Rc<RefCell<Option<wry::WebView>>>,
    building: bool,
    /// The page to load once the view is made.
    queued: Option<String>,
    url: Option<String>,
    title: String,
    favicon: Option<Arc<Image>>,
    favicon_generation: u64,
    /// Shell-provided provenance for the page currently open in this session.
    source: (String, String),
    feedback_enabled: bool,
    standalone_toolbar: bool,
    panel_width: f32,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    error: Option<PageError>,
    error_details: bool,
    recent: Vec<Recent>,
    servers: Vec<String>,
    /// The panel shows the browser; something of the shell's covers it.
    open: bool,
    covered: bool,
    /// Focus the empty omnibox when the panel opens, matching the desktop blank-browser entry state.
    focus_blank_address: bool,
    focus_address: bool,
    /// The browser's tips occupy a GPUI row between its chrome and the child WebView2 HWND.
    tooltip_target: Option<&'static str>,
    tooltip_visible: Option<&'static str>,
    tooltip_task: Option<Task<()>>,
    /// The last applied rectangle in device pixels and whether the page is shown.
    applied: Rc<Cell<(Option<Bounds<DevicePixels>>, bool)>>,
    events: UnboundedSender<PageEvent>,
    /// When making the page started (for the timing lines on stderr).
    started: Option<Instant>,
    release: Option<Task<()>>,
    /// Surface tabs set this while they are backgrounded. Their WebView2
    /// process must remain alive to preserve forms, history and annotations.
    retained: bool,
    _events: Task<()>,
    _subscription: Subscription,
}

impl EventEmitter<BrowserEvent> for Browser {}

impl Browser {
    pub fn new(
        p: Palette,
        zh: bool,
        profile_root: Option<PathBuf>,
        source_session_id: String,
        annotation_queue: Rc<RefCell<AnnotationQueue>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder(zh)));
        let design = Design::new(annotation_queue, zh, window, cx);
        let page_fence = Rc::new(PageFence::new(source_session_id, uuid::Uuid::new_v4().to_string()));
        let subscription = cx.subscribe_in(
            &address,
            window,
            |this, address, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    && let Some(url) = normalize(address.read(cx).value().trim())
                {
                    this.navigate(url, window, cx);
                }
            },
        );
        let address_focus = address.read(cx).focus_handle(cx);
        cx.on_focus(&address_focus, window, |_, _, cx| cx.notify()).detach();
        cx.on_blur(&address_focus, window, |_, _, cx| cx.notify()).detach();
        let (events, mut rx) = unbounded();
        let pump = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.next().await {
                if this.update_in(cx, |this, window, cx| this.on_page(event, window, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            p,
            zh,
            address,
            design,
            agent: agent::BrowserAgent::new(cx),
            page_fence,
            address_text: None,
            address_hovered: false,
            address_hover_transition: 0,
            relabel: false,
            #[cfg(windows)]
            page: Rc::new(RefCell::new(None)),
            building: false,
            queued: None,
            url: None,
            title: String::new(),
            favicon: None,
            favicon_generation: 0,
            source: Default::default(),
            feedback_enabled: false,
            standalone_toolbar: false,
            panel_width: f32::MAX,
            loading: false,
            can_back: false,
            can_forward: false,
            error: None,
            error_details: false,
            recent: load_recent(profile_root.as_deref()),
            profile_root,
            #[cfg(windows)]
            clear_requests: Vec::new(),
            servers: Vec::new(),
            open: false,
            covered: false,
            focus_blank_address: false,
            focus_address: false,
            tooltip_target: None,
            tooltip_visible: None,
            tooltip_task: None,
            applied: Rc::new(Cell::new((None, false))),
            events,
            started: None,
            release: None,
            retained: false,
            _events: pump,
            _subscription: subscription,
        }
    }

    pub fn set_theme(&mut self, p: Palette, cx: &mut Context<Self>) {
        self.p = p;
        #[cfg(windows)]
        if let Some(page) = self.page.borrow().as_ref() {
            use wry::WebViewExtWindows as _;
            let _ = page.set_theme(theme(p.dark));
        }
        cx.notify();
    }

    pub fn set_language(&mut self, zh: bool, cx: &mut Context<Self>) {
        if zh != self.zh {
            self.zh = zh;
            self.relabel = true;
            cx.notify();
        }
    }

    /// Refreshes the compact provenance line after session, branch, or project
    /// metadata changes. The WebView itself is deliberately untouched.
    pub fn set_source(&mut self, source: (String, String), cx: &mut Context<Self>) {
        if self.source != source {
            self.source = source;
            cx.notify();
        }
    }

    /// When Preview is the only item, its toolbar shares the top row with the pane controls.
    pub fn set_standalone_toolbar(&mut self, standalone: bool, cx: &mut Context<Self>) {
        if self.standalone_toolbar != standalone {
            self.standalone_toolbar = standalone;
            cx.notify();
        }
    }

    pub fn set_panel_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.panel_width != width {
            self.panel_width = width;
            cx.notify();
        }
    }

    pub fn set_feedback_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.feedback_enabled != enabled {
            self.feedback_enabled = enabled;
            if !enabled && self.design.open && !self.design.has_pending() {
                self.end_design(cx);
            }
            cx.notify();
        }
    }

    pub fn set_project_preview_urls(&mut self, urls: Vec<String>, cx: &mut Context<Self>) {
        let mut valid = Vec::new();
        for url in urls {
            if (url.starts_with("http://") || url.starts_with("https://")) && !valid.contains(&url)
            {
                valid.push(url);
            }
        }
        if self.servers != valid {
            self.servers = valid;
            cx.emit(BrowserEvent::ServersChanged);
            cx.notify();
        }
    }

    /// A right-panel Browser tab can be temporarily covered or selected away
    /// from while retaining the live WebView2 instance. Closing the tab clears
    /// this flag, restoring the configured inactive-page unloading policy.
    pub fn set_retained(&mut self, retained: bool, cx: &mut Context<Self>) {
        if self.retained == retained {
            return;
        }
        self.retained = retained;
        if retained {
            self.release = None;
        } else {
            self.rearm_unload(cx);
        }
    }

    /// Called by the shell on every draw: whether the panel shows the browser and whether one of its overlays is open.
    pub fn show(&mut self, open: bool, covered: bool, cx: &mut Context<Self>) {
        if (open, covered) == (self.open, self.covered) {
            return;
        }
        let was_open = self.open;
        if was_open && !self.covered && (!open || covered) {
            self.page_fence.emit(PageLife::Hidden(self.page_fence.key()));
        }
        (self.open, self.covered) = (open, covered);
        if !open {
            self.end_design(cx);
            self.clear_tooltip(cx);
        }
        if !open || covered {
            self.hide_page();
        }
        if was_open && !open {
            self.rearm_unload(cx);
        }
        if open && !was_open {
            self.release = None;
            if self.url.is_none() {
                self.focus_blank_address = true;
            }
        }
        cx.notify();
    }

    pub(crate) fn rearm_unload(&mut self, cx: &mut Context<Self>) {
        self.release = None;
        let minutes = Preferences::load(self.profile_root.as_deref()).unload_after_minutes;
        if self.open || self.retained || minutes == 0 {
            return;
        }
        self.release = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(u64::from(minutes) * 60))
                .await;
            let _ = this.update(cx, |s, cx| s.release_page(cx));
        }));
    }

    #[cfg(windows)]
    pub(crate) fn clear_profile(
        &mut self,
        window: &Window,
    ) -> futures::channel::oneshot::Receiver<Result<(), String>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        if let Some(page) = self.page.borrow().as_ref() {
            let _ = tx.send(page.clear_all_browsing_data().map_err(|e| e.to_string()));
            return rx;
        }
        if !self
            .profile_root
            .as_ref()
            .is_some_and(|r| r.join("browser").exists())
        {
            let _ = tx.send(Ok(()));
            return rx;
        }
        self.clear_requests.push(tx);
        self.build(window);
        if !self.building {
            self.finish_clear();
        }
        rx
    }
    #[cfg(windows)]
    fn finish_clear(&mut self) {
        if self.clear_requests.is_empty() {
            return;
        }
        let result = self
            .page
            .borrow()
            .as_ref()
            .ok_or_else(|| match &self.error {
                Some(PageError::Engine(detail)) => detail.clone(),
                _ => "Browser unavailable".into(),
            })
            .and_then(|p| p.clear_all_browsing_data().map_err(|e| e.to_string()));
        for tx in self.clear_requests.drain(..) {
            let _ = tx.send(result.clone());
        }
    }

    pub fn navigate(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.revert_design_styles();
        self.error = None;
        self.error_details = false;
        self.url = Some(url.clone());
        self.address_text = Some(url.clone());
        self.loading = true;
        self.favicon = None;
        self.favicon_generation = self.favicon_generation.wrapping_add(1);
        window.blur(cx);
        #[cfg(windows)]
        {
            if let Some(page) = self.page.borrow().as_ref() {
                if let Err(error) = page.load_url(&url) {
                    self.error = Some(PageError::Engine(error.to_string()));
                    self.loading = false;
                    let _ = page.set_visible(false);
                    self.applied.set((self.applied.get().0, false));
                } else if window.is_window_active() {
                    let _ = page.focus();
                }
                cx.notify();
                return;
            }
            self.queued = Some(url);
            self.build(window);
        }
        cx.notify();
    }

    pub fn tab_url(&self) -> Option<&str> {
        self.url.as_deref()
    }

    /// The right-panel tab observes this rather than duplicating browser
    /// document-title state. An empty title is intentionally presented as no
    /// title so the tab can use its stable surface label.
    pub fn tab_title(&self) -> Option<String> {
        (!self.title.trim().is_empty()).then(|| self.title.clone())
    }

    /// WebView2 supplies the page favicon after navigation. The panel uses a
    /// duotone globe when this is `None`, including on pages without an icon.
    pub fn tab_favicon(&self) -> Option<Arc<Image>> {
        self.favicon.clone()
    }

    pub(super) fn origin(&self) -> Option<url::Origin> {
        self.url.as_deref().and_then(web_origin)
    }

    pub fn focus_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.url.is_none() {
            self.address.read(cx).focus_handle(cx).focus(window, cx);
            self.focus_blank_address = false;
            cx.notify();
            return;
        }
        #[cfg(windows)]
        if window.is_window_active() {
            if let Some(page) = self.page.borrow().as_ref() {
                let _ = page.focus();
            }
        }
        cx.notify();
    }

    /// Shell shortcut routing uses this to yield Ctrl+Alt+/ and peers when a
    /// WebView descendant owns native keyboard focus.
    pub fn page_has_focus(&self) -> bool {
        #[cfg(windows)]
        {
            use wry::WebViewExtWindows as _;
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
            use windows_sys::Win32::UI::WindowsAndMessaging::IsChild;
            let slot = self.page.borrow();
            let Some(page) = slot.as_ref() else { return false };
            let focused = unsafe { GetFocus() };
            let child = page.hwnd().0;
            return focused == child || unsafe { IsChild(child, focused) != 0 };
        }
        #[cfg(not(windows))]
        false
    }

    /// A click on GPUI while the page has the keyboard: GPUI gets it back (Windows does not move focus to the
    /// parent window on a click).
    pub fn take_keyboard(&self) {
        #[cfg(windows)]
        if let Some(page) = self.page.borrow().as_ref() {
            let _ = page.focus_parent();
        }
    }

    fn hide_page(&self) {
        #[cfg(windows)]
        {
            let (bounds, shown) = self.applied.get();
            if shown && let Some(page) = self.page.borrow().as_ref() {
                let _ = page.set_visible(false);
                self.applied.set((bounds, false));
            }
        }
    }

    fn release_page(&mut self, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        let key = self.page_fence.key();
        self.page_fence.invalidate();
        self.design.queue.borrow_mut().mark_document_stale(&key);
        self.page_fence.emit(PageLife::Closed(key));
        #[cfg(windows)]
        {
            let page = self.page.borrow_mut().take();
            if page.is_some() {
                eprintln!("browser: inactive page released");
            }
            drop(page);
        }
        self.applied.set((None, false));
        self.loading = false;
        cx.notify();
    }

    #[cfg(windows)]
    fn build(&mut self, window: &Window) {
        if self.building || self.page.borrow().is_some() {
            return;
        }
        let Some(parent) = hwnd(window) else {
            self.error = Some(PageError::Engine("no window handle".into()));
            self.loading = false;
            return;
        };
        self.building = true;
        self.started = Some(Instant::now());
        let (slot, events, fence) = (self.page.clone(), self.events.clone(), self.page_fence.clone());
        let profile = self.profile_root.as_ref().map(|root| root.join("browser"));
        let dark = self.p.dark;
        outside_app(
            move || match make_page(parent, profile, dark, fence, events.clone()) {
                Ok(page) => {
                    *slot.borrow_mut() = Some(page);
                    let _ = events.unbounded_send(PageEvent::Ready);
                }
                Err(error) => {
                    let _ = events.unbounded_send(PageEvent::Failed(error.to_string()));
                }
            },
        );
    }

    fn on_page(&mut self, event: PageEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PageEvent::AgentLife(event) => self.on_page_life(event, cx),
            PageEvent::ChildFocused => self.agent_child_focus(cx),
            PageEvent::Ready => {
                self.building = false;
                #[cfg(windows)]
                if !self.clear_requests.is_empty() {
                    self.finish_clear();
                    self.rearm_unload(cx);
                }
                // Made at no size and hidden: the next paint gives it the panel's rectangle.
                self.applied.set((None, false));
                if let Some(started) = self.started {
                    eprintln!(
                        "browser: page made after {} ms",
                        started.elapsed().as_millis()
                    );
                }
                #[cfg(windows)]
                if let (Some(url), Some(page)) = (self.queued.take(), self.page.borrow().as_ref())
                    && let Err(error) = page.load_url(&url)
                {
                    self.error = Some(PageError::Engine(error.to_string()));
                    self.loading = false;
                }
            }
            PageEvent::Failed(error) => {
                self.building = false;
                self.loading = false;
                self.error = Some(PageError::Engine(error));
                #[cfg(windows)]
                self.finish_clear();
            }
            PageEvent::Started(key, url) => {
                self.invalidate_design_document(&key, window, cx);
                self.loading = true;
                self.error = None;
                self.error_details = false;
                self.favicon = None;
                self.favicon_generation = self.favicon_generation.wrapping_add(1);
                self.set_url(url);
            }
            PageEvent::Finished(key, url) => {
                if key != self.page_fence.key() {
                    return;
                }
                self.loading = false;
                self.set_url(url.clone());
                #[cfg(windows)]
                self.refresh_history_state();
                if let Some(started) = self.started.take() {
                    eprintln!(
                        "browser: first page loaded after {} ms",
                        started.elapsed().as_millis()
                    );
                }
                self.remember(url, self.title.clone());
                if self.design.open && self.current_page_key().is_some() {
                    self.sync_design_script();
                }
                #[cfg(windows)]
                self.request_favicon(self.favicon_generation);
            }
            PageEvent::NavigationFailed(key, url, reason) => {
                if key != self.page_fence.key() {
                    return;
                }
                self.loading = false;
                self.started = None;
                self.title.clear();
                self.set_url(url);
                self.error = Some(PageError::Navigation(reason));
                self.hide_page();
                #[cfg(windows)]
                self.refresh_history_state();
                cx.emit(BrowserEvent::TabChanged);
            }
            PageEvent::NavigationCanceled(key) => {
                if key != self.page_fence.key() {
                    return;
                }
                self.loading = false;
            }
            PageEvent::Title(title) => {
                if self.error.is_some() {
                    return;
                }
                let changed = self.title != title;
                self.title = title.clone();
                if let Some(url) = self.url.clone()
                    && self.recent.first().is_some_and(|r| r.url == url)
                {
                    self.remember(url, title);
                }
                if changed {
                    cx.emit(BrowserEvent::TabChanged);
                }
            }
            PageEvent::Favicon(generation, favicon) if generation == self.favicon_generation => {
                self.favicon = favicon;
                cx.emit(BrowserEvent::TabChanged);
            }
            PageEvent::Favicon(_, _) => {}
            #[cfg(windows)]
            PageEvent::FaviconChanged => {
                self.favicon_generation = self.favicon_generation.wrapping_add(1);
                self.request_favicon(self.favicon_generation);
            }
            PageEvent::Open(url) =>
            {
                #[cfg(windows)]
                if let Some(page) = self.page.borrow().as_ref() {
                    let _ = page.load_url(&url);
                }
            }
            PageEvent::Design { source, envelope } => {
                self.on_design_message(&source, envelope, window, cx);
            }
            PageEvent::DesignScreenshot(key, request, shot) => {
                self.on_design_screenshot(&key, request, shot, window, cx);
            }
            PageEvent::ToggleDesign => {
                if self.open && !self.covered {
                    self.toggle_design(window, cx);
                }
            }
            PageEvent::SourceChanged(key, address) => {
                if self.page_fence.ready_key().as_ref() == Some(&key) {
                    self.set_url(address);
                    self.close_design_surface(false, window, cx);
                    self.sync_pins();
                    #[cfg(windows)]
                    self.refresh_history_state();
                }
            }
            PageEvent::FocusAddress => {
                if self.open && !self.covered && self.page_has_focus() {
                    self.focus_address = true;
                }
            }
        }
        cx.notify();
    }

    fn set_url(&mut self, url: String) {
        if self.url.as_deref() != Some(url.as_str()) {
            self.address_text = Some(url.clone());
            self.url = Some(url);
        }
    }

    fn remember(&mut self, url: String, title: String) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        self.recent.retain(|r| r.url != url);
        self.recent.insert(0, Recent { url, title });
        self.recent.truncate(RECENT);
        save_recent(self.profile_root.as_deref(), &self.recent);
    }

    fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        if !matches!(step, Step::Stop) {
            self.revert_design_styles();
        }
        if matches!(step, Step::Stop) {
            self.loading = false;
        }
        #[cfg(windows)]
        if let Some(page) = self.page.borrow().as_ref() {
            let _ = match step {
                Step::Back => page.go_back(),
                Step::Forward => page.go_forward(),
                Step::Reload => page.reload(),
                Step::Stop => {
                    use wry::WebViewExtWindows as _;
                    let _ = unsafe { page.webview().Stop() };
                    Ok(())
                }
            };
        }
        let _ = step;
        cx.notify();
    }

    fn find_in_page(&self) {
        #[cfg(windows)]
        if let Some(page) = self.page.borrow().as_ref() {
            // WebView2 hosts its platform find UI for `window.find`, keeping
            // matching and navigation inside the page process.
            let _ = page.evaluate_script("window.find();");
        }
    }

    fn open_devtools(&self) {
        #[cfg(windows)]
        if let Some(page) = self.page.borrow().as_ref() {
            page.open_devtools();
        }
    }

    #[cfg(windows)]
    fn refresh_history_state(&mut self) {
        if let Some(page) = self.page.borrow().as_ref() {
            self.can_back = page.can_go_back().unwrap_or(false);
            self.can_forward = page.can_go_forward().unwrap_or(false);
        }
    }

    /// Fetch the raster favicon through WebView2 itself. This keeps the tab
    /// faithful to the page's current document and avoids a second network
    /// request with a separate cookie or proxy context.
    #[cfg(windows)]
    fn request_favicon(&self, generation: u64) {
        use webview2_com::{
            GetFaviconCompletedHandler,
            Microsoft::Web::WebView2::Win32::{
                COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, ICoreWebView2_15,
            },
        };
        use webview2_windows::core::Interface as _;
        use wry::WebViewExtWindows as _;

        let borrowed_page = self.page.borrow();
        let Some(page) = borrowed_page.as_ref() else {
            return;
        };
        let Ok(webview) = page.webview().cast::<ICoreWebView2_15>() else {
            return;
        };
        let events = self.events.clone();
        let callback = GetFaviconCompletedHandler::create(Box::new(move |result, stream| {
            let image = result
                .map_err(|error| error.to_string())
                .and_then(|_| stream.ok_or_else(|| "The page returned no favicon".to_owned()))
                .and_then(|stream| favicon_image(&stream));
            let _ = events.unbounded_send(PageEvent::Favicon(generation, image.ok()));
            Ok(())
        }));
        // WebView2 owns the request and retains the COM callback until it has
        // delivered the one result.
        let _ = unsafe { webview.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &callback) };
    }

    fn hover_tool(&mut self, label: &'static str, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            let changing_tool = self.tooltip_visible.is_some();
            self.tooltip_target = Some(label);
            self.tooltip_task = None;
            if changing_tool {
                self.tooltip_visible = Some(label);
                cx.notify();
                return;
            }
            self.tooltip_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(450))
                    .await;
                let _ = this.update(cx, move |this, cx| {
                    if this.tooltip_target == Some(label) {
                        this.tooltip_visible = Some(label);
                        cx.notify();
                    }
                });
            }));
        } else if self.tooltip_target == Some(label) {
            self.tooltip_target = None;
            self.tooltip_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.tooltip_target.is_none() && this.tooltip_visible.take().is_some() {
                        cx.notify();
                    }
                });
            }));
        }
    }

    fn clear_tooltip(&mut self, cx: &mut Context<Self>) {
        self.tooltip_target = None;
        self.tooltip_task = None;
        if self.tooltip_visible.take().is_some() {
            cx.notify();
        }
    }

    fn tool(
        &self,
        id: &'static str,
        name: &'static str,
        label: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        // A WebView2 child covers a floating tooltip. Use the shared button state
        // and render the delayed tip in the reserved chrome row.
        mac::style_button(Button::new(id), self.p.into(), mac::ButtonKind::Ghost)
            .w(px(28.))
            .p_0()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.hover_tool(label, *hovered, cx)))
            .accessibility_id(format!("browser-{id}"))
            .accessibility_label(label)
            .disabled(!enabled)
            .styles(|s| s.disabled(|s| s.opacity(0.45)))
            .child(crate::icon(name, 15., self.p.muted))
    }

    fn row(
        &self,
        id: SharedString,
        glyph: &'static str,
        title: String,
        detail: String,
        url: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        mac::list_row(id.clone(), p.into(), false)
            .accessibility_id(format!("browser-{id}"))
            .aria_label(format!("{title} {detail}"))
            .on_click(
                cx.listener(move |this, _, window, cx| this.navigate(url.clone(), window, cx)),
            )
            .child(crate::icon(glyph, 14., p.muted))
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .text_color(p.text)
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.faint)
                    .child(detail),
            )
            .into_any_element()
    }

    fn start_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let heading = |text: &'static str| {
            div()
                .px(px(8.))
                .pb(px(4.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.muted)
                .child(text)
        };
        let servers: Vec<AnyElement> = self
            .servers
            .clone()
            .into_iter()
            .enumerate()
            .map(|(index, url)| {
                let label = host(&url);
                self.row(
                    format!("server-{index}").into(),
                    "server",
                    label,
                    String::new(),
                    url,
                    cx,
                )
            })
            .collect();
        let recent: Vec<AnyElement> = self
            .recent
            .clone()
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let host = host(&r.url);
                let title = if r.title.trim().is_empty() {
                    host.clone()
                } else {
                    r.title.clone()
                };
                self.row(
                    format!("recent-{i}").into(),
                    "globe",
                    title,
                    host,
                    r.url,
                    cx,
                )
            })
            .collect();
        let empty = servers.is_empty() && recent.is_empty();
        div()
            .id("browser-start")
            .size_full()
            .overflow_y_scroll()
            .px(px(18.))
            .py(px(24.))
            .flex()
            .flex_col()
            .gap(px(18.))
            .text_size(px(12.5))
            .when(!servers.is_empty(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(heading(if zh { "本机服务" } else { "Local servers" }))
                        .children(servers),
                )
            })
            .when(!recent.is_empty(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(heading(if zh { "最近" } else { "Recent" }))
                        .children(recent),
                )
            })
            .when(empty, |this| {
                this.child(div().text_color(p.muted).child(if zh {
                    "输入网址，或运行服务后在这里打开。"
                } else {
                    "Enter an address, or run a service to open it here."
                }))
            })
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum Step {
    Back,
    Forward,
    Reload,
    Stop,
}

fn track_pointer_bounds(bounds: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(move |rect, _, _| bounds.set(rect), |_, _, _, _| {})
        .absolute()
        .size_full()
}

impl Browser {
    pub(crate) fn browser_escape(
        &mut self,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.open || self.covered {
            return false;
        }
        if held {
            return self.design_active() || self.agent.overlays_page();
        }
        (self.agent.layer_focused(window, cx) && self.agent_escape(window, cx))
            || self.design_escape(window, cx)
            || self.agent_escape(window, cx)
    }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.agent.restore_focus(window, cx);
        if std::mem::take(&mut self.relabel) {
            let text = placeholder(self.zh);
            self.address
                .update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
        if self.open && (self.focus_address || self.focus_blank_address && self.url.is_none()) {
            if self.focus_address {
                self.take_keyboard();
                self.address.update(cx, |field, cx| field.select_all(window, cx));
                self.focus_address = false;
            }
            let focus = self.address.read(cx).focus_handle(cx);
            focus.focus(window, cx);
            self.focus_blank_address = false;
        }
        let editing = self.address.read(cx).focus_handle(cx).is_focused(window);
        if !editing && let Some(text) = self.address_text.take() {
            self.address
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        #[cfg(windows)]
        if self.open
            && self.url.is_some()
            && self.page.borrow().is_none()
            && !self.building
            && self.error.is_none()
        {
            self.queued = self.url.clone();
            self.build(window);
        }
        let p = self.p;
        let zh = self.zh;
        let secure = self
            .url
            .as_deref()
            .is_some_and(|u| u.starts_with("https://"));
        let has_page = self.url.is_some();
        let tokens = p.into();
        let address_fill = p.bg.alpha(1.).blend(p.sidebar.alpha(0.55));
        let display_url = self.url.as_deref().filter(|url| {
            !editing && self.address.read(cx).value().as_ref() == *url
        });
        let hover_fill = (!editing && self.address_hover_transition != 0).then(|| {
            let hovered = self.address_hovered;
            mac::omnibox(tokens)
                .absolute()
                .inset_0()
                .border_0()
                .with_animation(
                    ("address-hover", self.address_hover_transition),
                    Animation::new(Duration::from_millis(120)),
                    move |field, progress| {
                        let amount = if hovered { progress } else { 1. - progress };
                        field.bg(p.fill_hover.opacity(amount))
                    },
                )
        });
        let address = mac::omnibox(tokens)
            .h(px(mac::FIELD_HEIGHT))
            .id("browser-omnibox")
            .relative()
            .flex_1()
            .bg(if editing { p.bg.alpha(1.) } else { address_fill })
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.address_hovered != *hovered {
                    this.address_hovered = *hovered;
                    this.address_hover_transition += 1;
                    cx.notify();
                }
            }))
            .when(editing && window.last_input_was_keyboard(), |field| {
                mac::focus_ring(field, tokens)
            })
            .gap(px(6.))
            .children(hover_fill)
            .child(crate::icon(if secure { "lock" } else { "globe" }, 14., p.muted))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .child(
                        div().when(display_url.is_some(), |input| input.opacity(0.)).child(
                            Input::new(&self.address)
                                .accessibility_id("browser-address")
                                .appearance(false)
                                .bordered(false)
                                .focus_bordered(false)
                                .px_0()
                                .aria_label(if zh { "地址" } else { "Address" }),
                        ),
                    )
                    .when_some(display_url, |el, url| {
                        let (host, suffix) = resting_address(url);
                        el.child(
                            div().absolute().inset_0().flex().items_center().overflow_hidden()
                                .child(div().flex_none().max_w_full().truncate().text_color(p.text).child(host))
                                .child(div().min_w_0().truncate().text_color(p.muted).child(suffix)),
                        )
                    }),
            );
        let compact = self.panel_width < 420. && has_page;
        let toolbar = div()
            .h(px(40.))
            .flex_none()
            .pl(px(8.))
            .pr(px(if self.standalone_toolbar { 62. } else { 8. }))
            .flex()
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(p.border)
            .when(has_page, |this| {
                this.child(
                    self.tool(
                        "back",
                        "arrow-left",
                        if zh { "后退" } else { "Back" },
                        self.can_back,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.go(Step::Back, cx))),
                )
                .child(
                    self.tool(
                        "forward",
                        "arrow-right",
                        if zh { "前进" } else { "Forward" },
                        self.can_forward,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.go(Step::Forward, cx))),
                )
                .child(
                    self.tool(
                        if self.loading { "stop" } else { "reload" },
                        if self.loading { "x" } else { "rotate-cw" },
                        if self.loading {
                            if zh { "停止载入" } else { "Stop loading" }
                        } else if zh {
                            "刷新"
                        } else {
                            "Reload"
                        },
                        true,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.error.is_some() && let Some(url) = this.url.clone() {
                            this.navigate(url, window, cx);
                        } else {
                            this.go(if this.loading { Step::Stop } else { Step::Reload }, cx);
                        }
                    })),
                )
            })
            .child(address);
        let page_tools = div().flex_none().flex().items_center().gap(px(4.))
            .child(self.annotation_button(cx))
            .children(self.agent_slot(window, cx))
            .when(has_page, |this| {
                this.child(
                    self.tool(
                        "find",
                        "search",
                        if zh { "在页面中查找" } else { "Find in page" },
                        true,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, _| this.find_in_page())),
                )
                .child(
                    self.tool(
                        "devtools",
                        "code-2",
                        if zh { "开发者工具" } else { "Developer tools" },
                        true,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, _| this.open_devtools())),
                )
                .child({
                    let url = self.url.clone();
                    self.tool(
                        "external",
                        "external-link",
                        if zh {
                            "在浏览器中打开"
                        } else {
                            "Open in browser"
                        },
                        true,
                        cx,
                    )
                    .on_click(move |_, _, cx| {
                        if let Some(url) = &url {
                            cx.open_url(url);
                        }
                    })
                })
            });
        let (toolbar, tools_row) = if compact {
            (toolbar, Some(div().flex().justify_end().px(px(8.)).pb(px(4.)).child(page_tools)))
        } else {
            (toolbar.child(page_tools), None)
        };
        let progress = div()
            .h(px(2.))
            .flex_none()
            .when(self.loading && has_page, |this| {
                this.bg(p.primary.opacity(0.7))
            });
        let context_label = &self.source.0;
        let source = (!context_label.is_empty()).then(|| {
            div()
                .id("browser-source")
                .accessibility_id("browser-source")
                .role(Role::Label)
                .aria_label(context_label.to_owned())
                .h(px(20.))
                .flex_none()
                .px(px(12.))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(p.border)
                .bg(p.bg)
                .text_size(px(11.))
                .text_color(p.muted)
                .truncate()
                .child(context_label.to_owned())
        });
        // The WebView2 page is a child HWND and would cover a normal GPUI tooltip. Reserving this
        // row keeps the delayed tip below the chrome and outside the page's canvas bounds.
        let tooltip = self.tooltip_visible.map(|text| {
            div()
                .id("browser-tooltip")
                .accessibility_id("browser-tooltip")
                .role(Role::Tooltip)
                .aria_label(text)
                .h(px(28.))
                .flex_none()
                .px(px(8.))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(p.border)
                .bg(p.bg)
                .child(mac::tooltip(tokens).child(text))
        });
        let agent_layer = self.render_agent_layer(cx);
        let design_toolbar = self.design_toolbar(cx);
        let card = self.design_surface(cx);
        let body: AnyElement = if let Some(error) = self.error.clone() {
            div()
                .size_full()
                .pt(px(90.))
                .px(px(24.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .text_size(px(12.5))
                .text_color(p.muted)
                .child(crate::icons::duotone(crate::icons::Duotone::Globe, 28., p.faint))
                .child(if zh {
                    "页面打不开"
                } else {
                    "The page could not open"
                })
                .child(match &error {
                    PageError::Navigation(reason) => reason.summary(zh),
                    PageError::Engine(_) => NavigationFailure::Other.summary(zh),
                })
                .child(mac::button("browser-retry", if zh { "重试" } else { "Retry" }, tokens, mac::ButtonKind::Ghost).bg(tokens.hover)
                    .accessibility_id("browser-retry")
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(url) = this.url.clone() {
                            this.navigate(url, window, cx);
                        }
                    })))
                .when_some(match error { PageError::Engine(detail) => Some(detail), _ => None }, |el, detail| {
                    el.child(mac::button("browser-error-details", if zh { "技术细节" } else { "Technical details" }, tokens, mac::ButtonKind::Ghost)
                        .aria_expanded(self.error_details)
                        .on_click(cx.listener(|this, _, _, cx| { this.error_details = !this.error_details; cx.notify(); })))
                    .when(self.error_details, |el| el.child(div().text_color(p.muted).child(detail.clone()))
                        .child(mac::button("browser-error-copy", if zh { "复制" } else { "Copy" }, tokens, mac::ButtonKind::Ghost).bg(tokens.hover)
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(detail.clone())))))
                })
                .into_any_element()
        } else if !has_page {
            self.start_view(cx)
        } else {
            #[cfg(windows)]
            let (page, applied, show) = (
                self.page.clone(),
                self.applied.clone(),
                self.open && !self.covered,
            );
            div()
                .size_full()
                .relative()
                .child(
                    canvas(
                        move |bounds, window, _| {
                            #[cfg(windows)]
                            {
                                let (last, shown) = applied.get();
                                let page = page.borrow();
                                let Some(page) = page.as_ref() else { return };
                                let bounds = bounds.to_device_pixels(window.scale_factor());
                                if last != Some(bounds) {
                                    let _ = page.set_bounds(rect(bounds));
                                }
                                if show && !shown {
                                    let _ = page.set_visible(true);
                                }
                                applied.set((Some(bounds), shown || show));
                            }
                            #[cfg(not(windows))]
                            let _ = (bounds, window);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .when(self.building, |this| {
                    this.child(
                        div()
                            .size_full()
                            .flex()
                            .justify_center()
                            .pt(px(90.))
                            .text_size(px(12.5))
                            .text_color(p.faint)
                            .child(if zh { "正在打开…" } else { "Opening…" }),
                    )
                })
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && this.browser_escape(event.is_held, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && this.address.read(cx).focus_handle(cx).is_focused(window)
                {
                    window.blur(cx);
                    if this.url.is_some() {
                        this.focus_current(window, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .child(toolbar)
            .children(tools_row)
            .child(progress)
            .when_some(source, |this, source| this.child(source))
            .when_some(tooltip, |this, tooltip| this.child(tooltip))
            .children(design_toolbar)
            .children(agent_layer)
            .child(self.design_layout(body, card, cx))
    }
}

/// What the address field means: a URL as typed, `host[:port]` (http for local hosts, https otherwise), or a search.
pub fn normalize(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.contains("://") || text.starts_with("about:") {
        return Some(text.to_owned());
    }
    let host = text.split(['/', '?', '#']).next().unwrap_or_default();
    let name = host.rsplit_once(':').map_or(host, |(name, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) {
            name
        } else {
            host
        }
    });
    let local = name == "localhost"
        || name.ends_with(".localhost")
        || name.parse::<std::net::IpAddr>().is_ok();
    if !text.contains(char::is_whitespace) && (local || name.contains('.')) {
        let scheme = if local { "http" } else { "https" };
        return Some(format!("{scheme}://{text}"));
    }
    let query: String = text
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    Some(format!("https://www.bing.com/search?q={query}"))
}

fn placeholder(zh: bool) -> &'static str {
    if zh { "输入网址或搜索" } else { "Enter an address or search" }
}

fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .to_owned()
}

fn resting_address(address: &str) -> (String, String) {
    use url::Position::{AfterPort, BeforeHost};
    match url::Url::parse(address) {
        Ok(url) if url.has_host() => (url[BeforeHost..AfterPort].to_owned(), url[AfterPort..].to_owned()),
        _ => (address.to_owned(), String::new()),
    }
}

pub(super) fn web_origin(address: &str) -> Option<url::Origin> {
    let parsed = url::Url::parse(address).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.origin())
}

pub(crate) fn native_root() -> Option<PathBuf> {
    std::env::var_os("THREADTERM_NATIVE_DATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("ThreadTermNative"))
        })
}

fn load_recent(root: Option<&std::path::Path>) -> Vec<Recent> {
    root.and_then(|root| std::fs::read(root.join("browser-recent.json")).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_recent(root: Option<&std::path::Path>, recent: &[Recent]) {
    if let (Some(root), Ok(bytes)) = (root, serde_json::to_vec_pretty(recent)) {
        let _ = std::fs::create_dir_all(&root);
        let _ = std::fs::write(root.join("browser-recent.json"), bytes);
    }
}

#[cfg(windows)]
fn hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::RawWindowHandle;
    match raw_window_handle::HasWindowHandle::window_handle(window)
        .ok()?
        .as_raw()
    {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(windows)]
fn rect(bounds: Bounds<DevicePixels>) -> wry::Rect {
    use wry::dpi::{PhysicalPosition, PhysicalSize};
    // GPUI's factor already includes Windows DPI and the user zoom. Logical WRY
    // coordinates would pick up just Windows DPI when positioning the child HWND.
    wry::Rect {
        position: PhysicalPosition::new(bounds.origin.x.0, bounds.origin.y.0).into(),
        size: PhysicalSize::new(
            bounds.size.width.0.max(0) as u32,
            bounds.size.height.0.max(0) as u32,
        )
        .into(),
    }
}

/// WebView2 hands `GetFavicon` an arbitrary COM stream. Read it through the
/// standard `IStream` contract rather than assuming the implementation uses a
/// global-memory stream, then decode only formats GPUI can paint in a tab.
#[cfg(windows)]
fn favicon_image(
    stream: &webview2_windows::Win32::System::Com::IStream,
) -> Result<Arc<Image>, String> {
    use webview2_windows::Win32::System::Com::{STATFLAG_NONAME, STATSTG};

    let mut stat = STATSTG::default();
    unsafe { stream.Stat(&mut stat, STATFLAG_NONAME) }.map_err(|error| error.to_string())?;
    let length = usize::try_from(stat.cbSize).map_err(|_| "The favicon is too large".to_owned())?;
    // A tab mark is tiny. Bound malformed pages before allocating their stream.
    if length == 0 || length > 2 * 1024 * 1024 {
        return Err("The favicon has an invalid size".into());
    }
    let mut bytes = vec![0_u8; length];
    let mut read = 0_u32;
    unsafe {
        stream
            .Read(
                bytes.as_mut_ptr().cast(),
                u32::try_from(bytes.len()).map_err(|_| "The favicon is too large".to_owned())?,
                Some(&mut read),
            )
            .ok()
            .map_err(|error| error.to_string())?;
    }
    bytes.truncate(read as usize);
    if bytes.is_empty() {
        return Err("The favicon is empty".into());
    }
    // `GetFavicon(PNG)` asks the runtime for PNG, yet it can return a payload
    // from a legacy page cache. Refuse an unknown payload and use the globe.
    let image = Image::from_bytes(ImageFormat::Png, bytes);
    Ok(Arc::new(image))
}

#[cfg(windows)]
fn theme(dark: bool) -> wry::Theme {
    if dark {
        wry::Theme::Dark
    } else {
        wry::Theme::Light
    }
}

/// The main window, as wry takes its parent.
#[cfg(windows)]
struct Parent(isize);

#[cfg(windows)]
impl raw_window_handle::HasWindowHandle for Parent {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let hwnd = std::num::NonZeroIsize::new(self.0)
            .ok_or(raw_window_handle::HandleError::Unavailable)?;
        let raw = raw_window_handle::RawWindowHandle::Win32(
            raw_window_handle::Win32WindowHandle::new(hwnd),
        );
        // SAFETY: the main window outlives the page made in it (the shell owns both and closes the page first).
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(raw) })
    }
}

#[cfg(windows)]
fn make_page(
    parent: isize,
    profile: Option<PathBuf>,
    dark: bool,
    fence: Rc<PageFence>,
    events: UnboundedSender<PageEvent>,
) -> wry::Result<wry::WebView> {
    use wry::WebViewBuilderExtWindows as _;
    let mut context = wry::WebContext::new(profile);
    let (title, open, ipc) = (events.clone(), events.clone(), events.clone());
    let page = wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_initialization_script(ADDRESS_SHORTCUT_SCRIPT)
        .with_url("about:blank")
        .with_bounds(rect(Bounds::default()))
        .with_visible(false)
        // Pages that follow `prefers-color-scheme` match the app's theme.
        .with_theme(theme(dark))
        .with_devtools(true)
        .with_hotkeys_zoom(true)
        .with_document_title_changed_handler(move |text| {
            let _ = title.unbounded_send(PageEvent::Title(text));
        })
        .with_new_window_req_handler(move |url, _| {
            let _ = open.unbounded_send(PageEvent::Open(url));
            wry::NewWindowResponse::Deny
        })
        .with_ipc_handler(move |request| {
            if request.body().len() > 65_536 {
                return;
            }
            if let Ok(envelope) = serde_json::from_str::<Envelope>(request.body()) {
                let _ = ipc.unbounded_send(PageEvent::Design {
                    source: request.uri().to_string(),
                    envelope,
                });
            } else if request.body() == r#"{"kind":"threadterm-focus-address"}"# {
                let _ = ipc.unbounded_send(PageEvent::FocusAddress);
            }
        })
        .build_as_child(&Parent(parent))?;
    // Same-document navigation (including history.pushState) changes the address
    // without a page load. Ask WebView2 for the authoritative current URI.
    use wry::WebViewExtWindows as _;
    use webview2_windows::core::Interface as _;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_15;
    let core = page.webview();
    unsafe { core.Settings()?.SetIsBuiltInErrorPageEnabled(false)?; }
    if let Ok(core) = page.webview().cast::<ICoreWebView2_15>() {
        let favicons = events.clone();
        let changed = webview2_com::FaviconChangedEventHandler::create(Box::new(move |_, _| {
            let _ = favicons.unbounded_send(PageEvent::FaviconChanged);
            Ok(())
        }));
        let mut token = 0;
        let _ = unsafe { core.add_FaviconChanged(&changed, &mut token) };
    }
    design_bridge::connect(&page, fence, events).map_err(|error| {
        wry::Error::WebView2Error(error.into())
    })?;
    Ok(page)
}

#[cfg(windows)]
thread_local! {
    static JOBS: RefCell<Vec<Box<dyn FnOnce()>>> = RefCell::new(Vec::new());
}

/// Runs `job` from a thread timer of the main loop: GPUI is between updates there, so a nested message loop inside
/// `job` (WebView2 runs one while it starts) cannot meet GPUI mid-update.
#[cfg(windows)]
fn outside_app(job: impl FnOnce() + 'static) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetTimer;
    JOBS.with(|jobs| jobs.borrow_mut().push(Box::new(job)));
    unsafe { SetTimer(std::ptr::null_mut(), 0, 0, Some(run_jobs)) };
}

#[cfg(windows)]
unsafe extern "system" fn run_jobs(
    _: windows_sys::Win32::Foundation::HWND,
    _: u32,
    id: usize,
    _: u32,
) {
    use windows_sys::Win32::UI::WindowsAndMessaging::KillTimer;
    unsafe { KillTimer(std::ptr::null_mut(), id) };
    let jobs = JOBS.with(|jobs| std::mem::take(&mut *jobs.borrow_mut()));
    for job in jobs {
        job();
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn resting_address_prioritizes_host_and_port_without_changing_edit_value() {
        let address = "http://127.0.0.1:8123/long/path?example#part";
        assert_eq!(super::resting_address(address), ("127.0.0.1:8123".into(), "/long/path?example#part".into()));
        assert_eq!(super::resting_address("https://example.com/"), ("example.com".into(), "/".into()));
        assert_eq!(super::resting_address("about:blank"), ("about:blank".into(), String::new()));
    }
    use super::{host, normalize};

    #[cfg(windows)]
    #[test]
    fn browser_child_bounds_use_gpui_device_pixels() {
        use super::{Bounds, point, px, rect, size};

        let bounds = Bounds::new(point(px(100.), px(64.)), size(px(320.), px(240.)));
        for zoom in [0.85, 1.0, 1.25, 1.5] {
            let display_scale = 1.25;
            let scale = display_scale * zoom;
            let page = rect(bounds.to_device_pixels(scale as f32));
            let position = page.position.to_physical::<i32>(display_scale);
            let size = page.size.to_physical::<u32>(display_scale);
            assert_eq!(position.x, (100. * scale).round() as i32);
            assert_eq!(position.y, (64. * scale).round() as i32);
            assert_eq!(size.width, (320. * scale).round() as u32);
            assert_eq!(size.height, (240. * scale).round() as u32);
        }
    }

    #[test]
    fn service_page_identity_uses_session_local_web_origins() {
        use super::web_origin;
        assert_eq!(web_origin("http://LOCALHOST:80/form?a=1"), web_origin("http://localhost/"));
        assert_ne!(web_origin("http://localhost:5173"), web_origin("http://localhost:5174"));
        assert_eq!(web_origin("about:blank"), None);
    }

    #[test]
    fn addresses() {
        assert_eq!(
            normalize("localhost:5173").as_deref(),
            Some("http://localhost:5173")
        );
        assert_eq!(
            normalize("127.0.0.1:8080/a").as_deref(),
            Some("http://127.0.0.1:8080/a")
        );
        assert_eq!(
            normalize("example.com").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            normalize("https://x.dev/p?q=1").as_deref(),
            Some("https://x.dev/p?q=1")
        );
        assert_eq!(
            normalize("rust gpui").as_deref(),
            Some("https://www.bing.com/search?q=rust+gpui")
        );
        assert_eq!(normalize("  "), None);
        assert_eq!(host("http://localhost:5173/a?b"), "localhost:5173");
    }
}

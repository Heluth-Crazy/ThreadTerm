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
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::icon;
use crate::palette::Palette;

/// How long a closed panel keeps its page (and the 150–250 MB of WebView2 processes behind it).
#[derive(Clone,serde::Serialize,serde::Deserialize)]
#[serde(default,rename_all="camelCase")]
pub(crate) struct Preferences {pub unload_after_minutes:u32,pub link_target:String,pub dev_server_offers:bool}
impl Default for Preferences {fn default()->Self{Self{unload_after_minutes:10,link_target:"builtin".into(),dev_server_offers:true}}}
impl Preferences {
    pub fn load(root: Option<&std::path::Path>)->Self{root.and_then(|p|std::fs::read(p.join("browser-preferences.json")).ok()).and_then(|v|serde_json::from_slice(&v).ok()).unwrap_or_default()}
    pub fn save(&self, root: Option<&std::path::Path>)->anyhow::Result<()>{
        use std::io::Write;
        let root=root.ok_or_else(||anyhow::anyhow!("Browser profile unavailable"))?;
        std::fs::create_dir_all(&root)?;
        let mut file=tempfile::NamedTempFile::new_in(&root)?;
        file.write_all(&serde_json::to_vec(self)?)?;file.persist(root.join("browser-preferences.json"))?;Ok(())
    }
}
const RECENT: usize = 8;
/// Ports dev servers usually listen on; the start view offers the ones that answer on 127.0.0.1.
const DEV_PORTS: &[u16] = &[3000, 3001, 4173, 4200, 4321, 5000, 5173, 5174, 8000, 8080, 8081, 8888, 9000];

enum PageEvent {
    Ready,
    Failed(String),
    Started(String),
    Finished(String),
    Title(String),
    /// `window.open` or a `target=_blank` link: shown in the same page.
    Open(String),
}

/// The ✕ in the toolbar.
pub enum BrowserEvent {
    Close,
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
    clear_requests: Vec<futures::channel::oneshot::Sender<Result<(),String>>>,
    zh: bool,
    address: Entity<InputState>,
    /// Text for the address field, applied while drawing (setting it needs the window); the placeholder after a
    /// language change, likewise.
    address_text: Option<String>,
    relabel: bool,
    #[cfg(windows)]
    page: Rc<RefCell<Option<wry::WebView>>>,
    building: bool,
    /// The page to load once the view is made.
    queued: Option<String>,
    url: Option<String>,
    title: String,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    error: Option<String>,
    recent: Vec<Recent>,
    servers: Vec<u16>,
    /// The panel shows the browser; something of the shell's covers it.
    open: bool,
    covered: bool,
    /// Focus the empty omnibox when the panel opens, matching the desktop blank-browser entry state.
    focus_blank_address: bool,
    /// The browser's tips occupy a GPUI row between its chrome and the child WebView2 HWND.
    tooltip_target: Option<&'static str>,
    tooltip_visible: Option<&'static str>,
    tooltip_task: Option<Task<()>>,
    /// What the page was last given: its rectangle (window coordinates) and whether it shows.
    applied: Rc<Cell<(Option<Bounds<Pixels>>, bool)>>,
    events: UnboundedSender<PageEvent>,
    /// When making the page started (for the timing lines on stderr).
    started: Option<Instant>,
    release: Option<Task<()>>,
    scan: Option<Task<()>>,
    _events: Task<()>,
    _subscription: Subscription,
}

impl EventEmitter<BrowserEvent> for Browser {}

impl Browser {
    pub fn new(p: Palette, zh: bool, profile_root: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder(zh)));
        let subscription = cx.subscribe_in(&address, window, |this, address, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some(url) = normalize(address.read(cx).value().trim())
            {
                this.navigate(url, window, cx);
            }
        });
        let (events, mut rx) = unbounded();
        let pump = cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                let _ = this.update(cx, |this, cx| this.on_page(event, cx));
            }
        });
        Self {
            p,
            zh,
            address,
            address_text: None,
            relabel: false,
            #[cfg(windows)]
            page: Rc::new(RefCell::new(None)),
            building: false,
            queued: None,
            url: None,
            title: String::new(),
            loading: false,
            can_back: false,
            can_forward: false,
            error: None,
            recent: load_recent(profile_root.as_deref()),
            profile_root,
            #[cfg(windows)]
            clear_requests: Vec::new(),
            servers: Vec::new(),
            open: false,
            covered: false,
            focus_blank_address: false,
            tooltip_target: None,
            tooltip_visible: None,
            tooltip_task: None,
            applied: Rc::new(Cell::new((None, false))),
            events,
            started: None,
            release: None,
            scan: None,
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

    /// Called by the shell on every draw: whether the panel shows the browser and whether one of its overlays is open.
    pub fn show(&mut self, open: bool, covered: bool, cx: &mut Context<Self>) {
        if (open, covered) == (self.open, self.covered) {
            return;
        }
        let was_open = self.open;
        (self.open, self.covered) = (open, covered);
        if !open { self.clear_tooltip(cx); }
        if !open || covered {
            self.hide_page();
        }
        if was_open && !open { self.rearm_unload(cx); }
        if open && !was_open {
            self.release = None;
            if self.url.is_none() {
                self.focus_blank_address = true;
                self.scan_servers(cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn rearm_unload(&mut self, cx: &mut Context<Self>) {
        self.release = None;
        let minutes = Preferences::load(self.profile_root.as_deref()).unload_after_minutes;
        if self.open || minutes == 0 { return; }
        self.release = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(u64::from(minutes)*60)).await;
            let _ = this.update(cx, |s,cx| s.release_page(cx));
        }));
    }

    #[cfg(windows)]
    pub(crate) fn clear_profile(&mut self, window: &Window) -> futures::channel::oneshot::Receiver<Result<(),String>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        if let Some(page) = self.page.borrow().as_ref() {
            let _ = tx.send(page.clear_all_browsing_data().map_err(|e|e.to_string()));
            return rx;
        }
        if !self.profile_root.as_ref().is_some_and(|r| r.join("browser").exists()) {
            let _ = tx.send(Ok(()));
            return rx;
        }
        self.clear_requests.push(tx);
        self.build(window);
        if !self.building { self.finish_clear(); }
        rx
    }
    #[cfg(windows)]
    fn finish_clear(&mut self) {
        if self.clear_requests.is_empty() { return; }
        let result = self.page.borrow().as_ref().ok_or_else(|| self.error.clone().unwrap_or_else(||"Browser unavailable".into()))
            .and_then(|p| p.clear_all_browsing_data().map_err(|e|e.to_string()));
        for tx in self.clear_requests.drain(..) { let _ = tx.send(result.clone()); }
    }

    pub fn navigate(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.url = Some(url.clone());
        self.address_text = Some(url.clone());
        self.loading = true;
        window.blur(cx);
        #[cfg(windows)]
        {
            if let Some(page) = self.page.borrow().as_ref() {
                if let Err(error) = page.load_url(&url) {
                    self.error = Some(error.to_string());
                }
                let _ = page.focus();
                cx.notify();
                return;
            }
            self.queued = Some(url);
            self.build(window);
        }
        cx.notify();
    }

    /// A click on GPUI while the page has the keyboard: GPUI gets it back (Windows does not move focus to the
    /// parent window on a click).
    pub fn take_keyboard(&self) {
        #[cfg(windows)]
        if let Some(page) = self.page.borrow().as_ref() {
            let _ = page.focus_parent();
        }
    }

    // ux-stub: W2 restores the session browser or focuses its empty address bar.
    pub(crate) fn focus_current(&self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if self.url.is_some() && let Some(page) = self.page.borrow().as_ref() {
            let _ = page.focus();
            return;
        }
        self.address.read(cx).focus_handle(cx).focus(window, cx);
    }

    // ux-stub: W2's browser exposes this same native focus check.
    pub(crate) fn page_has_focus(&self) -> bool {
        #[cfg(windows)]
        {
            use wry::WebViewExtWindows as _;
            use windows_sys::Win32::UI::{Input::KeyboardAndMouse::GetFocus, WindowsAndMessaging::IsChild};
            let page = self.page.borrow();
            let Some(page) = page.as_ref() else { return false };
            let child = page.hwnd().0;
            let focused = unsafe { GetFocus() };
            focused == child || unsafe { IsChild(child, focused) != 0 }
        }
        #[cfg(not(windows))]
        { false }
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
            self.error = Some("no window handle".into());
            return;
        };
        self.building = true;
        self.started = Some(Instant::now());
        let url = self.queued.take().unwrap_or_else(|| "about:blank".into());
        let (slot, events) = (self.page.clone(), self.events.clone());
        let profile = self.profile_root.as_ref().map(|root| root.join("browser"));
        let dark = self.p.dark;
        outside_app(move || match make_page(parent, &url, profile, dark, events.clone()) {
            Ok(page) => {
                *slot.borrow_mut() = Some(page);
                let _ = events.unbounded_send(PageEvent::Ready);
            }
            Err(error) => {
                let _ = events.unbounded_send(PageEvent::Failed(error.to_string()));
            }
        });
    }

    fn on_page(&mut self, event: PageEvent, cx: &mut Context<Self>) {
        match event {
            PageEvent::Ready => {
                self.building = false;
                #[cfg(windows)]
                if !self.clear_requests.is_empty() { self.finish_clear(); self.rearm_unload(cx); }
                // Made at no size and hidden: the next paint gives it the panel's rectangle.
                self.applied.set((None, false));
                if let Some(started) = self.started {
                    eprintln!("browser: page made after {} ms", started.elapsed().as_millis());
                }
                #[cfg(windows)]
                if let (Some(url), Some(page)) = (self.queued.take(), self.page.borrow().as_ref()) {
                    let _ = page.load_url(&url);
                }
            }
            PageEvent::Failed(error) => {
                self.building = false;
                self.loading = false;
                self.error = Some(error);
                #[cfg(windows)]
                self.finish_clear();
            }
            PageEvent::Started(url) => {
                self.loading = true;
                self.set_url(url);
            }
            PageEvent::Finished(url) => {
                self.loading = false;
                self.set_url(url.clone());
                #[cfg(windows)]
                if let Some(page) = self.page.borrow().as_ref() {
                    self.can_back = page.can_go_back().unwrap_or(false);
                    self.can_forward = page.can_go_forward().unwrap_or(false);
                }
                if let Some(started) = self.started.take() {
                    eprintln!("browser: first page loaded after {} ms", started.elapsed().as_millis());
                }
                self.remember(url, self.title.clone());
            }
            PageEvent::Title(title) => {
                self.title = title.clone();
                if let Some(url) = self.url.clone()
                    && self.recent.first().is_some_and(|r| r.url == url)
                {
                    self.remember(url, title);
                }
            }
            PageEvent::Open(url) => {
                #[cfg(windows)]
                if let Some(page) = self.page.borrow().as_ref() {
                    let _ = page.load_url(&url);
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

    fn scan_servers(&mut self, cx: &mut Context<Self>) {
        let probe = cx.background_executor().spawn(async {
            std::thread::scope(|scope| {
                let probes: Vec<_> = DEV_PORTS
                    .iter()
                    .map(|&port| {
                        scope.spawn(move || {
                            let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
                            std::net::TcpStream::connect_timeout(&address, Duration::from_millis(150)).is_ok().then_some(port)
                        })
                    })
                    .collect();
                probes.into_iter().filter_map(|probe| probe.join().ok().flatten()).collect::<Vec<u16>>()
            })
        });
        self.scan = Some(cx.spawn(async move |this, cx| {
            let servers = probe.await;
            let _ = this.update(cx, |this, cx| {
                this.servers = servers;
                cx.notify();
            });
        }));
    }

    fn go(&mut self, step: Step, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if let Some(page) = self.page.borrow().as_ref() {
            let _ = match step {
                Step::Back => page.go_back(),
                Step::Forward => page.go_forward(),
                Step::Reload => page.reload(),
                Step::DevTools => {
                    page.open_devtools();
                    Ok(())
                }
            };
        }
        let _ = step;
        cx.notify();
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
                cx.background_executor().timer(Duration::from_millis(450)).await;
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
                cx.background_executor().timer(Duration::from_millis(100)).await;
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
        if self.tooltip_visible.take().is_some() { cx.notify(); }
    }

    fn tool(&self, id: &'static str, name: &'static str, label: &'static str, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.p;
        div()
            .id(id)
            .accessibility_id(format!("browser-{id}"))
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .size(px(28.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(enabled, |this| this.cursor_pointer().hover(move |s| s.bg(p.fill_hover)))
            .on_hover(cx.listener(move |this, visible: &bool, _, cx| this.hover_tool(label, *visible, cx)))
            .child(icon(name, 15., if enabled { p.muted } else { p.faint.opacity(0.6) }))
    }

    fn panel_close_tool(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.p;
        let label = if self.zh { "关闭侧栏" } else { "Close side bar" };
        div()
            .id("close")
            .accessibility_id("browser-close")
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .w(px(26.))
            .h(px(24.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(p.fill_hover))
            .on_hover(cx.listener(move |this, visible: &bool, _, cx| this.hover_tool(label, *visible, cx)))
            .child(icon("x", 15., p.muted))
    }

    fn row(&self, id: SharedString, glyph: &'static str, title: String, detail: String, url: String, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        div()
            .id(id.clone())
            .accessibility_id(format!("browser-{id}"))
            .role(Role::Button)
            .flex_none()
            .h(px(30.))
            .px(px(8.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .hover(move |s| s.bg(p.fill_hover))
            .on_click(cx.listener(move |this, _, window, cx| this.navigate(url.clone(), window, cx)))
            .child(icon(glyph, 14., p.muted))
            .child(div().flex_shrink(1.).min_w_0().truncate().text_color(p.text).child(title))
            .child(div().flex_1().min_w_0().truncate().text_color(p.faint).child(detail))
            .into_any_element()
    }

    fn start_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let heading = |text: &'static str| div().px(px(8.)).pb(px(4.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(p.faint).child(text);
        let servers: Vec<AnyElement> = self
            .servers
            .clone()
            .into_iter()
            .map(|port| {
                let url = format!("http://localhost:{port}");
                self.row(format!("server-{port}").into(), "server", format!("localhost:{port}"), String::new(), url, cx)
            })
            .collect();
        let recent: Vec<AnyElement> = self
            .recent
            .clone()
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let host = host(&r.url);
                let title = if r.title.trim().is_empty() { host.clone() } else { r.title.clone() };
                self.row(format!("recent-{i}").into(), "globe", title, host, r.url, cx)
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
                this.child(div().flex().flex_col().child(heading(if zh { "本机服务" } else { "Local servers" })).children(servers))
            })
            .when(!recent.is_empty(), |this| this.child(div().flex().flex_col().child(heading(if zh { "最近" } else { "Recent" })).children(recent)))
            .when(empty, |this| {
                this.child(
                    div()
                        .text_color(p.muted)
                        .child(if zh { "输入网址，或运行服务后在这里打开。" } else { "Enter an address, or run a service to open it here." }),
                )
            })
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum Step {
    Back,
    Forward,
    Reload,
    DevTools,
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.relabel) {
            let text = placeholder(self.zh);
            self.address.update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
        if self.focus_blank_address && self.open && self.url.is_none() {
            let focus = self.address.read(cx).focus_handle(cx);
            focus.focus(window, cx);
            self.focus_blank_address = false;
        }
        let editing = self.address.read(cx).focus_handle(cx).is_focused(window);
        if !editing && let Some(text) = self.address_text.take() {
            self.address.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        #[cfg(windows)]
        if self.open && self.url.is_some() && self.page.borrow().is_none() && !self.building && self.error.is_none() {
            self.queued = self.url.clone();
            self.build(window);
        }
        let p = self.p;
        let zh = self.zh;
        let secure = self.url.as_deref().is_some_and(|u| u.starts_with("https://"));
        let has_page = self.url.is_some();
        let header = div()
            .h(px(43.))
            .flex_none()
            .pt(px(10.))
            .pl(px(14.))
            .pr(px(6.))
            .flex()
            .items_center()
            .border_b_1()
            .border_color(p.border)
            .bg(p.raised)
            .child(div().flex_1().min_w_0().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(if zh { "浏览器" } else { "Browser" }))
            .child(
                self.panel_close_tool(cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(BrowserEvent::Close))),
            );
        let toolbar = div()
            .h(px(38.))
            .flex_none()
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(2.))
            .border_b_1()
            .border_color(p.border)
            .when(has_page, |this| {
                this.child(
                    self.tool("back", "arrow-left", if zh { "后退" } else { "Back" }, self.can_back, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.go(Step::Back, cx))),
                )
                .child(
                    self.tool("forward", "arrow-right", if zh { "前进" } else { "Forward" }, self.can_forward, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.go(Step::Forward, cx))),
                )
                .child(
                    self.tool("reload", "rotate-cw", if zh { "刷新" } else { "Reload" }, true, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.go(Step::Reload, cx))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(26.))
                    .mx(px(4.))
                    .pl(px(4.))
                    .pr(px(4.))
                    .rounded(px(7.))
                    .bg(p.soft)
                    .when(editing, |field| field.border_2().border_color(p.primary).bg(p.bg))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(if secure { "lock" } else { "globe" }, 12., p.faint))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).child(Input::new(&self.address).appearance(false).bordered(false).focus_bordered(false).px_0().aria_label(if zh {"地址"} else {"Address"}))),
            )
            .when(has_page, |this| {
                this.child(
                    self.tool("devtools", "code-xml", if zh { "开发者工具" } else { "Developer tools" }, true, cx)
                        .on_click(cx.listener(|this, _, _, cx| this.go(Step::DevTools, cx))),
                )
                .child({
                    let url = self.url.clone();
                    self.tool("external", "external-link", if zh { "在浏览器中打开" } else { "Open in browser" }, true, cx)
                        .on_click(move |_, _, cx| {
                            if let Some(url) = &url {
                                cx.open_url(url);
                            }
                        })
                })
            });
        let progress = div().h(px(2.)).flex_none().when(self.loading && has_page, |this| this.bg(p.primary.opacity(0.7)));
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
                .child(crate::tooltip(text, window, cx))
        });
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
                .child(icon("globe", 28., p.faint))
                .child(if zh { "页面打不开" } else { "The page could not open" })
                .child(div().text_color(p.faint).child(error))
                .into_any_element()
        } else if !has_page {
            self.start_view(cx)
        } else {
            #[cfg(windows)]
            let (page, applied, show) = (self.page.clone(), self.applied.clone(), self.open && !self.covered);
            div()
                .size_full()
                .relative()
                .child(
                    canvas(
                        move |bounds, _, _| {
                            #[cfg(windows)]
                            {
                                let (last, shown) = applied.get();
                                let page = page.borrow();
                                let Some(page) = page.as_ref() else { return };
                                if last != Some(bounds) {
                                    let _ = page.set_bounds(rect(bounds));
                                }
                                if show && !shown {
                                    let _ = page.set_visible(true);
                                }
                                applied.set((Some(bounds), shown || show));
                            }
                            #[cfg(not(windows))]
                            let _ = bounds;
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
            .child(header)
            .child(toolbar)
            .child(progress)
            .when_some(tooltip, |this, tooltip| this.child(tooltip))
            .child(div().flex_1().min_h_0().child(body))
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
    let name = host.rsplit_once(':').map_or(host, |(name, port)| if port.chars().all(|c| c.is_ascii_digit()) { name } else { host });
    let local = name == "localhost" || name.ends_with(".localhost") || name.parse::<std::net::IpAddr>().is_ok();
    if !text.contains(char::is_whitespace) && (local || name.contains('.')) {
        let scheme = if local { "http" } else { "https" };
        return Some(format!("{scheme}://{text}"));
    }
    let query: String = text
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    Some(format!("https://www.bing.com/search?q={query}"))
}

fn placeholder(zh: bool) -> &'static str {
    // The desktop omnibox is intentionally unlabeled in its empty state. Its accessible name is “地址”.
    let _ = zh;
    ""
}

fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).to_owned()
}

pub(crate) fn native_root() -> Option<PathBuf> {
    std::env::var_os("THREADTERM_NATIVE_DATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("ThreadTermNative")))
}

fn load_recent(root: Option<&std::path::Path>) -> Vec<Recent> {
    root
        .and_then(|root| std::fs::read(root.join("browser-recent.json")).ok())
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
    match raw_window_handle::HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(windows)]
fn rect(bounds: Bounds<Pixels>) -> wry::Rect {
    use wry::dpi::{LogicalPosition, LogicalSize};
    wry::Rect {
        position: LogicalPosition::new(f64::from(f32::from(bounds.origin.x)), f64::from(f32::from(bounds.origin.y))).into(),
        size: LogicalSize::new(f64::from(f32::from(bounds.size.width)), f64::from(f32::from(bounds.size.height))).into(),
    }
}

#[cfg(windows)]
fn theme(dark: bool) -> wry::Theme {
    if dark { wry::Theme::Dark } else { wry::Theme::Light }
}

/// The main window, as wry takes its parent.
#[cfg(windows)]
struct Parent(isize);

#[cfg(windows)]
impl raw_window_handle::HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let hwnd = std::num::NonZeroIsize::new(self.0).ok_or(raw_window_handle::HandleError::Unavailable)?;
        let raw = raw_window_handle::RawWindowHandle::Win32(raw_window_handle::Win32WindowHandle::new(hwnd));
        // SAFETY: the main window outlives the page made in it (the shell owns both and closes the page first).
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(raw) })
    }
}

#[cfg(windows)]
fn make_page(
    parent: isize,
    url: &str,
    profile: Option<PathBuf>,
    dark: bool,
    events: UnboundedSender<PageEvent>,
) -> wry::Result<wry::WebView> {
    use wry::WebViewBuilderExtWindows as _;
    let mut context = wry::WebContext::new(profile);
    let (title, load, open) = (events.clone(), events.clone(), events);
    wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url)
        .with_bounds(rect(Bounds::default()))
        .with_visible(false)
        // Pages that follow `prefers-color-scheme` match the app's theme.
        .with_theme(theme(dark))
        .with_devtools(true)
        .with_hotkeys_zoom(true)
        .with_document_title_changed_handler(move |text| {
            let _ = title.unbounded_send(PageEvent::Title(text));
        })
        .with_on_page_load_handler(move |event, url| {
            let _ = load.unbounded_send(match event {
                wry::PageLoadEvent::Started => PageEvent::Started(url),
                wry::PageLoadEvent::Finished => PageEvent::Finished(url),
            });
        })
        .with_new_window_req_handler(move |url, _| {
            let _ = open.unbounded_send(PageEvent::Open(url));
            wry::NewWindowResponse::Deny
        })
        .build_as_child(&Parent(parent))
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
unsafe extern "system" fn run_jobs(_: windows_sys::Win32::Foundation::HWND, _: u32, id: usize, _: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::KillTimer;
    unsafe { KillTimer(std::ptr::null_mut(), id) };
    let jobs = JOBS.with(|jobs| std::mem::take(&mut *jobs.borrow_mut()));
    for job in jobs {
        job();
    }
}

#[cfg(test)]
mod tests {
    use super::{host, normalize};

    #[test]
    fn addresses() {
        assert_eq!(normalize("localhost:5173").as_deref(), Some("http://localhost:5173"));
        assert_eq!(normalize("127.0.0.1:8080/a").as_deref(), Some("http://127.0.0.1:8080/a"));
        assert_eq!(normalize("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(normalize("https://x.dev/p?q=1").as_deref(), Some("https://x.dev/p?q=1"));
        assert_eq!(normalize("rust gpui").as_deref(), Some("https://www.bing.com/search?q=rust+gpui"));
        assert_eq!(normalize("  "), None);
        assert_eq!(host("http://localhost:5173/a?b"), "localhost:5173");
    }
}

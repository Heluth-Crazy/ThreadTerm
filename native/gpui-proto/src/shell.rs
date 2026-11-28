//! The main window: sidebar (project tree), session header, tabs, and the open session.
//!
//! The window copies what it draws from the store whenever the store changes (the project tree is small), so drawing
//! never holds the store borrowed while it creates click handlers.

use std::collections::{HashMap, HashSet};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use threadterm_client::protocol::{ChatItem, Session, Worktree};

use crate::browser::{Browser, BrowserEvent};
use crate::chat::ChatView;
use menus::{Dialog, MenuTarget};

#[path = "session_picker.rs"] mod session_picker; // parity-p4
#[path = "workbench_landing.rs"] mod workbench_landing; // parity-p4
mod command;
mod details;
mod menus;
mod settle;

pub use command::OpenCommand;
use threadterm_workbench::{Language as WbLanguage, Scope as WbScope, View as WbView, Workbench, WorkbenchEvent, WorkbenchTheme};
use threadterm_terminal::{TerminalHost, TerminalView};

/// What a terminal view asks of its session; the shell sends it with the session's lease, in order.
enum TermAction {
    Input(String),
    Resize(u16, u16),
}

/// `TerminalHost` for the app: hands keystrokes and grid sizes to the shell's per-terminal task (the view may call
/// from its parser thread, so only a channel crosses).
struct TermHost(futures::channel::mpsc::UnboundedSender<TermAction>);

impl TerminalHost for TermHost {
    fn input(&self, data: String) {
        let _ = self.0.unbounded_send(TermAction::Input(data));
    }
    fn resize(&self, cols: u16, rows: u16) {
        let _ = self.0.unbounded_send(TermAction::Resize(cols, rows));
    }
}
use crate::desktop::{self, DesktopEvent};
use crate::new_session::NewSession;
use crate::pages::{InboxPage, TerminalsPage};

/// One command the 运行 menu offers: a saved command (`commandId`) or a detected one (`detectedKey`).
#[derive(Clone, Debug)]
pub struct RunEntry {
    name: String,
    command: String,
    saved_id: Option<String>,
    detected_key: Option<String>,
    group: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Landing, // parity-p4
    Session,
    Inbox,
    Terminals,
}
use crate::palette::Palette;
use crate::sidebar::{self, ProjectRow, Row};
use crate::store::{Link, Store, StoreEvent};
use crate::{apply_theme, icon, icon_button, stress, tip};

#[derive(Default)]
pub struct Options {
    pub fixture: bool,
    pub theme: Option<bool>,
    pub session: Option<String>,
    pub stream_test: bool,
    pub scroll_test: bool,
    pub selection_probe: bool,
    /// `--page settings|inbox|terminals`: open that page first (screenshots).
    pub page: Option<String>,
}

#[path = "group/shell_hooks.rs"]
mod group_hooks;

pub struct Shell {
    groups: Vec<threadterm_client::protocol::group::GroupSummary>,
    rooms: HashMap<String, Entity<crate::group::Room>>,
    group_overlay: Option<AnyView>,
    pub p: Palette,
    pub(crate) computers: Option<Entity<crate::machines::Computers>>,
    pub(crate) machine: Option<crate::machines::Machine>,
    pub(crate) machine_action: Option<crate::machines::Action>,
    pub(crate) project_form: Option<Entity<crate::machines::ProjectForm>>,
    zh: bool,
    theme_forced: bool,
    fixture: bool,
    store: Entity<Store>,
    link: Link,
    projects: Vec<ProjectRow>,
    sessions: Vec<Session>,
    trees: HashMap<String, Vec<Worktree>>,
    visibility: HashMap<(String, String), String>,
    inbox: usize,
    closed_projects: HashSet<String>,
    closed_branches: HashSet<String>,
    open_folds: HashSet<String>,
    /// Open sessions, in tab order, and the views of those that were shown.
    tabs: Vec<String>,
    views: HashMap<String, Entity<ChatView>>,
    terminals: HashMap<String, (Entity<TerminalView>, Task<()>)>,
    active: Option<String>,
    fixture_items: Vec<ChatItem>,
    options: Options,
    window: AnyWindowHandle,
    opened_first: bool,
    picker: Option<Entity<NewSession>>,
    session_picker: Option<session_picker::SessionPicker>, // parity-p4
    landing: Option<Entity<workbench_landing::WorkbenchLanding>>, // parity-p4
    pub(crate) created_notices: Vec<(String, Option<String>)>, // parity-p4
    /// A created session to open on the next render (opening needs the window).
    pending_open: Option<String>,
    #[cfg(windows)]
    desktop: Option<desktop::Desktop>,
    /// The accelerators last registered, so a settings change re-registers only when they differ.
    shortcuts: String,
    terminal_offers: bool,
    taskbar_badge: Option<(u16,bool)>,
    island: Option<AnyWindowHandle>,
    page: Page,
    preview_palette: Option<Palette>,
    settings_dialog: Option<Entity<crate::settings::Dialog>>,
    inbox_page: Option<Entity<InboxPage>>,
    terminals_page: Option<Entity<TerminalsPage>>,
    /// A right-click menu (`shell/menus.rs`): a session's, project's or branch's, and where it opened.
    menu: Option<(MenuTarget, Point<Pixels>)>,
    /// The rename or delete dialog a menu opened.
    dialog: Option<Dialog>,
    /// A refused menu action, shown for a few seconds.
    menu_issue: Option<String>,
    menu_issue_task: Option<Task<()>>,
    /// The 已收尾 shelf: open or not, how many rows it shows, and the 撤销 notice after a settle.
    settled_open: bool,
    settled_shown: usize,
    settle_notice: Option<(Vec<String>, String)>,
    settle_notice_task: Option<Task<()>>,
    /// The command palette (Ctrl K / 搜索), while open.
    command: Option<command::Command>,
    /// The bell's notifications popover.
    notifications_open: bool,
    /// The sidebar is hidden (the header's panel button brings it back).
    sidebar_collapsed: bool,
    /// The window's root focus, so Ctrl K reaches the shell when nothing inside has focus.
    focus: FocusHandle,
    /// ⓘ: the session details panel on the right (instead of the workbench).
    details_open: bool,
    /// ⋯: the header's session menu, where it opened.
    more_menu: Option<Point<Pixels>>,
    /// 配置: the session configuration dialog.
    config: Option<details::ConfigForm>,
    /// 全屏: only the open session shows; Esc leaves.
    fullscreen: bool,
    /// 运行: the commands of the open session's project (saved, then detected), while the menu is open.
    run_menu: Option<Vec<RunEntry>>,
    /// The right-hand workbench (files, search, Source Control, agent changes), made on first use, with the language
    /// it was made in (a language change makes it again).
    workbench: Option<(Entity<Workbench>, bool, Subscription)>,
    /// 浏览器 (`browser.rs`): made on first use, and whether the panel shows it.
    browser: Option<(Entity<Browser>, Subscription)>,
    browser_open: bool,
    /// The panel's width for the workbench and for the browser, and whether its edge is being dragged.
    panel_width: threadterm_workbench::panel_size::PanelWidths, // parity-p3
    /// The window was closed to the tray (the browser's page counts as closed meanwhile).
    window_hidden: bool,
    pub(crate) recent_sessions: Vec<String>, // parity-p4
    /// Sessions opened before the current one, for the header's back button.
    back: Vec<String>,
    going_back: bool,
    /// Where 运行 was last drawn (window coordinates): its menu opens under it.
    run_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    _subscriptions: Vec<Subscription>,
}

/// What the header's tool group opens on the right.
#[derive(Clone, Copy, PartialEq)]
enum Tool {
    View(WbView),
    Browser,
    Details,
}

impl Shell {
    pub fn new(p: Palette, store: Entity<Store>, fixture_items: Vec<ChatItem>, options: Options, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![cx.subscribe_in(&store, window, |this, _, event: &StoreEvent, window, cx| match event {
            StoreEvent::Changed | StoreEvent::Ready => {
                if matches!(event, StoreEvent::Ready)
                    && let (Some(workbench), Some(client)) = (this.wb(), this.store.read(cx).client())
                {
                    workbench.update(cx, |workbench, cx| workbench.set_client(client, cx));
                }
                this.sync(cx);
                if matches!(event, StoreEvent::Ready) && this.store.read(cx).is_peer() {
                    // Output authentication is bound to the new control group after a reconnect.
                    let ids: Vec<_> = this.terminals.keys().cloned().collect();
                    for id in ids { this.bind_terminal(&id, window, cx); }
                }
                this.open_first(window, cx);
                if !this.fixture && !this.store.read(cx).is_peer() {
                    this.apply_shortcuts(cx);
                    this.apply_island(cx);
                    this.apply_taskbar_badge(window,cx);
                }
            }
            StoreEvent::Lease(_) => this.sync(cx),
            StoreEvent::Runtime(event) => {
                this.notify(event, window, cx);
                if let Some(workbench) = this.wb() {
                    workbench.update(cx, |workbench, cx| workbench.on_runtime_event(event, cx));
                }
            }
        })];
        subscriptions.push(cx.observe_window_appearance(window, |s, _, cx| s.sync(cx)));
        let fixture = options.fixture;
        let local = !fixture && !store.read(cx).is_peer();
        if store.read(cx).is_peer() {
            subscriptions.push(cx.observe(&store, |s,store,cx| {
                s.link = store.read(cx).link.clone();
                cx.notify();
            }));
        }
        let owner = cx.weak_entity();
        let computers = local.then(|| cx.new(|cx| crate::machines::Computers::new(store.clone(), owner, p, window, cx)));
        if let Some(hub) = &computers {
            subscriptions.push(cx.observe(hub, |_, _, cx| cx.notify()));
        }
        let terminal_offers=crate::browser::Preferences::load(store.read(cx).browser_profile_root().as_deref()).dev_server_offers;
        let recent_sessions = workbench_landing::recent_sessions(&store, fixture, cx); // parity-p4
        let mut this = Self {
            computers, machine: None, machine_action: None, project_form: None,
            p,
            zh: true,
            theme_forced: options.theme.is_some(),
            fixture,
            store,
            link: Link::Connecting,
            projects: Vec::new(),
            sessions: Vec::new(),
            trees: HashMap::new(),
            visibility: HashMap::new(),
            inbox: 0,
            closed_projects: HashSet::new(),
            closed_branches: HashSet::new(),
            open_folds: HashSet::new(),
            groups: Vec::new(),
            rooms: HashMap::new(),
            group_overlay: None,
            tabs: Vec::new(),
            views: HashMap::new(),
            terminals: HashMap::new(),
            active: None,
            fixture_items,
            options,
            window: window.window_handle(),
            opened_first: false,
            picker: None,
            landing: None, session_picker: None, created_notices: Vec::new(), // parity-p4
            pending_open: None,
            #[cfg(windows)]
            desktop: None,
            shortcuts: String::new(),
            taskbar_badge: None,
            terminal_offers,
            island: None,
            page: Page::Session,
            preview_palette: None,
            settings_dialog: None,
            inbox_page: None,
            terminals_page: None,
            menu: None,
            dialog: None,
            menu_issue: None,
            menu_issue_task: None,
            settled_open: false,
            settled_shown: 10,
            settle_notice: None,
            settle_notice_task: None,
            command: None,
            notifications_open: false,
            sidebar_collapsed: false,
            focus: cx.focus_handle(),
            details_open: false,
            more_menu: None,
            config: None,
            fullscreen: false,
            run_menu: None,
            workbench: None,
            browser: None,
            browser_open: false,
            panel_width: Default::default(), // parity-p3
            window_hidden: false,
            recent_sessions, // parity-p4
            back: Vec::new(),
            going_back: false,
            run_anchor: Default::default(),
            _subscriptions: subscriptions,
        };
        if local {
            this.start_desktop(window, cx);
        }
        this.sync(cx);
        if fixture {
            this.open_session("chat-1".into(), window, cx);
        }
        this
    }

    /// Tray, shortcuts, notifications and close-to-tray, as the desktop's main process provides them.
    fn start_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (events_tx, mut events) = futures::channel::mpsc::unbounded();
        #[cfg(windows)]
        {
            self.desktop = desktop::Desktop::start(events_tx);
        }
        // Closing the main window keeps ThreadTerm in the tray; 退出 in the tray menu quits.
        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            #[cfg(windows)]
            desktop::hide_window(window);
            // A hidden window may not draw, so the browser hears it here (its page is released after a while).
            let _ = shell.update(cx, |shell, cx| {
                shell.window_hidden = true;
                if let Some((browser, _)) = &shell.browser {
                    browser.update(cx, |browser, cx| browser.show(false, false, cx));
                }
            });
            false
        });
        cx.spawn_in(window, async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(event) = events.next().await {
                let alive = this.update_in(cx, |this, window, cx| this.on_desktop(event, window, cx));
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn on_desktop(&mut self, event: DesktopEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(event, DesktopEvent::Quit) {
            self.window_hidden = false;
            cx.notify();
        }
        match event {
            DesktopEvent::Show | DesktopEvent::Shortcut(1) => {
                #[cfg(windows)]
                desktop::show_window(window);
            }
            // `floatLastSession`: the desktop floats the last session; here it brings it forward.
            DesktopEvent::Shortcut(_) => {
                #[cfg(windows)]
                desktop::show_window(window);
                if let Some(id) = self.active.clone() {
                    self.open_session(id, window, cx);
                }
            }
            DesktopEvent::NotificationClicked(session) => {
                #[cfg(windows)]
                desktop::show_window(window);
                if let Some(id) = session.filter(|id| self.sessions.iter().any(|s| &s.id == id)) {
                    self.open_session(id, window, cx);
                }
            }
            DesktopEvent::Quit => cx.quit(),
        }
    }

    /// Global shortcuts from `settings.shortcuts` with the desktop's defaults; re-registered when they change.
    fn apply_taskbar_badge(&mut self, window: &Window, cx: &App) {
        let enabled=self.store.read(cx).settings.notifications.as_ref().and_then(|n|n["taskbarBadge"].as_bool())!=Some(false);
        let mut badge=0;
        if enabled {
            for session in self.sessions.iter().filter(|s|!s.archived && !s.read_only) {
                match sidebar::activity_state(session) {
                    "awaiting_approval"|"awaiting_input"=>{badge=3;break;}
                    "running"=>badge=2,
                    _=>{}
                }
            }
        }
        #[cfg(windows)]
        if self.taskbar_badge!=Some((badge,self.zh)) && desktop::set_taskbar_badge(window,badge,self.zh){self.taskbar_badge=Some((badge,self.zh));}
    }

    fn apply_shortcuts(&mut self, cx: &mut Context<Self>) {
        let settings = self.store.read(cx).settings.shortcuts.clone().unwrap_or_default();
        let pick = |key: &str, default: &str| match settings.get(key) {
            Some(value) => value.as_str().unwrap_or_default().to_owned(),
            None => default.to_owned(),
        };
        let wanted = [(1, pick("showMainWindow", "CommandOrControl+Shift+Space")), (2, pick("floatLastSession", "CommandOrControl+Shift+O"))];
        let key = format!("{wanted:?}");
        if key == self.shortcuts {
            return;
        }
        self.shortcuts = key;
        #[cfg(windows)]
        if let Some(desktop) = self.desktop.as_mut() {
            desktop.unregister_shortcuts();
            for (id, accelerator) in wanted {
                if !accelerator.is_empty() && !desktop.register_shortcut(id, &accelerator) {
                    eprintln!("global shortcut {accelerator} is unavailable");
                }
            }
        }
    }

    /// The task island, in its own window, while the settings want it (on unless turned off, never in lightweight
    /// mode); it shares this window's store.
    fn apply_island(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let notifications = store.settings.notifications.clone().unwrap_or_default();
        let wanted = notifications.get("island").and_then(|v| v.as_bool()) != Some(false) && !store.settings.lightweight_mode;
        match (wanted, self.island) {
            (true, None) => {
                let shell = cx.weak_entity();
                let window = self.window;
                let open: std::rc::Rc<dyn Fn(String, &mut App)> = std::rc::Rc::new(move |id, cx| {
                    let shell = shell.clone();
                    let _ = window.update(cx, |_, window, cx| {
                        #[cfg(windows)]
                        desktop::show_window(window);
                        let _ = shell.update(cx, |shell, cx| {
                            shell.window_hidden = false;
                            shell.open_session(id, window, cx);
                        });
                    });
                });
                self.island = crate::island::open_with(false, Some(self.store.clone()), Some(open), cx);
            }
            (false, Some(handle)) => {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                self.island = None;
            }
            _ => {}
        }
    }

    /// `notificationPreferences.ts::nativeDelivery` for a session event: opted in, this kind on, ThreadTerm not in
    /// front, and the task island not carrying session events instead.
    fn notify(&mut self, event: &threadterm_client::protocol::RuntimeEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.event != "inbox.created" {
            return;
        }
        let data = &event.data;
        let kind = data.get("kind").and_then(|v| v.as_str()).unwrap_or_default();
        if !matches!(kind, "approval" | "reply" | "error" | "waiting" | "quiet") {
            return;
        }
        let store = self.store.read(cx);
        let prefs = store.settings.notifications.clone().unwrap_or_default();
        let flag = |key: &str, default: bool| prefs.get(key).and_then(|v| v.as_bool()).unwrap_or(default);
        let category = if kind == "reply" { "completed" } else { "attention" };
        let island_carries = flag("island", true) && !store.settings.lightweight_mode && !flag("islandToasts", false);
        #[cfg(windows)]
        let in_front = desktop::window_in_front(window);
        #[cfg(not(windows))]
        let in_front = false;
        if !flag("native", false) || !flag(category, true) || in_front || island_carries {
            return;
        }
        let session_id = data.get("sessionId").and_then(|v| v.as_str()).map(str::to_owned);
        let session = session_id.as_ref().and_then(|id| store.session(id));
        let title = data.get("title").and_then(|v| v.as_str()).map(str::to_owned).or_else(|| session.map(|s| s.title.clone())).unwrap_or_default();
        let provider = session.and_then(|s| store.providers.iter().find(|p| p.id == s.provider)).map(|p| p.name.clone()).unwrap_or_default();
        // `inboxNotification.ts::inboxNotificationCopy`.
        let zh = store.zh();
        let who = [provider, title.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        let (heading, body) = if zh {
            let heading = if title.is_empty() { if kind == "reply" { "ThreadTerm 有新回复".to_owned() } else { "ThreadTerm 需要你处理".to_owned() } } else { title.clone() };
            let reason = match kind {
                "quiet" => "已有一段时间没有活动。",
                "approval" | "waiting" => "正在等待你的批准。",
                "reply" => "有新的结构化回复。",
                _ => "提供方请求失败。",
            };
            (heading, if who.is_empty() { reason.to_owned() } else { format!("{who}：{reason}") })
        } else {
            let heading = if title.is_empty() { if kind == "reply" { "ThreadTerm reply ready".to_owned() } else { "ThreadTerm needs attention".to_owned() } } else { title.clone() };
            let reason = match kind {
                "quiet" => "has had no activity for a while.",
                "approval" | "waiting" => "is waiting for your approval.",
                "reply" => "has a new structured reply.",
                _ => "had a provider request fail.",
            };
            (heading, if who.is_empty() { reason.to_owned() } else { format!("{who} {reason}") })
        };
        let silent = !flag("sound", false);
        let _ = cx;
        #[cfg(windows)]
        if let Some(desktop) = self.desktop.as_ref() {
            desktop.notify(&heading, &body, silent, session_id);
        }
    }

    /// Copies what the window draws from the store.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        self.link = store.link.clone();
        self.projects = store.projects.clone();
        self.sessions = store.sessions.clone();
        self.groups = store.groups.clone();
        self.trees = store.trees.clone();
        self.visibility = store.visibility.clone();
        self.inbox = store.inbox;
        let zh = store.zh();
        if !store.is_peer() { desktop::ZH.store(zh, std::sync::atomic::Ordering::Relaxed); }
        let palette = crate::settings::theme::resolve(&store.settings, matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark));
        let loaded = store.loaded;
        if loaded && !self.fixture {
            self.zh = zh;
            self.sync_terminal_hints(cx);
            if let Some((browser, _)) = &self.browser {
                browser.update(cx, |browser, cx| browser.set_language(zh, cx));
            }
            let palette = self.preview_palette.unwrap_or(palette);
            if !self.theme_forced && palette != self.p {
                self.set_palette(palette, cx);
            }
        }
        // A session that is gone closes its tab.
        let known: HashSet<String> = self.sessions.iter().map(|s| s.id.clone()).chain(self.rooms.keys().cloned()).collect();
        if loaded && !self.fixture {
            self.tabs.retain(|id| known.contains(id));
            self.views.retain(|id, _| known.contains(id));
            if self.active.as_ref().is_some_and(|id| !known.contains(id)) {
                self.active = self.tabs.last().cloned();
            }
        }
        cx.notify();
    }

    /// The first time the data is in: the session asked for on the command line, or the Workbench. // parity-p4
    fn open_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opened_first || !self.store.read(cx).loaded || self.fixture {
            return;
        }
        self.opened_first = true;
        let wanted = self.options.session.clone().filter(|id| self.sessions.iter().any(|s| &s.id == id));
        // parity-p4: an explicit launch target takes precedence over the Workbench.
        if let Some(id) = wanted {
            self.open_session(id, window, cx);
        } else {
            self.show_page(Page::Landing, window, cx);
        }
        match self.options.page.as_deref() {
            Some("computers") if self.computers.is_some() => self.open_settings("computers", window, cx),
            Some("settings") => self.open_settings("appearance", window, cx),
            Some("inbox") => self.show_page(Page::Inbox, window, cx),
            Some("terminals") => self.show_page(Page::Terminals, window, cx),
            _ => {}
        }
    }

    fn set_palette(&mut self, p: Palette, cx: &mut Context<Self>) {
        self.p = p;
        if let Some(view) = &self.landing { view.update(cx, |v,cx| { v.p = p; cx.notify(); }); } // parity-p4
        if self.machine.is_none() && let Some(hub) = &self.computers { hub.update(cx, |hub, cx| { hub.p = p; cx.notify() }); }
        apply_theme(&p, cx);
        for room in self.rooms.values() {
            room.update(cx, |s, cx| {
                s.p = p;
                cx.notify();
            });
        }
        for view in self.views.values() {
            view.update(cx, |view, cx| view.set_palette(p, cx));
        }
        let theme = p.terminal;
        for (view, _) in self.terminals.values() {
            view.update(cx, |view, cx| view.set_theme(theme, cx));
        }
        if let Some(workbench) = self.wb() {
            workbench.update(cx, |workbench, cx| workbench.set_theme(Self::panel_theme(&p), cx));
        }
        if let Some((browser, _)) = &self.browser {
            browser.update(cx, |browser, cx| browser.set_theme(p, cx));
        }
        if let Some(page) = &self.settings_dialog {
            page.update(cx, |page, cx| {
                page.p = p;
                cx.notify();
            });
        }
        if let Some(page) = &self.inbox_page {
            page.update(cx, |page, cx| {
                page.p = p;
                cx.notify();
            });
        }
        if let Some(page) = &self.terminals_page {
            page.update(cx, |page, cx| {
                page.p = p;
                cx.notify();
            });
        }
    }

    pub(crate) fn share_computers(&mut self, hub: Entity<crate::machines::Computers>, cx: &mut Context<Self>) {
        self._subscriptions.push(cx.observe(&hub, |_, _, cx| cx.notify()));
        self.computers = Some(hub);
    }

    pub fn active_chat(&self) -> Option<Entity<ChatView>> {
        self.active.as_ref().and_then(|id| self.views.get(id)).cloned()
    }

    pub(crate) fn open_settings(&mut self, tab: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None; self.session_picker = None; // parity-p4
        let shell = cx.weak_entity();
        let store = self.store.clone();
        let computers = self.computers.clone();
        self.settings_dialog = Some(cx.new(|cx| crate::settings::Dialog::new(store, shell, computers, self.p, tab, window, cx)));
        cx.notify();
    }

    pub(crate) fn preview_settings_palette(&mut self, palette: Option<Palette>, cx: &mut Context<Self>) {
        if self.settings_dialog.is_some() && self.preview_palette != palette {
            self.preview_palette = palette;
            self.sync(cx);
        }
    }

    pub(crate) fn present_settings_session(&mut self, id: String, cx:&mut Context<Self>) {
        self.settings_dialog = None;
        if self.preview_palette.take().is_some() { self.sync(cx); }
        self.pending_open = Some(id);
        self.store.update(cx, |s,cx|s.reload(false,cx));
        cx.notify();
    }

    pub(crate) fn shortcut_available(&self, accelerator: &str) -> bool {
        #[cfg(windows)]
        if let Some(desktop) = &self.desktop { return desktop.shortcut_available(accelerator); }
        true
    }

    pub(crate) fn test_notification(&self, title:&str, body:&str) -> bool {
        #[cfg(windows)]
        if let Some(desktop)=&self.desktop { desktop.notify(title,body,false,None); return true; }
        false
    }
    pub(crate) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_dialog = None;
        if self.preview_palette.take().is_some() { self.sync(cx); }
        window.focus(&self.focus,cx);
        cx.notify();
    }

    pub(crate) fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let (store, p, shell) = (self.store.clone(), self.p, cx.weak_entity());
        self.picker = None; self.session_picker = None; // parity-p4
        match page {
            Page::Landing if self.landing.is_none() => self.landing = Some(cx.new(|cx| workbench_landing::WorkbenchLanding::new(store, shell, p, window, cx))), // parity-p4
            Page::Inbox if self.inbox_page.is_none() => self.inbox_page = Some(cx.new(|cx| InboxPage::new(store, shell, p, window, cx))), // parity-p4
            Page::Terminals => self.terminals_page = Some(cx.new(|cx| TerminalsPage::new(store, shell, p, window, cx))), // parity-p4
            _ => {}
        }
        self.visible_room(None, cx);
        self.page = page;
        cx.notify();
    }

    /// Where 运行 runs: the open session's project and worktree (or project folder).
    fn run_scope(&self) -> Option<(String, String)> {
        if let Some(scope) = self.group_run_scope() { return Some(scope); } // parity-p1
        let session = self.active.as_ref().and_then(|id| self.sessions.iter().find(|s| &s.id == id))?;
        let project = session.project_id.clone()?;
        let cwd = session.worktree_path.clone().or_else(|| self.projects.iter().find(|p| p.id == project).map(|p| p.path.clone()))?;
        Some((project, cwd))
    }

    /// Opens the 运行 menu: saved commands (`quickLaunch.list`), then what the runtime detects (`quickLaunch.detect`).
    fn open_run_menu(&mut self, cx: &mut Context<Self>) {
        if self.run_menu.take().is_some() {
            cx.notify();
            return;
        }
        let Some((project, cwd)) = self.run_scope() else { return };
        self.run_menu = Some(Vec::new());
        let store = self.store.read(cx);
        let saved = store.request("quickLaunch.list", serde_json::json!({"projectId": project}));
        let detected = store.request("quickLaunch.detect", serde_json::json!({"projectId": project, "cwd": cwd}));
        cx.spawn(async move |this, cx| {
            let (saved, detected) = futures::join!(saved, detected);
            let text = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_owned();
            let mut entries: Vec<RunEntry> = saved
                .ok()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default()
                .iter()
                .map(|c| RunEntry { name: text(c, "name"), command: text(c, "command"), saved_id: Some(text(c, "id")), detected_key: None, group: String::new() })
                .collect();
            entries.extend(
                detected
                    .ok()
                    .and_then(|v| v.get("entries").and_then(|e| e.as_array()).cloned())
                    .unwrap_or_default()
                    .iter()
                    .filter(|e| e.get("missingTool").is_none())
                    .map(|e| RunEntry { name: text(e, "name"), command: text(e, "command"), saved_id: None, detected_key: Some(text(e, "key")), group: text(e, "group") }),
            );
            let _ = this.update(cx, |this, cx| {
                if this.run_menu.is_some() {
                    this.run_menu = Some(entries);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Runs a command (`quickLaunch.run`): the runtime starts it in a terminal session, which opens as a tab.
    fn run(&mut self, entry: RunEntry, cx: &mut Context<Self>) {
        self.run_menu = None;
        let Some((project, cwd)) = self.run_scope() else { return };
        let mut params = serde_json::json!({"projectId": project, "cwd": cwd, "operationId": crate::store::operation_id()});
        if let Some(id) = entry.saved_id {
            params["commandId"] = serde_json::json!(id);
        }
        if let Some(key) = entry.detected_key {
            params["detectedKey"] = serde_json::json!(key);
        }
        let request = self.store.read(cx).request("quickLaunch.run", params);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            match request.await {
                Ok(result) => {
                    let session: Option<Session> = result.get("session").cloned().and_then(|v| serde_json::from_value(v).ok());
                    if let Some(session) = session {
                        let id = session.id.clone();
                        store.update(cx, |store, cx| {
                            if store.session(&id).is_none() {
                                store.sessions.push(session);
                            }
                            store.reload_soon(cx);
                        });
                        let _ = this.update(cx, |this, cx| this.created(id, cx));
                    }
                }
                Err(error) => eprintln!("quickLaunch.run: {error}"),
            }
        })
        .detach();
        cx.notify();
    }

    fn render_run_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entries = self.run_menu.clone()?;
        let p = self.p;
        let zh = self.zh;
        Some(
            div()
                .id("run-scrim")
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.run_menu = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("run-menu")
                        .absolute()
                        .left(self.run_anchor.get().map_or(px(560.), |at| at.left()))
                        .top(self.run_anchor.get().map_or(px(42.), |at| at.bottom() + px(4.)))
                        .w(px(420.))
                        .max_h(px(420.))
                        .overflow_y_scroll()
                        .p(px(4.))
                        .rounded(px(10.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.25), offset: point(px(0.), px(8.)), blur_radius: px(24.), spread_radius: px(0.), inset: false }])
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .when(entries.is_empty(), |this| {
                            this.child(div().px(px(10.)).py(px(10.)).text_size(px(12.5)).text_color(p.muted).child(if zh { "正在查找可运行的命令…" } else { "Looking for commands…" }))
                        })
                        .children(entries.into_iter().enumerate().map(|(at, entry)| {
                            let run = entry.clone();
                            div()
                                .id(SharedString::from(format!("run-{at}")))
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(7.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.fill_hover))
                                .on_click(cx.listener(move |this, _, _, cx| this.run(run.clone(), cx)))
                                .child(icon("play", 12., if entry.saved_id.is_some() { p.primary } else { p.muted }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().truncate().text_size(px(12.5)).text_color(p.text).child(SharedString::from(entry.name.clone())))
                                        .child(div().truncate().font_family(crate::MONO_FONT).text_size(px(11.)).text_color(p.muted).child(SharedString::from(entry.command.clone()))),
                                )
                                .when(!entry.group.is_empty(), |this| this.child(div().text_size(px(11.)).text_color(p.faint).child(SharedString::from(entry.group.clone()))))
                        })),
                )
                .into_any_element(),
        )
    }

    pub fn open_session(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(group_id) = id.strip_prefix("group:")
            && !self.rooms.contains_key(&id)
        {
            self.open_group(group_id, window, cx);
            return;
        }
        if let Some(wb) = self.wb() { wb.update(cx, |wb, cx| wb.show_session(cx)); } // parity-p3
        self.picker = None; self.session_picker = None; // parity-p4
        self.remember_session(&id, cx); // parity-p4
        self.visible_room(Some(&id), cx);
        self.page = Page::Session;
        if let Some(session) = self.sessions.iter().find(|s| s.id == id) {
            self.closed_projects.remove(&session.project_id.clone().unwrap_or_default());
        }
        if !self.tabs.contains(&id) {
            self.tabs.push(id.clone());
        }
        let chat_mode = self.sessions.iter().find(|s| s.id == id).is_some_and(|s| s.mode == "chat");
        if !self.terminals.contains_key(&id) && self.sessions.iter().find(|s| s.id == id).is_some_and(|s| s.mode == "terminal") {
            self.bind_terminal(&id, window, cx);
        }
        if chat_mode && !self.views.contains_key(&id) {
            let items = if self.fixture && id == "chat-1" { self.fixture_items.clone() } else { Vec::new() };
            let (p, zh, store, session) = (self.p, self.zh, self.store.clone(), id.clone());
            let view = cx.new(|cx| ChatView::new(session, store, items, p, zh, window, cx));
            let shell = cx.entity().downgrade();
            let panel_shell = shell.clone();
            let link_shell = shell.clone();
            view.update(cx, |view, _| {
                view.on_link = Some(std::rc::Rc::new(move |url: String, window: &mut Window, cx: &mut App| {
                    let _ = link_shell.update(cx, |shell, cx| shell.open_link(url, window, cx));
                }));
                view.on_open = Some(std::rc::Rc::new(move |id: String, window: &mut Window, cx: &mut App| {
                    let _ = shell.update(cx, |shell, cx| shell.open_session(id, window, cx));
                }));
                // Opens the panel on the view; already open there, it stays open.
                view.on_panel = Some(std::rc::Rc::new(move |target: WbView, window: &mut Window, cx: &mut App| {
                    let _ = panel_shell.update(cx, |shell, cx| {
                        if shell.panel_view(cx) != Some(target) {
                            shell.toggle_panel(target, window, cx);
                        }
                    });
                }));
            });
            if self.options.stream_test {
                stress::stream_into(view.clone(), self.window, cx);
            } else if self.options.scroll_test {
                stress::scroll_through(view.clone(), self.window, cx);
            }
            if self.options.stream_test {
                let composer = view.read(cx).composer().clone();
                stress::watch_typing(&composer, window, cx);
            }
            self.views.insert(id.clone(), view);
        }
        // The lease of a hidden tab is renewed as not visible, so the runtime may release its idle agent.
        let previous = self.active.replace(id.clone());
        if !self.going_back && let Some(previous) = previous.clone().filter(|previous| previous != &id) {
            self.back.retain(|seen| seen != &previous);
            self.back.push(previous);
            if self.back.len() > 50 {
                self.back.remove(0);
            }
        }
        self.store.update(cx, |store, _| {
            if let Some(previous) = previous {
                store.set_visible(&previous, false);
            }
            store.set_visible(&id, true);
        });
        self.sync_panel(cx);
        cx.notify();
    }

    // ── Workbench panel ─────────────────────────────────────────────────────────────────────────

    pub(crate) fn panel_theme(p: &Palette) -> WorkbenchTheme {
        WorkbenchTheme {
            background: p.editor,
            panel: if p.dark && p.bg == Palette::dark().bg { rgb(0x232325).into() } else if !p.dark && p.bg == Palette::light().bg { rgb(0xf6f6f8).into() } else { p.bg }, // parity-p3
            text: p.text,
            muted: p.muted,
            faint: p.faint,
            border: p.border,
            hover: p.fill_hover,
            selected: p.fill_selected,
            accent: p.primary,
            success: p.running,
            warning: p.warning,
            danger: p.danger,
            ui_font: crate::UI_FONT.into(),
            mono_font: crate::MONO_FONT.into(),
        }
    }

    /// The panel follows the open session's project and worktree (else the first project).
    fn panel_scope(&self, cx: &App) -> Option<WbScope> {
        if self.active.as_deref().is_some_and(|key| key.starts_with("group:")) {
            return self.group_scope(cx);
        }
        let session = self.active.as_ref().and_then(|id| self.sessions.iter().find(|s| &s.id == id));
        match session.and_then(|s| s.project_id.clone().map(|project| (project, s.worktree_path.clone()))) {
            Some((project_id, worktree_path)) => Some(WbScope { project_id, worktree_path }),
            None => self.projects.first().map(|p| WbScope { project_id: p.id.clone(), worktree_path: None }),
        }
    }

    /// Tells the panel its scope and the sessions in it (their turns refresh it; the open one is its 智能体改动).
    fn sync_panel(&mut self, cx: &mut Context<Self>) {
        let Some(workbench) = self.wb() else { return };
        let Some(scope) = self.panel_scope(cx) else { return };
        let same = |a: &Option<String>, b: &Option<String>| a.as_deref().map(crate::sidebar::canonical) == b.as_deref().map(crate::sidebar::canonical);
        let members: Vec<String> = self
            .sessions
            .iter()
            .filter(|s| s.project_id.as_deref() == Some(scope.project_id.as_str()) && same(&s.worktree_path, &scope.worktree_path))
            .map(|s| s.id.clone())
            .collect();
        let project_root = self.projects.iter().find(|p| p.id == scope.project_id).map(|p| p.path.clone().into()); // parity-p3
        let active = self.active.clone();
        workbench.update(cx, |workbench, cx| {
            workbench.set_scope(scope, cx);
            workbench.set_project_root(project_root); // parity-p3
            workbench.set_host_sessions(&self.sessions, &members, active.clone(), &self.store.read(cx).providers.clone(), cx); // parity-p3
            workbench.set_sessions(members, active, cx);
        });
    }

    /// A header tool button: opens the panel on that view, or closes it when that view is already open.
    pub fn toggle_panel(&mut self, view: WbView, window: &mut Window, cx: &mut Context<Self>) {
        self.details_open = false;
        self.browser_open = false;
        if self.workbench.as_ref().is_some_and(|(_, zh, _)| *zh != self.zh) {
            self.workbench = None;
        }
        if let Some(workbench) = self.wb() {
            if workbench.read(cx).open_view() == Some(view) {
                workbench.update(cx, |workbench, cx| workbench.hide(cx));
            } else {
                self.sync_panel(cx);
                workbench.update(cx, |workbench, cx| {
                    workbench.select_view(view, cx);
                    if view == WbView::Search {
                        workbench.focus_search(window, cx);
                    }
                });
            }
            cx.notify();
            return;
        }
        let (Some(client), Some(scope)) = (self.store.read(cx).client(), self.panel_scope(cx)) else { return };
        let (lang, theme) = (if self.zh { WbLanguage::Chinese } else { WbLanguage::English }, Self::panel_theme(&self.p));
        let workbench = cx.new(|cx| {
            let mut workbench = Workbench::new(client, scope, lang, theme, window, cx);
            workbench.set_strip(false, cx);
            workbench.select_view(view, cx);
            if view == WbView::Search {
                workbench.focus_search(window, cx);
            }
            workbench
        });
        cx.observe(&workbench, |_, _, cx| cx.notify()).detach(); // parity-p3
        let subscription = cx.subscribe_in(&workbench, window, |s, _, event: &WorkbenchEvent, window, cx| match event { // parity-p3
            WorkbenchEvent::Closed => cx.notify(),
            WorkbenchEvent::Compose { session_id, text } => { // parity-p3
                s.open_session(session_id.clone(), window, cx); // parity-p3
                if let Some(chat) = s.views.get(session_id) { Workbench::append_draft(&chat.read(cx).composer().clone(), text, window, cx); } // parity-p3
            },
            WorkbenchEvent::AttachFileContext { session_id, context } => { // parity-p3
                s.open_session(session_id.clone(), window, cx);
                if let Some(chat) = s.views.get(session_id) { chat.update(cx, |chat, cx| chat.attach_file_context(context.clone(), cx)); }
            },
            WorkbenchEvent::PreviewAddress(url) => s.preview_web(url.clone(), window, cx), // parity-p3
        });
        self.workbench = Some((workbench, self.zh, subscription));
        self.sync_panel(cx);
        cx.notify();
    }

    /// 浏览器 in the header: opens the panel on the browser, or closes it.
    fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browser_open {
            self.browser_open = false;
        } else {
            self.ensure_browser(window, cx);
            self.details_open = false;
            if let Some(workbench) = self.wb() {
                workbench.update(cx, |workbench, cx| workbench.hide(cx));
            }
            self.browser_open = true;
        }
        cx.notify();
    }

    pub(crate) fn set_terminal_offers(&mut self,on:bool,cx:&mut Context<Self>){self.terminal_offers=on;self.sync_terminal_hints(cx);}
    fn sync_terminal_hints(&self, cx:&mut Context<Self>) {
        let store=self.store.read(cx);
        let completion=store.settings.extra.get("terminalCompatibility").is_some_and(|v|v["aiCompletionHints"]==true);
        let offers=self.terminal_offers && !store.is_peer();
        for (id,(view,_)) in &self.terminals {
            let supported=self.sessions.iter().find(|s|s.id==*id).is_some_and(|s|matches!(s.provider.as_str(),"codex"|"claude"|"kimi"|"gemini"|"opencode"));
            view.update(cx,|v,cx|v.set_hints(completion&&supported,offers,self.zh,cx));
        }
    }
    pub(crate) fn rearm_browser_unload(&self, cx: &mut Context<Self>) {
        if let Some((browser,_)) = &self.browser { browser.update(cx,|v,cx|v.rearm_unload(cx)); }
    }

    #[cfg(windows)]
    pub(crate) fn clear_browser_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) -> futures::channel::oneshot::Receiver<Result<(),String>> {
        self.ensure_browser(window,cx);
        self.browser.as_ref().unwrap().0.update(cx,|v,_|v.clear_profile(window))
    }
    fn ensure_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Browser> {
        if let Some((browser, _)) = &self.browser {
            return browser.clone();
        }
        let (p, zh) = (self.p, self.zh);
        let root = self.store.read(cx).browser_profile_root();
        let browser = cx.new(|cx| Browser::new(p, zh, root, window, cx));
        let subscription = cx.subscribe(&browser, |this, _, event: &BrowserEvent, cx| match event {
            BrowserEvent::Close => {
                this.browser_open = false;
                cx.notify();
            }
        });
        self.browser = Some((browser.clone(), subscription));
        browser
    }

    /// A web link clicked in a chat: shown in the panel's browser.
    pub fn open_link(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        if crate::browser::Preferences::load(self.store.read(cx).browser_profile_root().as_deref()).link_target == "system" { cx.open_url(&url); return; }
        self.preview_web(url,window,cx);
    }
    fn preview_web(&mut self,url:String,window:&mut Window,cx:&mut Context<Self>){
        let browser = self.ensure_browser(window, cx);
        if !self.browser_open {
            self.toggle_browser(window, cx);
        }
        browser.update(cx, |browser, cx| browser.navigate(url, window, cx));
    }

    fn toggle_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        match tool {
            Tool::View(view) => self.toggle_panel(view, window, cx),
            Tool::Browser => self.toggle_browser(window, cx),
            Tool::Details => self.toggle_details(cx),
        }
    }

    fn open_tool(&self, cx: &App) -> Option<Tool> {
        if self.details_open {
            Some(Tool::Details)
        } else if self.browser_open {
            Some(Tool::Browser)
        } else {
            self.panel_view(cx).map(Tool::View)
        }
    }

    /// One of the shell's popovers, menus or dialogs is open. The browser's page (a child window, drawn above GPUI)
    /// hides meanwhile, or it would cover them.
    fn covered(&self) -> bool {
        self.settings_dialog.is_some() || self.menu.is_some()
            || self.dialog.is_some()
            || self.notifications_open
            || self.command.is_some()
            || self.more_menu.is_some()
            || self.config.is_some()
            || self.run_menu.is_some()
            || self.group_overlay.is_some()
            || self.session_picker.is_some() // parity-p4
            || self.picker.is_some()
            || self.project_form.is_some()
    }

    /// Workbench tools and session details in the session header.
    fn tool_group(&self, _compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let open = self.open_tool(cx);
        let badge = self.wb().and_then(|wb| wb.read(cx).changed_files_badge()); // parity-p3
        let tools = [
            ("files", "file", Tool::View(WbView::Files), "文件", "Files"), // parity-p3
            ("find", "search", Tool::View(WbView::Search), "搜索", "Search"),
            ("git", "git-branch", Tool::View(WbView::SourceControl), "源代码管理", "Source Control"),
            ("diff", "diff", Tool::View(WbView::AgentChanges), "Agent 改动", "Agent changes"), // parity-p3
            ("browser", "globe", Tool::Browser, "浏览器", "Browser"),
            ("info", "info", Tool::Details, "会话详情", "Session details"),
        ];
        let mut buttons: Vec<AnyElement> = tools.into_iter().map(|(id, glyph, tool, zh_name, en_name)| {
            let active = open == Some(tool);
            let name = if self.zh { zh_name } else { en_name };
            let label = (tool == Tool::View(WbView::SourceControl)).then(|| badge.clone()).flatten();
            threadterm_workbench::switcher::button(id, name, tool == Tool::Details, active, label, &Self::panel_theme(&p), icon(glyph, 16., if active { p.text } else { p.muted }).into_any_element()) // parity-p3
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_tool(tool, window, cx)))
                .tooltip(move |window, cx| crate::tooltip(name, window, cx))
                .into_any_element()
        }).collect();
        let details = buttons.pop();
        threadterm_workbench::switcher::group(buttons, details, p.soft) // parity-p3
    }

    fn wb(&self) -> Option<Entity<Workbench>> {
        self.workbench.as_ref().map(|(workbench, _, _)| workbench.clone())
    }

    fn panel_view(&self, cx: &App) -> Option<WbView> {
        self.workbench.as_ref().and_then(|(workbench, _, _)| workbench.read(cx).open_view())
    }

    /// A terminal session's view: output from the runtime's output pipe, input and resizes sent with the lease the
    /// shell holds for it while the tab is open.
    fn bind_terminal(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let store = self.store.read(cx);
        let (Some(client), Some(endpoint)) = (store.client(), store.endpoint()) else { return };
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let theme = self.p.terminal;
        let session = id.to_owned();
        let view = cx.new(|cx| TerminalView::new(session.clone(), client, endpoint, std::sync::Arc::new(TermHost(tx)), theme, window, cx));
        cx.subscribe_in(&view,window,|s,_,event:&threadterm_terminal::TerminalEvent,w,cx|match event {
            threadterm_terminal::TerminalEvent::OpenLink(url)=>s.open_link(url.clone(),w,cx),
            threadterm_terminal::TerminalEvent::PreviewServer(url)=>s.preview_web(url.clone(),w,cx),
            threadterm_terminal::TerminalEvent::Resumed(live) => { s.store.update(cx, |store, cx| { if let Some(old) = store.sessions.iter_mut().find(|old| old.id == live.id) { *old = live.clone(); } store.reload_soon(cx); }); cx.notify(); } // parity-p3
            threadterm_terminal::TerminalEvent::Reran(new) => { s.store.update(cx, |store, cx| { if store.session(&new.id).is_none() { store.sessions.push(new.clone()); } store.reload_soon(cx); }); s.created(new.id.clone(), cx); } // parity-p3
        }).detach();
        let store = self.store.clone();
        let task = cx.spawn(async move |_, cx| {
            use futures::StreamExt as _;
            while let Some(action) = rx.next().await {
                // The first resize comes as soon as the view is laid out, usually before the claim has answered:
                // wait for a claim in flight (not for a lease another window holds; then input is not ours to send).
                let mut epoch = None;
                for _ in 0..50 {
                    let (held, claiming) = store.read_with(cx, |store, _| {
                        (store.epoch(&session), matches!(store.lease(&session), None | Some(crate::store::LeaseState::Claiming)))
                    });
                    epoch = held;
                    if epoch.is_some() || !claiming {
                        break;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                }
                let Some(epoch) = epoch else { continue };
                let (method, params) = match action {
                    TermAction::Resize(cols, rows) => ("terminal.resize", serde_json::json!({"sessionId": session, "cols": cols, "rows": rows, "leaseEpoch": epoch})),
                    TermAction::Input(data) => ("terminal.input", serde_json::json!({"sessionId": session, "data": data, "leaseEpoch": epoch})),
                };
                let pending = store.read_with(cx, |store, _| store.request(method, params));
                let _ = pending.await;
            }
        });
        if self.terminals.insert(id.to_owned(), (view, task)).is_none() {
            self.store.update(cx, |store, cx| store.acquire(id, cx));
        }
        self.sync_terminal_hints(cx);
    }

    fn close_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|tab| tab == id) else { return };
        self.tabs.remove(at);
        // Dropping the view releases its lease (ChatView's release hook); a terminal's is released here.
        self.rooms.remove(id);
        self.views.remove(id);
        if self.terminals.remove(id).is_some() {
            self.store.update(cx, |store, cx| store.release(id, cx));
        }
        if self.active.as_deref() == Some(id) {
            self.active = None;
            if let Some(next) = self.tabs.get(at.min(self.tabs.len().saturating_sub(1))).cloned() {
                self.open_session(next, window, cx);
            } else { self.show_page(Page::Landing, window, cx); } // parity-p4
        }
        cx.notify();
    }

    fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_session_in_scope(window, cx); // parity-p4
    }

    pub fn close_picker(&mut self, cx: &mut Context<Self>) {
        self.group_overlay = None;
        self.picker = None;
        cx.notify();
    }

    /// A session was created: show it.
    pub fn created(&mut self, id: String, cx: &mut Context<Self>) {
        self.picker = None;
        self.sync(cx);
        self.pending_open = Some(id);
        cx.notify();
    }

    /// Whether ‹ has somewhere to go: the session area from a page, else an earlier session that still exists.
    fn can_go_back(&self) -> bool {
        self.page != Page::Landing || self.active.is_some() // parity-p4
            || self.back.iter().any(|id| self.active.as_ref() != Some(id) && (self.sessions.iter().any(|s| &s.id == id) || self.rooms.contains_key(id)))
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Session {
            if self.active.is_none() { self.show_page(Page::Landing, window, cx); return; } // parity-p4
            self.page = Page::Session;
            self.visible_room(self.active.as_deref(), cx);
            cx.notify();
            return;
        }
        while let Some(id) = self.back.pop() {
            let known = self.sessions.iter().any(|s| s.id == id) || self.rooms.contains_key(&id);
            if known && self.active.as_ref() != Some(&id) {
                self.going_back = true;
                self.open_session(id, window, cx);
                self.going_back = false;
                return;
            }
        }
        self.show_page(Page::Landing, window, cx); // parity-p4
    }

    fn active_project(&self) -> Option<String> {
        self.active.as_ref().and_then(|id| self.sessions.iter().find(|s| &s.id == id)).and_then(|s| s.project_id.clone())
    }

    fn session_row(&self, session: &Session, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let active = self.active.as_deref() == Some(session.id.as_str());
        let id = session.id.clone();
        let attention = sidebar::attention(session);
        let ended = sidebar::ended(session);
        let provider = if session.mode == "terminal" { session.terminal_agent.clone().unwrap_or_else(|| "shell".into()) } else { session.provider.clone() };
        let dot = match attention {
            "needs" => Some(Hsla::from(rgb(if p.dark { 0xff9f0a } else { 0xff9500 }))),
            "failed" => Some(Hsla::from(rgb(if p.dark { 0xff453a } else { 0xff3b30 }))),
            _ => None,
        };
        let settleable = !settle::working(session);
        div()
            .id(SharedString::from(format!("session-{}", session.id)))
            .group("session-row")
            .flex_none()
            .h(px(28.))
            .mt(px(1.))
            .mx(px(10.))
            .pl(px(34. + 16. * depth as f32))
            .pr(px(10.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .when(active, |this| this.bg(p.fill_selected))
            .when(!active, |this| this.hover(move |s| s.bg(p.fill_hover)))
            .on_click(cx.listener(move |this, _, window, cx| this.open_session(id.clone(), window, cx)))
            .on_mouse_down(MouseButton::Right, {
                let id = session.id.clone();
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.menu = Some((MenuTarget::Session(id.clone()), event.position));
                    cx.notify();
                })
            })
            .child(
                // A running session keeps a green ring around its agent icon.
                div()
                    .flex_none()
                    .size(px(20.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(attention == "running", |this| this.border_1().border_color(p.running))
                    .when(ended, |this| this.opacity(0.55))
                    .child(crate::settings::terminal_icons::mark(&provider,16.,p,&self.store.read(cx).settings)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if ended { p.muted } else { p.text })
                    .child(SharedString::from(if depth > 0 {
                        session
                            .group
                            .as_ref()
                            .map(|g| format!("@{}", g.handle))
                            .unwrap_or_else(|| session.title.clone())
                    } else {
                        session.title.clone()
                    })),
            )
            // One 20 px slot at the row's end (`ProjectCatalog.tsx`): the status dot, and on hover the ✓ (收尾 — stop it
            // and move it to 已收尾; not while it works) in its place, so the dot sits at the same x on every row.
            .child({
                let id = session.id.clone();
                let tip = if self.zh { "收尾：停止它，移到「已收尾」" } else { "Settle: stop it and move it to Settled" };
                div()
                    .flex_none()
                    .relative()
                    .size(px(20.))
                    .when_some(dot, |this, color| {
                        this.child(
                            div()
                                .absolute()
                                .right_0()
                                .top(px(6.5))
                                .size(px(7.))
                                .rounded_full()
                                .bg(color)
                                .when(settleable, |dot| dot.group_hover("session-row", |s| s.invisible())),
                        )
                    })
                    .when(settleable, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("settle-{}", session.id)))
                                .absolute()
                                .inset_0()
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .invisible()
                                .group_hover("session-row", |s| s.visible())
                                .hover(move |s| s.bg(p.fill_hover))
                                .tooltip(move |window, cx| crate::tooltip(tip, window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.settle(&id, cx);
                                }))
                                .child(icon("check", 12., p.muted)),
                        )
                    })
            })
            .into_any_element()
    }

    fn tree(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = self.p;
        let zh = self.zh;
        let tree = sidebar::Tree {
            groups: &self.groups,
            projects: &self.projects,
            sessions: &self.sessions,
            trees: &self.trees,
            visibility: &self.visibility,
            closed_projects: &self.closed_projects,
            closed_branches: &self.closed_branches,
            open_folds: &self.open_folds,
            active: self.active.as_deref(),
            zh,
        };
        let row = move |id: SharedString, pad: f32| {
            div()
                .id(id)
                .flex_none()
                .h(px(28.))
                .mt(px(1.))
                .mx(px(10.))
                .pl(px(pad))
                .pr(px(10.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
        };
        let mut out = Vec::new();
        for entry in tree.rows() {
            out.push(match entry {
                Row::Project { id, name, open, count } => row(SharedString::from(format!("project-{id}")), 8.)
                    .on_mouse_down(MouseButton::Right, {
                        let id = id.clone();
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.menu = Some((MenuTarget::Project(id.clone()), event.position));
                            cx.notify();
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.closed_projects.remove(&id) {
                            this.closed_projects.insert(id.clone());
                        }
                        cx.notify();
                    }))
                    .child(icon(if open { "folder-open" } else { "folder" }, 15., p.primary))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(SharedString::from(name)))
                    .when(!open && count > 0, |this| this.child(div().text_size(px(11.)).text_color(p.faint).child(SharedString::from(count.to_string()))))
                    .into_any_element(),
                Row::Branch { key, name, attention } => row(SharedString::from(format!("branch-{key}")), 22.)
                    .on_mouse_down(MouseButton::Right, {
                        let key = key.clone();
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            // The branch key is the worktree's canonical path.
                            let found = this.trees.iter().find_map(|(project, trees)| {
                                trees.iter().find(|t| crate::sidebar::canonical(&t.path) == key).map(|t| (project.clone(), t.clone()))
                            });
                            if let Some((project_id, tree)) = found {
                                let name = tree.branch.clone().unwrap_or_else(|| crate::shell::menus::display_path(&tree.path));
                                this.menu = Some((MenuTarget::Branch { project_id, path: tree.path, name }, event.position));
                                cx.notify();
                            }
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.closed_branches.remove(&key) {
                            this.closed_branches.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .child(icon("git-branch", 14., p.muted))
                    .child(div().flex_1().min_w_0().truncate().text_color(p.text).child(SharedString::from(name)))
                    .when(attention == "needs", |this| this.child(div().size(px(7.)).rounded_full().bg(rgb(0xff9f0a))))
                    .when(attention == "running", |this| this.child(div().size(px(7.)).rounded_full().bg(p.running)))
                    .into_any_element(),
                Row::OtherBranches { project_id, count, open } => row(SharedString::from(format!("other-{project_id}")), 44.)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open_folds.remove(&project_id) {
                            this.open_folds.insert(project_id.clone());
                        }
                        cx.notify();
                    }))
                    .child(div().flex_1().text_size(px(12.)).text_color(p.muted).child(SharedString::from(match (open, zh) {
                        (true, true) => "收起其他分支".to_owned(),
                        (true, false) => "Hide other branches".to_owned(),
                        (false, true) => format!("其他 {count} 个分支"),
                        (false, false) => format!("{count} other branches"),
                    })))
                    .into_any_element(),
                Row::OlderSessions { key, count, open } => row(SharedString::from(format!("older-{key}")), 60.)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open_folds.remove(&key) {
                            this.open_folds.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .child(div().flex_1().text_size(px(12.)).text_color(p.muted).child(SharedString::from(match (open, zh) {
                        (true, true) => "收起较早的会话".to_owned(),
                        (true, false) => "Hide older sessions".to_owned(),
                        (false, true) => format!("更早的 {count} 个会话"),
                        (false, false) => format!("{count} older sessions"),
                    })))
                    .into_any_element(),
                Row::Group(g) => {
                    let id = g.id.clone();
                    let key = crate::group::tab_key(&id);
                    row(SharedString::from(format!("group-row-{id}")), 34.)
                        .accessibility_id(format!("group-row-{id}"))
                        .role(Role::Button)
                        .aria_label(g.title.clone())
                        .when(self.active.as_ref() == Some(&key), |b| b.bg(p.fill_selected))
                        .on_click(cx.listener(move |s, _, w, cx| s.open_group(&id, w, cx)))
                        .child(icon("users", 16., p.muted))
                        .child(div().flex_1().truncate().child(g.title.clone()))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child(crate::group::model::catalog_label(g, &self.sessions, zh)),
                        )
                        .into_any_element()
                }
                Row::Session { session, depth } => self.session_row(session, depth, cx),
            });
        }
        out
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let current = self.page;
        let nav_row = |id: &'static str, glyph: &'static str, label: String, count: Option<String>| {
            let page = if id == "inbox" { Page::Inbox } else { Page::Terminals };
            div()
                .id(id)
                .accessibility_id(id)
                .role(Role::Button)
                .aria_label(label.clone())
                .h(px(28.))
                .mx(px(10.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .when(current == page, |this| this.bg(p.fill_selected))
                .hover(move |s| s.bg(p.fill_hover))
                .on_click(cx.listener(move |this, _, window, cx| this.show_page(page, window, cx)))
                .child(icon(glyph, 15., p.primary))
                .child(div().flex_1().text_color(p.text).child(label))
                .when_some(count, |this, count| this.child(div().text_size(px(12.)).text_color(p.muted).child(count)))
        };
        let terminals = self.sessions.iter().filter(|s| self.store.read(cx).current_terminal(s)).count(); // parity-p4
        let (link_label, link_color) = match &self.link {
            _ if self.fixture => (if zh { "示例数据" } else { "Sample data" }.to_owned(), p.muted),
            Link::Connecting => (if zh { "正在连接运行时…" } else { "Connecting…" }.to_owned(), p.muted),
            Link::Starting => (if zh { "正在启动运行时…" } else { "Starting the runtime…" }.to_owned(), p.muted),
            Link::Connected => (if zh { "已连接运行时" } else { "Connected" }.to_owned(), p.running),
            Link::Failed { reason, retrying } => (
                format!("{}{reason}{}", if zh { "未连接：" } else { "Not connected: " }, if *retrying { if zh { "（正在重试）" } else { " (retrying)" } } else { "" }),
                rgb(0xff6961).into(),
            ),
        };
        div()
            .w(px(244.))
            .h_full()
            .flex_none()
            .bg(p.sidebar)
            .flex()
            .flex_col()
            .text_size(px(13.))
            .child(
                div()
                    .h(px(46.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .id("brand-home").accessibility_id("brand-home").role(Role::Button).aria_label("ThreadTerm").cursor_pointer() // parity-p4
                            .on_click(cx.listener(|s, _, w, cx| s.show_page(Page::Landing, w, cx))) // parity-p4
                            .size(px(18.))
                            .rounded(px(5.))
                            .bg(linear_gradient(180., linear_color_stop(rgb(0x8f7dff), 0.), linear_color_stop(rgb(0x5a46e6), 1.)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("square-terminal", 12., hsla(0., 0., 1., 1.))),
                    )
                    .child(div().flex_1())
                    .when_some(self.machine.as_ref(), |bar, m| bar.child(div().max_w(px(110.)).mr(px(8.)).text_color(m.tint()).truncate().child(m.name.clone())))
                    .child(tip(icon_button("toggle-sidebar", "panel-left", &p), if self.zh { "隐藏侧栏" } else { "Hide sidebar" }).bg(p.fill_selected).on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_collapsed = true;
                        cx.notify();
                    })))
                    .child(div().w(px(4.)))
                    .child(
                        {
                            // No tip over its own popover.
                            let bell = icon_button("bell", "bell", &p);
                            if self.notifications_open { bell } else { tip(bell, if self.zh { "通知" } else { "Notifications" }) }
                        }
                            .relative()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.notifications_open = !this.notifications_open;
                                cx.notify();
                            }))
                            .when(self.inbox > 0, |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .top(px(2.))
                                        .right(px(1.))
                                        .min_w(px(14.))
                                        .h(px(14.))
                                        .px(px(3.))
                                        .rounded(px(7.))
                                        .bg(rgb(0xff9f0a))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(9.5))
                                        .text_color(rgb(0x1b1b1b))
                                        .child(SharedString::from(if self.inbox > 99 { "99+".to_owned() } else { self.inbox.to_string() })),
                                )
                            }),
                    )
                    .child(div().w(px(4.)))
                    .child(tip(icon_button("new-chat", "square-pen", &p), if self.zh { "新建" } else { "New session" }).on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx)))),
            )
            .child(
                div()
                    .id("search")
                    .accessibility_id("command-search")
                    .role(Role::Button)
                    .aria_label(if zh { "搜索" } else { "Search" })
                    .mx(px(10.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .bg(p.fill_selected)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| { if this.settings_dialog.is_none() && this.session_picker.is_none() && this.picker.is_none() { this.open_command(window, cx); } })) // parity-p4
                    .child(icon("search", 14., p.faint))
                    .child(div().flex_1().text_color(p.faint).child(if zh { "搜索" } else { "Search" }))
                    .child(div().text_size(px(11.)).text_color(p.faint).child("Ctrl K")),
            )
            .child(div().h(px(9.)))
            .child(nav_row("inbox", "inbox", if zh { "待处理" } else { "Inbox" }.into(), (self.inbox > 0).then(|| self.inbox.to_string())))
            .child(nav_row("terminals", "square-terminal", if zh { "所有终端" } else { "Terminals" }.into(), (terminals > 0).then(|| terminals.to_string())))
            .child(
                div()
                    .mt(px(14.))
                    .mb(px(4.))
                    .mx(px(10.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(p.faint).child(if zh { "项目" } else { "Projects" }))
                    .child(
                        div()
                            .id("add-project")
                            .size(px(20.))
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .tooltip(move |window, cx| crate::tooltip(if zh { "添加项目" } else { "Add project" }, window, cx))
                            .on_click(cx.listener(|this, _, window, cx| this.add_project(window, cx)))
                            .child(icon("plus", 13., p.muted)),
                    ),
            )
            .child(div().id("tree").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().pb(px(8.)).children({
                let rows = self.tree(cx);
                match &self.computers {
                    Some(hub) => crate::machines::rows(hub, self.machine.as_ref().map_or("local", |m| &m.id), rows, cx),
                    None => rows,
                }
            }))
            .child(self.render_settled(cx))
            .child(
                div()
                    .min_h(px(40.))
                    .px(px(16.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(11.5))
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(link_color))
                    .child(div().flex_1().min_w_0().text_color(p.muted).child(SharedString::from(link_label)))
                    .child(
                        div()
                            .id("open-settings").accessibility_id("open-settings").role(Role::Button).aria_label(if self.zh {"设置"} else {"Settings"})
                            .tooltip({
                                let text = if self.zh { "设置" } else { "Settings" };
                                move |window, cx| crate::tooltip(text, window, cx)
                            })
                            .size(px(26.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(self.settings_dialog.is_some(), |this| this.bg(p.fill_selected))
                            .hover(move |s| s.bg(p.fill_hover))
                            .on_click(cx.listener(|this, _, window, cx| this.open_settings("appearance", window, cx)))
                            .child(icon("settings", 15., p.muted)),
                    ),
            )
    }

    fn header(&self, session: Option<&Session>, compact: bool, inset: bool, cx: &mut Context<Self>) -> impl IntoElement { // parity-p3
        let p = self.p;
        let control = |id: &'static str, glyph: &'static str, area: WindowControlArea, danger: bool| {
            div()
                .id(id)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .window_control_area(area)
                .hover(move |s| if danger { s.bg(rgb(0xe81123)) } else { s.bg(p.fill_hover) })
                .child(icon(glyph, 14., p.text))
        };
        // parity-p4: catalogue pages supply their own page header under the caption controls.
        let caption = div().flex_none().h_full().flex().child(control("min", "minus", WindowControlArea::Min, false))
            .child(control("max", "square", WindowControlArea::Max, false)).child(control("close", "x", WindowControlArea::Close, true));
        if matches!(self.page, Page::Inbox | Page::Terminals) {
            return div().h(px(46.)).flex().child(caption);
        }
        if self.page == Page::Landing { return self.landing_header(caption, cx); } // parity-p4
        let on_session = self.page == Page::Session;
        let room = self.active.as_ref().and_then(|id| self.rooms.get(id)).filter(|_| on_session);
        let session = session.or_else(|| self.group_header_session(cx)).filter(|_| on_session); // parity-p1
        let title = session.map(|s| s.title.clone()).or_else(|| room.map(|r| r.read(cx).title.clone()));
        let project = session.and_then(|s| s.project_id.as_ref()).and_then(|id| self.projects.iter().find(|p| &p.id == id));
        let place = session.and_then(|s| s.worktree_path.clone()).or_else(|| project.map(|p| p.path.clone())).unwrap_or_default();
        let leaf = place.rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
        let zh = self.zh;
        let can_back = self.can_go_back();
        // 运行 needs the session's project; without one it would be a box that does nothing.
        let runnable = session.is_some() && self.run_scope().is_some();
        div()
            .h(px(if inset { 57. } else { 46. })).when(inset, |header| header.pt(px(11.))) // parity-p3
            .flex_none()
            .pl(px(10.))
            .flex()
            .items_center()
            .bg(p.bg)
            .window_control_area(WindowControlArea::Drag)
            .when(self.sidebar_collapsed, |this| {
                this.child(tip(icon_button("show-sidebar", "panel-left", &p), if zh { "显示侧栏" } else { "Show sidebar" }).on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar_collapsed = false;
                    cx.notify();
                })))
            })
            .child(
                tip(icon_button("back", "chevron-left", &p), if zh { "返回" } else { "Back" })
                    .when(!can_back, |this| this.opacity(0.35))
                    .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx))),
            )
            .when_some(title, |this, title| {
                this.child(
                    div()
                        .ml(px(10.))
                        .w(px(286.))
                        .flex_shrink(1.)
                        .min_w(px(90.))
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).truncate().child(SharedString::from(title)))
                        .when_some(project, |this, project| {
                            this.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .overflow_hidden()
                                    .child(div().flex_none().child(SharedString::from(format!("{} ·", project.name))))
                                    .child(icon("git-branch", 10., p.muted))
                                    .child(div().min_w_0().truncate().child(SharedString::from(leaf))),
                            )
                        }),
                )
            })
            // 开始群聊's slot is kept on every session, so 运行 does not jump between a chat and a terminal.
            .when(session.is_some(), |this| {
                let group = session.filter(|s| s.mode == "chat" && s.group.is_none() && !s.archived).map(|s| s.id.clone());
                this.child(div().flex_none().size(px(28.)).when_some(group, |slot, id| {
                    slot.child(
                        tip(icon_button("start-group", "users", &p), if zh { "开始群聊" } else { "Start group chat" })
                            .accessibility_id("start-group")
                            .role(Role::Button)
                            .aria_label(if zh { "开始群聊" } else { "Start group chat" })
                            .on_click(cx.listener(move |s, _, w, cx| s.start_group(None, Some(id.clone()), w, cx))),
                    )
                }))
            })
            .when(runnable, |this| {
                let open = self.run_menu.is_some();
                this.child(
                    div()
                        .id("run-box")
                        .ml(px(12.))
                        .w(px(300.))
                        .flex_shrink(1.)
                        .min_w(px(92.))
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(7.))
                        .bg(if open { p.fill_selected } else { p.soft })
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| this.open_run_menu(cx)))
                        .relative()
                        .child({
                            let anchor = self.run_anchor.clone();
                            canvas(move |bounds, _, _| anchor.set(Some(bounds)), |_, _, _, _| {}).absolute().size_full()
                        })
                        .child(icon("play", 12., p.muted))
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(if zh { "运行" } else { "Run" }))
                        .child(div().flex_1().min_w_0().truncate().text_color(p.muted).child(if zh { "选择命令" } else { "Pick a command" }))
                        .child(icon("chevron-down", 12., p.faint)),
                )
            })
            .child(div().flex_1().min_w(px(8.)))
            .when(on_session, |this| {
                this.child(self.tool_group(compact, cx)).child(div().flex_none().w(px(2.))).child(
                    {
                        let more = icon_button("more", "ellipsis", &p);
                        if self.more_menu.is_some() { more } else { tip(more, if zh { "更多" } else { "More" }) }
                    }
                    .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                        this.more_menu = if this.more_menu.is_some() { None } else { Some(event.position()) };
                        cx.notify();
                    })),
                )
            })
            .child(div().flex_none().w(px(20.)))
            .child(caption) // parity-p4
    }

    fn tab_bar(&self, room: f32, inset: bool, cx: &mut Context<Self>) -> impl IntoElement { // parity-p3
        let p = self.p;
        let overview = self.active_chat().filter(|_| self.page == Page::Session).and_then(|view| view.update(cx, |view, cx| view.header_overview(cx)));
        // The width each tab would get: the bar less its padding, ＋ and the overview chip.
        let count = self.tabs.len().max(1) as f32;
        let narrow = (room - 24. - 36. - if overview.is_some() { 120. } else { 0. }) / count < 110.;
        let tabs: Vec<AnyElement> = self
            .tabs
            .iter()
            .filter_map(|id| {
                if let Some(room) = self.rooms.get(id) {
                    return Some((id, room.read(cx).title.clone(), None));
                }
                let session = self.sessions.iter().find(|s| &s.id == id)?;
                let provider = if session.mode == "terminal" {
                    session.terminal_agent.clone().unwrap_or_else(|| "shell".into())
                } else {
                    session.provider.clone()
                };
                Some((id, session.title.clone(), Some(provider)))
            })
            .map(|(id, title, provider)| {
                let active = self.active.as_deref() == Some(id.as_str()) && !self.wb().is_some_and(|wb| wb.read(cx).file_is_active()); // parity-p3
                let quiet_close = narrow && !active;
                let (open, close) = (id.clone(), id.clone());
                div()
                    .id(SharedString::from(format!("tab-{}", id)))
                    .group("tab")
                    .h(px(34.))
                    .w(px(176.))
                    .flex_shrink(1.)
                    .min_w(px(64.))
                    .px(px(10.))
                    .rounded_t(px(8.))
                    .when(active, |this| this.bg(p.bg))
                    .when(!active, |this| this.hover(move |s| s.bg(p.fill_hover)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.open_session(open.clone(), window, cx)))
                    .child(provider.map_or_else(
                        || icon("users", 14., p.muted).into_any_element(),
                        |p_id| crate::settings::terminal_icons::mark(&p_id,14.,p,&self.store.read(cx).settings).into_any_element(),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if active { p.text } else { p.muted })
                            .child(SharedString::from(title)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("close-{}", id)))
                            .flex_none()
                            .when(quiet_close, |this| this.invisible().group_hover("tab", |s| s.visible()))
                            .size(px(18.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(p.fill_selected))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(&close, window, cx);
                            }))
                            .child(icon("x", 12., p.muted)),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .h(px(if inset { 43. } else { 44. })) // parity-p3
            .flex_none()
            .overflow_hidden()
            .bg(p.tabbar)
            .pl(px(12.))
            .pr(px(12.))
            .flex()
            .items_end()
            .gap(px(2.))
            .children(tabs)
            .children(self.wb().and_then(|wb| wb.update(cx, |wb, cx| wb.workspace_tabs(cx)))) // parity-p3
            .child(
                div()
                    .id("new-tab")
                    .accessibility_id("new-tab")
                    .role(Role::Button)
                    // parity-p4: the tab strip opens an existing session.
                    .aria_label(if self.zh { "打开会话" } else { "Open session" })
                    .tooltip({
                        let text = if self.zh { "打开会话" } else { "Open session" };
                        move |window, cx| crate::tooltip(text, window, cx)
                    })
                    .flex_none()
                    .h(px(34.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.pick_session(window, cx))) // parity-p4
                    .child(icon("plus", 15., p.muted)),
            )
            .child(div().flex_1())
            // A narrow chat's overview chip (`ChatOverview.tsx` puts it in the header there).
            .when_some(overview, |this, overview| this.child(div().flex_none().h(px(34.)).flex().items_center().child(overview)))
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.opened_first && let Some(action) = self.machine_action.take() {
            match action {
                crate::machines::Action::Open => (),
                crate::machines::Action::Session(id) => self.open_session(id, window, cx),
                crate::machines::Action::New(project, path) => {
                    let mut form = NewSession::new(self.store.clone(), cx.weak_entity(), self.p, self.zh, project);
                    form.cwd = path;
                    self.picker = Some(cx.new(|_| form));
                }
                crate::machines::Action::AddProject => {
                    let shell = cx.weak_entity();
                    self.project_form = Some(cx.new(|cx| crate::machines::ProjectForm::new(self.store.clone(), shell, self.p, window, cx)));
                }
            }
        }
        if let Some(id) = self.pending_open.take() {
            self.open_session(id, window, cx);
        }
        let p = self.p;
        let session = self.active.as_ref().and_then(|id| self.sessions.iter().find(|s| &s.id == id)).cloned();
        let page: Option<AnyElement> = match self.page {
            Page::Landing => self.landing.clone().map(|v| v.into_any_element()), // parity-p4
            Page::Session => self
                .active
                .as_ref()
                .and_then(|id| self.rooms.get(id))
                .map(|room| room.clone().into_any_element()),
            Page::Inbox => self.inbox_page.clone().map(|v| v.into_any_element()),
            Page::Terminals => self.terminals_page.clone().map(|v| v.into_any_element()),
        };
        let page = if self.page == Page::Session { self.wb().and_then(|wb| wb.update(cx, |wb,cx| wb.workspace_body(window,cx))).or(page) } else { page }; // parity-p3
        let terminal = self.active.as_ref().and_then(|id| self.terminals.get(id)).map(|(view, _)| view.clone());
        // 待处理, 所有终端, 设置 and 电脑 replace the session area (`App.tsx` routes): no tabs, tools or side panel.
        let on_session = self.page == Page::Session;
        let catalog_page = matches!(self.page, Page::Inbox | Page::Terminals); // parity-p4
        let viewport = f32::from(window.viewport_size().width);
        let compact = viewport < 1180.;
        let panel = self
            .workbench
            .as_ref()
            .filter(|(workbench, _, _)| on_session && workbench.read(cx).open_view().is_some())
            .map(|(workbench, _, _)| workbench.clone());
        let covered = self.covered();
        let browser = self.browser.as_ref().map(|(browser, _)| browser.clone());
        if let Some(browser) = &browser {
            let open = self.browser_open && !self.window_hidden && on_session;
            browser.update(cx, |browser, cx| browser.show(open, covered, cx));
        }
        let main_width = viewport - if self.sidebar_collapsed || self.fullscreen { 0. } else { 244. }; // parity-p3
        let workspace_width = main_width - 22.; // parity-p3
        let panel_view = if self.browser_open { None } else { self.panel_view(cx) }; // parity-p3
        let width = self.panel_width.width(panel_view, workspace_width); // parity-p3
        let side: Option<(AnyElement, f32)> = match browser.filter(|_| self.browser_open && on_session) {
            Some(browser) => Some((browser.into_any_element(), width)), // parity-p3
            None => panel.map(|panel| (panel.into_any_element(), width)), // parity-p3
        };
        let tab_room = workspace_width - side.as_ref().map_or(0., |(_, width)| *width) - if self.details_open && session.is_some() { 320. } else { 0. }; // parity-p3
        let edge = self.panel_width.divider(panel_view, workspace_width, p.primary, window, self.zh, |s: &mut Shell| &mut s.panel_width, cx); // parity-p3
        let inset_workspace = on_session && !self.fullscreen && (terminal.is_some() || side.is_some()); // parity-p3
        let details = if on_session && session.is_some() && !self.fullscreen { self.render_details(cx) } else { None };
        let body: AnyElement = if let Some(page) = page { page } else if let Some(terminal) = terminal {
            let id = self.active.clone().unwrap_or_default();
            let ended = session.as_ref().is_some_and(|s| s.read_only || !matches!(s.status.as_str(), "starting" | "running" | "idle" | "waiting")); // parity-p3
            if let Some(current) = &session { terminal.update(cx, |view, cx| view.update_session(current, self.zh, cx)); } // parity-p3
            let busy = !ended && matches!(self.store.read(cx).lease(&id), Some(crate::store::LeaseState::Busy | crate::store::LeaseState::Lost(_)));
            let zh = self.zh;
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(p.editor)
                .when(busy, |this| {
                    this.child(
                        div()
                            .h(px(32.))
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .bg(p.soft)
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(if zh { "另一个窗口正在控制这个终端，这里只能看" } else { "Another window controls this terminal; this view is read-only" })
                            .child(
                                div()
                                    .id("take-over")
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .bg(p.control)
                                    .text_color(p.text)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let id = id.clone();
                                        this.store.update(cx, |store, cx| store.take_over(&id, cx));
                                    }))
                                    .child(if zh { "接管" } else { "Take over" }),
                            ),
                    )
                })
                .child(div().flex_1().min_h_0().child(terminal)) // parity-p3
                .into_any_element()
        } else { match (self.active_chat(), &session) {
            (Some(chat), _) => chat.into_any_element(),
            (None, Some(session)) => div()
                .size_full()
                .pt(px(120.))
                .flex()
                .justify_center()
                .text_color(p.muted)
                .child(SharedString::from(if session.mode == "terminal" {
                    if self.zh { "正在连接终端…" } else { "Connecting the terminal…" }
                } else if self.zh {
                    "（无内容）"
                } else {
                    "(empty)"
                }))
                .into_any_element(),
            (None, None) => div()
                .size_full()
                .pt(px(160.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .text_color(p.muted)
                .child(icon("message-square", 28., p.faint))
                .child(if self.zh { "从左侧选择一个会话，或新建对话" } else { "Pick a session on the left, or start a chat" })
                .into_any_element(),
        } };
        let menu = self.render_menu(cx);
        let dialog = self.render_dialog(cx);
        let issue = self.render_issue();
        self.panel_width.track(div(), workspace_width, |s: &mut Shell| &mut s.panel_width, cx) // parity-p3
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && (s.group_overlay.is_some() || s.picker.is_some()) {
                    s.close_picker(cx);
                }
            }))
            .size_full()
            .flex()
            .bg(p.bg)
            .font(crate::ui_font())
            .text_color(p.text)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OpenCommand, window, cx| { if this.settings_dialog.is_none() && this.session_picker.is_none() && this.picker.is_none() { this.open_command(window, cx); } })) // parity-p4
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                if let Some((browser, _)) = &this.browser {
                    browser.read(cx).take_keyboard();
                }
            }))
            .when(!self.sidebar_collapsed && !self.fullscreen, |this| this.child(self.sidebar(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.fullscreen && event.keystroke.key == "escape" {
                    this.fullscreen = false;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .when(!self.fullscreen && !catalog_page, |this| this.child(self.header(session.as_ref(), compact, inset_workspace, cx))) // parity-p4
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .when(inset_workspace, |row| row.px(px(11.)).pb(px(11.))) // parity-p3
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .flex()
                                    .flex_col()
                                    .when(!self.fullscreen && on_session, |this| this.child(self.tab_bar(tab_room, inset_workspace, cx))) // parity-p3
                                    .child(div().flex_1().min_h_0().child(body)),
                            )
                            .when_some(side, |this, (side, width)| {
                                this.child(div().relative().w(px(width)).flex_none().h_full().child(side).child(edge)) // parity-p3
                            })
                            .when_some(details, |this, details| {
                                this.child(div().w(px(320.)).flex_none().h_full().border_l_1().border_color(p.border).child(details))
                            }),
                    ),
            )
            .when(catalog_page && !self.fullscreen, |root| root.child(div().absolute().right_0().top_0().child(self.header(None, compact, false, cx)))) // parity-p4
            .when(catalog_page && self.sidebar_collapsed, |root| root.child(workbench_landing::show_sidebar(self.p, cx))) // parity-p4
            .when_some(self.project_form.clone(), |this, form| this.child(crate::machines::project_overlay(form, cx)))
            .when_some(menu, |this, menu| this.child(menu))
            .when_some(dialog, |this, dialog| this.child(dialog))
            .when_some(self.render_notifications(cx), |this, popover| this.child(popover))
            .when_some(self.render_command(cx), |this, command| this.child(command))
            .when_some(self.render_more_menu(cx), |this, menu| this.child(menu))
            .when_some(self.render_config(cx), |this, config| this.child(config))
            .when_some(issue, |this, issue| this.child(issue))
            .when_some(self.render_run_menu(cx), |this, menu| this.child(menu))
            .when_some(self.group_overlay.clone().or_else(|| self.picker.clone().map(Into::into)), |this, picker| {
                this.child(
                    div()
                        .id("picker-scrim")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .bg(hsla(0., 0., 0., 0.35))
                        .flex()
                        .justify_center()
                        .pt(px(120.))
                        .on_click(cx.listener(|this, _, _, cx| this.close_picker(cx)))
                        .child(div().id("picker").on_click(|_, _, cx| cx.stop_propagation()).child(picker)),
                )
            })
            .when_some(self.render_session_picker(window, cx), |root, picker| root.child(picker)) // parity-p4
            .when_some(self.settings_dialog.clone(), |root, dialog| root.child(dialog))
            .when_some(self.created_notice(cx), |root, notice| root.child(notice)) // parity-p4
    }
}

//! The main window: sidebar (project tree), session header, tabs, and the open session.
//!
//! The window copies what it draws from the store whenever the store changes (the project tree is small), so drawing
//! never holds the store borrowed while it creates click handlers.

use std::collections::{HashMap, HashSet};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use threadterm_mac as mac;
use threadterm_client::protocol::{ChatItem, Session, Worktree};

use crate::browser::{Browser, BrowserEvent};
use crate::browser::design::AnnotationQueue;
use crate::chat::ChatView;
use menus::{Dialog, MenuTarget};

#[path = "session_picker.rs"]
mod session_picker;
pub(crate) use session_picker::corner_notice;
#[path = "workbench_landing.rs"]
mod workbench_landing;

mod background;
mod browser_feedback;
mod catalogue;
mod catalogue_room_menu; // ux2-b
mod catalogue_cards; // ux2-b
mod catalogue_checkout; // ux2-b
pub mod sidebar_modes; // ux2-b
mod catalogue_progress; // ux-w1
mod catalogue_archive; // ux-w1
mod catalogue_preferences;
mod catalogue_rooms; // ux2-b · locally persisted archived room shelf entries
mod catalogue_scope_menu;
mod sidebar_chrome;
mod catalogue_visibility;
pub mod content;
pub mod right_panel;
mod overview_card;
mod editor_launcher;
mod panel_tab_actions;
mod terminal_drawer;
mod workbench_surfaces;
pub use right_panel::{ReviewScope, Surface};

mod chat_links;
pub(crate) use chat_links::{file_location, is_chat_link};
mod header;
mod frame;
mod header_branch;
mod handoff;
mod navigation;
mod scope;
pub mod sidebar_views;
use content::Content;
mod command;
mod details;
pub mod menus;
mod overview;
mod preview_servers;
mod run;
pub(crate) mod settle;
mod workspace;

pub use command::OpenCommand;
use threadterm_terminal::{TerminalHost, TerminalView};
use threadterm_workbench::{
    Language as WbLanguage, Scope as WbScope, View as WbView, Workbench, WorkbenchEvent,
    WorkbenchTheme,
};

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
use crate::pages::{InboxPage, TerminalsPage, UsagePage};

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Landing,
    Session,
    Inbox,
    Terminals,
    Usage,
}
use crate::palette::Palette;
use crate::sidebar::{self, ProjectRow, Row};
use crate::store::{Link, Store, StoreEvent};
use crate::{apply_theme, icon, icon_button, stress, tip};

const SESSION_HEADER_HEIGHT: f32 = 46.;
const SESSION_TAB_BAR_HEIGHT: f32 = 43.;

#[derive(Default)]
pub struct Options {
    pub start_in_tray: bool, // ux-w4
    pub fixture: bool,
    pub detached: bool,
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

struct HeaderGit {
    line_stats: Option<(u32,u32)>,
    scope: WbScope,
    head: Option<String>,
    branch: Option<String>,
    paths: Vec<String>,
}

pub struct Shell {
    groups: Vec<threadterm_client::protocol::group::GroupSummary>,
    rooms: HashMap<String, Entity<crate::group::Room>>,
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
    tab_close_hint_seen: bool,
    views: HashMap<String, Entity<ChatView>>,
    terminals: HashMap<String, (Entity<TerminalView>, Task<()>)>,
    active: Option<String>,
    fixture_items: Vec<ChatItem>,
    options: Options,
    window: AnyWindowHandle,
    opened_first: bool,
    picker: Option<Entity<NewSession>>,
    pub(crate) draft_visit: u64, // ux-w3: a receipt belongs to one visit, including the cached landing.
    pub(crate) draft_remedy: Option<(String, Entity<NewSession>, bool)>, // ux-w3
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
    taskbar_badge: Option<(u16, bool)>,
    island: Option<AnyWindowHandle>,
    page: Page,
    preview_appearance: Option<threadterm_client::protocol::Settings>,
    settings_dialog: Option<Entity<crate::settings::Dialog>>,
    settings_closing: Option<Entity<crate::settings::Dialog>>,
    tool_panel_closing: Option<(std::time::Instant, f32, bool, u64)>,
    inbox_page: Option<Entity<InboxPage>>,
    terminals_page: Option<Entity<TerminalsPage>>,
    usage_page: Option<Entity<UsagePage>>,
    usage_project: Option<String>,
    /// A right-click menu (`shell/menus.rs`): a session's, project's or branch's, and where it opened.
    menu: Option<(MenuTarget, threadterm_mac::MenuPosition)>,
    menu_index: Option<usize>, // ux-w1
    menu_scroll: ScrollHandle,
    menu_focus: FocusHandle,
    menu_needs_focus: bool,
    menu_request: u64,
    menu_idle: Option<String>,
    /// The rename or delete dialog a menu opened.
    dialog: Option<Dialog>,
    /// Stable tab stops for generic catalogue sheets. Handoff owns its richer
    /// control set and keeps its dedicated focus cycle.
    dialog_action_focus: FocusHandle,
    dialog_cancel_focus: FocusHandle,
    dialog_primary_focus: FocusHandle,
    /// A refused menu action, shown for a few seconds.
    menu_issue: Option<String>,
    neutral_notice: bool,
    menu_issue_task: Option<Task<()>>,
    /// The 已归档 shelf: open or not, how many rows it shows, and the 撤销 notice after a settle.
    settled_open: bool,
    settled_shown: usize,
    settle_notice: Option<(Vec<String>, String)>,
    settle_notice_task: Option<Task<()>>,
    /// Automatic archiving and the way back (`settle::Upkeep`).
    upkeep: settle::Upkeep,
    progress_notice: Option<(String, String, Task<()>)>, // ux-w1
    /// The command palette (Ctrl K / 搜索), while open.
    command: Option<command::Command>,
    /// The bell's notifications popover.
    notifications_open: bool,
    /// The sidebar is hidden (the header's panel button brings it back).
    sidebar_collapsed: bool,
    /// D16 tracks a layout-only compact rail independently of the user's hide choice.
    sidebar_rail: sidebar_chrome::SidebarRailState,
    /// D19 bottom-row computer chooser.
    machine_switcher_open: bool,
    machine_switcher_anchor: mac::MenuTrigger,
    machine_switcher_selection: usize,
    machine_switcher_focus: FocusHandle,
    /// The window's root focus, so Ctrl K reaches the shell when nothing inside has focus.
    focus: FocusHandle,
    /// Header branch picker returns keyboard focus to its breadcrumb trigger.
    branch_crumb_focus: FocusHandle,
    /// ⓘ: the session details panel on the right (instead of the workbench).
    details_open: bool,
    /// 配置: the session configuration dialog.
    config: Option<details::ConfigForm>,
    /// 全屏: only the open session shows; Esc leaves.
    fullscreen: bool,
    /// 运行: the commands of the open session's project (saved, then detected), while the menu is open.
    runs: run::RunState,
    panes: workspace::Panes,
    detail_state: details::DetailState,
    catalogue_state: catalogue::CatalogueState,
    /// Native-profile directory for durable catalogue presentation choices.
    /// Fixtures deliberately leave this unset and never read or write user state.
    catalogue_preferences_root: Option<std::path::PathBuf>,
    pub(crate) recent_sessions: Vec<String>,
    mru: navigation::TabHistory,
    previous_focus: Option<WeakFocusHandle>,
    overlay_visible: bool,
    chosen_folders: HashMap<String, WbScope>,
    header_git: Option<HeaderGit>,
    header_branch: Option<header_branch::HeaderBranchMenu>,
    choosing_folder: bool,
    browser_key: Option<(scope::BrowserScope,Option<u16>)>,
    parked_browsers: HashMap<(scope::BrowserScope,Option<u16>), (Entity<Browser>, Subscription)>,
    annotation_queue: std::rc::Rc<std::cell::RefCell<AnnotationQueue>>,
    catalogue_scope: Option<WbScope>,
    catalogue_pages: overview::CataloguePages,
    /// 浏览器 (`browser.rs`): made on first use, and whether the panel shows it.
    browser: Option<(Entity<Browser>, Subscription)>,
    browser_open: bool,
    content: content::ContentState,
    overview: overview_card::OverviewState,
    editor_launcher: editor_launcher::EditorLauncher,
    drawer: terminal_drawer::DrawerState,
    sidebar_area: FocusHandle,
    chat_area: FocusHandle,
    drawer_area: FocusHandle,
    area_history: [Option<WeakFocusHandle>; 4],
    /// The window was closed to the tray (the browser's page counts as closed meanwhile).
    window_hidden: bool,
    background: background::State,
    /// Secondary text on the frame while a window picture shows (see `background::Picture::chrome_muted`).
    chrome_muted: Option<Hsla>,
    /// Where 运行 was last drawn (window coordinates): its menu opens under it.
    preview_servers: preview_servers::PreviewServers,
    run_list_focus: FocusHandle,
    run_anchor: mac::MenuTrigger,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(
        p: Palette,
        store: Entity<Store>,
        fixture_items: Vec<ChatItem>,
        options: Options,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions =
            vec![
                cx.subscribe_in(&store, window, |this, _, event: &StoreEvent, window, cx| {
                    match event {
                        StoreEvent::Changed | StoreEvent::Ready => {
                            let motion_store = this.computers.as_ref()
                                .map(|hub| hub.read(cx).local_settings_store())
                                .unwrap_or_else(|| this.store.clone());
                            let motion = crate::settings::motion::preference(&motion_store.read(cx).settings);
                            crate::settings::motion::apply(motion, cx);
                            if matches!(event, StoreEvent::Ready)
                                && let Some(client) = this.store.read(cx).client()
                            {
                                for editor in this.content.editors() {
                                    editor.update(cx, |wb, cx| wb.set_client(client.clone(), cx));
                                }
                                for review in this.content.reviews() {
                                    review.update(cx, |review, cx| review.set_client(client.clone(), cx));
                                }
                            }
                            this.sync(cx);
                            if matches!(event, StoreEvent::Ready) && this.store.read(cx).is_peer() {
                                // Output authentication is bound to the new control group after a reconnect.
                                let ids: Vec<_> = this.terminals.keys().cloned().collect();
                                for id in ids {
                                    this.bind_terminal(&id, window, cx);
                                }
                            }
                            this.open_first(window, cx);
                            if !this.options.detached
                                && !this.fixture
                                && !this.store.read(cx).is_peer()
                            {
                                this.apply_shortcuts(cx);
                                this.apply_island(cx);
                                this.apply_taskbar_badge(window, cx);
                            }
                        }
                        StoreEvent::Lease(_) => this.sync(cx),
                        StoreEvent::Runtime(event) => {
                            if event.event == "chat.item"
                                && let Some(id) = event.data["sessionId"].as_str()
                                && let Some(created_at) = event.data["item"]["createdAt"].as_str()
                            {
                                this.catalogue_state.activation_ranks.observe_item(id, created_at);
                            }
                            this.consider_turn_review(event,window,cx);
                            this.notify(event, window, cx);
                            if event.event == "state.changed" && event.data["kind"] == "git" {
                                this.invalidate_header_git(
                                    event.data["projectId"].as_str(),
                                    event.data["worktreePath"].as_str(),
                                    cx,
                                );
                            }
                            for editor in this.content.editors() {
                                editor.update(cx, |wb, cx| wb.on_runtime_event(event, cx));
                            }
                            let run = event.data["sessionId"].as_str()
                                .filter(|_| event.event == "session.status")
                                .and_then(|id| this.sessions.iter().find(|s| s.id == id && s.run.is_some()))
                                .and_then(|session| {
                                    let id = session.project_id.as_ref()?;
                                    let project = this.projects.iter().find(|project| &project.id == id)?;
                                    Some((session, project.path.as_str()))
                                });
                            for review in this.content.reviews() {
                                review.update(cx, |review, cx| review.on_runtime_event(event, run, cx));
                            }
                        }
                    }
                }),
            ];
        subscriptions.push(cx.observe_window_appearance(window, |s, _, cx| s.sync(cx)));
        subscriptions.push(cx.on_release(|shell, cx| {
            for id in shell.terminals.keys() {
                shell.store.update(cx, |store, cx| store.release(id, cx));
            }
        }));
        let fixture = options.fixture;
        let local = !options.detached && !fixture && !store.read(cx).is_peer();
        // ux-w1: connection failures can arrive without a snapshot or lease event.
        subscriptions.push(cx.observe(&store, |shell, store, cx| {
            let link = &store.read(cx).link;
            if shell.link != *link {
                shell.link = link.clone();
                cx.notify();
            }
        }));
        let owner = cx.weak_entity();
        let computers = local.then(|| {
            cx.new(|cx| crate::machines::Computers::new(store.clone(), owner, p, window, cx))
        });
        if let Some(hub) = &computers {
            subscriptions.push(cx.observe(hub, |_, _, cx| cx.notify()));
        }
        let terminal_offers =
            crate::browser::Preferences::load(store.read(cx).browser_profile_root().as_deref())
                .dev_server_offers;
        let catalogue_preferences_root = if fixture {
            None
        } else {
            // One catalogue preference set for every Shell in this native
            // installation, including peer-machine windows.
            crate::browser::native_root()
        };
        let catalogue_preferences =
            catalogue_preferences::Preferences::load(catalogue_preferences_root.as_deref());
        let recent_sessions = workbench_landing::recent_sessions(&store, fixture, cx);
        let editor_launcher=editor_launcher::EditorLauncher::load(catalogue_preferences_root.as_deref());
        let panel_state = content::ContentState::new(catalogue_preferences_root.as_deref(), cx);
        let mut this = Self {
            computers,
            machine: None,
            machine_action: None,
            project_form: None,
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
            closed_projects: catalogue_preferences
                .closed_projects
                .iter()
                .cloned()
                .collect(),
            closed_branches: catalogue_preferences
                .closed_branches
                .iter()
                .cloned()
                .collect(),
            open_folds: catalogue_preferences.open_folds.iter().cloned().collect(),
            groups: Vec::new(),
            rooms: HashMap::new(),
            tabs: Vec::new(),
            tab_close_hint_seen: false,
            views: HashMap::new(),
            terminals: HashMap::new(),
            active: None,
            fixture_items,
            options,
            window: window.window_handle(),
            opened_first: false,
            picker: None,
            draft_visit: 0,
            draft_remedy: None,
            landing: None,
            session_picker: None,
            created_notices: Vec::new(),
            pending_open: None,
            #[cfg(windows)]
            desktop: None,
            shortcuts: String::new(),
            taskbar_badge: None,
            terminal_offers,
            island: None,
            page: Page::Session,
            preview_appearance: None,
            settings_dialog: None,
            settings_closing: None,
            tool_panel_closing: None,
            inbox_page: None,
            terminals_page: None,
            usage_page: None,
            usage_project: None,
            menu: None,
            menu_index: None, // ux-w1
            menu_scroll: ScrollHandle::new(),
            menu_focus: cx.focus_handle(),
            menu_needs_focus: false,
            menu_request: 0,
            menu_idle: None,
            dialog: None,
            dialog_action_focus: cx.focus_handle().tab_stop(true),
            dialog_cancel_focus: cx.focus_handle().tab_stop(true),
            dialog_primary_focus: cx.focus_handle().tab_stop(true),
            menu_issue: None,
            neutral_notice: false,
            menu_issue_task: None,
            settled_open: catalogue_preferences.settled_open,
            // Desktop restores only the shelf disclosure; pagination starts at
            // one page in every new window.
            settled_shown: 10,
            settle_notice: None,
            settle_notice_task: None,
            upkeep: settle::Upkeep::from_saved(&catalogue_preferences.restored_at),
            progress_notice: None,
            command: None,
            notifications_open: false,
            sidebar_collapsed: false,
            sidebar_rail: Default::default(),
            machine_switcher_open: false,
            machine_switcher_anchor: mac::MenuTrigger::default(),
            machine_switcher_selection: 0,
            machine_switcher_focus: cx.focus_handle(),
            focus: cx.focus_handle(),
            branch_crumb_focus: cx.focus_handle(),
            details_open: false,
            config: None,
            fullscreen: false,
            runs: Default::default(),
            panes: workspace::Panes::new(cx),
            detail_state: Default::default(),
            catalogue_state: catalogue::CatalogueState::new(catalogue_preferences.machine("local"), cx),
            catalogue_preferences_root,
            mru: Default::default(),
            previous_focus: None,
            overlay_visible: false,
            chosen_folders: HashMap::new(),
            header_git: None,
            header_branch: None,
            choosing_folder: false,
            browser_key: None,
            parked_browsers: HashMap::new(),
            annotation_queue: Default::default(),
            catalogue_scope: None,
            catalogue_pages: Default::default(),
            browser: None,
            browser_open: false,
            recent_sessions,
            content: panel_state,
            overview: overview_card::OverviewState::new(cx),
            editor_launcher,
            drawer: Default::default(),
            sidebar_area: cx.focus_handle(),
            chat_area: cx.focus_handle(),
            drawer_area: cx.focus_handle(),
            area_history: Default::default(),
            window_hidden: false,
            background: background::State::default(),
            chrome_muted: None,
            preview_servers: Default::default(),
            run_list_focus: cx.focus_handle(),
            run_anchor: Default::default(),
            _subscriptions: subscriptions,
        };
        if local {
            this.start_desktop(window, cx);
        }
        this.sync(cx);
        if fixture {
            this.open_session(
                this.options
                    .session
                    .clone()
                    .unwrap_or_else(|| "chat-1".into()),
                window,
                cx,
            );
        } else if this.options.detached {
            this.open_first(window, cx);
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
        // ux-w4: a background launch needs a working tray icon to reopen the window.
        #[cfg(windows)]
        let tray_available = self.desktop.as_ref().is_some_and(|d| d.tray_available);
        #[cfg(not(windows))]
        let tray_available = false;
        self.window_hidden = self.options.start_in_tray && tray_available;
        #[cfg(windows)]
        if self.options.start_in_tray && !tray_available {
            desktop::show_window(window);
        }
        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            // ux-w4: preserve the tray by default. A user who disabled it can
            // quit directly by closing the main window.
            if !tray_available || !crate::desktop_preferences::Preferences::load(crate::browser::native_root().as_deref()).close_to_tray {
                cx.quit();
                return true;
            }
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
            DesktopEvent::Quit => {
                #[cfg(windows)]
                desktop::show_window(window);
                self.request_quit(window, cx);
            }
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
        let data = &event.data;
        let store = self.store.read(cx);
        let session_id = data["sessionId"].as_str().map(str::to_owned);
        let session = session_id.as_deref().and_then(|id| store.session(id));
        let progress = session.and_then(|session| catalogue_progress::followed_progress(&event.event, data, session, &store.sessions));
        let kind = match event.event.as_str() {
            "inbox.created" => data["kind"].as_str().unwrap_or_default(),
            "session.status" if progress == Some(catalogue_progress::Progress::Delivery) => "reply",
            "session.status" if progress == Some(catalogue_progress::Progress::Failure) => "error",
            _ => return,
        };
        if !matches!(kind, "approval" | "reply" | "error" | "waiting" | "quiet")
            || (kind == "quiet" && session.is_some_and(|s| s.followed)) {
            return;
        }
        let prefs = store.settings.notifications.clone().unwrap_or_default();
        let flag = |key: &str, default: bool| prefs.get(key).and_then(|v| v.as_bool()).unwrap_or(default);
        let category = if kind == "reply" { "completed" } else { "attention" };
        if !flag(category, true) { return; }
        let island_carries = flag("island", true) && !store.settings.lightweight_mode && !flag("islandToasts", false);
        #[cfg(windows)]
        let in_front = desktop::window_in_front(window);
        #[cfg(not(windows))]
        let in_front = false;
        if in_front {
            if let Some((progress, session)) = progress.zip(session) {
                self.announce_progress(session.id.clone(), session.title.clone(), progress, cx);
            }
            return;
        }
        if !flag("native", false) || (island_carries && event.event == "inbox.created") { return; }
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
            desktop.notify(&heading, progress.map(|p| p.message(zh)).unwrap_or(&body), silent, session_id);
        }
    }

    /// Copies what the window draws from the store.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        self.link = store.link.clone();
        self.projects = store.projects.clone();
        self.sessions = store.sessions.clone();
        self.catalogue_state.activation_ranks.refresh(&self.sessions);
        // ux2-b: a group.list membership change can originate in another window.
        let new_rooms: HashSet<_> = store.groups.iter().map(|g| g.id.as_str()).collect();
        let removed_rooms: Vec<_> = self.groups.iter().filter(|g| !new_rooms.contains(g.id.as_str()))
            .map(|g| g.id.clone()).chain(self.catalogue_state.rooms.entries.iter()
                .filter(|g| new_rooms.contains(g.id.as_str()) && self.groups.iter().all(|old| old.id != g.id))
                .map(|g| g.id.clone())).collect();
        self.groups = store.groups.clone();
        self.trees = store.trees.clone();
        self.visibility = store.visibility.clone();
        self.inbox = store.inbox;
        let zh = store.zh();
        if !store.is_peer() { desktop::ZH.store(zh, std::sync::atomic::Ordering::Relaxed); }
        let palette = crate::settings::theme::resolve(
            self.preview_appearance.as_ref().unwrap_or(&store.settings),
            matches!(
                cx.window_appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        );
        let loaded = store.loaded;
        if loaded && !self.fixture {
            // ux2-b: only a confirmed catalogue can invalidate a saved scope.
            if let Some(id) = self.catalogue_state.scope_project.as_deref()
                && (!self.projects.iter().any(|p| p.id == id)
                    || self.visibility.get(&("project".into(), id.to_owned())).is_some_and(|v| v != "active"))
            {
                self.set_catalogue_scope_project(None, cx);
            }
            if self.catalogue_state.rooms.hydrated {
                self.check_room_archives(removed_rooms.into_iter(), cx);
            } else {
                self.refresh_archived_rooms(cx);
            } // ux2-b
            self.zh = zh;
            self.sync_terminal_views(cx);
            if let Some((browser, _)) = &self.browser {
                browser.update(cx, |browser, cx| browser.set_language(zh, cx));
            }
            if !self.theme_forced && palette != self.p {
                self.set_palette(palette, cx);
            }
        }
        if loaded { self.reconcile_terminal_drawer(); }
        // The snapshot retains deleted session rows for history. Only a live
        // source can own an open tab or receive an annotation batch.
        let removed_sources: HashSet<_> = self.visibility.iter()
            .filter(|((kind, _), visibility)| kind == "session" && visibility.as_str() == "removed")
            .map(|((_, id), _)| id.as_str())
            .collect();
        let known: HashSet<String> = self.sessions.iter()
            .filter(|session| !removed_sources.contains(session.id.as_str()))
            .map(|session| session.id.clone())
            .chain(self.rooms.keys().cloned())
            .collect();
        if loaded && !self.fixture {
            let removed: Vec<_> = self.tabs.iter().filter(|id| !known.contains(*id)).cloned().collect();
            for id in removed {
                self.workspace_tab_closed(&id);
                if self.terminals.remove(&id).is_some() {
                    self.store.update(cx, |store, cx| store.release(&id, cx));
                }
            }
            self.tabs.retain(|id| known.contains(id));
            self.views.retain(|id, _| known.contains(id));
            self.content.retain(&known);
            self.annotation_queue.borrow_mut().retain_sources(&known);
            self.parked_browsers.retain(|(scope,_), (browser, _)| {
                let keep = scope.session_id().is_some_and(|id| known.contains(id));
                if !keep {
                    browser.update(cx, |browser, cx| browser.page_closed(true, cx));
                }
                keep
            });
            if self.browser_key.as_ref().and_then(|(scope,_)|scope.session_id()).is_some_and(|id| !known.contains(id)) {
                if let Some((browser, _)) = self.browser.take() {
                    browser.update(cx, |browser, cx| {
                        browser.page_closed(true, cx);
                        browser.show(false, true, cx);
                    });
                }
                self.browser_key = None;
                self.browser_open = false;
            }
            self.chosen_folders.retain(|id, _| known.contains(id));
            self.mru.retain(&self.tabs);
            if self.active.as_ref().is_some_and(|id| !known.contains(id)) {
                self.active = None;
                self.pending_open = self.mru.latest(&self.tabs);
                self.runs.scope_changed();
            }
        }
        self.check_draft_remedy(cx); // ux-w3
        self.settle_upkeep(cx);
        cx.notify();
    }

    /// The first time the data is in: the session asked for on the command line, or the Workbench. // parity-p4
    fn open_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opened_first || !self.store.read(cx).loaded || self.fixture {
            return;
        }
        self.opened_first = true;
        let wanted = self.options.session.clone().filter(|id| {
            self.sessions.iter().any(|s| &s.id == id)
                || id.strip_prefix("group:").is_some_and(|group| self.groups.iter().any(|g| g.id == group))
        });
        if matches!(self.machine_action, None | Some(crate::machines::Action::Open)) && let Some(id) = wanted {
            self.open_session(id, window, cx);
        } else {
            self.show_page(Page::Landing, window, cx);
        }
        match self.options.page.as_deref() {
            Some("computers") if self.computers.is_some() => self.open_settings("computers", window, cx),
            Some("settings") => self.open_settings("appearance", window, cx),
            Some("inbox") => self.show_page(Page::Inbox, window, cx),
            Some("terminals") => self.show_page(Page::Terminals, window, cx),
            Some("usage") => self.show_page(Page::Usage, window, cx),
            _ => {}
        }
    }

    fn set_palette(&mut self, p: Palette, cx: &mut Context<Self>) {
        self.p = p;
        for draft in self.picker.iter().cloned().chain(self.landing.as_ref().map(|l| l.read(cx).draft.clone())) { // ux-w3
            draft.update(cx, |d, cx| d.set_colors(p, self.zh, cx));
        }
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
        for editor in self.content.editors() {
            editor.update(cx, |wb, cx| wb.set_theme(Self::panel_theme(&p), cx));
        }
        for review in self.content.reviews() {
            review.update(cx,|view,cx|view.set_theme(Self::panel_theme(&p),cx));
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
        if let Some(page) = &self.usage_page {
            page.update(cx, |page, cx| { page.p = p; cx.notify(); });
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
        if let Some(room) = self.active.as_ref().and_then(|id| self.rooms.get(id)) {
            room.update(cx, |room, cx| room.dismiss_header_layers(cx));
        }
        let shell = cx.weak_entity();
        let store = self.store.clone();
        let computers = self.computers.clone();
        if self.previous_focus.is_none() { self.remember_focus(window, cx); }
        self.settings_dialog = Some(cx.new(|cx| crate::settings::Dialog::new(store, shell, computers, self.p, tab, window, cx)));
        cx.notify();
    }

    pub(crate) fn preview_appearance_settings(
        &mut self,
        settings: Option<threadterm_client::protocol::Settings>,
        cx: &mut Context<Self>,
    ) {
        if self.settings_dialog.is_some()
            && (settings.is_some() || self.preview_appearance.is_some())
        {
            self.preview_appearance = settings;
            self.sync(cx);
            cx.notify();
        }
    }

    pub(crate) fn present_settings_session(&mut self, id: String, cx: &mut Context<Self>) {
        self.settings_dialog = None;
        if self.preview_appearance.take().is_some() {
            self.sync(cx);
        }
        self.pending_open = Some(id);
        self.store.update(cx, |s, cx| s.reload(false, cx));
        cx.notify();
    }

    pub(crate) fn shortcut_available(&self, accelerator: &str) -> bool {
        #[cfg(windows)]
        if let Some(desktop) = &self.desktop { return desktop.shortcut_available(accelerator); }
        true
    }

    pub(crate) fn test_notification(&self, title:&str, body:&str) -> bool {
        #[cfg(windows)]
        if let Some(desktop)=&self.desktop { return desktop.notify(title,body,false,None); }
        false
    }
    pub(crate) fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let local_settings = self.computers.as_ref()
            .map(|hub| hub.read(cx).local_settings_store())
            .unwrap_or_else(|| self.store.clone());
        let duration = crate::settings::motion::preference(&local_settings.read(cx).settings)
            .duration_ms(cx.reduce_motion());
        if let Some(dialog) = self.settings_dialog.take() {
            if duration > 0 {
                // The close button, Esc and the scrim call this from inside the dialog's own listener, while the
                // dialog is being updated: a direct update here panics (re-entrant lease). Start the fade after it.
                let fading = dialog.clone();
                cx.defer(move |cx| fading.update(cx, |dialog, cx| dialog.begin_close(cx)));
                let closing_id = dialog.entity_id();
                self.settings_closing = Some(dialog);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(duration)).await;
                    let _ = this.update(cx, |shell, cx| {
                        if shell.settings_closing.as_ref().is_some_and(|dialog| dialog.entity_id() == closing_id) {
                            shell.settings_closing = None;
                            cx.notify();
                        }
                    });
                }).detach();
            }
        }
        if self.preview_appearance.take().is_some() {
            self.sync(cx);
        }
        self.restore_focus(window, cx);
        cx.notify();
    }

    pub(crate) fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let usage_open_trace = if page == Page::Usage && self.usage_page.is_none() {
            UsagePage::trace_open()
        } else {
            None
        };
        self.draft_visit += 1; // ux-w3
        let (store, p, shell) = (self.store.clone(), self.p, cx.weak_entity());
        self.picker = None;
        self.session_picker = None; // parity-p4
        match page {
            Page::Landing if self.landing.is_none() => { // ux-w3: the landing hosts the same form as the new-tab action.
                self.open_new_draft(Default::default(), window, cx);
                if let Some(draft) = self.picker.take() {
                    draft.update(cx, |d, _| d.set_embedded());
                    self.landing = Some(cx.new(|cx| workbench_landing::WorkbenchLanding::new(store, shell, p, draft, window, cx)));
                }
            }
            Page::Inbox if self.inbox_page.is_none() => self.inbox_page = Some(cx.new(|cx| InboxPage::new(store, shell, p, window, cx))), // parity-p4
            Page::Terminals if self.terminals_page.is_none() => self.terminals_page = Some(cx.new(|cx| TerminalsPage::new(store, shell, p, window, cx))), // parity-p4
            Page::Usage => {
                let project = self.usage_project.take();
                if let Some(page) = &self.usage_page {
                    page.update(cx, |page, cx| page.set_project(project, cx));
                } else {
                    self.usage_page = Some(cx.new(|cx| {
                        UsagePage::new(store, shell, p, project, usage_open_trace, window, cx)
                    }));
                }
            }
            _ => {}
        }
        self.visible_room(None, cx);
        self.header_branch = None;
        self.catalogue_scope = None;
        self.catalogue_pages.usage_parent = None;
        self.catalogue_pages.dismiss();
        self.runs.scope_changed();
        self.page = page;
        cx.notify();
    }

    pub(crate) fn show_usage_for_project(&mut self, project_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.usage_project = Some(project_id);
        self.show_page(Page::Usage, window, cx);
    }

    /// Where 运行 runs: the open session's project and worktree (or project folder).
    fn run_scope(&self) -> Option<(String, String)> {
        if self.page != Page::Session { return None; }
        if let Some(scope) = &self.catalogue_scope { // ux-w1: branch and project run menus retain their own target.
            let project = self.projects.iter().find(|p| p.id == scope.project_id)?;
            return Some((project.id.clone(), scope.worktree_path.clone().unwrap_or_else(|| project.path.clone())));
        }
        if let Some(scope) = self.group_run_scope() {
            return Some(scope);
        }
        let id = self.active.as_ref()?;
        let session = self.sessions.iter().find(|s| &s.id == id)?;
        let assigned = session.project_id.as_ref()
            .and_then(|id| self.projects.iter().find(|p| &p.id == id))
            .map(|project| (&project.id, session.worktree_path.as_ref().unwrap_or(&project.path)));
        let (project, folder) = assigned.or_else(|| {
            let choice = self.chosen_folders.get(id)?;
            let project = self.projects.iter().find(|p| p.id == choice.project_id)?;
            Some((&project.id, choice.worktree_path.as_ref().unwrap_or(&project.path)))
        })?;
        Some((project.clone(), folder.clone()))
    }

    pub fn open_session(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.draft_visit += 1; // ux-w3
        if let Some(chat) = self.active_chat() { // ux-w3: capture the outgoing tree while it is mounted.
            chat.update(cx, |chat, cx| chat.remember_chat_focus(window, cx));
        }
        if let Some(group_id) = id.strip_prefix("group:")
            && !self.rooms.contains_key(&id)
        {
            self.open_group(group_id, window, cx);
            return;
        }
        let focus_session = self.active.as_ref() != Some(&id) || self.should_focus_session(window, cx); // ux-w3
        let old_run = self.run_scope();
        self.header_branch = None;
        self.picker = None;
        self.session_picker = None;
        self.remember_session(&id, cx);
        self.catalogue_scope = None;
        self.catalogue_pages.dismiss();
        self.choosing_folder = false;
        self.visible_room(Some(&id), cx);
        self.page = Page::Session;
        self.catalogue_state.select_conversation(&id);
        if !self.tabs.contains(&id) {
            self.tabs.push(id.clone());
        }
        self.ensure_session_view(&id, window, cx);
        // The lease of a hidden tab is renewed as not visible, so the runtime may release its idle agent.
        self.prepare_workspace_activation(&id);
        let previous = self.active.replace(id.clone());
        self.mru.visit(&id);
        if previous.as_ref() != Some(&id) {
            self.previous_focus = None;
            self.overlay_visible = false;
        }
        if old_run != self.run_scope() {
            self.runs.scope_changed();
        }
        let keep_previous = previous
            .as_deref()
            .is_some_and(|id| self.pane_keeps_visible(id));
        self.store.update(cx, |store, _| {
            if let Some(previous) = previous {
                store.set_visible(&previous, keep_previous);
            }
            store.set_visible(&id, true);
        });
        self.content.finish_transition();
        self.content.restore(&id);
        self.restore_terminal_drawer_preferences();
        self.browser_open = self.panel_open() && matches!(self.selected_content(),Some(Content::Browser{..}));
        self.details_open = self.panel_open() && self.selected_content() == Some(&Content::Details);
        if self.details_open && !id.starts_with("group:") {
            self.load_documents(&id, cx);
        }
        self.sync_browser_scope(window, cx);
        if focus_session {
            self.focus_session(window, cx);
        }
        cx.notify();
    }

    // ux-w4: catalogue text matches identify a concrete chat item. Open the
    // owning session once, then let its paged transcript locate that item.
    // Later paging stays in the view and never opens a different session.
    pub(crate) fn open_session_message(
        &mut self,
        session_id: String,
        item_id: String,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_session(session_id.clone(), window, cx);
        if let Some(view) = self.views.get(&session_id).cloned() {
            view.update(cx, |view, cx| {
                view.jump_to_item(&item_id, &query, cx);
            });
        }
    }

    fn ensure_session_view(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let chat_mode = self.sessions.iter().find(|s| s.id == id).is_some_and(|s| s.mode == "chat");
        if !self.terminals.contains_key(id) && self.sessions.iter().find(|s| s.id == id).is_some_and(|s| s.mode == "terminal") {
            self.bind_terminal(id, window, cx);
        }
        if chat_mode && !self.views.contains_key(id) {
            if let Some(session) = self.sessions.iter().find(|s| s.id == id) {
                self.catalogue_state.activation_ranks.preserve(session);
            }
            let items = if self.fixture && id == "chat-1" { self.fixture_items.clone() } else { Vec::new() };
            let (p, zh, store, session) = (self.p, self.zh, self.store.clone(), id.to_owned());
            let view = cx.new(|cx| ChatView::new(session, store, items, p, zh, window, cx));
            let shell = cx.entity().downgrade();
            let panel_shell = shell.clone();
            let link_shell = shell.clone();
            let file_reference_shell = shell.clone();
            let review_shell = shell.clone(); // ux-w3
            let sign_in_shell = shell.clone(); // ux-w3
            let origin = id.to_owned(); // ux-w3
            let review_origin = origin.clone();
            let link_origin = origin.clone();
            let file_reference_origin = origin.clone();
            let open_origin = origin.clone(); // ux-w3
            view.update(cx, |view, _| {
                view.on_link = Some(std::rc::Rc::new(move |url: String, window: &mut Window, cx: &mut App| {
                    let _ = link_shell.update(cx, |shell, cx| shell.open_chat_link(&link_origin, url, window, cx)); // ux-w3
                }));
                view.on_file_reference = Some(std::rc::Rc::new(move |reference, window: &mut Window, cx: &mut App| {
                    let _ = file_reference_shell.update(cx, |shell, cx| {
                        shell.open_chat_file_reference(&file_reference_origin, reference, window, cx)
                    });
                }));
                view.on_review_turn = Some(std::rc::Rc::new(move |range, file, window, cx| { // ux2-c
                    let _ = review_shell.update(cx, |shell, cx| shell.show_turn_changes(&review_origin, range, file, window, cx));
                }));
                view.on_sign_in = Some(std::rc::Rc::new(move |window, cx| { // ux-w3
                    let _ = sign_in_shell.update(cx, |shell, cx| {
                        let Some(agent) = shell.store.read(cx).session(&origin).map(|s| s.provider.clone()) else { return };
                        shell.open_settings("agents", window, cx);
                        if let Some(dialog) = &shell.settings_dialog {
                            dialog.update(cx, |d, cx| d.sign_in_to_chat_agent(agent, cx));
                        }
                    });
                }));
                view.on_open = Some(std::rc::Rc::new(move |id: String, window: &mut Window, cx: &mut App| {
                    // ux-w3: navigation reads the old chat's focus. Finish its click listener first.
                    let shell = shell.clone();
                    let origin = open_origin.clone();
                    window.defer(cx, move |w, cx| { let _ = shell.update(cx, |s, cx| {
                        if s.page == Page::Session && s.catalogue_scope.is_none() && !s.covered()
                            && s.active.as_deref() == Some(&origin) {
                            s.open_session(id, w, cx);
                        } else {
                            s.created_notices.push((id, None));
                            cx.notify();
                        }
                    }); });
                }));
                // Opens the panel on the view; already open there, it stays open.
                view.on_panel = Some(std::rc::Rc::new(move |target: WbView, window: &mut Window, cx: &mut App| {
                    let _ = panel_shell.update(cx, |shell, cx| {
                        shell.open_surface(match target {
                            WbView::Files=>Surface::Files,
                            WbView::Search=>Surface::Search,
                            WbView::SourceControl=>Surface::Review{scope:ReviewScope::WorkingTree},
                            WbView::AgentChanges=>Surface::Review{scope:ReviewScope::ThisSession},
                        },window,cx);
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
            self.views.insert(id.to_owned(), view);
        }
    }

    // ── Workbench panel ─────────────────────────────────────────────────────────────────────────

    pub(crate) fn panel_theme(p: &Palette) -> WorkbenchTheme {
        WorkbenchTheme {
            dark: p.dark,
            background: p.editor,
            raised: p.raised,
            control: p.control,
            on_accent: p.on_accent,
            panel: p.inspector,
            text: p.text,
            muted: p.muted,
            faint: p.faint,
            border: p.border,
            search_marks: p.search_marks,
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

    fn create_workbench(
        &self,
        scope: WbScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<Workbench>, Subscription)> {
        let client = self.store.read(cx).client()?;
        let lang = if self.zh {
            WbLanguage::Chinese
        } else {
            WbLanguage::English
        };
        let theme = Self::panel_theme(&self.p);
        let workbench = cx.new(|cx| {
            let mut wb = Workbench::new(client, scope, lang, theme, window, cx);
            wb.set_strip(false, cx);
            wb
        });
        cx.observe(&workbench, |_, _, cx| cx.notify()).detach();
        let owner = self.active.clone();
        let subscription = cx.subscribe_in(
            &workbench,
            window,
            move |s, _, event: &WorkbenchEvent, window, cx| {
                if s.active != owner {
                    return;
                }
                match event {
                    // parity-p3
                    WorkbenchEvent::Closed => cx.notify(),
                    WorkbenchEvent::PanelDocumentSaved { path, clean } => {
                        s.panel_document_save_finished(path, *clean, window, cx)
                    }
                    WorkbenchEvent::PanelDocumentSaveFailed { path, message } => {
                        s.panel_document_save_failed(path, message.clone(), cx)
                    }
                    WorkbenchEvent::PreviewContentFile { path, pin, .. } => {
                        s.mirror_file_preview(path.clone(), *pin, window, cx);
                    }
                    WorkbenchEvent::OpenContentFile { path, location } => {
                        s.open_document_at(path.clone(), *location, window, cx);
                    }
                    WorkbenchEvent::OpenExternalFile { path, id } => {
                        s.open_external_document(path.clone(), id.clone(), window, cx);
                    }
                    WorkbenchEvent::OpenContentDiff { path, scope } => {
                        s.open_content(
                            Content::Diff {
                                path: path.clone(),
                                scope: scope.clone(),
                            },
                            window,
                            cx,
                        );
                    }
                    WorkbenchEvent::Compose { session_id, text } => {
                        // parity-p3
                        s.open_session(session_id.clone(), window, cx); // parity-p3
                        if let Some(chat) = s.views.get(session_id) {
                            Workbench::append_draft(
                                &chat.read(cx).composer().clone(),
                                text,
                                window,
                                cx,
                            );
                        } // parity-p3
                    }
                    WorkbenchEvent::AttachFileContext {
                        session_id,
                        context,
                    } => {
                        // parity-p3
                        s.open_session(session_id.clone(), window, cx);
                        if let Some(chat) = s.views.get(session_id) {
                            chat.update(cx, |chat, cx| chat.attach_file_context(context.clone(), cx));
                        }
                    }
                    WorkbenchEvent::PreviewAddress(url) => s.preview_web(url.clone(), window, cx), // parity-p3
                }
            },
        );
        Some((workbench, subscription))
    }

    pub(super) fn open_session_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.active.clone() else { return };
        if self.page != Page::Session || self.catalogue_scope.is_some() {
            self.open_session(session, window, cx);
        }
        self.open_surface(Surface::Browser {service:None},window,cx);
    }

    fn preview_service(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = url::Url::parse(&url)
            .ok()
            .and_then(|u| u.port_or_known_default())
        else {
            return;
        };
        self.open_surface(
            Surface::Browser {
                service: Some(port),
            },
            window,
            cx,
        );
    }

    fn selected_browser_service(&self) -> Option<u16> {
        if let Some(Content::Browser { service }) = self.selected_content() {
            *service
        } else {
            self.session_content().and_then(|s| s.recent_browser)
        }
    }

    fn browser_for_service(&self, service: Option<u16>, cx: &App) -> Option<&Entity<Browser>> {
        let key = (self.browser_scope(cx), service);
        if self.browser_key.as_ref() == Some(&key) {
            self.browser.as_ref().map(|(b, _)| b)
        } else {
            self.parked_browsers.get(&key).map(|(b, _)| b)
        }
    }

    fn panel_browser_url(&self, service: Option<u16>, cx: &App) -> Option<String> {
        self.browser_for_service(service, cx)?
            .read(cx)
            .tab_url()
            .map(str::to_owned)
    }

    fn close_browser_page(&mut self, service: Option<u16>, cx: &mut Context<Self>) {
        let key = (self.browser_scope(cx), service);
        let removed = if self.browser_key.as_ref() == Some(&key) {
            self.browser_key = None;
            self.browser.take()
        } else {
            self.parked_browsers.remove(&key)
        };
        if let Some((b, _)) = removed {
            b.update(cx, |b, cx| {
                b.page_closed(false, cx);
                b.set_retained(false, cx);
                b.show(false, true, cx);
            });
        }
    }

    fn shortcut_belongs_to_control(&self, window: &Window, cx: &App) -> bool {
        navigation::input_context(&window.context_stack())
            || self.browser.as_ref().is_some_and(|(browser, _)| browser.read(cx).page_has_focus())
    }

    pub(crate) fn set_terminal_offers(&mut self, on: bool, cx: &mut Context<Self>) {
        self.terminal_offers = on;
        self.sync_terminal_views(cx);
    }

    fn sync_terminal_views(&self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let completion = store.settings.extra.get("terminalCompatibility").is_some_and(|v| v["aiCompletionHints"] == true);
        let offers = self.terminal_offers && !store.is_peer();
        for (id, (view, _)) in &self.terminals {
            let session = self.sessions.iter().find(|s| &s.id == id);
            let supported = session.is_some_and(|s| matches!(s.provider.as_str(), "codex" | "claude" | "kimi" | "gemini" | "opencode"));
            view.update(cx, |view, cx| {
                if let Some(session) = session {
                    view.update_session(session, self.zh, cx);
                }
                view.set_hints(completion && supported, offers, self.zh, cx);
            });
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
            let source = self.browser_source_line(cx);
            let feedback = self.active_chat().is_some();
            browser.update(cx, |browser, cx| {
                browser.set_source(source, cx);
                browser.set_feedback_enabled(feedback, cx);
            });
            return browser.clone();
        }
        let service=self.selected_browser_service();
        let scope = (self.browser_scope(cx),service);
        if let Some((browser, subscription)) = self.parked_browsers.remove(&scope) {
            let source = self.browser_source_line(cx);
            let feedback = self.active_chat().is_some();
            browser.update(cx, |b, cx| {
                b.set_theme(self.p, cx);
                b.set_language(self.zh, cx);
                b.set_source(source, cx);
                b.set_feedback_enabled(feedback, cx);
            });
            self.browser_key = Some(scope);
            self.browser = Some((browser.clone(), subscription));
            return browser;
        }
        let (p, zh) = (self.p, self.zh);
        let root = self.store.read(cx).browser_profile_root();
        let source_session_id = scope.0.session_id().unwrap_or_default().to_owned();
        let queue = self.annotation_queue.clone();
        let browser = cx.new(|cx| Browser::new(p, zh, root, source_session_id, queue, window, cx));
        let store = self.store.clone();
        browser.update(cx, |browser, cx| {
            browser.bind_browser_agent(store, cx);
            browser.set_retained(true, cx);
        });
        let source = self.browser_source_line(cx);
        let feedback = self.active_chat().is_some();
        browser.update(cx, |browser, cx| {
            browser.set_source(source, cx);
            browser.set_feedback_enabled(feedback, cx);
        });
        if let Some(port)=service {
            let url=self.folder_preview_urls().into_iter().find(|s|url::Url::parse(s).ok().and_then(|u|u.port_or_known_default())==Some(port))
                .unwrap_or_else(||format!("http://localhost:{port}"));
            browser.update(cx,|b,cx|b.navigate(url,window,cx));
        }
        let subscription = cx.subscribe_in(
            &browser,
            window,
            |shell, browser, event: &BrowserEvent, window, cx| {
                shell.handle_browser_event(&browser, event, window, cx);
            },
        );
        self.browser_key = Some(scope);
        self.browser = Some((browser.clone(), subscription));
        browser
    }

    /// A web link clicked in a chat: shown in the panel's browser.
    pub fn open_link(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        if crate::browser::Preferences::load(self.store.read(cx).browser_profile_root().as_deref()).link_target == "system" { cx.open_url(&url); return; }
        self.preview_web(url,window,cx);
    }
    fn preview_web(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let origin = crate::browser::web_origin(&url);
        let matching_tab = origin.as_ref().and_then(|origin| {
            self.session_content()?.items.iter().find_map(|tab| {
                let Content::Browser { service } = tab else { return None };
                (self.browser_for_service(*service, cx)?.read(cx).origin().as_ref() == Some(origin))
                    .then_some(*service)
            })
        });
        let service = matching_tab.unwrap_or_else(|| {
            self.folder_preview_urls().iter().find_map(|service| {
                let address = url::Url::parse(service).ok()?;
                (Some(address.origin()) == origin).then(|| address.port_or_known_default()).flatten()
            })
        });
        self.open_content(Content::Browser { service }, window, cx);
        if let Some((browser, _)) = &self.browser && browser.read(cx).tab_url() != Some(&url) {
            browser.update(cx, |browser, cx| browser.navigate(url, window, cx));
        }
    }

    /// One of the shell's popovers, menus or dialogs is open. The browser's page (a child window, drawn above GPUI)
    /// hides meanwhile, or it would cover them.
    fn covered(&self) -> bool {
        self.settings_dialog.is_some() || self.menu.is_some() || self.machine_switcher_open
            || self.catalogue_pages.covered()
            || self.dialog.is_some()
            || self.notifications_open || self.catalogue_state.scope_open || self.catalogue_state.room_menu.is_some() // ux2-b
            || self.command.is_some()
            || self.header_branch.is_some()
            || self.overview_overlay_open()
            || self.content.menu_open || self.content.tab_menu.is_some() || self.content.dirty_close.is_some()
            || self.config.is_some()
            || self.runs.covered() || self.panes.covered()
            || self.session_picker.is_some() // parity-p4
            || self.picker.is_some()
            || self.project_form.is_some()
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
        let ended = session.clone();
        let view = cx.new(|cx| TerminalView::new(session.clone(), client, endpoint, std::sync::Arc::new(TermHost(tx)), theme, window, cx));
        cx.subscribe_in(&view,window,move |s,_,event:&threadterm_terminal::TerminalEvent,w,cx|match event {
            threadterm_terminal::TerminalEvent::OpenLink(url)=>s.open_link(url.clone(),w,cx),
            threadterm_terminal::TerminalEvent::PreviewServer(url)=>s.preview_web(url.clone(),w,cx),
            threadterm_terminal::TerminalEvent::Resumed(live) => { s.store.update(cx, |store, cx| { if let Some(old) = store.sessions.iter_mut().find(|old| old.id == live.id) { *old = live.clone(); } store.reload_soon(cx); }); cx.notify(); } // parity-p3
            threadterm_terminal::TerminalEvent::Reran(new) => { s.store.update(cx, |store, cx| { if store.session(&new.id).is_none() { store.sessions.push(new.clone()); } store.reload_soon(cx); }); s.rerun_in_place(&ended, new.id.clone(), w, cx); } // parity-p3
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
        self.sync_terminal_views(cx);
    }

    fn close_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tabs.iter().position(|tab| tab == id) else { return };
        self.note_background_session_hint(id, cx);
        let was_active = self.active.as_deref() == Some(id) && self.page == Page::Session && self.catalogue_scope.is_none(); // ux-w3
        self.tabs.remove(at);
        self.workspace_tab_closed(id);
        self.mru.remove(id);
        // Dropping the view releases its lease (ChatView's release hook); a terminal's is released here.
        self.rooms.remove(id);
        self.views.remove(id);
        if self.terminals.remove(id).is_some() {
            self.store.update(cx, |store, cx| store.release(id, cx));
        }
        if self.active.as_deref() == Some(id) {
            self.active = None;
            if let Some(next) = self.mru.latest(&self.tabs) {
                self.open_session(next, window, cx);
            } else {
                self.runs.scope_changed();
                self.details_open=false;
                self.browser_open=false;
                self.go_home(window, cx);
                self.focus.focus(window,cx);
            }
        }
        self.finish_draft_remedy(id, was_active, cx); // ux-w3
        cx.notify();
    }

    fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_session_in_scope(window, cx); // parity-p4
    }

    pub fn close_picker(&mut self, cx: &mut Context<Self>) {
        self.draft_visit += 1; // ux-w3
        self.picker = None;
        cx.notify();
    }

    /// "Run again" on an ended terminal starts a new session with the same launch (#84). It takes the ended one's
    /// place: its workspace tab, or its panel and drawer entries, instead of opening beside it. The ended session
    /// stays in the session list.
    fn rerun_in_place(&mut self, ended: &str, new: String, window: &mut Window, cx: &mut Context<Self>) {
        self.sync(cx);
        let mut replaced = false;
        if let Some(at) = self.tabs.iter().position(|tab| tab == ended) {
            if !self.tabs.contains(&new) {
                self.tabs.insert(at, new.clone());
            }
            self.open_session(new.clone(), window, cx);
            self.close_tab(ended, window, cx);
            replaced = true;
        }
        if self.content.replace_terminal(ended, &new) {
            if self.terminals.remove(ended).is_some() {
                self.store.update(cx, |store, cx| store.release(ended, cx));
            }
            replaced = true;
        }
        if replaced {
            cx.notify();
        } else {
            self.created(new, cx);
        }
    }

    /// A session was created: show it.
    pub fn created(&mut self, id: String, cx: &mut Context<Self>) {
        self.picker = None;
        self.sync(cx);
        self.pending_open = Some(id);
        cx.notify();
    }

    fn active_project(&self) -> Option<String> {
        self.active.as_ref().and_then(|id| self.sessions.iter().find(|s| &s.id == id)).and_then(|s| s.project_id.clone())
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The task island reads which session the main window shows (#83); no notification, nothing renders from it.
        let shown = (self.page == Page::Session && self.catalogue_scope.is_none()).then(|| self.active.clone()).flatten();
        if self.store.read(cx).shown_session != shown {
            self.store.update(cx, |store, _| store.shown_session = shown);
        }
        if self.page != Page::Usage || self.catalogue_scope.is_some() {
            self.usage_page.take();
            self.usage_project = None;
        }
        if self.opened_first
            && let Some(action) = self.machine_action.take()
        {
            match action {
                crate::machines::Action::Open => (),
                crate::machines::Action::Session(id) => self.open_session(id, window, cx),
                crate::machines::Action::LinkedSession { id, title, request_id, machine_id } =>
                    self.open_linked_session(id, title, request_id, machine_id, window, cx),
                crate::machines::Action::New(project, path) => {
                    self.open_new_draft(crate::new_session::DraftScope { // ux-w3
                        project_id: project, worktree_path: path, ..Default::default()
                    }, window, cx);
                }
                crate::machines::Action::Draft(scope, text) => { // ux-w3
                    self.open_new_draft(scope, window, cx);
                    if let Some(form) = &self.picker {
                        form.update(cx, |d, _| d.set_initial_text(text));
                    }
                }
                crate::machines::Action::AddProject => {
                    let shell = cx.weak_entity();
                    self.project_form = Some(cx.new(|cx| {
                        crate::machines::ProjectForm::new(
                            self.store.clone(),
                            shell,
                            self.p,
                            window,
                            cx,
                        )
                    }));
                }
            }
        }
        if let Some(id) = self.pending_open.take() {
            self.open_session(id, window, cx);
        }
        self.sync_header_git(cx);
        self.sync_default_run(cx);
        self.sync_terminal_preview_servers(cx);
        self.sync_browser_scope(window, cx);
        self.update_overlay_focus(window, cx);
        if std::mem::take(&mut self.menu_needs_focus) { self.menu_focus.focus(window, cx); } // ux-w1
        let p = self.p;
        let session = self
            .active
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|s| &s.id == id))
            .cloned();
        let viewport = f32::from(window.viewport_size().width);
        let height = f32::from(window.viewport_size().height);
        self.update_sidebar_rail((viewport - 244.).max(1.));
        let workspace_width = (viewport - self.catalog_sidebar_width()).max(1.);
        let page: Option<AnyElement> =
            self.render_catalogue_scope(workspace_width, window, cx).or_else(|| match self.page {
                Page::Landing => self.landing.clone().map(IntoElement::into_any_element),
                Page::Session => self
                    .active
                    .as_ref()
                    .and_then(|id| self.rooms.get(id))
                    .map(|room| room.clone().into_any_element()),
                Page::Inbox => self.inbox_page.clone().map(|v| v.into_any_element()),
                Page::Terminals => self.terminals_page.clone().map(|v| v.into_any_element()),
                Page::Usage => self.usage_page.clone().map(|v| v.into_any_element()),
            });
        let terminal = self
            .active
            .as_ref()
            .and_then(|id| self.terminals.get(id))
            .map(|(view, _)| view.clone());
        // 待处理, 所有终端, 设置 and 电脑 replace the session area (`App.tsx` routes): no tabs, tools or side panel.
        let on_session = self.page == Page::Session && self.catalogue_scope.is_none();
        let catalog_page = matches!(self.page, Page::Inbox | Page::Terminals | Page::Usage);
        self.begin_terminal_mount_pass();
        if on_session && !self.fullscreen {self.prepare_terminal_drawer(window,cx);}
        let settings = self
            .preview_appearance
            .clone()
            .unwrap_or_else(|| self.store.read(cx).settings.clone());
        let motion_store = self.computers.as_ref()
            .map(|hub| hub.read(cx).local_settings_store())
            .unwrap_or_else(|| self.store.clone());
        let motion_preference = crate::settings::motion::preference(&motion_store.read(cx).settings);
        let motion_duration = motion_preference.duration_ms(cx.reduce_motion());
        let motion_travel = motion_preference.has_travel(cx.reduce_motion());
        let picture = self
            .background
            .resolve(&settings, p, window.viewport_size(), cx);
        self.chrome_muted = picture.as_ref().map(background::Picture::chrome_muted);
        let show_panel = on_session && !self.fullscreen && self.panel_open();
        let sheet = viewport <= 980.;
        let frame_radius = frame::paint_radius(window);
        frame::sync_corners(window, cx);
        let modal_panel = show_panel && sheet && !self.session_content().is_some_and(|s| s.maximized);
        let width = self.panel_width(viewport, workspace_width);
        let maximized = show_panel && self.session_content().is_some_and(|s| s.maximized);
        let chat_width = if show_panel && (!sheet || maximized) {
            workspace_width - width
        } else {
            workspace_width
        };
        let body_height = (height - SESSION_HEADER_HEIGHT - SESSION_TAB_BAR_HEIGHT).max(0.);
        let drawer_height = if self.drawer_visible() {
            self.drawer_height(body_height)
        } else {
            0.
        };
        let inline_overview = self.layout_overview(chat_width, body_height - drawer_height - 24.);
        let mut side = if show_panel {
            self.render_content(width, window, cx, picture.as_ref(), modal_panel)
        } else {
            None
        };
        self.sync_drawer_leases(
            show_panel,
            on_session && !self.fullscreen && !maximized && self.drawer_visible(),
            cx,
        );
        let covered = self.covered() || self.fullscreen || self.content.drag.is_some();
        if let Some((browser, _)) = &self.browser {
            let open =
                self.browser_open && show_panel && !self.window_hidden;
            let source = self.browser_source_line(cx);
            let servers = self.folder_preview_urls();

            let feedback_enabled = self.active_chat().is_some();
            browser.update(cx, |browser, cx| {
                browser.set_browser_agent_width(width, cx);
                browser.set_source(source, cx);
                browser.set_project_preview_urls(servers, cx);
                browser.set_standalone_toolbar(false, cx);
                browser.set_feedback_enabled(feedback_enabled, cx);
                browser.show(open, covered, cx);
            });
        }
        let tab_room = chat_width;
        let body: AnyElement = if let Some(page) = page {page}
        else if !self.fullscreen && self.active.as_deref().is_some_and(|id| self.terminal_hosted_in_tool(id)) && terminal.is_some() {
            let title=if self.zh {"在会话中显示终端"}else{"Show terminal in session"};
            div().size_full().flex().items_center().justify_center()
                .child(mac::style_button(gpui_kit::base::Button::new("return-terminal").accessibility_label(title),
                    p.into(), mac::ButtonKind::Default).child(title)
                    .on_click(cx.listener(|s,_,w,cx|{
                        if s.panel_open() && matches!(s.selected_content(),Some(Content::Terminal{session_id}) if session_id==&s.active) {s.toggle_right_panel(w,cx);}
                        if s.drawer_visible(){s.toggle_terminal_drawer(w,cx);}
                        s.focus_session(w,cx);
                    }))).into_any_element()
        } else if let Some(terminal) = terminal {
            let id = self.active.clone().unwrap_or_default();
            let ended = session.as_ref().is_some_and(|s| s.read_only || !matches!(s.status.as_str(), "starting" | "running" | "idle" | "waiting")); // parity-p3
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
                                    .bg(p.fill_hover)
                                    .hover(move |s| s.bg(p.fill_selected))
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
        let menu = self.room_menu(cx).or_else(|| self.render_menu(window, cx)); // ux2-b
        let dialog = self.render_dialog(window, cx);
        let issue = self.render_issue();
        let primary = if on_session {
            self.workspace_body(body, window, cx)
        } else {
            body
        };
        let mut card = if on_session && !self.fullscreen && !maximized {
            self.render_overview_card(window, cx)
        } else {
            None
        };
        let popover = if !inline_overview { card.take() } else { None };
        let tab_row = !self.fullscreen && on_session && !modal_panel;
        let chat_column = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            // Over a window picture the chat page and its active tab are one translucent sheet, painted under them.
            .when(picture.is_some() && on_session && !modal_panel, |column| {
                column.child(self.picture_sheet(tab_room, tab_row))
            })
            .when(tab_row, |column| {
                column.child(self.tab_bar(tab_room, picture.is_some(), cx))
            })
            .when(!modal_panel, |column| column.child(
                div()
                    .id("workspace-chat-area")
                    .track_focus(&self.chat_area)
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .size_full()
                            .when(inline_overview && on_session && !self.fullscreen, |body| {
                                body.pr(px(324.))
                            })
                            .child(primary),
                    )
                    .when_some(card, |body, card| body.child(card)),
            ))
            .when_some(
                if on_session && !self.fullscreen && !modal_panel {
                    self.render_terminal_drawer(body_height, cx)
                } else {
                    None
                },
                |col, drawer| {
                    col.child(
                        div()
                            .id("workspace-drawer-area")
                            .track_focus(&self.drawer_area)
                            .flex_none()
                            .child(drawer),
                    )
                },
            );
        let sheet_content = if sheet && !maximized {
            side.take()
        } else {
            None
        };
        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .when(!maximized, |row| row.child(chat_column))
            .when_some(side, |row, side| {
                let panel = div()
                    .relative()
                    .flex_none()
                    .h_full()
                    .w(px(width))
                    .child(side)
                    .when(!maximized, |panel| {
                        panel.child(self.content_divider(viewport, workspace_width, cx))
                    });
                row.child(crate::settings::motion::animate("tool-panel-docked-open", panel,
                    motion_duration, |panel, progress| panel.opacity(progress)))
            });
        let root = self.track_content_drag(div(), viewport, workspace_width, cx);
        self.track_drawer_resize(root,body_height,cx)
            .key_context(if self.dialog.is_some() { "ThreadTerm CatalogueSheet" } else { "ThreadTerm" })
            .relative()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.remember_focus(window, cx);
                if this.catalogue_page_overlay_key(event, window, cx) { return; }
                if this.room_menu_key(event, window, cx) { return; } // ux2-b
                if !this.covered() && this.browser_escape_shortcut(event, window, cx) { return; }
                if this.panel_layout_shortcut(event,window,cx) {return;}
                if this.catalogue_menu_key(event, window, cx) { return; } // ux-w1
                if !this.covered() && event.keystroke.key == "left"
                    && event.keystroke.modifiers == Modifiers::alt()
                    && !this.shortcut_belongs_to_control(window, cx)
                {
                    this.go_back(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if !this.covered() && this.entry_shortcut(event, window, cx) { return; } // ux-w1
                let key = event.keystroke.key.as_str();
                if this.handle_machine_switcher_key(key, window, cx) { cx.stop_propagation(); return; }
                if key == "escape" && this.config.as_ref().is_some_and(|form| !form.busy()) {
                    this.config = None;
                    this.restore_focus(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if key == "escape" && this.catalogue_state.scope_open {
                    this.catalogue_state.scope_open = false;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if key == "escape" && this.fullscreen && !this.covered()
                    && !this.shortcut_belongs_to_control(window, cx)
                {
                    this.fullscreen = false;
                    this.panes.leave_fullscreen();
                    this.focus_session(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "tab"
                    && event.keystroke.modifiers.control
                    && !this.covered()
                    && !this.shortcut_belongs_to_control(window, cx)
                {
                    this.cycle_tab(event.keystroke.modifiers.shift, window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, _, _| {
                if !e.modifiers.control {
                    this.mru.finish_cycle();
                }
            }))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, window, cx| {
                if s.page == Page::Session && s.catalogue_scope.is_none() && !s.covered()
                    && let Some(shortcut) = navigation::session_shortcut(&event.keystroke, s.shortcut_belongs_to_control(window, cx))
                {
                    use navigation::SessionShortcut;
                    match shortcut {
                        SessionShortcut::Browser => s.open_session_browser(window, cx),
                        SessionShortcut::Run => s.shortcut_run(window, cx),
                        SessionShortcut::Restart => s.shortcut_restart_run(cx),
                        SessionShortcut::Stop => s.shortcut_stop_run(cx),
                    }
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key != "escape" || s.settings_dialog.is_some() || s.session_picker.is_some() {
                    return;
                }
                if s.project_form.take().is_some() {
                    if let Some(form) = s.visible_draft(cx) {
                        form.update(cx, |draft, cx| draft.focus_project(window, cx));
                    }
                    cx.stop_propagation();
                    cx.notify();
                } else if s.picker.is_some() {
                    s.close_picker(cx);
                    cx.stop_propagation();
                } else if !event.is_held && !event.keystroke.modifiers.control
                    && s.dismiss_panel_layer(window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .font(crate::ui_font())
            .text_color(p.text)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OpenCommand, window, cx| { // ux-w4
                if this.covered() || this.shortcut_belongs_to_control(window, cx) {
                    cx.propagate();
                } else {
                    this.open_command(window, cx);
                }
            }))
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.remember_focus(window, cx);
                if let Some((browser, _)) = &this.browser {
                    browser.read(cx).take_keyboard();
                }
            }))
            .child(
                mac::edge_fill(div(), frame_radius, 0., mac::Edge::All)
                    .relative()
                    .size_full()
                    .flex()
                    .bg(p.bg)
                    .when_some(picture.as_ref(), |root, picture| root.child(picture.window()))
                    .when(!self.fullscreen, |root| {
                        let sidebar = if modal_panel {
                            // The placeholder beside a panel sheet keeps the frame's frost over a picture.
                            div()
                                .w(px(self.catalog_sidebar_width()))
                                .h_full()
                                .relative()
                                .when(picture.is_none(), |column| column.bg(p.sidebar))
                                .when_some(picture.as_ref(), |column, picture| {
                                    column.child(picture.frost(Pixels::ZERO))
                                })
                                .when(!self.sidebar_is_rail(), |column| {
                                    column.child(self.render_sidebar_top(cx))
                                }).into_any_element()
                        } else if self.sidebar_is_rail() {
                            self.render_sidebar_rail(cx, picture.as_ref()).into_any_element()
                        } else {
                            self.sidebar(window, cx, picture.as_ref())
                        };
                        let sidebar = div().id("workspace-sidebar-area")
                            .track_focus(&self.sidebar_area).flex_none().h_full().child(sidebar);
                        root.child(crate::settings::motion::animate(
                            ("workspace-sidebar-motion", usize::from(self.sidebar_is_rail())),
                            sidebar,
                            motion_duration,
                            move |sidebar, progress| {
                                let x = if motion_travel { -12. * (1. - progress) } else { 0. };
                                sidebar.opacity(progress).relative().left(px(x))
                            },
                        ))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .when(!self.fullscreen && !catalog_page, |el| {
                                el.child(self.header(session.as_ref(), window, cx, picture.is_some()))
                            })
                            .child(body),
                    )
                    .when_some(self.tool_panel_closing.filter(|_| on_session && !show_panel && motion_duration > 0), |root, (_, width, sheet, duration)| {
                        let tokens: mac::Tokens = p.into();
                        let panel = div()
                            .absolute().top(px(if sheet { mac::SHEET_TOP } else { SESSION_HEADER_HEIGHT }))
                            .right(px(if sheet { 8. } else { 0. }))
                            .bottom(px(if sheet { 8. } else { 0. }))
                            .w(px(width))
                            .bg(p.inspector)
                            .border_l_1().border_color(tokens.hairline());
                        root.child(crate::fade_overlay_out("tool-panel-close", panel, duration))
                    })
                    .when_some(sheet_content, |root, side| {
                        let t = p.into();
                        let title = if self.zh { "右侧面板" } else { "Workspace panel" };
                        root.child(
                            div().absolute().top(px(SESSION_HEADER_HEIGHT)).right_0().left_0().bottom_0()
                                .child(mac::scrim().id("panel-backdrop").bg(p.bg.blend(black().opacity(0.12))).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|s, _, w, cx| {
                                        s.toggle_right_panel(w, cx);
                                        cx.stop_propagation();
                                    }),
                                ))
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(mac::SHEET_TOP - SESSION_HEADER_HEIGHT))
                                        .right(px(8.))
                                        .bottom(px(8.))
                                        .w(px(width))
                                        .child(mac::sheet_slide_with_duration(
                                            "right-panel-slide",
                                            mac::dialog("right-panel-sheet", title, t)
                                                .accessibility_id("right-panel-sheet")
                                                .size_full()
                                                .overflow_hidden()
                                                .child(side),
                                            motion_duration,
                                            motion_travel,
                                        )),
                                ),
                        )
                    })
                    .when_some(popover,|root,card|root
                        .child(div().id("overview-dismiss").absolute().top(px(SESSION_HEADER_HEIGHT)).right_0().left_0().bottom_0()
                            .occlude().on_mouse_down(MouseButton::Left,cx.listener(|s,_,w,cx|{
                                s.dismiss_overview_popover();s.focus_session(w,cx);cx.notify();cx.stop_propagation();
                            })))
                        .child(div().absolute().top(px(SESSION_HEADER_HEIGHT-8.))
                            .right(px(200.)).w(px(304.)).bottom_0().child(card))),
            )
            .when_some(menu, |this, menu| this.child(menu))
            .when_some(self.render_catalogue_page_overlay(window, cx), |this, overlay| this.child(overlay))
            .when_some(dialog, |this, dialog| this.child(dialog))
            .when_some(self.render_dirty_panel_close(cx), |root, dialog| root.child(dialog))
            .when_some(self.render_notifications(cx), |this, popover| {
                this.child(popover)
            })
            .when_some(self.render_command(window, cx), |this, command| {
                this.child(command)
            })
            .when_some(self.render_config(window, cx), |this, config| this.child(config))
            .when_some(self.render_progress(cx), |el, notice| el.child(notice)) // ux-w1
            .when_some(self.render_settle_notice(cx), |el, notice| el.child(notice))
            .when_some(issue, |this, issue| this.child(issue))
            .when_some(self.render_workspace_menu(window, cx), |this, menu| {
                this.child(menu)
            })
            .when_some(self.render_header_branch_menu(window, cx), |root, menu| {
                root.child(menu)
            })
            .when_some(self.render_run_editor(window, cx), |this, editor| {
                this.child(editor)
            })
            .when_some(self.render_run_menu(window, cx), |this, menu| {
                this.child(menu)
            })
            .when_some(
                self.picker.clone(),
                |this, picker| {
                    this.child(
                        threadterm_mac::scrim()
                            .id("picker-scrim")
                            .flex()
                            .justify_center()
                            .items_start()
                            .pt(px(threadterm_mac::SHEET_TOP))
                            .on_click(cx.listener(|this, _, _, cx| this.close_picker(cx)))
                            .child(
                                threadterm_mac::sheet_slide("new-session-sheet-in", div()
                                    .id("picker")
                                    .on_click(|_, _, cx| cx.stop_propagation())
                                    .child(picker)),
                            ),
                    )
                },
            )
            .when_some(self.render_session_picker(window, cx), |root, picker| {
                root.child(picker)
            }) // parity-p4
            .when_some(self.project_form.clone(), |this, form| {
                this.child(crate::machines::project_overlay(form, cx))
            })
            .when_some(self.settings_closing.clone(), |root, dialog| {
                root.child(dialog)
            })
            .when_some(self.settings_dialog.clone(), |root, dialog| {
                root.child(dialog)
            })
            .when_some(self.computers.clone().filter(|_| self.machine.is_none())
                .and_then(|hub| crate::machines::handoff::render_notices(hub, self.p, cx)), |root, notices| root.child(notices))
            .when_some(self.created_notice(cx), |root, notice| root.child(notice)) // parity-p4
            .when(!self.fullscreen, |root| {
                root.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .h(px(mac::CAPTION_SIZE))
                        .child(header::caption_controls(self.p, self.zh, frame_radius, window)),
                )
            })
    }
}

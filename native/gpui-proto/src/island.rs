//! `--island`: the task island (任务岛) as a native window — pilot B.
//!
//! A borderless, always-on-top tool window at the top centre of the primary screen. It never takes focus: the window
//! has `WS_EX_NOACTIVATE`, and a subclass answers `WM_MOUSEACTIVATE` with `MA_NOACTIVATE` (GPUI's own handler would
//! activate it). Instead of a transparent overlay with a global mouse hook for click-through (the Electron island's
//! design, which made the cursor stutter on 11-25), the window has a fixed size (the largest panel) and a window
//! region shaped like what it shows: the pill, or the open panel. Clicks outside the region go to the windows below,
//! decided by the system, with no hook and no polling.
//!
//! Behaviour follows `desktop/src/taskIslandModel.ts` and the owner's 11-16 design: it shows running and
//! waiting-for-approval sessions while ThreadTerm is not in front and no full-screen app runs; it hides when nothing is
//! live; a click opens the panel, leaving it closes after 1.4 s; 查看 asks the runtime to present the session
//! (`session.present`), which the desktop app answers by opening it.
//!
//! `--island-demo` feeds three synthetic sessions instead of the runtime's, to judge the look, focus and idle cost.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::StreamExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::{CatalogVisibility, Project, Session, SessionActivity, Snapshot};
use threadterm_client::{Client, Endpoint, Incoming};

use crate::palette::Palette;
use crate::widgets_status::StatusWord;
use crate::tile;

const PILL_HEIGHT: f32 = 36.;
const TOP: f32 = 8.;
const PANEL_WIDTH: f32 = 420.;
const ROW_HEIGHT: f32 = 52.;
const MAX_ROWS: usize = 5;
/// The window: the largest panel. What is drawn sits at its top centre.
const WINDOW: (f32, f32) = (PANEL_WIDTH, 58. + MAX_ROWS as f32 * ROW_HEIGHT + 14.);

#[derive(Clone, Copy, PartialEq)]
enum Live {
    Running,
    Approval,
    /// A turn the island showed working ended with a reply (`inbox.created` kind `reply`) or an error. It stays until
    /// it has been seen (#83): see `Island::finished`.
    Done,
    Failed,
}

impl Live {
    fn status(self, session_status: Option<&str>) -> StatusWord {
        match self {
            Self::Running => StatusWord::Working,
            Self::Approval => StatusWord::Answer,
            Self::Done => StatusWord::Ended,
            Self::Failed if session_status == Some("interrupted") => StatusWord::Interrupted,
            Self::Failed => StatusWord::Error,
        }
    }
}

fn island_provider_name(id: &str) -> &str {
    match id {
        "claude" => "Claude",
        "kimi" => "Kimi",
        "gemini" => "Gemini",
        "grok" => "Grok",
        _ => crate::tiles::usage_provider_name(id),
    }
}

/// How long the panel stays open on its own for a new finished card and an approval (`taskIsland.ts`, alert on: 5.2 s;
/// alertHold 5.5). The card itself stays until seen.
const ANNOUNCE: Duration = Duration::from_millis(5200);
const APPROVAL_HOLD: Duration = Duration::from_millis(5500);
/// How long a panel the user opened waits after the pointer has left it (#86): the desktop island's leave delay.
const AWAY_CLOSE: Duration = Duration::from_millis(1500);

struct Finished {
    item: Item,
    /// The session has read as idle since the card was made. The reply notice comes while its activity still says
    /// running, so only work after that (a reply) puts the card away.
    settled: bool,
    /// An error's `inbox.created` notice, read elsewhere (待处理) to clear it. A reply's notice is born read: none.
    inbox_id: Option<String>,
}

/// When the island started showing `id` working, if it did: live now, or stopped at most `RECENT` ago (#83). Older
/// entries are dropped on the way.
fn shown_working(
    live: &HashMap<String, SystemTime>,
    ended: &mut HashMap<String, (SystemTime, std::time::Instant)>,
    id: &str,
    now: std::time::Instant,
) -> Option<SystemTime> {
    ended.retain(|_, (_, at)| now.duration_since(*at) <= RECENT);
    live.get(id).copied().or_else(|| ended.get(id).map(|(since, _)| *since))
}

/// How long a session that stopped being live still gets its finished card when the notice comes late.
const RECENT: Duration = Duration::from_secs(120);

/// The finished cards still unseen (#83): a card goes when its session works or waits again after it was idle (it is
/// among the live `items` once settled) or when its error notice has been read in 待处理. Right after the notice the
/// session's activity may still say running: that live row is the finished turn and gives way to the card.
fn keep_unseen(cards: &mut Vec<Finished>, items: &mut Vec<Item>, read: &std::collections::HashSet<String>) {
    let live = |items: &[Item], id: &str| items.iter().any(|item| item.session_id == id);
    cards.retain(|card| {
        !(card.settled && live(items, &card.item.session_id)) && card.inbox_id.as_ref().is_none_or(|id| !read.contains(id))
    });
    for card in cards.iter_mut() {
        if !live(items, &card.item.session_id) {
            card.settled = true;
        }
    }
    items.retain(|item| !cards.iter().any(|card| !card.settled && card.item.session_id == item.session_id));
}

/// ThreadTerm is in front: the card of the session the main window shows has been seen. `shown` is `None` without the
/// app's store (the standalone island), where any ThreadTerm in front counts for every card. True when a card went.
fn drop_seen_in_front(cards: &mut Vec<Finished>, shown: Option<Option<&str>>) -> bool {
    let before = cards.len();
    match shown {
        Some(shown) => cards.retain(|card| Some(card.item.session_id.as_str()) != shown),
        None => cards.clear(),
    }
    cards.len() != before
}

#[derive(Clone)]
struct Item {
    session_id: String,
    title: String,
    provider: String,
    project: Option<String>,
    state: Live,
    since: SystemTime,
}

pub struct Island {
    p: Palette,
    zh: bool,
    client: Option<Client>,
    sessions: Vec<Session>,
    projects: Vec<Project>,
    archived: Vec<String>,
    /// When each live session was first seen live (a turn already running at launch starts at its `updatedAt`).
    since: HashMap<String, SystemTime>,
    /// Sessions that stopped being live, with when they started and when they stopped (#83). The turn's activity goes
    /// idle before its reply notice arrives, so the notice looks here for the session the island showed working.
    ended: HashMap<String, (SystemTime, std::time::Instant)>,
    /// Finished results not seen yet (#83). A card goes when its session works or waits again, when 查看 opens it,
    /// when ThreadTerm is in front showing that session, when its 待处理 notice is read, or when it is dismissed.
    finished: Vec<Finished>,
    /// The approval sessions already announced, so each opens the panel once.
    announced: std::collections::HashSet<String>,
    auto_close: Option<Task<()>>,
    items: Vec<Item>,
    open: bool,
    hovering: bool,
    leave: Option<Task<()>>,
    /// The panel was opened by a click (#86), not by an announcement: it closes once the pointer has been away.
    user_open: bool,
    #[cfg(windows)]
    window_hwnd: Option<isize>,
    /// Since when the pointer has been off a panel the user opened.
    away_since: Option<std::time::Instant>,
    ticker: Option<Task<()>>,
    refresh: Option<Task<()>>,
    shown: Option<bool>,
    box_size: Size<Pixels>,
    demo: bool,
    status: Option<String>,
    /// In the app: its store (no second connection) and how 查看 opens a session in the main window.
    _store: Option<Entity<crate::store::Store>>,
    open_session: Option<std::rc::Rc<dyn Fn(String, &mut App)>>,
    _subscriptions: Vec<Subscription>,
}

/// `taskIslandModel.ts::liveState`, without `input` (the Electron island shows it only once it has read a pending
/// question from the transcript, which this pilot does not).
fn live_state(session: &Session) -> Option<Live> {
    if crate::sidebar::qa_running(&session.id) {
        return Some(Live::Running);
    }
    if session.read_only || matches!(session.status.as_str(), "exited" | "interrupted" | "error") {
        return None;
    }
    let state = match &session.activity {
        Some(activity) => activity.state.as_str(),
        None if session.mode != "chat" => return None,
        None => match session.status.as_str() {
            "waiting" => "awaiting_approval",
            "running" => "running",
            _ => return None,
        },
    };
    match state {
        "running" => Some(Live::Running),
        "awaiting_approval" => Some(Live::Approval),
        _ => None,
    }
}

/// `2026-11-27T10:00:00.000Z` → a time; anything else → `None`.
pub(crate) fn parse_utc(text: &str) -> Option<SystemTime> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let time = time.trim_end_matches('Z');
    let time = time.split(['+', 'Z']).next()?;
    let mut clock = time.split(':');
    let (hour, minute) = (clock.next()?.parse::<i64>().ok()?, clock.next()?.parse::<i64>().ok()?);
    let second = clock.next().and_then(|s| s.split('.').next()).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    (seconds >= 0).then(|| UNIX_EPOCH + Duration::from_secs(seconds as u64))
}

fn clock(since: SystemTime) -> String {
    let seconds = SystemTime::now().duration_since(since).unwrap_or_default().as_secs();
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

impl Island {
    pub fn new(
        demo: bool,
        store: Option<Entity<crate::store::Store>>,
        open_session: Option<std::rc::Rc<dyn Fn(String, &mut App)>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        #[cfg(windows)]
        {
            win::never_activate(window);
            // Until something is live the window has no region: nothing to see and nothing to click.
            win::clear(window);
        }
        let mut this = Self {
            p: Palette::dark(),
            zh: true,
            client: None,
            sessions: Vec::new(),
            projects: Vec::new(),
            archived: Vec::new(),
            since: HashMap::new(),
            ended: HashMap::new(),
            finished: Vec::new(),
            announced: std::collections::HashSet::new(),
            auto_close: None,
            items: Vec::new(),
            open: false,
            hovering: false,
            leave: None,
            user_open: false,
            #[cfg(windows)]
            window_hwnd: None,
            away_since: None,
            ticker: None,
            refresh: None,
            shown: None,
            box_size: size(px(0.), px(0.)),
            demo,
            status: None,
            _store: store.clone(),
            open_session,
            _subscriptions: Vec::new(),
        };
        if demo {
            let ago = |seconds: u64| SystemTime::now() - Duration::from_secs(seconds);
            this.items = vec![
                Item { session_id: "demo-1".into(), title: "修复登录超时".into(), provider: "codex".into(), project: Some("ThreadTerm".into()), state: Live::Running, since: ago(193) },
                Item { session_id: "demo-2".into(), title: "重构设置页".into(), provider: "claude".into(), project: Some("ThreadTerm".into()), state: Live::Approval, since: ago(43) },
                Item { session_id: "demo-3".into(), title: "分析崩溃日志".into(), provider: "kimi".into(), project: Some("WeaveVec".into()), state: Live::Running, since: ago(611) },
            ];
            this.after_items_changed(window, cx);
        } else if let Some(store) = store {
            this._subscriptions.push(cx.subscribe_in(&store, window, |this, store, event: &crate::store::StoreEvent, window, cx| {
                use crate::store::StoreEvent;
                match event {
                    StoreEvent::Changed | StoreEvent::Ready => this.sync_from(store.clone(), window, cx),
                    StoreEvent::Runtime(event) if event.event == "inbox.created" => this.on_event(&event.event, event.data.clone(), window, cx),
                    _ => {}
                }
            }));
            this.sync_from(store, window, cx);
        } else {
            this.connect(window, cx);
        }
        this
    }

    /// In the app: the sessions, projects and settled list come from the shared store.
    fn sync_from(&mut self, store: Entity<crate::store::Store>, window: &mut Window, cx: &mut Context<Self>) {
        let store = store.read(cx);
        self.zh = store.zh();
        self.sessions = store.sessions.clone();
        self.projects = store
            .projects
            .iter()
            .map(|p| Project { id: p.id.clone(), name: p.name.clone(), path: p.path.clone() })
            .collect();
        self.archived = store.visibility.keys().filter(|(kind, _)| kind == "session").map(|(_, id)| id.clone()).collect();
        self.derive_items(window, cx);
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (events_tx, mut events) = futures::channel::mpsc::unbounded();
        let endpoint = match Endpoint::from_env() {
            Ok(endpoint) => endpoint,
            Err(error) => {
                self.status = Some(format!("{error:#}"));
                return;
            }
        };
        cx.spawn_in(window, async move |this, cx| {
            let connected = cx.background_spawn(async move { Client::connect(&endpoint, "gpui-island", events_tx) }).await;
            let client = match connected {
                Ok(client) => client,
                Err(error) => {
                    eprintln!("island: not connected: {error:#}");
                    return;
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.client = Some(client);
                this.reload(window, cx);
            });
            while let Some(incoming) = events.next().await {
                let alive = this.update_in(cx, |this, window, cx| match incoming {
                    Incoming::Event(event) => this.on_event(&event.event, event.data, window, cx),
                    Incoming::Closed(reason) => eprintln!("island: runtime connection closed: {reason}"),
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else { return };
        let snapshot = client.call::<Snapshot>("runtime.snapshot", json!({}));
        let visibility = client.call::<Vec<CatalogVisibility>>("catalog.visibility.list", json!({}));
        self.refresh = Some(cx.spawn_in(window, async move |this, cx| {
            let (snapshot, visibility) = futures::join!(snapshot, visibility);
            let _ = this.update_in(cx, |this, window, cx| {
                if let Ok(snapshot) = snapshot {
                    this.zh = snapshot.settings.language.as_deref() != Some("en");
                    this.sessions = snapshot.sessions;
                    this.projects = snapshot.projects;
                }
                if let Ok(visibility) = visibility {
                    this.archived = visibility.into_iter().filter(|row| row.kind == "session" && row.visibility != "active").map(|row| row.id).collect();
                }
                this.derive_items(window, cx);
            });
        }));
    }

    fn on_event(&mut self, event: &str, data: Value, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            "session.activity" => {
                let id = data.get("sessionId").and_then(Value::as_str).unwrap_or_default().to_owned();
                let Ok(activity) = serde_json::from_value::<SessionActivity>(data.get("activity").cloned().unwrap_or_default()) else { return };
                if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id)
                    && session.activity.as_ref().is_none_or(|old| old.revision <= activity.revision)
                {
                    session.activity = Some(activity);
                    self.derive_items(window, cx);
                }
            }
            "inbox.created" => {
                // A reply or a failure from an agent the island showed working: announce it once.
                let id = data.get("sessionId").and_then(Value::as_str).unwrap_or_default().to_owned();
                let state = match data.get("kind").and_then(Value::as_str) {
                    Some("reply") => Live::Done,
                    Some("error") => Live::Failed,
                    _ => return,
                };
                let shown = shown_working(&self.since, &mut self.ended, &id, std::time::Instant::now());
                if std::env::var_os("THREADTERM_GPUI_DEBUG").is_some() {
                    eprintln!("island notice: {id} state={} shown_working={} known={}", if state == Live::Done { "done" } else { "failed" },
                        shown.is_some(), self.sessions.iter().any(|s| s.id == id));
                }
                let Some(since) = shown else { return };
                let Some(session) = self.sessions.iter().find(|s| s.id == id) else { return };
                let item = Item {
                    session_id: id.clone(),
                    title: session.title.clone(),
                    provider: session.terminal_agent.clone().unwrap_or_else(|| session.provider.clone()),
                    project: session.project_id.as_ref().and_then(|p| self.projects.iter().find(|x| &x.id == p)).map(|p| p.name.clone()),
                    state,
                    since,
                };
                self.finished.retain(|old| old.item.session_id != id);
                // Only an error's notice starts unread in 待处理 (the runtime stores a reply's as already read, so
                // that an ordinary finished turn is nothing to decide): only an error card goes when its notice is read.
                let inbox_id = (state == Live::Failed).then(|| data.get("id").and_then(Value::as_str).map(str::to_owned)).flatten();
                self.finished.push(Finished { item, inbox_id, settled: false });
                self.announce(ANNOUNCE, window, cx);
                self.derive_items(window, cx);
            }
            "state.changed" | "session.status" | "session.created" | "session.removed" => {
                self.refresh = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                    let _ = this.update_in(cx, |this, window, cx| this.reload(window, cx));
                }));
            }
            _ => {}
        }
    }

    /// `taskIslandModel.ts::islandSources`: visible, unarchived, live sessions; a delegate's or a code reviewer's
    /// running turn belongs to the agent that started it.
    fn derive_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = SystemTime::now();
        let mut items = Vec::new();
        for session in &self.sessions {
            if session.archived || self.archived.contains(&session.id) {
                continue;
            }
            let Some(state) = live_state(session) else {
                if let Some(since) = self.since.remove(&session.id) {
                    self.ended.insert(session.id.clone(), (since, std::time::Instant::now()));
                }
                continue;
            };
            if state == Live::Running && (session.delegation.is_some() || session.code_review.is_some()) {
                continue;
            }
            let since = *self.since.entry(session.id.clone()).or_insert_with(|| parse_utc(&session.updated_at).filter(|t| *t <= now).unwrap_or(now));
            items.push(Item {
                session_id: session.id.clone(),
                title: session.title.clone(),
                provider: session.terminal_agent.clone().unwrap_or_else(|| session.provider.clone()),
                project: session.project_id.as_ref().and_then(|id| self.projects.iter().find(|p| &p.id == id)).map(|p| p.name.clone()),
                state,
                since,
            });
        }
        // Finished cards stay until seen, unless the session works or waits again (a reply).
        let read: std::collections::HashSet<String> = self._store.as_ref()
            .map(|store| store.read(cx).inbox_items.iter().filter(|notice| notice.read).map(|notice| notice.id.clone()).collect())
            .unwrap_or_default();
        keep_unseen(&mut self.finished, &mut items, &read);
        items.extend(self.finished.iter().map(|card| card.item.clone()));
        if std::env::var_os("THREADTERM_GPUI_DEBUG").is_some() {
            eprintln!("island items: {} ({} finished)", items.len(), self.finished.len());
        }
        // Waiting for the user first, then finished cards, then the longest-running.
        let rank = |state: Live| match state {
            Live::Approval => 0,
            Live::Done | Live::Failed => 1,
            Live::Running => 2,
        };
        items.sort_by(|a, b| rank(a.state).cmp(&rank(b.state)).then(a.since.cmp(&b.since)));
        // A new request for approval opens the panel once, for a few seconds.
        let approvals: std::collections::HashSet<String> = items.iter().filter(|i| i.state == Live::Approval).map(|i| i.session_id.clone()).collect();
        let fresh = approvals.difference(&self.announced).next().is_some();
        self.announced = approvals;
        self.items = items;
        let alerts=self._store.as_ref().and_then(|s|s.read(cx).settings.notifications.as_ref()).and_then(|v|v["islandAlert"].as_bool()).unwrap_or(true);
        if fresh && alerts {
            self.announce(APPROVAL_HOLD, window, cx);
        }
        self.after_items_changed(window, cx);
    }

    /// Opens the panel for `hold`, then closes it unless the pointer is on it.
    fn announce(&mut self, hold: Duration, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.user_open = false;
        self.auto_close = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(hold).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.leave.is_none() && !this.hovering {
                    this.open = false;
                }
                this.derive_items(window, cx);
            });
        }));
    }

    fn after_items_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            self.open = false;
            self.ticker = None;
        } else if self.ticker.is_none() {
            // One repaint a second for the clocks, and the foreground / full-screen check; nothing while hidden.
            // THREADTERM_ISLAND_BLOCK_MS (test only): block the UI thread that long every 3 s, as the 11-25 stutter audit
            // did to Electron's main thread, to show that a stalled island cannot hold the system cursor.
            let block = std::env::var("THREADTERM_ISLAND_BLOCK_MS").ok().and_then(|ms| ms.parse::<u64>().ok());
            self.ticker = Some(cx.spawn_in(window, async move |this, cx| {
                for tick in 0u64.. {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if let Some(ms) = block
                        && tick % 3 == 2
                    {
                        std::thread::sleep(Duration::from_millis(ms));
                    }
                    if this.update_in(cx, |this, window, cx| this.place(window, cx)).is_err() {
                        return;
                    }
                }
            }));
        }
        self.place(window, cx);
    }

    fn panel_size(&self) -> Size<Pixels> {
        let rows = self.items.len().min(MAX_ROWS) as f32;
        size(px(PANEL_WIDTH), px(58. + rows * ROW_HEIGHT + 14.))
    }

    fn pill_size(&self) -> Size<Pixels> {
        size(px(if self.items.len() == 1 { 300. } else { 240. }), px(PILL_HEIGHT))
    }

    /// Shows or hides the window and shapes its region to the island's current box.
    fn place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            self.window_hwnd = win::raw(window);
        }
        self.close_when_left();
        #[cfg(windows)]
        let in_front = win::app_in_front();
        #[cfg(not(windows))]
        let in_front = false;
        if in_front && self.seen_in_front(cx) {
            // `derive_items` places the island again with the card gone.
            self.derive_items(window, cx);
            return;
        }
        // THREADTERM_QA_ISLAND_IGNORE_BUSY (test only): a private QA desktop is never the input desktop, and Windows
        // reports "busy" to it, so the full-screen check would hide the island there for good.
        #[cfg(windows)]
        let blocked = in_front || (std::env::var_os("THREADTERM_QA_ISLAND_IGNORE_BUSY").is_none() && win::fullscreen_app());
        #[cfg(not(windows))]
        let blocked = false;
        let show = !self.items.is_empty() && (self.demo || !blocked);
        let target = if self.open { self.panel_size() } else { self.pill_size() };
        if show && target != self.box_size {
            self.box_size = target;
            let radius = if self.open { 26. } else { PILL_HEIGHT / 2. };
            #[cfg(windows)]
            win::shape(window, (WINDOW.0 - f32::from(target.width)) / 2., f32::from(target.width), f32::from(target.height), radius);
        }
        if self.shown != Some(show) {
            self.shown = Some(show);
            #[cfg(windows)]
            {
                if !show {
                    win::clear(window);
                    self.box_size = size(px(0.), px(0.));
                }
                win::show(window, show);
            }
        }
        if show {
            cx.notify();
        }
        if std::env::var_os("THREADTERM_GPUI_DEBUG").is_some() {
            eprintln!("island place: open={} target={:?} bounds={:?} viewport={:?} scale={}", self.open, target, window.bounds(), window.viewport_size(), window.scale_factor());
        }
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open;
        self.user_open = self.open;
        self.away_since = None;
        self.leave = None;
        self.place(window, cx);
    }

    /// #86: a panel the user opened stays while the pointer is on it and closes 1.5 s after it has left. The pointer
    /// is read on the island's 1 s tick (`WindowFromPoint` honours the window's region), because a region-shaped
    /// window that never activates gets no reliable leave event.
    fn close_when_left(&mut self) {
        if !self.open || !self.user_open || self.demo {
            self.away_since = None;
            return;
        }
        // Not `hovering`: it is what stays stale when the leave event never comes.
        #[cfg(windows)]
        let over = self.window_hwnd.is_some_and(win::pointer_over);
        #[cfg(not(windows))]
        let over = self.hovering;
        let now = std::time::Instant::now();
        if over {
            self.away_since = None;
        } else if self.away_since.is_some_and(|since| now.duration_since(since) >= AWAY_CLOSE) {
            self.open = false;
            self.user_open = false;
            self.away_since = None;
        } else if self.away_since.is_none() {
            self.away_since = Some(now);
        }
    }

    fn hovered(&mut self, hovered: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.hovering = hovered;
        if hovered || !self.open {
            self.leave = None;
            return;
        }
        self.leave = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1400)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.open = false;
                this.place(window, cx);
            });
        }));
    }

    /// ThreadTerm is in front: a finished card whose session the main window shows has been seen (#83). Without the
    /// app's store (the standalone island) any ThreadTerm in front counts. True when a card went.
    fn seen_in_front(&mut self, cx: &App) -> bool {
        if self.demo {
            return false;
        }
        let shown = self._store.as_ref().map(|store| store.read(cx).shown_session.clone());
        drop_seen_in_front(&mut self.finished, shown.as_ref().map(Option::as_deref))
    }

    /// The × on a finished card: put it away without opening the session.
    fn dismiss(&mut self, session_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.finished.retain(|card| card.item.session_id != session_id);
        self.derive_items(window, cx);
    }

    fn present(&mut self, session_id: String, window: &mut Window, cx: &mut Context<Self>) {
        // Opening the result is seeing it.
        self.finished.retain(|card| card.item.session_id != session_id);
        self.derive_items(window, cx);
        self.open = false;
        self.place(window, cx);
        if let Some(open) = self.open_session.clone() {
            open(session_id, cx);
            return;
        }
        let Some(client) = self.client.clone() else {
            eprintln!("island: 查看 {session_id} (demo)");
            return;
        };
        let operation = format!("gpui-island-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis());
        let request = client.request(
            "session.present",
            json!({"sessionId": session_id, "placement": "workspace", "presentation": "focused", "operationId": operation}),
        );
        cx.background_spawn(async move {
            if let Err(error) = request.await {
                eprintln!("island: session.present failed: {error}");
            }
        })
        .detach();
    }

    fn item_status(&self, item: &Item) -> StatusWord {
        item.state.status(self.sessions.iter().find(|session| session.id == item.session_id)
            .map(|session| session.status.as_str()))
    }

    /// An agent mark in its ring box (rules agreed with Astra, 12-01): a running agent gets the turning ring, the
    /// others a static status dot at the box corner, as the desktop
    /// island's `.ti-ring` and `.ti-badge`. Only the front mark of a stack (`front`) carries either. The box reserves
    /// the ring's room, so the pill's rounded edge never cuts it.
    fn mark(&self, item: &Item, size: f32, front: bool, place: &str, cx: &App) -> Div {
        let p = self.p;
        let icon = match &self._store {
            Some(store) => crate::settings::terminal_icons::mark(
                &item.provider,
                size,
                p,
                &store.read(cx).settings,
            ),
            None => tile(&item.provider, size, &p),
        };
        let running = (front && item.state == Live::Running)
            .then(|| threadterm_mac::ring_ink(true, p.running));
        let dot: Option<Hsla> = match item.state {
            _ if !front => None,
            Live::Running => None,
            _ => Some(self.item_status(item).ink(Palette::dark())),
        };
        let dot_size = if size >= 24. { 12. } else { 9. };
        threadterm_mac::status_ring(
            SharedString::from(format!("island-{place}-ring-{}", item.session_id)),
            icon,
            size,
            running,
        )
        .when_some(dot, |mark, color| {
            mark.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .size(px(dot_size))
                    .rounded_full()
                    .bg(color)
                    .border_2()
                    .border_color(black()),
            )
        })
    }

    /// Up to three marks overlapping by 10 px; the first (the one the pill talks about) is painted last, so nothing
    /// covers its ring.
    fn stack(&self, size: f32, cx: &App) -> Div {
        let outer = threadterm_mac::ring_box(size);
        let step = outer - 10.;
        let shown: Vec<&Item> = self.items.iter().take(3).collect();
        let width = outer + step * shown.len().saturating_sub(1) as f32;
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(outer))
            .children(shown.iter().enumerate().rev().map(|(i, item)| {
                self.mark(item, size, i == 0, "pill", cx)
                    .absolute()
                    .top_0()
                    .left(px(step * i as f32))
            }))
    }

    fn render_pill(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.p;
        let zh = self.zh;
        let waiting = self.items.iter().filter(|item| item.state == Live::Approval).count();
        let first = &self.items[0];
        let answer = StatusWord::Answer;
        let waiting_label = |count: usize| {
            if zh {
                format!("{count} 个{}", answer.label(zh))
            } else {
                format!("{count} {}", answer.label(zh))
            }
        };
        let (label, color) = match (self.items.len(), waiting) {
            (1, 0) => (first.title.clone(), hsla(0., 0., 1., 0.95)),
            (1, _) => (waiting_label(1), answer.ink(Palette::dark())),
            (n, 0) => (if zh { format!("{n} 个任务") } else { format!("{n} tasks") }, hsla(0., 0., 1., 0.95)),
            (_, w) => (waiting_label(w), answer.ink(Palette::dark())),
        };
        // The clock counts live work only; an island holding just finished results says how they ended (#83).
        let oldest = self.items.iter().filter(|item| matches!(item.state, Live::Running | Live::Approval)).map(|item| item.since).min();
        let (tail, tail_ink) = match oldest {
            Some(oldest) => (clock(oldest), if waiting > 0 { answer.ink(Palette::dark()) } else { p.running }),
            None => {
                let status = self.item_status(first);
                (status.label(zh).to_owned(), status.ink(Palette::dark()))
            }
        };
        div()
            .id("pill")
            .size_full()
            .rounded_full()
            .bg(rgb(0x000000))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
            .child(self.stack(18., cx))
            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(color).child(SharedString::from(label)))
            .child(
                div()
                    .pr(px(8.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tail_ink)
                    .child(SharedString::from(tail)),
            )
    }

    fn render_panel(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let zh = self.zh;
        let running = self.items.iter().filter(|item| item.state == Live::Running).count();
        let finished = self.items.iter().filter(|item| matches!(item.state, Live::Done | Live::Failed)).count();
        let waiting = self.items.iter().filter(|item| item.state == Live::Approval).count();
        // #83: the header counts what the list holds, never "进行中 0": what needs you first, then the work.
        let running_ink: Hsla = rgb(0x30d158).into();
        let (title, count, tint) = if waiting > 0 {
            (StatusWord::Answer.label(zh), waiting, StatusWord::Answer.ink(Palette::dark()))
        } else if running == 0 && finished > 0 {
            (StatusWord::Ended.label(zh), finished, hsla(0., 0., 1., 0.55))
        } else {
            (StatusWord::Working.label(zh), running, running_ink)
        };
        div()
            .id("panel")
            .size_full()
            .rounded(px(26.))
            .bg(rgb(0x000000))
            .px(px(18.))
            .pt(px(14.))
            .flex()
            .flex_col()
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| this.hovered(*hovered, window, cx)))
            .child(
                // #86: the header folds the panel back into the pill.
                div()
                    .id("panel-header")
                    .accessibility_id("island-collapse")
                    .role(Role::Button)
                    .aria_label(if zh { "收起任务岛" } else { "Collapse the island" })
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open = false;
                        this.user_open = false;
                        this.away_since = None;
                        this.place(window, cx);
                    }))
                    .h(px(28.))
                    .mx(px(-8.))
                    .px(px(8.))
                    .rounded(px(10.))
                    .hover(|s| s.bg(hsla(0., 0., 1., 0.08)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).text_color(hsla(0., 0., 1., 0.95)).child(title))
                    .child(div().px(px(7.)).rounded_full().bg(tint.opacity(0.18)).text_size(px(11.)).text_color(tint).child(SharedString::from(count.to_string())))
                    .child(div().flex_1())
                    .child(div().text_size(px(12.)).text_color(hsla(0., 0., 1., 0.55)).child(if zh { "收起" } else { "Collapse" })),
            )
            .children(self.items.iter().take(5).map(|item| {
                let id = item.session_id.clone();
                let provider = island_provider_name(&item.provider);
                let sub = item.project.as_ref().map_or_else(|| provider.to_owned(), |project| format!("{provider} · {project}"));
                let status = self.item_status(item);
                let note = if item.state == Live::Running {
                    format!("{} · {}", status.label(zh), clock(item.since))
                } else {
                    status.label(zh).to_owned()
                };
                div()
                    .id(SharedString::from(format!("row-{}", item.session_id)))
                    .h(px(ROW_HEIGHT))
                    .mx(px(-8.))
                    .px(px(8.))
                    .rounded(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .hover(|s| s.bg(hsla(0., 0., 1., 0.08)))
                    .on_click(cx.listener(move |this, _, window, cx| this.present(id.clone(), window, cx)))
                    .child(self.mark(item, 26., true, "panel", cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(0., 0., 1., 0.95)).child(SharedString::from(item.title.clone())))
                            .child(div().truncate().text_size(px(11.5)).text_color(hsla(0., 0., 1., 0.55)).child(SharedString::from(sub))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(status.ink(Palette::dark()))
                            .child(SharedString::from(note)),
                    )
                    .when(matches!(item.state, Live::Done | Live::Failed), |row| {
                        // A finished card stays until seen (#83); × puts it away without opening the session.
                        let dismiss = item.session_id.clone();
                        let label = if zh { "移出任务岛" } else { "Remove from the island" };
                        row.child(
                            div()
                                .id(SharedString::from(format!("dismiss-{}", item.session_id)))
                                .accessibility_id(format!("island-dismiss-{}", item.session_id))
                                .role(Role::Button)
                                .aria_label(label)
                                .flex_none()
                                .size(px(22.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(hsla(0., 0., 1., 0.14)))
                                .child(crate::icon("x", 12., hsla(0., 0., 1., 0.6)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.dismiss(&dismiss, window, cx);
                                })),
                        )
                    })
            }))
    }
}

impl Render for Island {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::env::var_os("THREADTERM_GPUI_DEBUG").is_some() {
            eprintln!("island render: open={} viewport={:?}", self.open, window.viewport_size());
        }
        let target = if self.open { self.panel_size() } else { self.pill_size() };
        let body = if self.items.is_empty() {
            div().id("empty")
        } else if self.open {
            self.render_panel(cx)
        } else {
            self.render_pill(cx)
        };
        // Drawn at the top centre of the fixed window; the region (see `place`) matches this box.
        div()
            .size_full()
            .flex()
            .justify_center()
            .items_start()
            .font(crate::ui_font())
            .child(div().flex_none().w(target.width).h(target.height).child(body))
    }
}

pub fn open(demo: bool, cx: &mut App) {
    open_with(demo, None, None, cx);
}

/// Opens the island window; in the app with its store and a way to open a session in the main window.
pub fn open_with(
    demo: bool,
    store: Option<Entity<crate::store::Store>>,
    open_session: Option<std::rc::Rc<dyn Fn(String, &mut App)>>,
    cx: &mut App,
) -> Option<AnyWindowHandle> {
    let screen = cx.primary_display().map(|display| display.bounds()).unwrap_or(Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.))));
    let origin = point(screen.origin.x + (screen.size.width - px(WINDOW.0)) / 2., screen.origin.y + px(TOP));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, size(px(WINDOW.0), px(WINDOW.1))))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Island::new(demo, store, open_session, window, cx)))
        .ok()
        .map(|(handle, _)| handle)
}

#[cfg(windows)]
mod win {
    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, CreateRectRgn, CreateRoundRectRgn, SetWindowRgn};
    use windows_sys::Win32::UI::Shell::{
        DefSubclassProc, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
        SetWindowSubclass,
    };
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, MA_NOACTIVATE,
        SW_HIDE, SW_SHOWNOACTIVATE, SetWindowLongPtrW, ShowWindow, WM_MOUSEACTIVATE, WS_EX_NOACTIVATE,
    };

    /// The window's handle as a plain number, kept between ticks.
    pub fn raw(window: &Window) -> Option<isize> {
        hwnd(window).map(|hwnd| hwnd as isize)
    }

    /// The pointer is on the island's shape (its region), not on what lies below it.
    pub fn pointer_over(raw: isize) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, WindowFromPoint};
        unsafe {
            let mut point = POINT { x: 0, y: 0 };
            GetCursorPos(&mut point) != 0 && WindowFromPoint(point) as isize == raw
        }
    }

    fn hwnd(window: &Window) -> Option<HWND> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
            _ => None,
        }
    }

    unsafe extern "system" fn no_activate(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize) -> LRESULT {
        if msg == WM_MOUSEACTIVATE {
            return MA_NOACTIVATE as LRESULT;
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// Clicks on the island never activate it, so the app the user works in keeps the keyboard.
    pub fn never_activate(window: &Window) {
        let Some(hwnd) = hwnd(window) else { return };
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE as isize);
            SetWindowSubclass(hwnd, Some(no_activate), 0x7417, 0);
        }
    }

    /// Limits the window, for drawing and for the mouse, to a rounded box at `left`,0 of the client area (logical
    /// pixels). Outside it the window does not exist for clicks.
    pub fn shape(window: &Window, left: f32, width: f32, height: f32, radius: f32) {
        let Some(hwnd) = hwnd(window) else { return };
        unsafe {
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.;
            // The region is in window coordinates; the client area may sit inside a frame GPUI keeps.
            let mut frame = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(hwnd, &mut frame);
            let mut client = POINT { x: 0, y: 0 };
            ClientToScreen(hwnd, &mut client);
            let (dx, dy) = (client.x - frame.left, client.y - frame.top);
            let px = |v: f32| (v * scale).round() as i32;
            let region = CreateRoundRectRgn(dx + px(left), dy, dx + px(left + width) + 1, dy + px(height) + 1, px(radius * 2.), px(radius * 2.));
            SetWindowRgn(hwnd, region, 1);
        }
    }

    /// An empty region: the window neither draws nor takes clicks anywhere.
    pub fn clear(window: &Window) {
        let Some(hwnd) = hwnd(window) else { return };
        unsafe {
            SetWindowRgn(hwnd, CreateRectRgn(0, 0, 0, 0), 1);
        }
    }

    pub fn show(window: &Window, show: bool) {
        let Some(hwnd) = hwnd(window) else { return };
        unsafe {
            ShowWindow(hwnd, if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
    }

    /// ThreadTerm (the Electron app, or this client's main window) is the foreground app.
    pub fn app_in_front() -> bool {
        unsafe {
            let foreground = GetForegroundWindow();
            if foreground.is_null() {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(foreground, &mut pid);
            pid == std::process::id() || process_name(pid).is_some_and(|name| name.eq_ignore_ascii_case("ThreadTerm.exe"))
        }
    }

    fn process_name(pid: u32) -> Option<String> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut buffer = [0u16; 512];
            let mut length = buffer.len() as u32;
            let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut length) != 0;
            CloseHandle(process);
            ok.then(|| String::from_utf16_lossy(&buffer[..length as usize])).and_then(|path| path.rsplit('\\').next().map(str::to_owned))
        }
    }

    /// A full-screen app, game or presentation has the screen (`system.notificationState` busy / d3d / presentation).
    pub fn fullscreen_app() -> bool {
        unsafe {
            let mut state = 0;
            SHQueryUserNotificationState(&mut state) == 0
                && matches!(state, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's glob brings its own `test` attribute along.
    use super::{Finished, Item, Live, RECENT, StatusWord, UNIX_EPOCH, drop_seen_in_front, island_provider_name, keep_unseen, parse_utc, shown_working};
    use std::collections::{HashMap, HashSet};
    use std::time::{Duration, Instant};

    /// #83: the reply notice comes after the activity went idle; the card must still be made.
    #[test]
    fn a_late_notice_still_finds_the_session_shown_working() {
        let start = Instant::now();
        let live = HashMap::new();
        let mut ended = HashMap::from([("a".to_owned(), (UNIX_EPOCH, start))]);
        assert_eq!(shown_working(&live, &mut ended, "a", start + Duration::from_secs(1)), Some(UNIX_EPOCH));
        assert_eq!(shown_working(&live, &mut ended, "b", start), None, "never shown working");
        assert_eq!(shown_working(&live, &mut ended, "a", start + RECENT + Duration::from_secs(1)), None);
        assert!(ended.is_empty(), "old entries are dropped");
    }

    fn card(session: &str, inbox: Option<&str>) -> Finished {
        Finished { item: item(session, Live::Done), inbox_id: inbox.map(str::to_owned), settled: false }
    }

    fn item(session: &str, state: Live) -> Item {
        Item { session_id: session.into(), title: session.into(), provider: "codex".into(), project: None, state, since: UNIX_EPOCH }
    }

    /// #83: a finished result stays until it is seen, however long that takes.
    #[test]
    fn finished_cards_stay_until_seen() {
        // The notice arrives while b's activity still says running: the card stays and that stale row goes.
        let mut cards = vec![card("a", Some("n-a")), card("b", Some("n-b")), card("c", None)];
        let mut items = vec![item("b", Live::Running)];
        keep_unseen(&mut cards, &mut items, &HashSet::new());
        assert_eq!(cards.len(), 3, "no timeout, and b's own finished turn does not count as new work");
        assert!(items.is_empty());
        // b goes idle, then works again (a reply); a's notice was read in 待处理.
        keep_unseen(&mut cards, &mut Vec::new(), &HashSet::new());
        let mut items = vec![item("b", Live::Running)];
        keep_unseen(&mut cards, &mut items, &HashSet::from(["n-a".to_owned()]));
        assert_eq!(cards.iter().map(|c| c.item.session_id.as_str()).collect::<Vec<_>>(), ["c"]);
        assert_eq!(items.len(), 1, "the new work shows");
    }

    #[test]
    fn a_card_goes_once_its_session_is_shown_in_front() {
        let mut cards = vec![card("a", None), card("b", None)];
        assert!(!drop_seen_in_front(&mut cards, Some(None)), "in front on another page");
        assert!(!drop_seen_in_front(&mut cards, Some(Some("x"))), "in front on another session");
        assert!(drop_seen_in_front(&mut cards, Some(Some("b"))));
        assert_eq!(cards.len(), 1);
        // The standalone island cannot tell which session the app shows.
        assert!(drop_seen_in_front(&mut cards, None));
        assert!(cards.is_empty());
    }

    #[test]
    fn island_subtitles_use_provider_display_names() {
        for (id, name) in [("codex", "Codex"), ("claude", "Claude"), ("kimi", "Kimi"), ("agy", "Antigravity")] {
            assert_eq!(island_provider_name(id), name);
        }
    }

    #[test]
    fn interrupted_announcements_differ_from_errors() {
        assert_eq!(Live::Failed.status(Some("interrupted")), StatusWord::Interrupted);
        assert_eq!(Live::Failed.status(Some("error")), StatusWord::Error);
    }

    #[test]
    fn parses_runtime_timestamps() {
        let t = parse_utc("2026-11-27T10:00:00.000Z").unwrap();
        assert_eq!(t.duration_since(UNIX_EPOCH).unwrap().as_secs(), 1_795_773_600);
        assert!(parse_utc("2026-11-27T10:00:00.068742300+00:00").is_some());
        assert!(parse_utc("yesterday").is_none());
    }
}

//! ThreadTerm's main window in GPUI, as another client of the running runtime (read-only: it never takes a session's
//! lease, so the Electron app keeps working beside it). `--fixture` shows the static reference data instead.
//!
//!   cargo run -- [--fixture] [--light|--dark] [--session <id>] [--scroll-test|--stream-test]
//!   cargo run -- --island | --island-demo
//!
//! The runtime is found like the desktop app finds it: `THREADTERM_V3_PIPE` / `THREADTERM_V3_DATA`, else the per-user
//! defaults.

mod assets;
mod chat;
mod island;
mod palette;
mod sidebar;
mod stress;
mod turns;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::{CatalogVisibility, ChatItem, ChatItemEvent, ProjectCatalogItem, Session, SessionActivity, Snapshot, Worktree};
use threadterm_client::{Client, Endpoint, Incoming};

use chat::ChatView;
use palette::Palette;
use sidebar::{ProjectRow, Row};

const FIXTURE: &str = include_str!("../reference/fixture.json");
pub const UI_FONT: &str = "Segoe UI";
pub const MONO_FONT: &str = "Cascadia Mono";

// ── Small building blocks ────────────────────────────────────────────────────────────────────────

pub fn icon(name: &str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// The session list's AgentTile: brand gradient, inset edge, top highlight, 72% mark.
fn tile(provider: &str, size: f32, p: &Palette) -> Div {
    let (top, bottom) = match provider {
        "claude" => (rgb(0xE8947A), rgb(0xD3694A)),
        "codex" => (rgb(0xA99CFF), rgb(0x3D46F2)),
        "kimi" | "pi" => (rgb(0x34343A), rgb(0x111114)),
        "shell" | "custom" | "" => (p.shell_a.to_rgb(), p.shell_b.to_rgb()),
        _ => (rgb(0x34343A), rgb(0x111114)),
    };
    let brand = matches!(provider, "claude" | "codex" | "kimi" | "pi");
    let lettered = !brand && provider != "shell";
    let mark_scale = if provider == "codex" { 0.84 } else { 0.72 };
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.27))
        .bg(linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(bottom, 1.)))
        .shadow(vec![
            BoxShadow { color: hsla(0., 0., 0., 0.45), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: true },
            BoxShadow { color: hsla(0., 0., 1., 0.30), offset: point(px(0.), px(1.)), blur_radius: px(0.), spread_radius: px(0.), inset: true },
        ])
        .flex()
        .items_center()
        .justify_center()
        .child(if brand {
            img(SharedString::from(format!("tiles/{provider}.svg"))).size(px(size * mark_scale)).into_any_element()
        } else if lettered {
            div()
                .text_size(px(size * 0.62))
                .font_weight(FontWeight::BOLD)
                .text_color(hsla(0., 0., 1., 0.92))
                .child(SharedString::from(provider.chars().next().unwrap_or('?').to_ascii_uppercase().to_string()))
                .into_any_element()
        } else {
            svg().path("tiles/shell.svg").size(px(size * 0.72)).text_color(p.shell_ink).into_any_element()
        })
}

fn icon_button(id: impl Into<ElementId>, name: &str, p: &Palette) -> Stateful<Div> {
    let hover = p.fill_hover;
    div()
        .id(id.into())
        .flex_none()
        .size(px(28.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(icon(name, 15., p.muted))
}

// ── The window ───────────────────────────────────────────────────────────────────────────────────

enum Link {
    Fixture,
    Connecting,
    Connected(Client),
    Failed(String),
}

struct Options {
    fixture: bool,
    theme: Option<bool>,
    session: Option<String>,
    stream_test: bool,
    scroll_test: bool,
    selection_probe: bool,
}

struct Shell {
    p: Palette,
    zh: bool,
    theme_forced: bool,
    link: Link,
    projects: Vec<ProjectRow>,
    sessions: Vec<Session>,
    trees: HashMap<String, Vec<Worktree>>,
    visibility: HashMap<(String, String), String>,
    closed_projects: HashSet<String>,
    closed_branches: HashSet<String>,
    open_folds: HashSet<String>,
    inbox: usize,
    active: Option<String>,
    chat: Option<Entity<ChatView>>,
    fixture_items: Vec<ChatItem>,
    composer: Entity<TextareaState>,
    refresh: Option<Task<()>>,
    options: Options,
    status: Option<String>,
    window: AnyWindowHandle,
}

impl Shell {
    fn new(p: Palette, options: Options, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| TextareaState::new(window, cx).placeholder("发送消息，或输入 / 命令").auto_grow(2, 8));
        let mut this = Self {
            p,
            zh: true,
            theme_forced: options.theme.is_some(),
            link: Link::Connecting,
            projects: Vec::new(),
            sessions: Vec::new(),
            trees: HashMap::new(),
            visibility: HashMap::new(),
            closed_projects: HashSet::new(),
            closed_branches: HashSet::new(),
            open_folds: HashSet::new(),
            inbox: 0,
            active: None,
            chat: None,
            fixture_items: Vec::new(),
            composer,
            refresh: None,
            options,
            status: None,
            window: window.window_handle(),
        };
        if this.options.fixture {
            this.load_fixture(cx);
        } else {
            this.connect(cx);
        }
        if this.options.stream_test {
            let composer = this.composer.clone();
            stress::watch_typing(&composer, window, cx);
        }
        if this.options.selection_probe {
            stress::report_selection(window, cx);
        }
        this
    }

    fn load_fixture(&mut self, cx: &mut Context<Self>) {
        let fx: Value = serde_json::from_str(FIXTURE).expect("fixture.json");
        self.link = Link::Fixture;
        self.projects = fx["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| ProjectRow { id: p["id"].as_str().unwrap().into(), name: p["name"].as_str().unwrap().into(), path: p["path"].as_str().unwrap_or_default().into(), git: false })
            .collect();
        self.sessions = serde_json::from_value(fx["sessions"].clone()).expect("fixture sessions");
        self.fixture_items = serde_json::from_value(fx["items"].clone()).expect("fixture items");
        self.open_session("chat-1".into(), cx);
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        self.link = Link::Connecting;
        let (events_tx, mut events) = futures::channel::mpsc::unbounded();
        let endpoint = match Endpoint::from_env() {
            Ok(endpoint) => endpoint,
            Err(error) => {
                self.link = Link::Failed(format!("{error:#}"));
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let connected = cx.background_spawn(async move { Client::connect(&endpoint, "gpui-proto", events_tx) }).await;
            let client = match connected {
                Ok(client) => client,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.link = Link::Failed(format!("{error:#}"));
                        cx.notify();
                    });
                    return;
                }
            };
            eprintln!("connected to the runtime in {} ms (epoch {})", started.elapsed().as_millis(), client.epoch);
            let _ = this.update(cx, |this, cx| {
                this.link = Link::Connected(client);
                this.reload(true, cx);
            });
            while let Some(incoming) = events.next().await {
                if this.update(cx, |this, cx| this.on_incoming(incoming, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn client(&self) -> Option<Client> {
        match &self.link {
            Link::Connected(client) => Some(client.clone()),
            _ => None,
        }
    }

    /// Reads the snapshot, the project catalog, the visibility list and every Git project's worktrees again.
    fn reload(&mut self, first: bool, cx: &mut Context<Self>) {
        let Some(client) = self.client() else { return };
        let started = Instant::now();
        let snapshot = client.call::<Snapshot>("runtime.snapshot", json!({}));
        let catalog = client.call::<Vec<ProjectCatalogItem>>("project.catalog.list", json!({}));
        let visibility = client.call::<Vec<CatalogVisibility>>("catalog.visibility.list", json!({}));
        self.refresh = Some(cx.spawn(async move |this, cx| {
            let (snapshot, catalog, visibility) = futures::join!(snapshot, catalog, visibility);
            let git: Vec<String> = catalog
                .as_ref()
                .map(|items| items.iter().filter(|item| item.git.as_ref().is_some_and(|git| git.available)).map(|item| item.id.clone()).collect())
                .unwrap_or_default();
            let lists = futures::future::join_all(git.iter().map(|id| client.call::<Vec<Worktree>>("worktree.list", json!({"projectId": id})))).await;
            let trees: HashMap<String, Vec<Worktree>> = git.into_iter().zip(lists).filter_map(|(id, list)| list.ok().map(|list| (id, list))).collect();
            let _ = this.update(cx, |this, cx| {
                match snapshot {
                    Ok(snapshot) => this.apply_snapshot(snapshot, catalog.ok(), visibility.ok(), trees, first, cx),
                    Err(error) => this.status = Some(format!("runtime.snapshot: {error:#}")),
                }
                if first {
                    eprintln!("sidebar data in {} ms: {} projects, {} sessions", started.elapsed().as_millis(), this.projects.len(), this.sessions.len());
                }
                cx.notify();
            });
        }));
    }

    fn apply_snapshot(
        &mut self,
        snapshot: Snapshot,
        catalog: Option<Vec<ProjectCatalogItem>>,
        visibility: Option<Vec<CatalogVisibility>>,
        trees: HashMap<String, Vec<Worktree>>,
        first: bool,
        cx: &mut Context<Self>,
    ) {
        if first {
            self.zh = snapshot.settings.language.as_deref() != Some("en");
            if !self.theme_forced {
                let dark = snapshot.settings.theme.as_deref() != Some("light");
                if dark != self.p.dark {
                    self.set_palette(if dark { Palette::dark() } else { Palette::light() }, cx);
                }
            }
        }
        self.visibility = visibility
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row.visibility != "active")
            .map(|row| ((row.kind, row.id), row.visibility))
            .collect();
        // `inboxVisibility.ts::isActionableInboxItem`.
        self.inbox = snapshot
            .inbox
            .iter()
            .filter(|item| item.get("read").and_then(Value::as_bool) != Some(true))
            .filter(|item| !matches!(item.get("kind").and_then(Value::as_str), Some("stalled" | "reply")))
            .count();
        self.projects = match catalog {
            Some(catalog) => catalog
                .into_iter()
                .map(|item| ProjectRow { git: item.git.as_ref().is_some_and(|git| git.available), id: item.id, name: item.name, path: item.path })
                .collect(),
            None => snapshot.projects.into_iter().map(|project| ProjectRow { id: project.id, name: project.name, path: project.path, git: false }).collect(),
        };
        if std::env::var_os("THREADTERM_GPUI_DEBUG").is_some() {
            for (project, list) in &trees {
                for tree in list {
                    eprintln!("tree {project} {:?} {:?} main={} missing={}", tree.path, tree.branch, tree.is_main, tree.missing);
                }
            }
        }
        self.trees = trees;
        self.sessions = snapshot.sessions;
        if first {
            let wanted = self.options.session.clone().filter(|id| self.sessions.iter().any(|s| &s.id == id));
            let latest = || {
                self.sessions
                    .iter()
                    .filter(|s| s.mode == "chat" && !s.archived && s.code_review.is_none())
                    .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
                    .map(|s| s.id.clone())
            };
            if let Some(id) = wanted.or_else(latest) {
                self.open_session(id, cx);
            }
        }
    }

    fn set_palette(&mut self, p: Palette, cx: &mut Context<Self>) {
        self.p = p;
        apply_theme(&p, cx);
        if let Some(chat) = &self.chat {
            chat.update(cx, |chat, cx| chat.set_palette(p, cx));
        }
    }

    fn on_incoming(&mut self, incoming: Incoming, cx: &mut Context<Self>) {
        let event = match incoming {
            Incoming::Event(event) => event,
            Incoming::Closed(reason) => {
                self.link = Link::Failed(reason);
                cx.notify();
                return;
            }
        };
        match event.event.as_str() {
            "chat.item" => {
                let Ok(data) = serde_json::from_value::<ChatItemEvent>(event.data) else { return };
                if let Some(chat) = &self.chat
                    && chat.read(cx).session_id == data.session_id
                {
                    chat.update(cx, |chat, cx| chat.on_item(event.seq, data.item, cx));
                }
            }
            "session.activity" => {
                let id = event.data.get("sessionId").and_then(Value::as_str).unwrap_or_default().to_owned();
                let Ok(activity) = serde_json::from_value::<SessionActivity>(event.data.get("activity").cloned().unwrap_or_default()) else { return };
                if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id)
                    && session.activity.as_ref().is_none_or(|old| old.revision <= activity.revision)
                {
                    session.activity = Some(activity);
                    cx.notify();
                }
            }
            "state.changed" | "session.status" | "session.created" | "session.removed" | "runtime.cursor" => {
                // Debounced: a burst of changes reads the snapshot once.
                self.refresh = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                    let _ = this.update(cx, |this, cx| this.reload(false, cx));
                }));
            }
            _ => {}
        }
    }

    fn open_session(&mut self, id: String, cx: &mut Context<Self>) {
        if self.active.as_deref() == Some(id.as_str()) {
            return;
        }
        if let Some(session) = self.sessions.iter().find(|s| s.id == id) {
            self.closed_projects.remove(&session.project_id.clone().unwrap_or_default());
        }
        let chat_mode = self.sessions.iter().find(|s| s.id == id).is_some_and(|s| s.mode == "chat");
        self.active = Some(id.clone());
        self.chat = chat_mode.then(|| {
            let (client, items) = match &self.link {
                Link::Fixture => (None, if id == "chat-1" { self.fixture_items.clone() } else { Vec::new() }),
                _ => (self.client(), Vec::new()),
            };
            let (p, zh) = (self.p, self.zh);
            cx.new(|cx| ChatView::new(id, client, items, p, zh, cx))
        });
        if let Some(chat) = &self.chat {
            if self.options.stream_test {
                stress::stream_into(chat.clone(), self.window, cx);
            } else if self.options.scroll_test {
                stress::scroll_through(chat.clone(), self.window, cx);
            }
        }
        cx.notify();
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
        div()
            .id(SharedString::from(format!("session-{}", session.id)))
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
            .on_click(cx.listener(move |this, _, _, cx| this.open_session(id.clone(), cx)))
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
                    .child(tile(&provider, 16., &p)),
            )
            .child(div().flex_1().min_w_0().truncate().text_color(if ended { p.muted } else { p.text }).child(SharedString::from(session.title.clone())))
            .when_some(dot, |this, color| this.child(div().flex_none().size(px(7.)).rounded_full().bg(color)))
            .into_any_element()
    }

    fn tree(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = self.p;
        let zh = self.zh;
        let tree = sidebar::Tree {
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
                Row::OtherBranches { project_id, count, open } => row(SharedString::from(format!("other-{project_id}")), 22.)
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
                Row::OlderSessions { key, count, open } => row(SharedString::from(format!("older-{key}")), 36.)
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
                Row::Session { session, depth } => self.session_row(session, depth, cx),
            });
        }
        out
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let zh = self.zh;
        let nav_row = |id: &'static str, glyph: &'static str, label: String, count: Option<String>| {
            div()
                .id(id)
                .h(px(28.))
                .mx(px(10.))
                .px(px(8.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .hover(move |s| s.bg(p.fill_hover))
                .child(icon(glyph, 15., p.primary))
                .child(div().flex_1().text_color(p.text).child(label))
                .when_some(count, |this, count| this.child(div().text_size(px(12.)).text_color(p.muted).child(count)))
        };
        let tree = sidebar::Tree {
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
        let (terminals, settled) = (tree.terminal_count(), tree.settled_count());
        let (link_label, link_color) = match &self.link {
            Link::Fixture => (if zh { "示例数据" } else { "Sample data" }.to_owned(), p.muted),
            Link::Connecting => (if zh { "正在连接运行时…" } else { "Connecting…" }.to_owned(), p.muted),
            Link::Connected(_) => (if zh { "已连接运行时（只读）" } else { "Connected (read-only)" }.to_owned(), p.running),
            Link::Failed(reason) => (format!("{}{reason}", if zh { "未连接：" } else { "Not connected: " }), rgb(0xff6961).into()),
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
                            .size(px(18.))
                            .rounded(px(5.))
                            .bg(linear_gradient(180., linear_color_stop(rgb(0x8f7dff), 0.), linear_color_stop(rgb(0x5a46e6), 1.)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("square-terminal", 12., hsla(0., 0., 1., 1.))),
                    )
                    .child(div().flex_1())
                    .child(icon_button("toggle-sidebar", "panel-left", &p).bg(p.fill_selected))
                    .child(div().w(px(4.)))
                    .child(icon_button("bell", "bell", &p))
                    .child(div().w(px(4.)))
                    .child(icon_button("new-chat", "square-pen", &p)),
            )
            .child(
                div()
                    .mx(px(10.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .bg(p.fill_selected)
                    .flex()
                    .items_center()
                    .gap(px(6.))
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
                    .child(div().flex_1().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(p.faint).child(if zh { "项目" } else { "Projects" })),
            )
            .child(div().id("tree").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().pb(px(8.)).children(self.tree(cx)))
            .when(settled > 0, |this| {
                this.child(
                    div()
                        .h(px(30.))
                        .mx(px(10.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(icon("chevron-right", 12., p.faint))
                        .child(if zh { "已收尾" } else { "Settled" })
                        .child(div().text_color(p.faint).child(SharedString::from(settled.to_string()))),
                )
            })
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
                    .child(icon("settings", 15., p.muted)),
            )
    }

    fn header(&self, session: Option<&Session>) -> impl IntoElement {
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
        let title = session.map(|s| s.title.clone()).unwrap_or_default();
        let project = session.and_then(|s| s.project_id.as_ref()).and_then(|id| self.projects.iter().find(|p| &p.id == id));
        let place = session.and_then(|s| s.worktree_path.clone()).or_else(|| project.map(|p| p.path.clone())).unwrap_or_default();
        let leaf = place.rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
        div()
            .h(px(46.))
            .flex_none()
            .pl(px(10.))
            .flex()
            .items_center()
            .bg(p.bg)
            .window_control_area(WindowControlArea::Drag)
            .child(icon_button("back", "chevron-left", &p))
            .child(
                div()
                    .ml(px(10.))
                    .w(px(286.))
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
                                .child(SharedString::from(format!("{} ·", project.name)))
                                .child(icon("git-branch", 10., p.muted))
                                .child(SharedString::from(leaf)),
                        )
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .h(px(30.))
                    .px(px(2.))
                    .rounded(px(8.))
                    .bg(p.soft)
                    .flex()
                    .items_center()
                    .child(icon_button("files", "file", &p))
                    .child(icon_button("find", "search", &p))
                    .child(icon_button("git", "git-branch", &p))
                    .child(icon_button("diff", "diff", &p))
                    .child(icon_button("browser", "globe", &p)),
            )
            .child(div().w(px(8.)))
            .child(icon_button("info", "info", &p))
            .child(icon_button("more", "ellipsis", &p))
            .child(div().w(px(20.)))
            .child(
                div()
                    .h_full()
                    .flex()
                    .child(control("min", "minus", WindowControlArea::Min, false))
                    .child(control("max", "square", WindowControlArea::Max, false))
                    .child(control("close", "x", WindowControlArea::Close, true)),
            )
    }

    fn tab_bar(&self, session: Option<&Session>) -> impl IntoElement {
        let p = self.p;
        div()
            .h(px(44.))
            .flex_none()
            .bg(p.tabbar)
            .pl(px(20.))
            .pr(px(12.))
            .flex()
            .items_end()
            .when_some(session, |this, session| {
                this.child(
                    div()
                        .h(px(34.))
                        .w(px(164.))
                        .px(px(10.))
                        .rounded_t(px(8.))
                        .bg(p.bg)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tile(&session.provider, 14., &p))
                        .child(div().flex_1().truncate().text_color(p.text).child(SharedString::from(session.title.clone())))
                        .child(icon("x", 12., p.muted)),
                )
            })
            .child(div().h(px(34.)).px(px(12.)).flex().items_center().child(icon("plus", 15., p.muted)))
            .child(div().flex_1())
            .child(div().h(px(34.)).flex().items_center().child(icon("ellipsis", 15., p.muted)))
    }

    fn composer(&self) -> impl IntoElement {
        let p = self.p;
        div()
            .w(px(760.))
            .flex_none()
            .mb(px(16.))
            .rounded(px(14.))
            .border_1()
            .border_color(p.border)
            .bg(p.composer)
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., 0.08), offset: point(px(0.), px(2.)), blur_radius: px(12.), spread_radius: px(-2.), inset: false }])
            .px(px(7.))
            .pb(px(7.))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(8.))
                    .pt(px(10.))
                    .text_size(px(13.5))
                    .line_height(px(20.25))
                    .child(Textarea::new(&self.composer).appearance(false).bordered(false).text_size(px(13.5))),
            )
            .child(
                div()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon_button("attach", "plus", &p))
                    .child(div().flex_1())
                    .child(
                        div()
                            .size(px(28.))
                            .rounded_full()
                            .bg(p.primary.opacity(0.45))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("arrow-up", 15., hsla(0., 0., 1., 1.))),
                    ),
            )
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let session = self.active.as_ref().and_then(|id| self.sessions.iter().find(|s| &s.id == id)).cloned();
        let body: AnyElement = match (&self.chat, &session) {
            (Some(chat), _) => chat.clone().into_any_element(),
            (None, Some(session)) => div()
                .size_full()
                .pt(px(120.))
                .flex()
                .justify_center()
                .text_color(p.muted)
                .child(SharedString::from(if session.mode == "terminal" {
                    if self.zh { "终端会话：试点暂不包含终端视图" } else { "Terminal sessions are not part of this pilot" }
                } else if self.zh {
                    "（无内容）"
                } else {
                    "(empty)"
                }))
                .into_any_element(),
            (None, None) => div().size_full().into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .bg(p.bg)
            .font_family(UI_FONT)
            .text_color(p.text)
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.header(session.as_ref()))
                    .child(self.tab_bar(session.as_ref()))
                    .child(div().flex_1().min_h_0().child(body))
                    .when_some(self.status.clone(), |this, status| {
                        this.child(div().px(px(20.)).py(px(4.)).text_size(px(11.)).text_color(p.muted).child(SharedString::from(status)))
                    })
                    .child(div().flex().justify_center().child(self.composer())),
            )
    }
}

fn apply_theme(p: &Palette, cx: &mut App) {
    Theme::change(if p.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let theme = Theme::global_mut(cx);
    theme.font_family = UI_FONT.into();
    theme.font_size = px(13.);
    theme.mono_font_family = MONO_FONT.into();
    theme.mono_font_size = px(12.);
    theme.radius = px(6.);
    theme.colors.background = p.bg;
    theme.colors.foreground = p.text;
    theme.colors.border = p.border;
    theme.colors.muted = p.soft;
    theme.colors.muted_foreground = p.muted;
    theme.colors.accent = p.soft;
    theme.colors.accent_foreground = p.text;
    theme.colors.table = hsla(0., 0., 0., 0.);
    theme.colors.table_head = hsla(0., 0., 0., 0.);
    theme.colors.table_head_foreground = p.text;
    theme.colors.table_row_border = p.border;
    theme.colors.link = p.primary;
    theme.colors.caret = p.primary;
    theme.colors.selection = p.primary.opacity(0.28);
    theme.colors.input = p.border;
    theme.colors.ring = p.primary;
    theme.colors.table_hover = hsla(0., 0., 0., 0.);
    match serde_json::from_value::<HighlightTheme>(p.highlight_json()) {
        Ok(highlight) => theme.highlight_theme = Arc::new(highlight),
        Err(error) => eprintln!("syntax theme: {error}"),
    }
    Theme::sync_base(cx);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let theme = if flag("--light") { Some(false) } else if flag("--dark") { Some(true) } else { None };
    let options = Options { fixture: flag("--fixture"), theme, session: value("--session"), stream_test: flag("--stream-test"), scroll_test: flag("--scroll-test"), selection_probe: flag("--selection-probe") };
    let palette = if theme == Some(false) { Palette::light() } else { Palette::dark() };
    let (island, island_demo) = (flag("--island") || flag("--island-demo"), flag("--island-demo"));
    let started = Instant::now();

    gpui_kit::application().with_assets(assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        apply_theme(&palette, cx);
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1420.), px(880.)), cx))),
            titlebar: Some(TitlebarOptions { title: Some("ThreadTerm (GPUI prototype)".into()), appears_transparent: true, traffic_light_position: None }),
            ..Default::default()
        };
        if island {
            island::open(island_demo, cx);
            eprintln!("island opened after {} ms", started.elapsed().as_millis());
            return;
        }
        gpui_kit::open_window(window_options, cx, |window, cx| cx.new(|cx| Shell::new(palette, options, window, cx))).expect("open window");
        eprintln!("window opened after {} ms", started.elapsed().as_millis());
    });
}

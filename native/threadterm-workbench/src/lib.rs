//! A scoped native workbench. Initialize gpui-kit in the host and forward runtime events to the entity.
mod files;
mod git;
mod model;
mod ui;

use gpui_kit::{
    component::input::{EditorState, InputEvent, InputState, Position, TextareaState},
    *,
};
pub use model::Scope;
use model::*;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::Arc,
    time::Duration,
};
use threadterm_client::{Client, protocol::RuntimeEvent};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Chinese,
}

#[derive(Clone)]
pub struct WorkbenchTheme {
    pub background: Hsla,
    pub panel: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub border: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub accent: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub ui_font: SharedString,
    pub mono_font: SharedString,
}
impl Default for WorkbenchTheme {
    fn default() -> Self {
        Self {
            background: rgb(0x1e1e1e).into(),
            panel: rgb(0x1e1e1e).into(),
            text: rgb(0xececec).into(),
            muted: rgb(0x98989d).into(),
            faint: rgb(0x85858a).into(),
            border: rgba(0xffffff16).into(),
            hover: rgba(0xffffff0e).into(),
            selected: rgba(0x0a84ff25).into(),
            accent: rgb(0x0a84ff).into(),
            success: rgb(0x30d158).into(),
            warning: rgb(0xff9f0a).into(),
            danger: rgb(0xff453a).into(),
            ui_font: "Segoe UI".into(),
            mono_font: "Cascadia Mono".into(),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Files,
    Search,
    SourceControl,
    AgentChanges,
}

#[derive(Clone, PartialEq, Eq)]
enum Target {
    File(String),
    Git(String, bool),
    Review {
        path: String,
        from: String,
        to: Option<String>,
    },
}
impl Target {
    fn path(&self) -> &str {
        match self {
            Self::File(p) | Self::Git(p, _) | Self::Review { path: p, .. } => p,
        }
    }
}
struct Buffer {
    state: Entity<EditorState>,
    saved: String,
    fingerprint: String,
    readonly: bool,
    _subscription: Subscription,
}
enum Detail {
    Loading,
    Text(Buffer),
    Image(Arc<Image>),
    Page(Page, Entity<EditorState>),
    Diff(Vec<DiffRow>),
    Notice(String),
}
enum Loaded {
    Text(Document),
    Page(Page),
}
struct Confirmation {
    path: String,
    untracked: bool,
    snapshot: Fingerprints,
}

/// What the panel tells its host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkbenchEvent {
    /// The user closed the side bar (its close button, or the open view's switcher button).
    Closed,
}

pub struct Workbench {
    /// The host draws the view switcher itself (the app's header tool group): hide the panel's own strip.
    strip: bool,
    client: Client,
    scope: Scope,
    lang: Language,
    theme: WorkbenchTheme,
    view: View,
    visible: bool,
    sessions: HashSet<String>,
    session: Option<String>,
    tree: Tree,
    status: Option<Status>,
    branches: Option<Branches>,
    closed_groups: HashSet<Group>,
    review: Option<Review>,
    checkpoint: Option<String>,
    review_files: Option<ReviewFiles>,
    query: Entity<InputState>,
    include: Entity<InputState>,
    exclude: Entity<InputState>,
    page_percent: Entity<InputState>,
    message: Entity<TextareaState>,
    clear_message: bool,
    filters: bool,
    options: [bool; 3],
    search: Option<SearchResult>,
    closed_files: HashSet<String>,
    debounce: Option<Task<()>>,
    refresh_task: Option<Task<()>>,
    target: Option<Target>,
    detail: Detail,
    loaded: Option<Loaded>,
    jump: Option<Position>,
    drafts: HashMap<(Scope, String), Buffer>,
    confirm: Option<Confirmation>,
    confirm_reload: bool,
    issue: Option<String>,
    busy: bool,
    sequence: u64,
    tickets: HashMap<String, u64>,
    _subscriptions: Vec<Subscription>,
}
impl EventEmitter<WorkbenchEvent> for Workbench {}

impl Workbench {
    pub fn new(
        client: Client,
        scope: Scope,
        lang: Language,
        theme: WorkbenchTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tr = |en, zh| if lang == Language::Chinese { zh } else { en };
        let mut input =
            |label: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(label));
        let query = input(tr("Search in files", "在文件中搜索"));
        let include = input(tr("e.g. src, *.ts", "例如 src, *.ts"));
        let exclude = input(tr("e.g. dist, *.min.js", "例如 dist, *.min.js"));
        let page_percent = input("0–100");
        let message = cx.new(|cx| {
            TextareaState::new(window, cx).rows(2).placeholder(tr(
                "Message (Ctrl+Enter to commit)",
                "提交说明（Ctrl+Enter 提交）",
            ))
        });
        let mut subs: Vec<_> = [&query, &include, &exclude]
            .into_iter()
            .map(|e| {
                cx.subscribe(e, |this: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.queue_search(cx)
                    }
                })
            })
            .collect();
        subs.push(
            cx.subscribe(&page_percent, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.jump_to_percent(cx);
                }
            }),
        );
        subs.push(cx.subscribe(&message, |this, _, event: &InputEvent, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: true,
                    ..
                }
            ) {
                this.commit(cx);
            }
        }));
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.queue_refresh(cx);
            }
        }));
        let mut this = Self {
            strip: true,
            client,
            scope,
            lang,
            theme,
            view: View::Files,
            visible: true,
            sessions: HashSet::new(),
            session: None,
            tree: Tree::default(),
            status: None,
            branches: None,
            closed_groups: HashSet::new(),
            review: None,
            checkpoint: None,
            review_files: None,
            query,
            include,
            exclude,
            page_percent,
            message,
            clear_message: false,
            filters: false,
            options: [false; 3],
            search: None,
            closed_files: HashSet::new(),
            debounce: None,
            refresh_task: None,
            target: None,
            detail: Detail::Loading,
            loaded: None,
            jump: None,
            drafts: HashMap::new(),
            confirm: None,
            confirm_reload: false,
            issue: None,
            busy: false,
            sequence: 0,
            tickets: HashMap::new(),
            _subscriptions: subs,
        };
        this.refresh(cx);
        this
    }
    fn t(&self, en: &'static str, zh: &'static str) -> &'static str {
        if self.lang == Language::Chinese {
            zh
        } else {
            en
        }
    }
    /// Switch project/worktree. Unsaved editors can be reopened when returning to their scope.
    pub fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.scope == scope {
            return;
        }
        self.leave_detail(cx);
        self.scope = scope;
        self.session = None;
        self.sessions.clear();
        self.review = None;
        self.review_files = None;
        self.checkpoint = None;
        self.tree = Tree::default();
        self.status = None;
        self.branches = None;
        self.search = None;
        self.tickets.clear();
        self.busy = false;
        self.confirm = None;
        self.debounce = None;
        self.reset_message(cx);
        self.refresh(cx)
    }
    /// Show or hide the panel's own view switcher (hidden when the host's header switches views).
    pub fn set_strip(&mut self, show: bool, cx: &mut Context<Self>) {
        self.strip = show;
        cx.notify();
    }
    pub fn set_theme(&mut self, theme: WorkbenchTheme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }
    /// Close the side bar (the host's switcher pressed the open view again).
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        if self.visible {
            self.leave_detail(cx);
            self.visible = false;
            cx.notify();
        }
    }
    /// Put the cursor in the search box (the host opened 搜索 from its own switcher).
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |input, cx| input.focus(window, cx));
    }
    /// The open view, while the side bar shows.
    pub fn open_view(&self) -> Option<View> {
        self.visible.then_some(self.view)
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn set_client(&mut self, client: Client, cx: &mut Context<Self>) {
        self.client = client;
        self.tickets.clear();
        self.busy = false;
        self.confirm = None;
        self.refresh(cx)
    }
    /// Supply the IDs in the current worktree and its selected review session from the shell store.
    pub fn set_sessions(
        &mut self,
        members: impl IntoIterator<Item = String>,
        active: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.sessions = members.into_iter().collect();
        let next = active.filter(|s| self.sessions.contains(s));
        if self.session != next {
            if self.view == View::AgentChanges {
                self.leave_detail(cx);
            }
            self.session = next;
            self.review = None;
            self.review_files = None;
            self.checkpoint = None;
            self.tickets.remove("review");
            self.tickets.remove("review-files");
            if self.view == View::AgentChanges {
                self.refresh(cx)
            }
        }
    }
    pub fn on_runtime_event(&mut self, event: &RuntimeEvent, cx: &mut Context<Self>) {
        if self.visible && self.scope.touched(event, &self.sessions) {
            self.queue_refresh(cx)
        }
    }
    fn queue_refresh(&mut self, cx: &mut Context<Self>) {
        if !self.visible || self.refresh_task.is_some() {
            return;
        }
        self.refresh_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(75))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.refresh_task = None;
                this.refresh(cx);
            });
        }));
    }
    pub fn select_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.debounce = None;
        self.tickets.retain(|key, _| key == "mutation");
        self.leave_detail(cx);
        self.view = view;
        self.visible = true;
        self.confirm = None;
        self.branches = None;
        self.refresh(cx)
    }
    /// Superseding a read invalidates its callback even if the old connection answers last.
    fn request<T: 'static, E: std::fmt::Display + 'static>(
        &mut self,
        key: impl Into<String>,
        future: impl Future<Output = Result<T, E>> + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let key = key.into();
        self.sequence += 1;
        let ticket = self.sequence;
        self.tickets.insert(key.clone(), ticket);
        cx.spawn(async move |weak, cx| {
            let result = future.await;
            let _ = weak.update(cx, |this, cx| {
                if this.tickets.get(&key) != Some(&ticket) {
                    return;
                }
                this.tickets.remove(&key);
                if key == "mutation" {
                    this.busy = false;
                }
                match result {
                    Ok(value) => apply(this, value, cx),
                    Err(err) => {
                        let error = err.to_string();
                        let message = if error.contains("file_conflict") || error.contains("index_conflict") {
                            this.t("The file or index changed on disk. Review the current version before trying again.",
                                "文件或索引已更改，请检查当前版本后重试。").to_owned()
                        } else if error.contains("binary_file") {
                            this.t("This file is not supported UTF-8 text.", "此文件不是受支持的 UTF-8 文本。").into()
                        } else {
                            error
                        };
                        if key == "detail" && !this.dirty(cx) {
                            this.detail = Detail::Notice(message);
                        } else {
                            this.issue = Some(message);
                        }
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify()
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        if let Some(target) = self.target.clone() {
            match target {
                Target::File(_) if self.dirty(cx) || self.busy => {}
                Target::File(p) => self.read_file(p, cx),
                other => self.read_diff(other, cx),
            }
        } else {
            match self.view {
                View::Files => {
                    let dirs = self.tree.expanded.clone();
                    self.list(String::new(), cx);
                    for dir in dirs {
                        self.list(dir, cx)
                    }
                }
                View::Search => self.queue_search(cx),
                View::SourceControl => {
                    self.load_status(cx);
                    if self.branches.is_some() {
                        self.load_branches(cx)
                    }
                }
                View::AgentChanges => self.load_review(cx),
            }
        }
        cx.notify()
    }
    fn queue_search(&mut self, cx: &mut Context<Self>) {
        self.debounce = None;
        self.tickets.remove("search");
        self.search = None;
        let query = self.query.read(cx).value();
        if query.trim().is_empty() {
            cx.notify();
            return;
        }
        let mut args = json!({"query":query.to_string(),"caseSensitive":self.options[0],"wholeWord":self.options[1],"regex":self.options[2]});
        for (key, field) in [("include", &self.include), ("exclude", &self.exclude)] {
            let value = field.read(cx).value();
            if !value.trim().is_empty() {
                args[key] = json!(value.to_string())
            }
        }
        let params = self.scope.params(args);
        self.debounce = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.request(
                    "search",
                    this.client.call("filesystem.search", params),
                    |this, result, cx| {
                        this.search = Some(result);
                        this.closed_files.clear();
                        this.issue = None;
                        cx.notify()
                    },
                    cx,
                )
            });
        }));
        cx.notify()
    }
}

#[cfg(test)]
mod tests;

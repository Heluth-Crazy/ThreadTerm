//! A scoped native workbench. Initialize gpui-kit in the host and forward runtime events to the entity.
mod content; // ux-w2
mod file_comments;
mod file_context;
mod files;
mod git;
pub mod icons;
mod model;
mod office;
pub mod panel_size;
pub mod reveal;
pub mod review;
mod scm_actions;
mod scm_compare;
mod scm_rows;
mod scm_ui;
mod search;
pub mod sidebar; // ux-w1
pub mod switcher;
mod ui;

pub use file_context::FileContext;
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
    pub dark: bool,
    pub background: Hsla,
    pub panel: Hsla,
    pub raised: Hsla,
    pub control: Hsla,
    pub on_accent: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub border: Hsla,
    pub search_marks: Option<[threadterm_mac::MarkColors; 2]>,
    pub hover: Hsla,
    pub selected: Hsla,
    pub accent: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub ui_font: SharedString,
    pub mono_font: SharedString,
}
impl From<&WorkbenchTheme> for threadterm_mac::Tokens {
    fn from(p: &WorkbenchTheme) -> Self {
        Self {
            dark: p.dark, surface: p.background, raised: p.raised, control: p.control,
            text: p.text, muted: p.muted, faint: p.faint, border: p.border,
            hover: p.hover, selected: p.selected, accent: p.accent, danger: p.danger,
            on_accent: p.on_accent,
        }
    }
}
impl Default for WorkbenchTheme {
    fn default() -> Self {
        let tokens = threadterm_mac::Tokens::neutral(true);
        Self {
            dark: true,
            raised: tokens.raised,
            control: tokens.control,
            on_accent: tokens.on_accent,
            background: rgb(0x1e1e1e).into(),
            panel: rgb(0x1e1e1e).into(),
            text: rgb(0xececec).into(),
            muted: rgb(0x98989d).into(),
            faint: rgb(0x85858a).into(),
            border: rgba(0xffffff16).into(),
            search_marks: None,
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

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Target {
    File(String),
    External {
        id: String,
        path: String,
    },
    Git(String, bool),
    /// Whole working-tree review, including staged plus unstaged changes.
    GitBranch(String),
    InitialWorkingTree(String),
    Compare {
        path: String,
        original_path: Option<String>,
        base: Value,
        merge_base: String,
        committed_only: bool,
    },
    Commit {
        path: String,
        original_path: Option<String>,
        commit: String,
    },
    Review {
        path: String,
        from: String,
        to: Option<String>,
    },
}
impl Target {
    fn path(&self) -> &str {
        match self {
            Self::Compare { path: p, .. }
            | Self::Commit { path: p, .. }
            | Self::External { path: p, .. }
            | Self::File(p)
            | Self::Git(p, _)
            | Self::GitBranch(p)
            | Self::InitialWorkingTree(p)
            | Self::Review { path: p, .. } => p,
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
    Office(Entity<office::Preview>),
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkbenchEvent {
    /// The user closed the side bar (its close button, or the open view's switcher button).
    Closed,
    Compose {
        session_id: String,
        text: String,
    },
    AttachFileContext {
        session_id: String,
        context: FileContext,
    },
    PreviewAddress(String),
    // ux-w2 · navigation in a hosted sidebar opens the session’s content pane.
    OpenContentFile {
        path: String,
        location: Option<(u32, u32)>,
    },
    OpenExternalFile {
        path: String,
        id: String,
    },
    OpenContentDiff {
        path: String,
        scope: String,
    },
    /// A retained Files or Search surface opened a file. Panel hosts use this
    /// to update their preview tab while the workbench keeps the editor state
    /// needed when the user returns to the surface.
    PreviewContentFile {
        path: String,
        location: Option<(u32, u32)>,
        /// Pinning is add-only. A following ordinary click must never unpin
        /// an already pinned preview.
        pin: bool,
    },
    /// Completion for a panel-host initiated save. The host keeps its close
    /// confirmation open until the exact optimistic write has settled.
    PanelDocumentSaved {
        path: String,
        clean: bool,
    },
    PanelDocumentSaveFailed {
        path: String,
        message: String,
    },
}

pub struct Workbench {
    /// The host draws the view switcher itself (the app's header tool group): hide the panel's own strip.
    strip: bool,
    sidebar_list: bool, // ux-w1
    sidebar_focus: FocusHandle,
    /// The Git panel's branch list takes focus while open, so Esc closes it.
    branch_menu_focus: FocusHandle,
    navigation_host: bool, // ux-w2 · tree and search live outside the content pane
    /// The right-panel host owns its tab strip. Files retain the local editor
    /// state and report preview intent to that strip.
    panel_host: bool,
    panel_document_projection: bool,
    /// The native panel keeps its Files navigator on the right of a file
    /// preview. These are local layout choices for this retained workbench.
    panel_explorer_width: f32,
    panel_explorer_available_width: f32,
    panel_explorer_collapsed: bool,
    panel_explorer_drag: Option<(f32, f32)>,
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
    status_fresh: bool,
    status_refresh_failed: bool,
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
    search: search::SearchState,
    file_finder: files::FileFinderState,
    search_menu: Option<search::ResultMenu>,
    project_root: Option<std::path::PathBuf>,
    file_workspace: files::FileWorkspaceState,
    file_comments: file_comments::FileCommentsState,
    scm: scm_ui::ScmState,
    session_names: HashMap<String, String>,
    active_session: Option<String>,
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
    issue_detail: Option<String>,
    show_issue_detail: bool,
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
        let query = input(tr("Search current worktree", "搜索当前工作树的文件内容"));
        let include = input(tr("e.g. src, *.ts", "例如 src, *.ts"));
        let exclude = input(tr("e.g. dist, *.min.js", "例如 dist, *.min.js"));
        let page_percent = input("0–100");
        let stash_message = input(tr("Message (optional)", "说明（可选）"));
        let file_finder = files::FileFinderState::new(window, lang, cx);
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
        subs.push(
            cx.subscribe(&file_finder.input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.queue_file_finder(cx)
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
            sidebar_list: false, // ux-w1
            sidebar_focus: cx.focus_handle(),
            branch_menu_focus: cx.focus_handle(),
            navigation_host: false, // ux-w2
            panel_host: false,
            panel_document_projection: false,
            panel_explorer_width: 256.,
            panel_explorer_available_width: 0.,
            panel_explorer_collapsed: false,
            panel_explorer_drag: None,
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
            status_fresh: false,
            status_refresh_failed: false,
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
            search: Default::default(),
            file_finder,
            search_menu: None,
            project_root: None,
            file_workspace: Default::default(),
            file_comments: Default::default(),
            scm: Default::default(),
            session_names: Default::default(),
            active_session: None,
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
            issue_detail: None,
            show_issue_detail: false,
            busy: false,
            sequence: 0,
            tickets: HashMap::new(),
            _subscriptions: subs,
        };
        this.init_scm_actions(stash_message);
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
        self.file_workspace = Default::default();
        self.file_comments = Default::default();
        let stash_message = self.scm.actions.stash_message.clone();
        self.scm = Default::default();
        if let Some(stash_message) = stash_message {
            self.init_scm_actions(stash_message);
        }
        self.session_names.clear();
        self.active_session = None;
        self.session = None;
        self.sessions.clear();
        self.review = None;
        self.review_files = None;
        self.checkpoint = None;
        self.tree = Tree::default();
        self.file_finder.reset();
        self.status = None;
        self.branches = None;
        self.search.clear();
        self.search_menu = None;
        self.project_root = None;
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
            if !self.file_is_active() {
                self.leave_detail(cx);
            }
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
    pub fn file_is_active(&self) -> bool {
        matches!(
            self.target,
            Some(Target::File(_) | Target::External { .. } | Target::Commit { .. })
        )
    }

    pub fn show_session(&mut self, cx: &mut Context<Self>) {
        if self.file_is_active() {
            self.leave_detail(cx);
            cx.notify();
        }
    }

    pub fn set_host_sessions(
        &mut self,
        sessions: &[threadterm_client::protocol::Session],
        members: &[String],
        active: Option<String>,
        providers: &[threadterm_client::protocol::ProviderCapability],
        cx: &mut Context<Self>,
    ) {
        let scoped = sessions.iter().filter(|s| members.contains(&s.id));
        self.set_session_names(
            scoped
                .clone()
                .map(|s| (s.id.clone(), s.title.clone()))
                .collect(),
        );
        let recipients = scoped
            .filter(|s| s.mode == "chat" && !s.archived)
            .map(|s| (s.id.clone(), s.title.clone()))
            .collect::<Vec<_>>();
        let active_chat = active.filter(|id| recipients.iter().any(|(s, _)| s == id));
        self.set_compose_recipients(recipients, active_chat, cx);
        self.set_reviewers(
            providers
                .iter()
                .filter(|p| p.installed && p.chat)
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect(),
            cx,
        );
    }

    pub fn append_draft(
        composer: &Entity<TextareaState>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        composer.update(cx, |draft, cx| {
            let old = draft.value();
            let next = if old.is_empty() {
                text.to_owned()
            } else {
                format!("{old}\n{text}")
            };
            draft.set_value(next, window, cx);
            draft.focus(window, cx);
        });
    }

    pub fn set_session_names(&mut self, names: HashMap<String, String>) {
        self.session_names = names;
    }

    /// Opens the real commit history surface requested by Review's More menu.
    pub fn open_review_history(&mut self, cx: &mut Context<Self>) {
        self.view = View::SourceControl;
        self.visible = true;
        self.show_scm_history(cx);
    }

    /// Performs the branch's current sync action. Pull wins when the upstream
    /// is ahead, push is previewed when only the local branch is ahead, and an
    /// otherwise up-to-date branch fetches remote state.
    pub fn open_review_sync(&mut self, cx: &mut Context<Self>) {
        self.view = View::SourceControl;
        self.visible = true;
        self.scm.surface = scm_ui::ScmSurface::Changes;
        self.scm.branch_mode = false;
        self.request(
            "review-sync-status",
            self.client.call("git.status", self.scope.params(json!({}))),
            |this, status: Status, cx| {
                let behind = status.behind;
                let ahead = status.ahead;
                let has_upstream = status.upstream.is_some();
                this.status = Some(status);
                if behind > 0 && has_upstream {
                    this.mutation("git.pull", json!({}), cx);
                } else if ahead > 0 && has_upstream {
                    this.prepare_push(cx);
                } else {
                    this.mutation("git.fetch", json!({}), cx);
                }
            },
            cx,
        );
    }

    /// Chat-capable recipients are owned by Shell; the Files workspace only
    /// chooses one and never treats a terminal as a message destination.
    pub fn set_compose_recipients(
        &mut self,
        recipients: Vec<(String, String)>,
        active_chat: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.file_workspace
            .set_compose_recipients(recipients, active_chat);
        cx.notify();
    }

    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn set_client(&mut self, client: Client, cx: &mut Context<Self>) {
        self.client = client;
        self.tickets.clear();
        self.busy = false;
        self.confirm = None;
        if matches!(self.detail, Detail::Office(_)) {
            self.detail = Detail::Loading;
            self.open_office_preview(cx);
        }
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
        let active = active.filter(|s| self.sessions.contains(s));
        let next = if active == self.active_session {
            self.session
                .clone()
                .filter(|s| self.sessions.contains(s))
                .or_else(|| active.clone())
        } else {
            active.clone()
        };
        if self.active_session != active {
            self.active_session = active;
            self.load_session_documents(cx);
        }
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
            if self.view != View::SourceControl {
                self.status = None;
            }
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
        let file_active = self.file_is_active();
        self.tickets.retain(|key, _| {
            matches!(key.as_str(), "mutation" | "status-badge") || (file_active && key == "detail")
        });
        if !file_active {
            self.leave_detail(cx);
        }
        self.search_menu = None;
        self.issue = None;
        self.issue_detail = None;
        self.show_issue_detail = false;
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
                    Err(_) if key == "scm-history" => this.scm.history_failed = true,
                    Err(err) => {
                        let error = err.to_string();
                        this.issue_detail = None;
                        this.show_issue_detail = false;
                        let message = if key == "status" {
                            this.status = None;
                            this.status_fresh = false;
                            this.status_refresh_failed = true;
                            this.confirm = None;
                            this.scm.actions.amend_subject = None;
                            this.issue_detail = Some(error);
                            this.t(
                                "The staging list could not be refreshed.",
                                "暂存清单未能刷新。",
                            )
                            .to_owned()
                        } else if let Some(summary) = git::stale_commit_notice(&error, this.lang).filter(|_| key == "mutation") {
                            this.load_status(cx);
                            this.issue_detail = Some(error);
                            summary.into()
                        } else if error.contains("file_conflict") || error.contains("index_conflict") {
                            this.t("The file or index changed on disk. Review the current version before trying again.",
                                "文件或索引已更改，请检查当前版本后重试。").to_owned()
                        } else if error.contains("binary_file") {
                            this.t("This file is not supported UTF-8 text.", "此文件不是受支持的 UTF-8 文本。").into()
                        } else if let Some(compact) = review::compact_git_error(&error) {
                            this.issue_detail = Some(error);
                            compact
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
        if (self.view == View::Files || !self.strip)
            && self.view != View::SourceControl
            && self.status.is_none()
            && !self.tickets.contains_key("status-badge")
        {
            let request = self
                .client
                .call::<Status>("git.status", self.scope.params(json!({})));
            self.request(
                "status-badge",
                async move { Ok::<_, String>(request.await.ok()) },
                |this, status, _| {
                    if this.view != View::SourceControl {
                        this.status = status;
                    }
                },
                cx,
            );
        }
        if let Some(target) = self.target.clone() {
            match target {
                Target::File(_) if self.dirty(cx) || self.busy => {}
                Target::File(p) => self.read_file(p, cx),
                Target::External { id, .. } if !self.busy => self.read_external_file(id, cx),
                other => self.read_diff(other, cx),
            }
        }
        if self.target.is_none() || self.file_is_active() {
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
    pub fn set_project_root(&mut self, root: Option<std::path::PathBuf>) {
        self.project_root = root;
    }
}

#[cfg(test)]
mod tests;

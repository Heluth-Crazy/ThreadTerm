use super::history::CatalogHistory;
use super::*;
use crate::widgets_status::{StatusWord, status_word};
use base64::Engine as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogScope {
    All,
    Chat,
    Terminal,
    Group,
    Active,
    Recent,
    Followed,
    Bookmarked,
    Archived,
}

fn catalogue_scope_options(zh: bool) -> [(CatalogScope, &'static str, &'static str); 9] {
    [
        (CatalogScope::All, "all", if zh { "全部" } else { "All" }),
        (
            CatalogScope::Chat,
            "chat",
            if zh { "聊天" } else { "Chats" },
        ),
        (
            CatalogScope::Terminal,
            "terminal",
            if zh { "终端" } else { "Terminals" },
        ),
        (
            CatalogScope::Group,
            "group",
            if zh { "群聊" } else { "Group chats" },
        ),
        (
            CatalogScope::Active,
            "active",
            if zh { "运行中" } else { "Running" },
        ),
        (
            CatalogScope::Recent,
            "recent",
            if zh { "最近" } else { "Recent" },
        ),
        (
            CatalogScope::Followed,
            "followed",
            if zh { "已关注" } else { "Followed" },
        ),
        (
            CatalogScope::Bookmarked,
            "bookmarked",
            if zh { "已收藏" } else { "Bookmarked" },
        ),
        (
            CatalogScope::Archived,
            "archived",
            if zh { "已归档" } else { "Archived" },
        ),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogLayout {
    Cards,
    List,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogPopup {
    Project,
    Directory,
    Status,
    Intent,
    Page,
}
#[derive(Clone, Debug, Default)]
struct CatalogPreview {
    text: String,
    hits: Vec<CatalogHit>,
    issue: Option<String>,
    complete: bool,
}
#[derive(Clone, Debug, Default)]
struct CatalogHit {
    item_id: String,
    created_at: String,
    text: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewKind {
    Chat,
    Terminal,
    Group,
}
struct PreviewJob {
    key: String,
    kind: PreviewKind,
    method: &'static str,
    params: Value,
    generation: u64,
    query: String,
    continuation: bool,
}
#[derive(Clone)]
struct FilterOption {
    value: Option<String>,
    label: String,
    selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BrowseFilters {
    scope: CatalogScope,
    project: Option<String>,
    directory: Option<String>,
    status: Option<String>,
    intent: Option<String>,
}

impl BrowseFilters {
    fn capture(
        scope: CatalogScope,
        project: Option<String>,
        directory: Option<String>,
        status: Option<String>,
        intent: Option<String>,
    ) -> Self {
        Self {
            scope,
            project,
            directory,
            status,
            intent,
        }
    }

    fn global_search() -> Self {
        Self::capture(CatalogScope::All, None, None, None, None)
    }
}

pub struct TerminalsPage {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    focus: FocusHandle,
    scroll: ScrollHandle,
    row_focus: HashMap<String, FocusHandle>,
    row_anchors: HashMap<String, ScrollAnchor>,
    keyboard_row: Option<String>,
    // Menus take focus so Escape can dismiss them consistently. Keep the
    // invoking control so dismissal returns keyboard users to where they were.
    layer_return_focus: Option<WeakFocusHandle>,
    history_close_focus: FocusHandle,
    search: Entity<InputState>,
    scope: CatalogScope,
    layout: CatalogLayout,
    project: Option<String>,
    directory: Option<String>,
    status: Option<String>,
    intent: Option<String>,
    saved_search_filters: Option<BrowseFilters>, // ux2-d
    popup: Option<CatalogPopup>,
    card_menu: Option<String>,
    menu_position: Option<Bounds<Pixels>>,
    previews: HashMap<String, CatalogPreview>,
    preview_queue: VecDeque<PreviewJob>,
    previews_in_flight: usize,
    preview_generation: u64,
    preview_query: String,
    preview_pending: bool,
    preview_debounce: Option<Task<()>>,
    selected: HashSet<String>,
    expanded: HashSet<String>,
    inspected: Option<String>,
    manual_order: bool,
    history: Option<Entity<CatalogHistory>>,
    issue: Option<String>,
    busy: HashSet<String>,
    ordering: bool,
    _subscriptions: Vec<Subscription>,
}

impl TerminalsPage {
    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let zh = store.read(cx).zh();
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if zh {
                "搜索会话标题或消息正文"
            } else {
                "Search session titles or messages"
            })
        });
        let subscriptions = vec![
            cx.subscribe(&store, |this, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Ready | StoreEvent::Changed) {
                    if matches!(event, StoreEvent::Ready) {
                        // Retry a live query after reconnect. The generation
                        // fence prevents responses from the previous client
                        // from entering the new result set.
                        this.restart_search(cx);
                    }
                    cx.notify();
                }
            }),
            cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.restore_browse_filters_if_search_cleared(cx);
                    this.restart_search(cx);
                }
            }),
        ];
        Self {
            store,
            shell,
            p,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            row_focus: HashMap::new(),
            row_anchors: HashMap::new(),
            keyboard_row: None,
            layer_return_focus: None,
            history_close_focus: cx.focus_handle(),
            search,
            scope: CatalogScope::All,
            // A dense one-session-per-row list is the primary catalogue. Cards
            // remain available for people who use visual scanning.
            layout: CatalogLayout::List,
            project: None,
            directory: None,
            status: None,
            intent: None,
            saved_search_filters: None,
            popup: None,
            card_menu: None,
            menu_position: None,
            previews: HashMap::new(),
            preview_queue: VecDeque::new(),
            previews_in_flight: 0,
            preview_generation: 0,
            preview_query: String::new(),
            preview_pending: false,
            preview_debounce: None,
            selected: HashSet::new(),
            expanded: HashSet::new(),
            inspected: None,
            manual_order: false,
            history: None,
            issue: None,
            busy: HashSet::new(),
            ordering: false,
            _subscriptions: subscriptions,
        }
    }

    /// Palette callers use this after navigating here. Keeping the input state
    /// on the page preserves the query and scroll position when the user goes
    /// back to the catalogue.
    pub(crate) fn search_all_sessions(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filters = BrowseFilters::capture(
            self.scope,
            self.project.clone(),
            self.directory.clone(),
            self.status.clone(),
            self.intent.clone(),
        );
        if self.saved_search_filters.is_none() {
            self.saved_search_filters = Some(filters);
        }
        self.apply_browse_filters(BrowseFilters::global_search());
        self.search
            .update(cx, |input, cx| input.set_value(query, window, cx));
        self.restart_search(cx);
        cx.notify();
    }

    fn restore_browse_filters_if_search_cleared(&mut self, cx: &mut Context<Self>) {
        if !self.search.read(cx).value().is_empty() {
            return;
        }
        let Some(filters) = self.saved_search_filters.take() else {
            return;
        };
        self.apply_browse_filters(filters);
    }

    fn apply_browse_filters(&mut self, filters: BrowseFilters) {
        self.scope = filters.scope;
        self.project = filters.project;
        self.directory = filters.directory;
        self.status = filters.status;
        self.intent = filters.intent;
    }

    /// Starts a new search epoch. Empty queries intentionally do no transcript
    /// I/O: the catalogue already has titles, status and last-activity dates in
    /// the runtime snapshot. Non-empty queries wait briefly for typing to settle
    /// before the bounded scheduler is populated.
    fn restart_search(&mut self, cx: &mut Context<Self>) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.preview_queue.clear();
        self.previews.clear();
        self.preview_query.clear();
        self.preview_debounce.take();
        let query = normalized_query(self.search.read(cx).value().as_ref());
        self.preview_pending = !query.is_empty();
        if query.is_empty() {
            cx.notify();
            return;
        }
        let generation = self.preview_generation;
        self.preview_debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            let _ = this.update(cx, |this, cx| {
                if search_epoch_matches(
                    this.preview_generation,
                    normalized_query(this.search.read(cx).value().as_ref()).as_str(),
                    generation,
                    &query,
                ) {
                    this.begin_search(generation, query, cx);
                }
            });
        }));
        cx.notify();
    }

    fn begin_search(&mut self, generation: u64, query: String, cx: &mut Context<Self>) {
        if !search_epoch_matches(
            self.preview_generation,
            normalized_query(self.search.read(cx).value().as_ref()).as_str(),
            generation,
            &query,
        ) {
            return;
        }
        self.preview_query.clone_from(&query);
        self.preview_pending = true;
        let recent = self.recent_index(cx);
        let (sessions, groups) = {
            let store = self.store.read(cx);
            let sessions = store
                .sessions
                .iter()
                .filter(|session| {
                    session.code_review.is_none()
                        && self.session_matches_filters(session, store, &recent)
                })
                .cloned()
                .collect::<Vec<_>>();
            let groups = store
                .groups
                .iter()
                .filter(|group| self.group_matches_filters(group, store, &recent))
                .cloned()
                .collect::<Vec<_>>();
            (sessions, groups)
        };
        for session in sessions {
            let (kind, method, params) = if session.mode == "chat" {
                (
                    PreviewKind::Chat,
                    "chat.read",
                    // Search the recent tail first. Only a query that did not
                    // match this page continues to the runtime's full read.
                    json!({"sessionId": session.id, "limit": 120}),
                )
            } else {
                (
                    PreviewKind::Terminal,
                    "terminal.read",
                    json!({"sessionId": session.id, "tail": true, "limit": 8192}),
                )
            };
            self.preview_queue.push_back(PreviewJob {
                key: session.id,
                kind,
                method,
                params,
                generation,
                query: query.clone(),
                continuation: false,
            });
        }
        for group in groups {
            self.preview_queue.push_back(PreviewJob {
                key: group_preview_key(&group.id),
                kind: PreviewKind::Group,
                method: "group.read",
                params: json!({"id": group.id, "limit": 100}),
                generation,
                query: query.clone(),
                continuation: false,
            });
        }
        if self.preview_queue.is_empty() {
            self.preview_pending = false;
        }
        self.pump_previews(cx);
    }

    fn toggle_popup(
        &mut self,
        popup: CatalogPopup,
        bounds: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.card_menu = None;
        self.popup = (self.popup != Some(popup)).then_some(popup);
        self.menu_position = bounds;
        if self.popup.is_some() {
            self.remember_layer_focus(window, cx);
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn remember_layer_focus(&mut self, window: &Window, cx: &App) {
        if self.layer_return_focus.is_none() {
            self.layer_return_focus = window.focused(cx).map(|handle| handle.downgrade());
        }
    }

    fn has_top_layer(&self) -> bool {
        self.popup.is_some() || self.card_menu.is_some() || self.history.is_some()
    }
    fn select_filter(
        &mut self,
        popup: CatalogPopup,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.saved_search_filters = None;
        match popup {
            CatalogPopup::Project => {
                self.project = value;
                self.directory = None;
            }
            CatalogPopup::Directory => self.directory = value,
            CatalogPopup::Status => self.status = value,
            CatalogPopup::Intent => self.intent = value,
            CatalogPopup::Page => {}
        }
        self.popup = None;
        self.selected.clear();
        self.restart_search(cx);
        cx.notify();
    }
    fn set_scope(&mut self, scope: CatalogScope, cx: &mut Context<Self>) {
        self.saved_search_filters = None;
        self.scope = scope;
        self.popup = None;
        self.selected.clear();
        self.restart_search(cx);
        cx.notify();
    }
    fn toggle_selected(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.selected.insert(id.clone()) {
            self.selected.remove(&id);
        }
        cx.notify();
    }
    fn inspect(&mut self, id: String, cx: &mut Context<Self>) {
        self.inspected = Some(id);
        self.history = None;
        self.card_menu = None;
        cx.notify();
    }
    fn toggle_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.is_some() {
            self.history = None;
        } else {
            self.inspected = None;
            self.remember_layer_focus(window, cx);
            let (store, p) = (self.store.clone(), self.p);
            self.history = Some(cx.new(|cx| CatalogHistory::new(store, p, window, cx)));
            let close_focus = self.history_close_focus.clone();
            cx.on_next_frame(window, move |page, window, cx| {
                if page.history.is_some() {
                    close_focus.focus(window, cx);
                }
            });
        }
        self.popup = None;
        cx.notify();
    }

    fn move_row_focus(
        &mut self,
        current: &str,
        order: &[String],
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = order.iter().position(|id| id == current) else {
            return;
        };
        let next = if down {
            (index + 1).min(order.len().saturating_sub(1))
        } else {
            index.saturating_sub(1)
        };
        let target = order[next].clone();
        self.keyboard_row = Some(target.clone());
        if let Some(focus) = self.row_focus.get(&target) {
            window.focus(focus, cx);
        }
        if let Some(anchor) = self.row_anchors.get(&target) {
            anchor.scroll_to(window, cx);
        }
        cx.notify();
    }

    fn pump_previews(&mut self, cx: &mut Context<Self>) {
        while self.previews_in_flight < 4 {
            let Some(job) = self.preview_queue.pop_front() else {
                break;
            };
            let PreviewJob {
                key,
                kind,
                method,
                params,
                generation,
                query,
                continuation,
            } = job;
            // Create and poll the transport future only after this job owns one
            // of the four scheduler slots (safe even if request creation is eager).
            let requested_before = params
                .get("before")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let request = self.store.read(cx).request(method, params);
            self.previews_in_flight += 1;
            cx.spawn(async move |this, cx| {
                let result = request.await;
                let _ = this.update(cx, |this, cx| {
                    this.previews_in_flight = this.previews_in_flight.saturating_sub(1);
                    if search_epoch_matches(
                        this.preview_generation,
                        &this.preview_query,
                        generation,
                        &query,
                    ) {
                        match result {
                            Ok(value) if kind == PreviewKind::Group => {
                                let page = group_preview_page(&value, &query);
                                let matched = !page.preview.hits.is_empty();
                                let can_continue = page.has_more
                                    && page.before.is_some()
                                    && page.before != requested_before;
                                let mut preview = this.previews.remove(&key).unwrap_or_default();
                                if preview.text.is_empty() {
                                    preview.text.clone_from(&page.preview.text);
                                }
                                let mut older_hits = page.preview.hits;
                                older_hits.append(&mut preview.hits);
                                preview.hits = older_hits;
                                preview.issue = page.preview.issue;
                                preview.complete = matched || !can_continue;
                                this.previews.insert(key.clone(), preview);
                                if !matched
                                    && can_continue
                                    && let Some(before) = page.before
                                {
                                    let id = key.strip_prefix("group:").unwrap_or(&key).to_owned();
                                    this.preview_queue.push_back(PreviewJob {
                                        key,
                                        kind,
                                        method,
                                        params: json!({"id": id, "limit": 100, "before": before}),
                                        generation,
                                        query: query.clone(),
                                        continuation: true,
                                    });
                                }
                            }
                            Ok(value) => {
                                let preview = match kind {
                                    PreviewKind::Chat => chat_preview(&value, Some(&query)),
                                    PreviewKind::Terminal => terminal_preview(&value, &query),
                                    PreviewKind::Group => unreachable!(),
                                };
                                let continue_chat = kind == PreviewKind::Chat
                                    && !continuation
                                    && preview.hits.is_empty()
                                    && value.as_array().is_some_and(|items| items.len() == 120);
                                if continue_chat {
                                    let mut recent = preview;
                                    recent.complete = false;
                                    this.previews.insert(key.clone(), recent);
                                    this.preview_queue.push_back(PreviewJob {
                                        key: key.clone(),
                                        kind,
                                        method,
                                        // Omitted limit means the complete local
                                        // transcript; remote runtimes apply their
                                        // documented safety bound.
                                        params: json!({"sessionId": key}),
                                        generation,
                                        query: query.clone(),
                                        continuation: true,
                                    });
                                } else {
                                    this.previews.insert(key, preview);
                                }
                            }
                            Err(error) => {
                                this.previews.insert(
                                    key,
                                    CatalogPreview {
                                        text: String::new(),
                                        hits: Vec::new(),
                                        issue: Some(error.message),
                                        complete: true,
                                    },
                                );
                            }
                        }
                        cx.notify();
                    }
                    this.pump_previews(cx);
                    if this.preview_queue.is_empty() && this.previews_in_flight == 0 {
                        this.preview_pending = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if self.preview_queue.is_empty() && self.previews_in_flight == 0 {
            self.preview_pending = false;
        }
    }

    fn organize(&mut self, session: Session, patch: Value, cx: &mut Context<Self>) {
        if self.busy.contains(&session.id) {
            return;
        }
        if patch["archived"] == true && catalog_active(&session) {
            self.issue = Some(if self.store.read(cx).zh() {
                "请先结束会话，再进行归档。".into()
            } else {
                "End the session before archiving it.".into()
            });
            cx.notify();
            return;
        }
        self.busy.insert(session.id.clone());
        self.issue = None;
        self.card_menu = None;
        let (store, id) = (self.store.clone(), session.id.clone());
        let zh = store.read(cx).zh();
        let restoring = patch["archived"] == false;
        let visibility =
            restoring.then(|| store.read(cx).request("catalog.visibility.list", json!({})));
        cx.spawn(async move |this, cx| {
            let result: Result<(), String> = async {
                if let Some(visibility) = visibility {
                    let rows = visibility.await.map_err(|error| error.message)?;
                    if archived_parent(&session, &rows) {
                        return Err(if zh {
                            "请先从侧栏恢复已归档的项目或工作树。".into()
                        } else {
                            "Restore the archived project or worktree from the sidebar first."
                                .into()
                        });
                    }
                }
                let mut params = json!({
                    "sessionId": session.id,
                    "expectedRevision": session.organization_revision,
                    "operationId": crate::store::operation_id(),
                });
                if let Some(object) = patch.as_object() {
                    params.as_object_mut().unwrap().extend(object.clone());
                }
                store
                    .read_with(cx, |store, _| store.request("session.organize", params))
                    .await
                    .map_err(|error| error.message)?;
                Ok(())
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.busy.remove(&id);
                this.issue = result.err();
                this.store.update(cx, |store, cx| store.reload_soon(cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn follow_one(&mut self, session: Session, followed: bool, cx: &mut Context<Self>) {
        if self.busy.contains(&session.id) {
            return;
        }
        self.busy.insert(session.id.clone());
        self.card_menu = None;
        let (id, store) = (session.id.clone(), self.store.clone());
        let request = store.read(cx).request("session.update", json!({
        "sessionId": session.id, "followed": followed, "operationId": crate::store::operation_id()
    }));
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.message);
            let _ = this.update(cx, |this, cx| {
                this.busy.remove(&id);
                this.issue = result.err();
                this.store.update(cx, |store, cx| store.reload_soon(cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn bulk_follow(&mut self, followed: bool, cx: &mut Context<Self>) {
        let targets = self
            .store
            .read(cx)
            .sessions
            .iter()
            .filter(|session| {
                self.selected.contains(&session.id)
                    && !self.busy.contains(&session.id)
                    && session.followed != followed
            })
            .map(|session| {
                let id = session.id.clone();
                let request = self.store.read(cx).request("session.update", json!({
                "sessionId": id, "followed": followed, "operationId": crate::store::operation_id()
            }));
                (id, request)
            })
            .collect::<Vec<_>>();
        if targets.is_empty() {
            return;
        }
        self.busy.extend(targets.iter().map(|(id, _)| id.clone()));
        self.issue = None;
        let store = self.store.clone();
        let zh = store.read(cx).zh();
        cx.spawn(async move |this, cx| {
            let outcomes = futures::future::join_all(
                targets
                    .into_iter()
                    .map(|(id, request)| async move { (id, request.await) }),
            )
            .await;
            let failed = outcomes
                .iter()
                .find_map(|(_, result)| result.as_ref().err().map(|error| error.message.clone()));
            let _ = this.update(cx, |this, cx| {
                for (id, result) in outcomes {
                    this.busy.remove(&id);
                    // Preserve any cards selected while this batch was in
                    // flight, and keep failed targets selected for retry.
                    if result.is_ok() {
                        this.selected.remove(&id);
                    }
                }
                this.issue = failed.map(|message| {
                    if message.is_empty() {
                        if zh {
                            "部分会话更新失败。".into()
                        } else {
                            "Some sessions could not be updated.".into()
                        }
                    } else {
                        message
                    }
                });
                store.update(cx, |store, cx| store.reload_soon(cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reorder(
        &mut self,
        ordered: Vec<Session>,
        source: &str,
        target: &str,
        cx: &mut Context<Self>,
    ) {
        if self.ordering || self.filters_locked(cx) {
            return;
        }
        let (Some(from), Some(to)) = (
            ordered.iter().position(|session| session.id == source),
            ordered.iter().position(|session| session.id == target),
        ) else {
            return;
        };
        if from == to {
            return;
        }
        let mut reordered = ordered;
        let moved = reordered.remove(from);
        reordered.insert(to, moved);
        let store = self.store.clone();
        let jobs = reordered
            .into_iter()
            .enumerate()
            .map(|(sort_order, session)| {
                store.read(cx).request(
                    "session.organize",
                    json!({
                        "sessionId": session.id,
                        "sortOrder": sort_order,
                        "expectedRevision": session.organization_revision,
                        "operationId": crate::store::operation_id(),
                    }),
                )
            })
            .collect::<Vec<_>>();
        let zh = store.read(cx).zh();
        self.ordering = true;
        self.issue = None;
        cx.spawn(async move |this, cx| {
            let failed = futures::future::join_all(jobs)
                .await
                .iter()
                .any(Result::is_err);
            let _ = this.update(cx, |this, cx| {
                this.ordering = false;
                this.issue = failed.then(|| {
                    if zh {
                        "排序发生修订冲突，已重新同步。".into()
                    } else {
                        "Ordering hit a revision conflict and was reconciled.".into()
                    }
                });
                store.update(cx, |store, cx| store.reload_soon(cx));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn recent_index(&self, cx: &App) -> HashMap<String, usize> {
        self.shell
            .upgrade()
            .map(|shell| shell.read(cx).recent_sessions.clone())
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(index, id)| (id, index))
            .collect()
    }

    fn session_matches_filters(
        &self,
        session: &Session,
        store: &Store,
        recent_index: &HashMap<String, usize>,
    ) -> bool {
        if session.group.is_some() {
            return false;
        }
        let visibility = store.page_visibility(session);
        let scope = match self.scope {
            CatalogScope::All => store.catalogue_session(session),
            CatalogScope::Chat => {
                store.catalogue_session(session)
                    && session.mode == "chat"
                    && session.group.is_none()
            }
            CatalogScope::Terminal => {
                store.catalogue_session(session)
                    && session.mode == "terminal"
                    && session.group.is_none()
            }
            CatalogScope::Group => false,
            CatalogScope::Active => {
                visibility == "active"
                    && !session.read_only
                    && matches!(session.status.as_str(), "starting" | "running")
            }
            CatalogScope::Recent => {
                visibility != "removed" && recent_index.contains_key(&session.id)
            }
            CatalogScope::Followed => visibility != "removed" && session.followed,
            CatalogScope::Bookmarked => visibility != "removed" && session.bookmarked,
            CatalogScope::Archived => {
                visibility != "removed" && (visibility == "archived" || session.archived)
            }
        };
        let project = self
            .project
            .as_ref()
            .is_none_or(|id| session.project_id.as_ref() == Some(id));
        let directory = self.directory.as_ref().is_none_or(|path| {
            owning_worktree(&store.trees, session).is_some_and(|tree| {
                crate::sidebar::canonical(&tree.path) == crate::sidebar::canonical(path)
            }) || session.worktree_path.as_deref().is_some_and(|cwd| {
                crate::sidebar::canonical(cwd) == crate::sidebar::canonical(path)
            })
        });
        let status = self
            .status
            .as_ref()
            .is_none_or(|status| session.status == *status);
        let intent = self
            .intent
            .as_ref()
            .is_none_or(|intent| session.intent.as_deref() == Some(intent.as_str()));
        scope && project && directory && status && intent
    }

    fn group_matches_filters(
        &self,
        group: &threadterm_client::protocol::group::GroupSummary,
        store: &Store,
        recent_index: &HashMap<String, usize>,
    ) -> bool {
        let scope = match self.scope {
            CatalogScope::All | CatalogScope::Group => store.catalogue_group(group),
            CatalogScope::Active => {
                store.group_page_visibility(group) == "active"
                    && group
                        .members
                        .iter()
                        .any(|member| matches!(member.state.as_str(), "queued" | "working"))
            }
            CatalogScope::Recent => {
                store.group_page_visibility(group) != "removed"
                    && recent_index.contains_key(&group_preview_key(&group.id))
            }
            CatalogScope::Chat
            | CatalogScope::Terminal
            | CatalogScope::Followed
            | CatalogScope::Bookmarked => false,
            CatalogScope::Archived => store.group_page_visibility(group) == "archived",
        };
        let project = self
            .project
            .as_ref()
            .is_none_or(|id| group.project_id.as_ref() == Some(id));
        let directory = self.directory.as_ref().is_none_or(|path| {
            group.worktree_path.as_deref().is_some_and(|cwd| {
                crate::sidebar::canonical(cwd) == crate::sidebar::canonical(path)
            })
        });
        let status = self.status.as_ref().is_none_or(|status| {
            group.members.iter().any(|member| match status.as_str() {
                "starting" | "running" => matches!(member.state.as_str(), "queued" | "working"),
                "waiting" => member.state == "needs_user",
                "error" => member.state == "failed",
                "idle" => member.state == "idle",
                _ => false,
            })
        });
        // Group rooms do not currently carry a catalogue tag on the wire.
        let intent = self.intent.is_none();
        scope && project && directory && status && intent
    }

    fn visible_sessions(&self, cx: &App) -> Vec<Session> {
        let store = self.store.read(cx);
        let query = normalized_query(self.search.read(cx).value().as_ref());
        let recent_index = self.recent_index(cx);
        let candidates = store
            .sessions
            .iter()
            .filter(|session| session.code_review.is_none())
            .cloned()
            .collect::<Vec<_>>();
        let mut visible = candidates
            .iter()
            .filter(|session| {
                let project_name = session
                    .project_id
                    .as_ref()
                    .and_then(|id| store.projects.iter().find(|project| &project.id == id))
                    .map(|project| project.name.as_str())
                    .unwrap_or_default();
                let branch = catalog_branch(&store.trees, session, store.zh());
                let preview = self
                    .previews
                    .get(&session.id)
                    .is_some_and(|preview| !preview.hits.is_empty());
                let metadata = format!(
                    "{} {} {} {} {}",
                    session.title,
                    session.provider,
                    project_name,
                    branch,
                    session.worktree_path.as_deref().unwrap_or_default()
                );
                let search = query.is_empty() || contains_query(&metadata, &query) || preview;
                self.session_matches_filters(session, store, &recent_index) && search
            })
            .cloned()
            .collect::<Vec<_>>();
        if self.manual_order {
            visible.sort_by(|left, right| {
                left.sort_order
                    .unwrap_or(f64::MAX)
                    .total_cmp(&right.sort_order.unwrap_or(f64::MAX))
                    .then(left.id.cmp(&right.id))
            });
        } else {
            visible.sort_by(|left, right| {
                catalog_rank(left)
                    .cmp(&catalog_rank(right))
                    .then(
                        recent_index
                            .get(&left.id)
                            .copied()
                            .unwrap_or(usize::MAX)
                            .cmp(&recent_index.get(&right.id).copied().unwrap_or(usize::MAX)),
                    )
                    .then(right.updated_at.cmp(&left.updated_at))
                    .then(left.id.cmp(&right.id))
            });
        }
        visible
    }

    fn visible_groups(&self, cx: &App) -> Vec<threadterm_client::protocol::group::GroupSummary> {
        let store = self.store.read(cx);
        let query = normalized_query(self.search.read(cx).value().as_ref());
        let recent_index = self.recent_index(cx);
        let mut groups = store
            .groups
            .iter()
            .filter(|group| self.group_matches_filters(group, store, &recent_index))
            .filter(|group| {
                if query.is_empty() {
                    return true;
                }
                let project = group
                    .project_id
                    .as_ref()
                    .and_then(|id| store.projects.iter().find(|project| &project.id == id))
                    .map(|project| project.name.as_str())
                    .unwrap_or_default();
                let members = group
                    .members
                    .iter()
                    .map(|member| format!("{} {}", member.handle, member.provider))
                    .collect::<Vec<_>>()
                    .join(" ");
                let metadata = format!(
                    "{} {} {} {}",
                    group.title,
                    project,
                    group.worktree_path.as_deref().unwrap_or_default(),
                    members
                );
                contains_query(&metadata, &query)
                    || self
                        .previews
                        .get(&group_preview_key(&group.id))
                        .is_some_and(|preview| !preview.hits.is_empty())
            })
            .cloned()
            .collect::<Vec<_>>();
        groups.sort_by(|left, right| {
            recent_index
                .get(&group_preview_key(&left.id))
                .copied()
                .unwrap_or(usize::MAX)
                .cmp(
                    &recent_index
                        .get(&group_preview_key(&right.id))
                        .copied()
                        .unwrap_or(usize::MAX),
                )
                .then(right.updated_at.cmp(&left.updated_at))
                .then(left.id.cmp(&right.id))
        });
        groups
    }

    fn filters_locked(&self, cx: &App) -> bool {
        !self.search.read(cx).value().is_empty()
            || self.project.is_some()
            || self.directory.is_some()
            || self.status.is_some()
            || self.intent.is_some()
    }

    fn render_filter(
        &self,
        kind: CatalogPopup,
        id: &'static str,
        label: &'static str,
        value: String,
        options: Vec<FilterOption>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let tokens: mac::Tokens = p.into();
        let page = cx.weak_entity();
        let open = self.popup == Some(kind);
        let placement = mac::MenuTrigger::default();
        let trigger = placement.clone();
        let accessible_label = format!("{label}: {value}");
        let visible_value = if compact {
            accessible_label.clone()
        } else {
            value
        };
        let mut button = div()
            .id(id)
            .relative()
            .w(px(match kind {
                CatalogPopup::Directory => 138.,
                _ => 112.,
            }))
            .when(compact, |filter| filter.w_full())
            .flex_none()
            .when(!compact, |filter| {
                filter
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(div().text_size(px(11.)).text_color(p.muted).child(label))
            })
            .when(compact, |filter| filter.flex().items_center())
            .child(
                placement.track(mac::menu_trigger(mac::field(tokens)
                    .id(SharedString::from(format!("{id}-trigger")))
                    .accessibility_id(format!("{id}-trigger"))
                    .role(Role::Button)
                    .aria_label(accessible_label)
                    .tab_stop(true)
                    .w_full()
                    .h(px(mac::FIELD_HEIGHT))
                    .bg(p.fill_hover)
                    .when(open, |trigger| trigger.border_color(p.primary))
                    .gap(px(5.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.fill_hover))
                    .active(move |style| style.bg(p.fill_selected))
                    .on_click({
                        let page = page.clone();
                        move |_, window, cx| {
                            let _ = page.update(cx, |page, cx| {
                                page.toggle_popup(kind, trigger.bounds(), window, cx);
                            });
                        }
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(p.text)
                            .child(visible_value),
                    ), open)),
            );
        if let Some(bounds) = self.menu_position.filter(|_| open) {
            let mut menu = mac::menu(tokens)
                .id(SharedString::from(format!("{id}-menu")))
                .accessibility_id(format!("{id}-menu"))
                .role(Role::Menu)
                .aria_label(label)
                .w(px(230.))
                .max_h(px(280.))
                .overflow_y_scroll()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key.as_str() == "escape" {
                        this.popup = None;
                        cx.notify();
                    }
                }))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.popup = None;
                    cx.notify();
                }));
            for option in options {
                let (pick, page) = (option.value.clone(), page.clone());
                let option_accessibility_id =
                    format!("{id}-option-{}", pick.as_deref().unwrap_or("all"));
                menu = menu.child(
                    mac::menu_item(SharedString::from(format!(
                            "{id}-{}",
                            pick.as_deref().unwrap_or("all")
                        )),
                        option.label.clone(),
                        p.into(),
                        option.selected,
                        false,
                    )
                        .accessibility_id(option_accessibility_id)
                        .on_click(move |_, _, cx| {
                            let _ = page
                                .update(cx, |page, cx| page.select_filter(kind, pick.clone(), cx));
                        })
                        .child(mac::check(option.selected))
                        .child(div().flex_1().min_w_0().truncate().child(option.label)),
                );
            }
            button = button.child(deferred(
                mac::menu_below(bounds, mac::MenuAlignment::Leading)
                    .child(crate::fade_overlay("catalogue-filter-open", menu)),
            ).with_priority(3),
            );
        }
        button.into_any_element()
    }

    fn render_page_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.popup != Some(CatalogPopup::Page) {
            return None;
        }
        let bounds = self.menu_position?;
        let (p, zh, page) = (self.p, self.store.read(cx).zh(), cx.weak_entity());
        let mut menu = mac::menu(p.into())
            .id("terminal-page-menu")
            .accessibility_id("terminal-page-menu")
            .w(px(230.))
            .gap(px(2.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key.as_str() == "escape" {
                    this.popup = None;
                    cx.notify();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.popup = None;
                cx.notify();
            }));
        let (order_disabled, order_page) = (self.filters_locked(cx), page.clone());
        menu = menu.child(
            menu_row(
                "terminal-manual-order".into(),
                if self.manual_order {
                    if zh {
                        "结束手动排序"
                    } else {
                        "Stop manual ordering"
                    }
                } else if zh {
                    "手动排序"
                } else {
                    "Manual order"
                },
                self.manual_order,
                p,
            )
            .when(order_disabled, |row| row.opacity(0.4))
            .on_click(move |_, _, cx| {
                let _ = order_page.update(cx, |page, cx| {
                    if !page.filters_locked(cx) {
                        page.manual_order = !page.manual_order;
                        page.popup = None;
                        cx.notify();
                    }
                });
            }),
        );
        menu = menu.child(
            menu_row(
                "terminal-native-history".into(),
                if self.history.is_some() {
                    if zh {
                        "隐藏本机会话历史"
                    } else {
                        "Hide native history"
                    }
                } else if zh {
                    "本机会话历史"
                } else {
                    "Native session history"
                },
                self.history.is_some(),
                p,
            )
            .on_click(move |_, window, cx| {
                let _ = page.update(cx, |page, cx| page.toggle_history(window, cx));
            }),
        );
        Some(deferred(
            mac::menu_below(bounds, mac::MenuAlignment::Trailing)
                .child(crate::fade_overlay("catalogue-menu-open", menu)),
        ).with_priority(4).into_any_element(),
        )
    }

    fn render_card_menu(&self, session: &Session, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.card_menu.as_deref() != Some(session.id.as_str()) {
            return None;
        }
        let bounds = self.menu_position?;
        let (p, zh, page) = (self.p, self.store.read(cx).zh(), cx.weak_entity());
        let (selected, busy) = (
            self.selected.contains(&session.id),
            self.busy.contains(&session.id),
        );
        let mut menu = mac::menu(p.into())
            .id(SharedString::from(format!(
                "terminal-card-menu-{}",
                session.id
            )))
            .accessibility_id(format!("terminal-card-menu-{}", session.id))
            .w(px(210.))
            .max_h(px(220.))
            .overflow_y_scroll()
            .gap(px(2.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key.as_str() == "escape" {
                    this.card_menu = None;
                    cx.notify();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.card_menu = None;
                cx.notify();
            }));
        let (id, select_page) = (session.id.clone(), page.clone());
        menu = menu.child(
            menu_row(
                "terminal-select".into(),
                if selected {
                    if zh { "取消选择" } else { "Unselect" }
                } else if zh {
                    "选择以批量操作"
                } else {
                    "Select for bulk actions"
                },
                selected,
                p,
            )
            .on_click(move |_, _, cx| {
                let _ = select_page.update(cx, |page, cx| {
                    page.toggle_selected(id.clone(), cx);
                    page.card_menu = None;
                });
            }),
        );
        {
            let label = if session.pinned {
                if zh { "取消固定" } else { "Unpin" }
            } else if zh {
                "固定到侧栏"
            } else {
                "Pin to sidebar"
            };
            let patch = json!({"pinned": !session.pinned});
            let (page, session) = (page.clone(), session.clone());
            menu = menu.child(
                menu_row("terminal-pin".into(), label, false, p)
                    .when(busy, |row| row.opacity(0.4))
                    .on_click(move |_, _, cx| {
                        if !busy {
                            let _ = page.update(cx, |page, cx| {
                                page.organize(session.clone(), patch.clone(), cx)
                            });
                        }
                    }),
            );
        }
        if session.bookmarked {
            let (page, session) = (page.clone(), session.clone());
            menu = menu.child(
                menu_row(
                    "terminal-remove-bookmark".into(),
                    if zh {
                        "移除书签"
                    } else {
                        "Remove bookmark"
                    },
                    false,
                    p,
                )
                .when(busy, |row| row.opacity(0.4))
                .on_click(move |_, _, cx| {
                    if !busy {
                        let _ = page.update(cx, |page, cx| {
                            page.organize(session.clone(), json!({"bookmarked": false}), cx)
                        });
                    }
                }),
            );
        }
        let (settle_page, settle_session) = (page.clone(), session.clone());
        let archived = self.store.read(cx).page_visibility(session) == "archived";
        menu = menu.child(
            menu_row(
                "terminal-settle".into(),
                if archived {
                    if zh { "回到列表" } else { "Back to the list" }
                } else if zh {
                    "收尾"
                } else {
                    "Settle"
                },
                false,
                p,
            )
            .when(busy, |row| row.opacity(0.4))
            .on_click(move |_, _, cx| {
                if !busy {
                    let _ = settle_page.update(cx, |page, cx| {
                        if page.card_menu.as_deref() != Some(&settle_session.id) {
                            return;
                        }
                        page.card_menu = None;
                        let shell = page.shell.clone();
                        let id = settle_session.id.clone();
                        let _ = shell.update(cx, |shell, cx| {
                            if archived {
                                shell.unsettle(&id, cx); // ux2-d
                            } else {
                                shell.settle(&id, cx); // ux2-d
                            }
                        });
                        cx.notify();
                    });
                }
            }),
        );
        let (follow_page, follow_session) = (page, session.clone());
        menu = menu.child(
            menu_row(
                "terminal-follow".into(),
                if session.followed {
                    if zh { "取消关注" } else { "Unfollow" }
                } else if zh {
                    "关注关键进展"
                } else {
                    "Follow key updates"
                },
                session.followed,
                p,
            )
            .when(busy, |row| row.opacity(0.4))
            .on_click(move |_, _, cx| {
                if !busy {
                    let followed = !follow_session.followed;
                    let _ = follow_page.update(cx, |page, cx| {
                        page.follow_one(follow_session.clone(), followed, cx)
                    });
                }
            }),
        );
        Some(deferred(
            mac::menu_below(bounds, mac::MenuAlignment::Trailing)
                .child(crate::fade_overlay("catalogue-menu-open", menu)),
        ).with_priority(4).into_any_element(),
        )
    }

    fn render_inspector(
        &self,
        session: &Session,
        stacked: Option<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (p, store) = (self.p, self.store.read(cx));
        let zh = store.zh();
        let (project, branch, status) = (
            project_name(&store, session, zh),
            catalog_branch(&store.trees, session, zh),
            catalog_status(session, zh),
        );
        let provider = provider_name(&store, &session.provider);
        let preview = self.previews.get(&session.id).cloned().unwrap_or_default();
        let (shell, open, page) = (self.shell.clone(), session.id.clone(), cx.weak_entity());
        let (follow_page, history_page, follow_session) =
            (page.clone(), page.clone(), session.clone());
        div()
            .id("terminal-inspector")
            .accessibility_id("terminal-inspector")
            .when(stacked.is_none(), |rail| {
                rail.w(px(304.)).h_full().pt(px(44.)).border_l_1()
            })
            .when_some(stacked, |rail, height| rail.w_full().h(height).border_t_1())
            .flex_none()
            .border_color(p.border)
            .bg(p.bg)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(48.))
                    .px(px(12.))
                    .flex_none()
                    .border_b_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(if zh {
                                        "会话摘要"
                                    } else {
                                        "Session summary"
                                    }),
                            )
                            .child(div().text_size(px(10.5)).text_color(p.muted).child(if zh {
                                "选择不会打开或恢复进程"
                            } else {
                                "Selecting does not open or resume a process"
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                action_button(
                                    "inspect-native-history",
                                    if zh { "本机历史" } else { "Native history" },
                                    false,
                                    p,
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = history_page
                                        .update(cx, |page, cx| page.toggle_history(window, cx));
                                }),
                            )
                            .child(
                                crate::icon_button("close-terminal-inspector", "x", &p)
                                    .accessibility_id("close-terminal-inspector")
                                    .role(Role::Button)
                                    .on_click(move |_, _, cx| {
                                        let _ = page.update(cx, |page, cx| {
                                            page.inspected = None;
                                            cx.notify();
                                        });
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .id("terminal-inspector-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(14.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                threadterm_mac::status_ring(
                                    SharedString::from(format!("inspector-ring-{}", session.id)),
                                    crate::settings::terminal_icons::mark(
                                        session_agent(session),
                                        20.,
                                        p,
                                        &store.settings,
                                    ),
                                    20.,
                                    session_running(Some(store), session)
                                        .then(|| threadterm_mac::ring_ink(p.dark, p.running)),
                                )
                                .m(px(-3.)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(session.title.clone()),
                            )
                            .child(session_status_indicator(store, session, p, zh)),
                    )
                    .child(div().text_size(px(11.5)).text_color(p.muted).child(format!(
                        "{project} · {branch} · {}",
                        catalog_date(&session.updated_at, zh)
                    )))
                    .child(
                        div()
                            .rounded(px(7.))
                            .bg(p.soft)
                            .p(px(8.))
                            .font_family(crate::MONO_FONT)
                            .text_size(px(10.5))
                            .text_color(p.muted)
                            .child(session.worktree_path.as_deref().map(crate::shell::menus::display_path).unwrap_or_else(|| "—".into())),
                    )
                    .child(div().text_size(px(11.)).text_color(p.muted).child(format!(
                        "{provider} · {} · {status}",
                        if session.mode == "chat" {
                            if zh {
                                "结构化聊天"
                            } else {
                                "Structured Chat"
                            }
                        } else if zh {
                            "终端"
                        } else {
                            "Terminal"
                        }
                    )))
                    .child(
                        div()
                            .min_h(px(70.))
                            .rounded(px(7.))
                            .bg(p.soft)
                            .p(px(8.))
                            .font_family(crate::MONO_FONT)
                            .text_size(px(12.5))
                            .text_color(if preview.issue.is_some() {
                                p.danger
                            } else {
                                p.muted
                            })
                            .child(
                                preview
                                    .issue
                                    .clone()
                                    .unwrap_or_else(|| preview_text(session, &preview, zh, false)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                action_button(
                                    "inspect-open",
                                    catalog_open_label(session, zh),
                                    true,
                                    p,
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = shell.update(cx, |shell, cx| {
                                        shell.open_session(open.clone(), window, cx)
                                    });
                                }),
                            )
                            .child(
                                action_button(
                                    "inspect-follow",
                                    if session.followed {
                                        if zh { "已关注" } else { "Following" }
                                    } else if zh {
                                        "关注"
                                    } else {
                                        "Follow"
                                    },
                                    false,
                                    p,
                                )
                                .on_click(move |_, _, cx| {
                                    let followed = !follow_session.followed;
                                    let _ = follow_page.update(cx, |page, cx| {
                                        page.follow_one(follow_session.clone(), followed, cx)
                                    });
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_catalog_rows(
        &self,
        sessions: &[Session],
        row_order: std::sync::Arc<Vec<String>>,
        projects: &[crate::sidebar::ProjectRow],
        trees: &HashMap<String, Vec<threadterm_client::protocol::Worktree>>,
        settings: &threadterm_client::protocol::Settings,
        zh: bool,
        columns: u16,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let mut rows = div()
            .id("terminal-cards")
            .accessibility_id("terminal-results")
            .pl(px(35.))
            .pr(px(46.))
            .pt(px(13.))
            .pb(px(12.))
            .when(self.layout == CatalogLayout::Cards, |root| {
                root.grid().grid_cols(columns).gap(px(12.))
            })
            .when(self.layout == CatalogLayout::List, |root| {
                root.flex().flex_col().gap(px(4.))
            });
        let query = self.search.read(cx).value().trim().to_lowercase();
        for (index, session) in sessions.iter().enumerate() {
            let project = project_name_rows(projects, session, zh);
            let branch = catalog_branch(trees, session, zh);
            let missing = session.worktree_path.is_some()
                && session
                    .project_id
                    .as_ref()
                    .and_then(|project| trees.get(project))
                    .is_some_and(|known| !known.is_empty())
                && owning_worktree(trees, session).is_none_or(|tree| tree.missing);
            let view_history = missing && !session.read_only;
            let history_page = cx.weak_entity();
            let preview = self.previews.get(&session.id).cloned().unwrap_or_default();
            let matching_hit = (!query.is_empty())
                .then(|| {
                    preview
                        .hits
                        .iter()
                        .find(|hit| hit.text.to_lowercase().contains(&query))
                        .cloned()
                })
                .flatten();
            let (inspected, busy, expanded) = (
                self.inspected.as_ref() == Some(&session.id),
                self.busy.contains(&session.id),
                self.expanded.contains(&session.id),
            );
            let keyboard_active = self.keyboard_row.as_deref() == Some(&session.id);
            let row_focus = self.row_focus.get(&session.id).cloned();
            let row_anchor = self.row_anchors.get(&session.id).cloned();
            let (page, inspect_page, shell) =
                (cx.weak_entity(), cx.weak_entity(), self.shell.clone());
            // A text hit is an entry point into the conversation. Open it
            // directly, while plain browsing keeps the non-destructive
            // inspector behavior.
            let hit_id = matching_hit
                .as_ref()
                .filter(|hit| !hit.item_id.is_empty())
                .map(|hit| hit.item_id.clone());
            let opens_search_result = !query.is_empty();
            let hit_query = query.clone();
            let row_shell = shell.clone();
            let (open, card_session, menu_id) =
                (session.id.clone(), session.clone(), session.id.clone());
            let menu_page = page.clone();
            let menu_trigger = mac::MenuTrigger::default();
            let source = session.id.clone();
            let reorder_disabled = self.ordering || self.filters_locked(cx);
            let before = (index > 0).then(|| sessions[index - 1].id.clone());
            let after = (index + 1 < sessions.len()).then(|| sessions[index + 1].id.clone());
            let ordered = sessions.to_vec();
            let menu = self.render_card_menu(session, cx);
            let status = session_status_indicator(self.store.read(cx), session, p, zh);
            let head = div()
                .flex_none()
                .flex()
                .items_start()
                .gap(px(8.))
                .when(self.layout == CatalogLayout::List, |head| {
                    head.flex_1().min_w_0()
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .h(px(21.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    threadterm_mac::status_ring(
                                        SharedString::from(format!("card-ring-{}", session.id)),
                                        crate::settings::terminal_icons::mark(
                                            session_agent(session),
                                            16.,
                                            p,
                                            settings,
                                        ),
                                        16.,
                                        session_running(Some(self.store.read(cx)), session)
                                            .then(|| threadterm_mac::ring_ink(p.dark, p.running)),
                                    )
                                    .m(px(-3.)),
                                )
                                .when(session.pinned, |title| {
                                    title.child(icon("bookmark", 13., p.muted))
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(if self.layout == CatalogLayout::List {
                                            13.5
                                        } else {
                                            16.
                                        }))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(session.title.clone()),
                                )
                                .when_some(session.intent.clone(), |title, intent| {
                                    title.child(
                                        div()
                                            .h(px(18.))
                                            .px(px(6.))
                                            .rounded_full()
                                            .bg(p.primary.opacity(0.10))
                                            .text_size(px(10.))
                                            .text_color(p.primary)
                                            .flex()
                                            .items_center()
                                            .child(intent_label(&intent, zh)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .h(px(16.))
                                .truncate()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(format!("{project} · {branch}")),
                        ),
                )
                .child(status);
            let actions = div()
                .id(SharedString::from(format!(
                    "terminal-actions-{}",
                    session.id
                )))
                .relative()
                .flex()
                .items_center()
                .gap(px(4.))
                .on_click(|_, _, cx| cx.stop_propagation())
                .when(self.manual_order, |actions| {
                    actions
                        .when_some(before, |actions, target| {
                            actions.child(
                                icon_action(
                                    SharedString::from(format!(
                                        "terminal-move-before-{}",
                                        session.id
                                    )),
                                    "arrow-up",
                                    reorder_disabled,
                                    p,
                                )
                                .on_click({
                                    let (page, ordered, source) =
                                        (page.clone(), ordered.clone(), source.clone());
                                    move |_, _, cx| {
                                        let _ = page.update(cx, |page, cx| {
                                            page.reorder(ordered.clone(), &source, &target, cx)
                                        });
                                    }
                                }),
                            )
                        })
                        .when_some(after, |actions, target| {
                            actions.child(
                                icon_action(
                                    SharedString::from(format!(
                                        "terminal-move-after-{}",
                                        session.id
                                    )),
                                    "arrow-down",
                                    reorder_disabled,
                                    p,
                                )
                                .on_click({
                                    let (page, ordered, source) =
                                        (page.clone(), ordered.clone(), source.clone());
                                    move |_, _, cx| {
                                        let _ = page.update(cx, |page, cx| {
                                            page.reorder(ordered.clone(), &source, &target, cx)
                                        });
                                    }
                                }),
                            )
                        })
                })
                .child(
                    action_button(
                        SharedString::from(format!("terminal-open-{}", session.id)),
                        if view_history {
                            if zh { "查看历史" } else { "View history" }
                        } else {
                            catalog_open_label(session, zh)
                        },
                        false,
                        p,
                    )
                    .on_click(move |_, window, cx| {
                        if view_history {
                            let _ = history_page.update(cx, |page, cx| {
                                if page.history.is_none() {
                                    page.toggle_history(window, cx);
                                }
                            });
                        } else {
                            let _ = shell.update(cx, |shell, cx| {
                                shell.open_session(open.clone(), window, cx)
                            });
                        }
                    }),
                )
                .child(
                    menu_trigger.track(mac::menu_trigger(mac::icon_button(
                        SharedString::from(format!("terminal-more-{}", session.id)),
                        if zh { "更多选项" } else { "More options" },
                        p.into(),
                        icon("ellipsis", 15., p.muted),
                    ).size(px(28.)).accessibility_id(format!("terminal-more-{}", session.id)),
                        self.card_menu.as_deref() == Some(session.id.as_str()),
                    ))
                    .on_click(move |_, window, cx| {
                        let _ = menu_page.update(cx, |page, cx| {
                            let opening = page.card_menu.as_deref() != Some(&menu_id);
                            page.card_menu = opening.then_some(menu_id.clone());
                            if opening {
                                page.remember_layer_focus(window, cx);
                                window.focus(&page.focus, cx);
                                page.menu_position = menu_trigger.bounds();
                            }
                            page.popup = None;
                            cx.notify();
                        });
                    }),
                )
                .when_some(menu, |actions, menu| actions.child(menu));
            let (detail_page, detail_id) = (page.clone(), session.id.clone());
            let details = div()
                .id(SharedString::from(format!(
                    "terminal-details-{}",
                    session.id
                )))
                .accessibility_id(format!("terminal-details-{}", session.id))
                .role(Role::Button)
                .aria_expanded(expanded)
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_size(px(10.5))
                .text_color(p.muted)
                .cursor_pointer()
                .hover(move |row| row.bg(p.fill_hover))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = detail_page.update(cx, |page, cx| {
                        if !page.expanded.insert(detail_id.clone()) {
                            page.expanded.remove(&detail_id);
                        }
                        cx.notify();
                    });
                })
                .child(if expanded {
                    if zh {
                        "收起目录与会话信息"
                    } else {
                        "Hide directory and session info"
                    }
                } else if zh {
                    "目录与会话信息"
                } else {
                    "Directory and session info"
                })
                .when(expanded, |details| {
                    details.child(
                        div()
                            .p(px(6.))
                            .rounded(px(6.))
                            .bg(p.soft)
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .font_family(crate::MONO_FONT)
                                    .text_color(p.text)
                                    .child(
                                        session.worktree_path.as_deref().map(crate::shell::menus::display_path).unwrap_or_else(|| "—".into()),
                                    ),
                            )
                            .child(format!(
                                "{} · {} · {}",
                                provider_name(self.store.read(cx), &session.provider),
                                if session.mode == "chat" {
                                    if zh {
                                        "结构化聊天"
                                    } else {
                                        "Structured Chat"
                                    }
                                } else if zh {
                                    "终端"
                                } else {
                                    "Terminal"
                                },
                                catalog_date(&session.updated_at, zh)
                            )),
                    )
                });
            let activate = move |window: &mut Window, cx: &mut App| {
                if let Some(item_id) = hit_id.as_ref() {
                    let _ = row_shell.update(cx, |shell, cx| {
                        shell.open_session_message(
                            card_session.id.clone(),
                            item_id.clone(),
                            hit_query.clone(),
                            window,
                            cx,
                        )
                    });
                } else if opens_search_result {
                    let _ = row_shell.update(cx, |shell, cx| {
                        shell.open_session(card_session.id.clone(), window, cx)
                    });
                } else {
                    let _ = inspect_page
                        .update(cx, |page, cx| page.inspect(card_session.id.clone(), cx));
                }
            };
            let click_activate = activate.clone();
            let click_page = page.clone();
            let click_id = session.id.clone();
            let nav_page = page.clone();
            let nav_id = session.id.clone();
            let nav_order = row_order.clone();
            let card = div()
                .id(SharedString::from(format!("terminal-{}", session.id)))
                .accessibility_id(format!("terminal-card-{}", session.id))
                .role(Role::Button)
                .tab_stop(true)
                .when_some(row_focus, |row, focus| row.track_focus(&focus))
                .anchor_scroll(row_anchor)
                .relative()
                .when(self.layout == CatalogLayout::Cards, |card| {
                    card.w_full()
                        .min_w_0()
                        .min_h(px(160.))
                        .when(!expanded && !missing, |card| card.h(px(160.)))
                        .p(px(16.))
                        .rounded(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                })
                .when(self.layout == CatalogLayout::List, |card| {
                    card.w_full()
                        .min_h(px(58.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(7.))
                        .flex()
                        .flex_col()
                        .items_stretch()
                        .gap(px(4.))
                })
                .bg(if inspected || keyboard_active {
                    p.fill_selected
                } else {
                    p.control
                })
                .border_1()
                .border_color(if inspected || keyboard_active {
                    p.primary
                } else {
                    p.border
                })
                .cursor_pointer()
                .hover(move |style| style.bg(p.fill_hover))
                .active(move |style| style.bg(p.fill_selected))
                .focus_visible(move |style| style.border_2().border_color(p.primary))
                .on_click(move |_, window, cx| {
                    let _ = click_page.update(cx, |page, cx| {
                        page.keyboard_row = Some(click_id.clone());
                        cx.notify();
                    });
                    click_activate(window, cx);
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "enter" | "space" => activate(window, cx),
                        "up" | "down" => {
                            let down = event.keystroke.key == "down";
                            let _ = nav_page.update(cx, |page, cx| {
                                page.move_row_focus(&nav_id, &nav_order, down, window, cx)
                            });
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                })
                .when(missing, |card| card.opacity(0.85))
                .when(busy, |card| card.opacity(0.65));
            // Build only the active layout branch. Using two conditional closures here
            // would move the non-cloneable GPUI element trees (`head` and `actions`)
            // twice, even though only one condition can be true at runtime.
            let preview_value = matching_hit.as_ref().map(|hit| {
                let date = if hit.created_at.is_empty() {
                    &session.updated_at
                } else {
                    &hit.created_at
                };
                format!(
                    "{} · {}",
                    catalog_date(date, zh),
                    matching_sentence(&hit.text, &query)
                )
            });
            let preview_id = SharedString::from(format!("terminal-preview-{}", session.id));
            let card = if self.layout == CatalogLayout::Cards {
                card.child(head)
                    .when_some(preview_value.clone(), |card, preview_value| card.child(
                        div()
                            .id(preview_id.clone())
                            .accessibility_id(preview_id.clone())
                            .role(Role::Label)
                            .aria_label(preview_value.clone())
                            .h(px(16.))
                            .flex_none()
                            .truncate()
                            .font_family(crate::MONO_FONT).text_size(px(12.))
                            .text_color(p.muted)
                            .child(preview_value),
                    ))
                    .child(details)
                    .when(missing, |card| card.child(div().text_size(px(11.5)).text_color(p.muted)
                        .child(if zh { "目录不可用；历史仍可阅读，重新定位后才可继续。" } else { "Working directory is unavailable; history remains readable and can continue after relocation." })))
                    .child(actions)
            } else {
                card.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(head)
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(p.faint)
                                .child(catalog_date(&session.updated_at, zh)),
                        )
                        .child(actions),
                )
                    .when_some(preview_value, |card, preview_value| {
                        card.child(
                            div()
                                .id(preview_id.clone())
                                .accessibility_id(preview_id)
                                .role(Role::Label)
                                .aria_label(preview_value.clone())
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(p.muted)
                                .child(preview_value),
                        )
                    })
            };
            rows = rows.child(card);
        }
        rows.into_any_element()
    }

    fn render_group_rows(
        &self,
        groups: &[threadterm_client::protocol::group::GroupSummary],
        row_order: std::sync::Arc<Vec<String>>,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let page = cx.weak_entity();
        let query = normalized_query(self.search.read(cx).value().as_ref());
        let (projects, trees) = {
            let store = self.store.read(cx);
            (store.projects.clone(), store.trees.clone())
        };
        div()
            .id("catalogue-group-rows")
            .pl(px(35.))
            .pr(px(46.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(groups.iter().map(|group| {
                let (id, title, updated) = (
                    group.id.clone(),
                    group.title.clone(),
                    group.updated_at.clone(),
                );
                let project = group
                    .project_id
                    .as_ref()
                    .and_then(|id| projects.iter().find(|project| &project.id == id))
                    .map(|project| project.name.clone())
                    .unwrap_or_else(|| {
                        if zh {
                            "未归属".into()
                        } else {
                            "Unattributed".into()
                        }
                    });
                let branch = group
                    .project_id
                    .as_ref()
                    .and_then(|project| trees.get(project))
                    .and_then(|rows| {
                        group.worktree_path.as_ref().and_then(|path| {
                            rows.iter().find(|tree| {
                                crate::sidebar::canonical(&tree.path)
                                    == crate::sidebar::canonical(path)
                            })
                        })
                    })
                    .and_then(|tree| tree.branch.clone())
                    .or_else(|| {
                        group
                            .worktree_path
                            .as_ref()
                            .map(|path| path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned())
                    })
                    .unwrap_or_else(|| {
                        if zh {
                            "群聊".into()
                        } else {
                            "Group chat".into()
                        }
                    });
                let preview = self
                    .previews
                    .get(&group_preview_key(&id))
                    .cloned()
                    .unwrap_or_default();
                let matching_hit = (!query.is_empty())
                    .then(|| preview.hits.first().cloned())
                    .flatten();
                let preview_text = matching_hit
                    .as_ref()
                    .map(|hit| {
                        let date = if hit.created_at.is_empty() {
                            &updated
                        } else {
                            &hit.created_at
                        };
                        format!(
                            "{} · {}",
                            catalog_date(date, zh),
                            matching_sentence(&hit.text, &query)
                        )
                    })
                    .unwrap_or_else(|| {
                        if query.is_empty() {
                            if zh {
                                format!("群聊 · {} 位成员", group.members.len())
                            } else {
                                format!(
                                    "Group chat · {} member{}",
                                    group.members.len(),
                                    if group.members.len() == 1 { "" } else { "s" }
                                )
                            }
                        } else if preview.complete {
                            latest_line(&preview.text)
                        } else if zh {
                            "正在搜索群聊消息…".into()
                        } else {
                            "Searching group messages…".into()
                        }
                    });
                let target = matching_hit.map(|hit| hit.item_id);
                let status = group_status_indicator(group, p, zh);
                let row_key = group_preview_key(&id);
                let keyboard_active = self.keyboard_row.as_deref() == Some(&row_key);
                let row_focus = self.row_focus.get(&row_key).cloned();
                let row_anchor = self.row_anchors.get(&row_key).cloned();
                let page = page.clone();
                let activate_page = page.clone();
                let activate_id = id.clone();
                let hit_query = query.clone();
                let activate = move |window: &mut Window, cx: &mut App| {
                    let id = activate_id.clone();
                    let target = target.clone();
                    let _ = activate_page.update(cx, |page, cx| {
                        if let Some(shell) = page.shell.upgrade() {
                            let _ = shell.update(cx, |shell, cx| {
                                if let Some(message_id) = target {
                                    shell.open_group_message(
                                        id,
                                        message_id,
                                        hit_query.clone(),
                                        window,
                                        cx,
                                    );
                                } else {
                                    shell.open_session(format!("group:{id}"), window, cx);
                                }
                            });
                        }
                    });
                };
                let click_activate = activate.clone();
                let click_page = page.clone();
                let click_key = row_key.clone();
                let nav_page = page.clone();
                let nav_key = row_key;
                let nav_order = row_order.clone();
                div()
                    .id(SharedString::from(format!("catalogue-group-{id}")))
                    .accessibility_id(format!("catalogue-group-{id}"))
                    .role(Role::Button)
                    .tab_stop(true)
                    .when_some(row_focus, |row, focus| row.track_focus(&focus))
                    .anchor_scroll(row_anchor)
                    .cursor_pointer()
                    .min_h(px(48.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(7.))
                    .bg(if keyboard_active {
                        p.fill_selected
                    } else {
                        p.control
                    })
                    .border_1()
                    .border_color(if keyboard_active { p.primary } else { p.border })
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .hover(move |row| row.bg(p.fill_hover))
                    .active(move |row| row.bg(p.fill_selected))
                    .focus_visible(move |row| row.border_2().border_color(p.primary))
                    .on_click(move |_, window, cx| {
                        let _ = click_page.update(cx, |page, cx| {
                            page.keyboard_row = Some(click_key.clone());
                            cx.notify();
                        });
                        click_activate(window, cx);
                    })
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "enter" | "space" => activate(window, cx),
                            "up" | "down" => {
                                let down = event.keystroke.key == "down";
                                let _ = nav_page.update(cx, |page, cx| {
                                    page.move_row_focus(&nav_key, &nav_order, down, window, cx)
                                });
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    })
                    .child(icon("users", 16., p.primary))
                    .child(
                        div()
                            .w(px(230.))
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(p.muted)
                                    .child(format!("{project} · {branch}")),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(p.muted)
                            .child(preview_text),
                    )
                    .child(status)
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(p.faint)
                            .child(catalog_date(&updated, zh)),
                    )
            }))
            .into_any_element()
    }
}

impl Render for TerminalsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.has_top_layer()
            && let Some(return_focus) = self.layer_return_focus.take()
        {
            let target = return_focus
                .upgrade()
                .or_else(|| {
                    self.keyboard_row
                        .as_ref()
                        .and_then(|key| self.row_focus.get(key).cloned())
                })
                .unwrap_or_else(|| self.focus.clone());
            cx.on_next_frame(window, move |page, window, cx| {
                if !page.has_top_layer() {
                    target.focus(window, cx);
                }
            });
        }
        let p = self.p;
        let search_focus_visible = self.search.read(cx).focus_handle(cx).is_focused(window)
            && window.last_input_was_keyboard();
        let snapshot_sessions = self
            .store
            .read(cx)
            .sessions
            .iter()
            .filter(|session| session.code_review.is_none())
            .cloned()
            .collect::<Vec<_>>();
        let sessions = self.visible_sessions(cx);
        let groups = self.visible_groups(cx);
        let row_order = std::sync::Arc::new(
            sessions
                .iter()
                .map(|session| session.id.clone())
                .chain(groups.iter().map(|group| group_preview_key(&group.id)))
                .collect::<Vec<_>>(),
        );
        let row_scroll = self.scroll.clone();
        for key in row_order.iter() {
            self.row_focus
                .entry(key.clone())
                .or_insert_with(|| cx.focus_handle());
            self.row_anchors
                .entry(key.clone())
                .or_insert_with(|| ScrollAnchor::for_handle(row_scroll.clone()));
        }
        let store = self.store.read(cx);
        let zh = store.zh();
        let summary = catalog_summary(sessions.len() + groups.len(), self.scope, zh);
        let project_options = std::iter::once(FilterOption {
            value: None,
            label: if zh {
                "全部项目".into()
            } else {
                "All projects".into()
            },
            selected: self.project.is_none(),
        })
        .chain(store.projects.iter().map(|project| FilterOption {
            value: Some(project.id.clone()),
            label: project.name.clone(),
            selected: self.project.as_ref() == Some(&project.id),
        }))
        .collect::<Vec<_>>();
        let mut directories = store
            .trees
            .iter()
            .filter(|(project, _)| self.project.as_ref().is_none_or(|id| id == *project))
            .flat_map(|(_, trees)| trees.iter())
            .filter(|tree| !tree.missing)
            .map(|tree| {
                (
                    tree.path.clone(),
                    tree.branch.clone().unwrap_or_else(|| {
                        tree.path
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or(&tree.path)
                            .to_owned()
                    }),
                )
            })
            .collect::<Vec<_>>();
        directories.sort_by(|left, right| left.1.cmp(&right.1).then(left.0.cmp(&right.0)));
        directories.dedup_by(|left, right| {
            crate::sidebar::canonical(&left.0) == crate::sidebar::canonical(&right.0)
        });
        let directory_options = std::iter::once(FilterOption {
            value: None,
            label: if zh {
                "全部目录".into()
            } else {
                "All directories".into()
            },
            selected: self.directory.is_none(),
        })
        .chain(directories.into_iter().map(|(path, label)| FilterOption {
            selected: self.directory.as_ref().is_some_and(|value| {
                crate::sidebar::canonical(value) == crate::sidebar::canonical(&path)
            }),
            value: Some(path),
            label,
        }))
        .collect::<Vec<_>>();
        let status_values = [
            ("starting", if zh { "启动中" } else { "Starting" }),
            ("running", if zh { "运行中" } else { "Running" }),
            ("idle", if zh { "空闲" } else { "Idle" }),
            ("waiting", if zh { "需要你" } else { "Needs you" }),
            ("exited", if zh { "已结束" } else { "Ended" }),
            ("interrupted", if zh { "停滞" } else { "Stalled" }),
            ("error", if zh { "失败" } else { "Failed" }),
        ];
        let status_options = std::iter::once(FilterOption {
            value: None,
            label: if zh {
                "全部状态".into()
            } else {
                "All statuses".into()
            },
            selected: self.status.is_none(),
        })
        .chain(status_values.iter().map(|(value, label)| FilterOption {
            value: Some((*value).into()),
            label: (*label).into(),
            selected: self.status.as_deref() == Some(*value),
        }))
        .collect::<Vec<_>>();
        let intent_values = [
            ("review", if zh { "评审" } else { "Review" }),
            ("fix", if zh { "修复" } else { "Fix" }),
            ("research", if zh { "调研" } else { "Research" }),
            ("test", if zh { "测试" } else { "Test" }),
            ("docs", if zh { "文档" } else { "Documentation" }),
        ];
        let intent_options = std::iter::once(FilterOption {
            value: None,
            label: if zh {
                "全部标签".into()
            } else {
                "All tags".into()
            },
            selected: self.intent.is_none(),
        })
        .chain(intent_values.iter().map(|(value, label)| FilterOption {
            value: Some((*value).into()),
            label: (*label).into(),
            selected: self.intent.as_deref() == Some(*value),
        }))
        .collect::<Vec<_>>();
        let project_label = self
            .project
            .as_ref()
            .and_then(|id| store.projects.iter().find(|project| &project.id == id))
            .map(|project| project.name.clone())
            .unwrap_or_else(|| {
                if zh {
                    "全部项目".into()
                } else {
                    "All projects".into()
                }
            });
        let directory_label = self
            .directory
            .as_ref()
            .map(|path| path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned())
            .unwrap_or_else(|| {
                if zh {
                    "全部目录".into()
                } else {
                    "All directories".into()
                }
            });
        let status_label = self
            .status
            .as_deref()
            .map(|value| catalog_status_value(value, zh).to_owned())
            .unwrap_or_else(|| {
                if zh {
                    "全部状态".into()
                } else {
                    "All statuses".into()
                }
            });
        let intent_label = self
            .intent
            .as_deref()
            .and_then(|intent| {
                intent_values
                    .iter()
                    .find(|(value, _)| *value == intent)
                    .map(|(_, label)| (*label).to_owned())
            })
            .unwrap_or_else(|| {
                if zh {
                    "全部标签".into()
                } else {
                    "All tags".into()
                }
            });
        let (settings, projects, trees) = (
            store.settings.clone(),
            store.projects.clone(),
            store.trees.clone(),
        );
        let fresh_catalogue = projects.is_empty()
            && self.search.read(cx).value().trim().is_empty()
            && self.project.is_none()
            && self.directory.is_none()
            && self.status.is_none()
            && self.intent.is_none()
            && self.scope == CatalogScope::All;
        let group_rows = (!groups.is_empty())
            .then(|| self.render_group_rows(&groups, row_order.clone(), zh, cx));

        let (header_page, history_page) = (cx.weak_entity(), cx.weak_entity());
        let page_menu_trigger = mac::MenuTrigger::default();
        let selected_count = self.selected.len();
        let (follow_page, unfollow_page, clear_page) =
            (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let inspected = self
            .inspected
            .as_ref()
            .and_then(|id| snapshot_sessions.iter().find(|session| &session.id == id))
            .cloned();
        let history = self.history.clone();
        let close_history = cx.weak_entity();
        let sidebar = self
            .shell
            .upgrade()
            .map(|shell| shell.read(cx).catalog_sidebar_width())
            .unwrap_or(0.);
        let width = f32::from(window.viewport_size().width);
        let compact_filters = width < 1100.;
        let stacked = width < 1200.;
        let rail_height = px((f32::from(window.viewport_size().height) * 0.42).max(180.));
        let rail = if stacked {
            0.
        } else if inspected.is_some() {
            304.
        } else if history.is_some() {
            360.
        } else {
            0.
        };
        let columns = (((width - sidebar - rail - 81. + 12.) / 272.).floor() as u16).max(1);
        let selected_scope = self.scope;
        let scope_chips =
            div()
                .id("terminal-scope-filters")
                .accessibility_id("terminal-scope-filters")
                .min_h(px(if compact_filters { 30. } else { 36. }))
                .pl(px(35.))
                .pr(px(46.))
                .pb(px(if compact_filters { 0. } else { 8. }))
                .when(compact_filters, |chips| {
                    chips.flex().overflow_x_scroll().items_center().gap(px(6.))
                })
                .when(!compact_filters, |chips| {
                    chips.flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                })
                .children(catalogue_scope_options(zh).into_iter().map(
                    |(scope, scope_id, label)| {
                        let selected = selected_scope == scope;
                        let page = cx.weak_entity();
                        div()
                            .id(SharedString::from(format!("terminal-scope-{scope_id}")))
                            .accessibility_id(format!("terminal-scope-{scope_id}"))
                            .role(Role::Button)
                            .aria_label(label)
                            .tab_stop(true)
                            .h(px(mac::BUTTON_HEIGHT))
                            .px(px(10.))
                            .rounded_full()
                            .border_1()
                            .border_color(if selected { p.primary } else { p.border })
                            .bg(if selected {
                                p.primary.opacity(0.12)
                            } else {
                                p.control
                            })
                            .text_size(px(12.))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if selected { p.primary } else { p.muted })
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(move |chip| chip.bg(p.fill_hover).text_color(p.text))
                            .active(move |chip| chip.bg(p.fill_selected))
                            .focus_visible(move |chip| chip.border_2().border_color(p.primary))
                            .on_click(move |_, _, cx| {
                                let _ = page.update(cx, |page, cx| page.set_scope(scope, cx));
                            })
                            .child(label)
                    },
                ));

        let mut content =
            div()
                .w_full()
                .pb(px(14.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(if compact_filters { 48. } else { 56. }))
                        .flex_none()
                        .pl(px(
                            if self
                                .shell
                                .upgrade()
                                .is_some_and(|shell| shell.read(cx).sidebar_hidden())
                            {
                                46.
                            } else {
                                25.
                            },
                        ))
                        .pr(px(152.))
                        .flex()
                        .items_center()
                        .window_control_area(WindowControlArea::Drag)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .id("terminals-title")
                                        .accessibility_id("terminals-title")
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(if zh { "全部会话" } else { "All sessions" }),
                                )
                                .child(
                                    div()
                                        .id("terminals-summary")
                                        .accessibility_id("terminals-summary")
                                        .role(Role::Label)
                                        .aria_label(summary.clone())
                                        .text_size(px(11.))
                                        .text_color(p.muted)
                                        .child(summary),
                                ),
                        )
                        .child(
                            action_button(
                                "terminal-local-history",
                                if zh { "本机历史" } else { "Local history" },
                                false,
                                p,
                            )
                            .on_click(move |_, window, cx| {
                                let _ = history_page
                                    .update(cx, |page, cx| page.toggle_history(window, cx));
                            }),
                        )
                        .child(
                            div()
                                .relative()
                                .child(
                                    page_menu_trigger.track(mac::menu_trigger(
                                        crate::icon_button("terminal-page-options", "ellipsis", &p)
                                        .accessibility_id("terminal-page-options")
                                        .role(Role::Button)
                                        .aria_label(if zh { "更多选项" } else { "More options" })
                                    .tooltip(move |window, cx| {
                                        crate::tooltip(
                                            if zh { "更多选项" } else { "More options" },
                                            window,
                                            cx,
                                        )
                                    }),
                                        self.popup == Some(CatalogPopup::Page),
                                    ))
                                    .on_click(move |_, window, cx| {
                                            let _ = header_page.update(cx, |page, cx| {
                                                page.toggle_popup(
                                                    CatalogPopup::Page,
                                                    page_menu_trigger.bounds(),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        }),
                                )
                                .when_some(self.render_page_menu(cx), |root, menu| root.child(menu)),
                        ),
                )
                .child(scope_chips)
                .child(
                    div()
                        .min_h(px(if compact_filters { 60. } else { 72. }))
                        .flex_none()
                        .pl(px(35.))
                        .pr(px(46.))
                        .pb(px(if compact_filters { 4. } else { 10. }))
                        .when(compact_filters, |filters| {
                        filters.grid().grid_cols(3).gap(px(8.))
                    })
                    .when(!compact_filters, |filters| {
                        filters.flex()
                        .flex_wrap()
                        .items_end()
                        .gap(px(12.))
                    })
                    .child(
                            div()
                                .w(px(280.))
                            .when(compact_filters, |search| search.w_full())
                                .flex()
                                .when(!compact_filters, |search| {
                                    search
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.))
                                        .child(div().text_size(px(11.)).text_color(p.muted).child(if zh {
                                            "搜索"
                                        } else {
                                            "Search"
                                        }))
                                })
                                .child(
                                mac::field(p.into()).w_full()
                                        .px(px(9.))
                                        .gap(px(7.))
                                    .when(search_focus_visible, |field| {
                                        mac::focus_ring(field, p.into())
                                    })
                                        .child(icon("search", 14., p.muted))
                                        .child(
                                            div().flex_1().min_w_0().child(
                                                Input::new(&self.search)
                                                    .appearance(false)
                                                    .w_full()
                                                    .accessibility_id("terminal-search"),
                                            ),
                                        ),
                                ),
                        )
                        .child(self.render_filter(
                            CatalogPopup::Project,
                            "terminal-project",
                            if zh { "项目" } else { "Project" },
                            project_label,
                            project_options,
                        compact_filters,
                        cx,
                        ))
                        .child(self.render_filter(
                            CatalogPopup::Directory,
                            "terminal-directory",
                            if zh { "目录" } else { "Directory" },
                            directory_label,
                            directory_options,
                        compact_filters,
                            cx,
                        ))
                        .child(self.render_filter(
                            CatalogPopup::Status,
                            "terminal-status",
                            if zh { "状态" } else { "Status" },
                            status_label,
                            status_options,
                        compact_filters,
                        cx,
                        ))
                        .child(self.render_filter(
                            CatalogPopup::Intent,
                            "terminal-tags",
                            if zh { "标签" } else { "Tags" },
                            intent_label,
                            intent_options,
                        compact_filters,
                        cx,
                        ))
                        .child(
                            div()
                                .w(px(82.))
                            .when(compact_filters, |display| display.w_full())
                                .flex_none()
                                .when(!compact_filters, |display| {
                                    display
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.))
                                        .child(div().text_size(px(11.)).text_color(p.muted).child(if zh {
                                            "显示方式"
                                        } else {
                                            "Display"
                                        }))
                                })
                                .child(
                                mac::segment_track(p.into())
                                        .h(px(if compact_filters { 24. } else { 28. }))
                                        .flex()
                                        .child(layout_button(
                                            "terminal-cards",
                                            if zh { "卡片" } else { "Cards" },
                                            self.layout == CatalogLayout::Cards,
                                            p,
                                            {
                                                let page = cx.weak_entity();
                                                move |cx| {
                                                    let _ = page.update(cx, |page, cx| {
                                                        page.layout = CatalogLayout::Cards;
                                                        cx.notify();
                                                    });
                                                }
                                            },
                                        ))
                                        .child(layout_button(
                                            "terminal-list",
                                            if zh { "列表" } else { "List" },
                                            self.layout == CatalogLayout::List,
                                            p,
                                            {
                                                let page = cx.weak_entity();
                                                move |cx| {
                                                    let _ = page.update(cx, |page, cx| {
                                                        page.layout = CatalogLayout::List;
                                                        cx.notify();
                                                    });
                                                }
                                            },
                                        )),
                                ),
                        ),
                )
                .when(selected_count > 0, |root| {
                    root.child(
                        div()
                            .mx(px(24.))
                            .mb(px(10.))
                            .min_h(px(38.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(p.raised)
                            .border_1()
                            .border_color(p.border)
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().flex_1().text_size(px(12.)).text_color(p.muted).child(
                                if zh {
                                    format!("已选 {selected_count} 项")
                                } else {
                                    format!("{selected_count} selected")
                                }),
                        )
                            .child(
                                action_button(
                                    "terminal-bulk-follow",
                                    if zh {
                                        "关注所选"
                                    } else {
                                        "Follow selected"
                                    },
                                    false,
                                    p,
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = follow_page
                                        .update(cx, |page, cx| page.bulk_follow(true, cx));
                                }),
                            )
                            .child(
                                action_button(
                                    "terminal-bulk-unfollow",
                                    if zh {
                                        "取消关注所选"
                                    } else {
                                        "Unfollow selected"
                                    },
                                    false,
                                    p,
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = unfollow_page
                                        .update(cx, |page, cx| page.bulk_follow(false, cx));
                                }),
                            )
                            .child(
                                action_button(
                                    "terminal-bulk-clear",
                                    if zh { "清除" } else { "Clear" },
                                    false,
                                    p,
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = clear_page.update(cx, |page, cx| {
                                        page.selected.clear();
                                        cx.notify();
                                    });
                                }),
                            ),
                    )
                })
                .when_some(self.issue.clone(), |root, issue| {
                    root.child(
                        div()
                            .mx(px(24.))
                            .mb(px(8.))
                            .p(px(8.))
                            .rounded(px(7.))
                            .bg(p.danger.opacity(0.10))
                            .text_size(px(11.5))
                            .text_color(p.danger)
                            .child(issue),
                    )
                })
                .child(self.render_catalog_rows(
                    &sessions, row_order, &projects, &trees, &settings, zh, columns, cx,
                ))
                .when_some(group_rows, |root, rows| root.child(rows));

        if sessions.is_empty() && groups.is_empty() {
            let empty_page = cx.weak_entity();
            let empty_shell = self.shell.clone();
            let search = self.search.clone();
            let searching = self.preview_pending;
            content = content.child(
                div().mt(px(24.)).flex().justify_center().child(
                    div()
                        .id("catalogue-search-status")
                        .role(Role::Status)
                        .aria_label(if searching {
                            if zh {
                                "正在搜索消息，标题结果会立即出现，正文结果会在后台逐批加入。"
                            } else {
                                "Searching messages. Title results appear immediately and message matches arrive in batches."
                            }
                        } else if fresh_catalogue {
                            if zh { "添加项目以开始" } else { "Add a project to get started" }
                        } else if zh {
                            "没有匹配会话"
                        } else {
                            "No matching sessions"
                        })
                        .max_w(px(440.))
                        .px(px(16.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex()
                                .items_center()
                                .gap(px(6.))
                                .font_weight(FontWeight::SEMIBOLD).when(searching, |heading| {
                                    heading.child(running_spinner("catalogue-search", p))
                                })
                                .child(if fresh_catalogue && zh {
                                    "添加一个项目以开始"
                                } else if fresh_catalogue {
                                    "Add a project to get started"
                                } else if searching && zh {
                            "正在搜索消息…"
                        } else if searching {
                            "Searching messages…"
                        } else if zh {
                            "没有匹配会话"
                        } else {
                            "No matching sessions"
                        }),
                        )
                        .child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                            if fresh_catalogue {
                                "选择电脑上的项目文件夹，即可开始新的会话。"
                            } else if searching {
                                "标题结果会立即出现；正文结果会在后台逐批加入。"
                            } else {
                                "清除筛选，或选择其他项目和目录。"
                            }
                        } else {
                            if fresh_catalogue {
                                "Choose a project folder on this computer to start a new session."
                            } else if searching {
                                "Title results appear immediately; message matches are added in bounded batches."
                            } else {
                                "Clear filters or choose another project and directory."
                            }
                        }))
                        .when(fresh_catalogue, |empty| empty.child(
                            mac::button(
                                "catalogue-empty-add-project",
                                if zh { "添加项目" } else { "Add project" },
                                p.into(),
                                mac::ButtonKind::Primary,
                            )
                            .on_click(move |_, window, cx| {
                                let _ = empty_shell.update(cx, |shell, cx| {
                                    shell.add_project(window, cx);
                                });
                            }),
                        ))
                        .when(!fresh_catalogue && !searching, |empty| empty.child(
                            action_button(
                                "terminal-clear-filters",
                                if zh { "清除筛选" } else { "Clear filters" },
                                false,
                                p,
                            )
                            .on_click(move |_, window, cx| {
                                let _ = empty_page.update(cx, |page, cx| {
                                    page.saved_search_filters = None;
                                    page.project = None;
                                    page.directory = None;
                                    page.status = None;
                                    page.intent = None;
                                    page.scope = CatalogScope::All;
                                    search.update(cx, |input, cx| {
                                        input.set_value("", window, cx)
                                    });
                                    page.restart_search(cx);
                                    cx.notify();
                                });
                            }),
                        )),
                ),
            );
        }

        div()
            .id("terminals-page")
            .accessibility_id("terminals-page")
            .size_full()
            .relative()
            .flex()
            .bg(p.bg)
            .track_focus(&self.focus)
            .when(stacked, |page| page.flex_col())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key.as_str() == "escape" {
                    if this.history.is_some() {
                        this.history = None;
                    } else {
                        this.popup = None;
                        this.card_menu = None;
                    }
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("terminals-scroll")
                    .min_h_0()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(content),
            )
            .when_some(inspected, |root, session| {
                root.child(self.render_inspector(&session, stacked.then_some(rail_height), cx))
            })
            .when_some(history, |root, history| {
                let close_button = close_history.clone();
                let title = if zh { "本机历史" } else { "Native history" };
                root.child(
                    mac::scrim()
                        .id("catalog-history-scrim").flex()
                        .justify_center()
                        .items_start().pt(px(mac::SHEET_TOP)).px(px(12.)).pb(px(12.))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.history = None;
                            cx.notify();
                        }))
                        .child(mac::sheet_slide(
                            "catalog-history-sheet-in",
                            mac::dialog("catalog-history-sheet", title, p.into())
                                .w(px(680.)).max_w_full().h(px(620.))
                                .max_h((window.viewport_size().height - px(mac::SHEET_TOP + 12.)).max(px(0.)))
                                .overflow_hidden()
                                .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                                    mac::dialog_header()
                        .child(title).child(
                                        mac::icon_button(
                                            "catalog-history-close",
                                            if zh {
                                                "关闭本机历史"
                                            } else {
                                                "Close native history"
                                            },
                                            p.into(),
                                            icon("x", 14., p.muted),
                                        )
                                        .track_focus(&self.history_close_focus)
                                        .on_click(
                                            move |_, _, cx| {
                                                let _ = close_button.update(cx, |page, cx| {
                                                    page.history = None;
                                                    cx.notify();
                                                });
                                            },
                                        ),
                                    ),
                                )
                                .child(div().min_h_0().flex_1()
                        .child(history)),
                        )),
                )
            })
    }
}

fn menu_row(id: SharedString, label: &str, selected: bool, p: Palette) -> gpui_kit::base::Button {
    let accessibility_id = id.clone();
    mac::menu_item(id, label, p.into(), selected, false)
        .accessibility_id(accessibility_id)
        .child(mac::check(selected))
        .child(label.to_owned())
}
fn action_button(
    id: impl Into<SharedString>,
    label: &str,
    primary: bool,
    p: Palette,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .accessibility_id(id)
        .role(Role::Button)
        .tab_stop(true)
        .h(px(28.))
        .px(px(9.))
        .rounded(px(7.))
        .bg(if primary { p.primary } else { p.control })
        .border_1()
        .border_color(if primary { p.primary } else { p.border })
        .text_color(if primary { p.on_accent } else { p.text })
        .text_size(px(11.5))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |style| {
            style.bg(if primary {
                p.primary.opacity(0.85)
            } else {
                p.fill_hover
            })
        })
        .active(move |style| style.bg(p.fill_selected))
        .focus_visible(move |style| style.border_2().border_color(p.primary))
        .child(label.to_owned())
}
fn icon_action(
    id: impl Into<SharedString>,
    glyph: &'static str,
    disabled: bool,
    p: Palette,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .accessibility_id(id)
        .role(Role::Button)
        .tab_stop(!disabled)
        .size(px(28.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(disabled, |button| button.opacity(0.35))
        .when(!disabled, |button| {
            button
                .hover(move |style| style.bg(p.fill_hover))
                .active(move |style| style.bg(p.fill_selected))
                .focus_visible(move |style| style.border_2().border_color(p.primary))
        })
        .child(icon(glyph, 12., p.muted))
}
fn layout_button(
    id: &'static str,
    label: &'static str,
    selected: bool,
    p: Palette,
    on_pick: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .accessibility_id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_stop(true)
        .flex_1()
        .h_full()
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.5))
        .cursor_pointer()
        .when(selected, |button| {
            mac::elevated(
                button.bg(p.control).text_color(p.text),
                mac::Elevation::Card,
                p.into(),
            )
        })
        .when(!selected, |button| button.text_color(p.muted))
        .active(move |style| style.bg(p.fill_selected))
        .focus_visible(move |style| style.border_2().border_color(p.primary))
        .on_click(move |_, _, cx| on_pick(cx))
        .child(label)
}
fn session_status_word(store: &Store, session: &Session) -> Option<StatusWord> {
    let kinds = store
        .inbox_items
        .iter()
        .filter(|item| item.session_id == session.id && store.needs_attention(item))
        .filter_map(|item| store.inbox_status_word(item));
    status_word_for_kinds(kinds)
        .map(|kind| if kind == StatusWord::Error && session.status == "interrupted" { StatusWord::Interrupted } else { kind })
        .or_else(|| {
            store
                .acceptance_pending(session)
                .then_some(StatusWord::Accept)
        })
        .or_else(|| StatusWord::for_session(session, store))
}

fn status_word_for_kinds(kinds: impl Iterator<Item = StatusWord>) -> Option<StatusWord> {
    let mut approve = false;
    let mut answer = false;
    let mut error = false;
    for kind in kinds {
        match kind {
            StatusWord::Approve => approve = true,
            StatusWord::Answer => answer = true,
            StatusWord::Error => error = true,
            _ => {}
        }
    }
    if approve {
        Some(StatusWord::Approve)
    } else if answer {
        Some(StatusWord::Answer)
    } else if error {
        Some(StatusWord::Error)
    } else {
        None
    }
}

fn session_status_indicator(store: &Store, session: &Session, p: Palette, zh: bool) -> AnyElement {
    if let Some(kind) = session_status_word(store, session) {
        return status_word(kind.display(), zh, p).into_any_element();
    }
    // A running session shows the ring around its agent mark (`session_running`); idle and ended rows leave this
    // position quiet too.
    div().flex_none().w(px(0.)).h(px(18.)).into_any_element()
}

/// The running ring's condition on this page: executing now, or still starting (no status word in either case).
fn session_running(store: Option<&Store>, session: &Session) -> bool {
    let quiet = store.is_none_or(|store| session_status_word(store, session).is_none());
    quiet
        && !session.read_only
        && (crate::sidebar::executing(session) || session.status == "starting")
}

fn group_status_indicator(
    group: &threadterm_client::protocol::group::GroupSummary,
    p: Palette,
    zh: bool,
) -> AnyElement {
    if group
        .members
        .iter()
        .any(|member| member.state == "needs_user")
    {
        return status_word(StatusWord::Answer, zh, p).into_any_element();
    }
    if group.members.iter().any(|member| member.state == "failed") {
        return status_word(StatusWord::Error, zh, p).into_any_element();
    }
    if group
        .members
        .iter()
        .any(|member| matches!(member.state.as_str(), "queued" | "working"))
    {
        return div()
            .id(SharedString::from(format!(
                "catalogue-group-running-status-{}",
                group.id
            )))
            .flex_none()
            .size(px(18.))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |window, cx| {
                crate::tooltip(if zh { "运行中" } else { "Running" }, window, cx)
            })
            .child(running_spinner(&group_preview_key(&group.id), p))
            .into_any_element();
    }
    div().flex_none().w(px(0.)).h(px(18.)).into_any_element()
}

fn running_spinner(id: &str, p: Palette) -> AnyElement {
    icon("loader", 12., p.muted)
        .with_animation(
            SharedString::from(format!("catalogue-running-{id}")),
            Animation::new(Duration::from_millis(900))
                .repeat_synced()
                .with_max_fps(12.),
            |spinner, progress| {
                spinner.with_transformation(Transformation::rotate(radians(
                    progress * std::f32::consts::TAU,
                )))
            },
        )
        .into_any_element()
}
fn provider_name(store: &Store, id: &str) -> String {
    store
        .providers
        .iter()
        .find(|provider| provider.id == id)
        .map(|provider| provider.name.clone())
        .unwrap_or_else(|| crate::tiles::usage_provider_name(id).to_owned())
}
fn project_name(store: &Store, session: &Session, zh: bool) -> String {
    project_name_rows(&store.projects, session, zh)
}
fn project_name_rows(
    projects: &[crate::sidebar::ProjectRow],
    session: &Session,
    zh: bool,
) -> String {
    session
        .project_id
        .as_ref()
        .and_then(|id| projects.iter().find(|project| &project.id == id))
        .map(|project| project.name.clone())
        .unwrap_or_else(|| {
            if zh {
                "未归属".into()
            } else {
                "Unattributed".into()
            }
        })
}
fn session_agent(session: &Session) -> &str {
    if session.mode == "terminal" {
        session.terminal_agent.as_deref().unwrap_or("shell")
    } else {
        &session.provider
    }
}
fn catalog_active(session: &Session) -> bool {
    !session.read_only
        && matches!(
            session.status.as_str(),
            "starting" | "running" | "idle" | "waiting"
        )
}
fn catalog_rank(session: &Session) -> u8 {
    if session.read_only {
        4
    } else {
        match session.status.as_str() {
            "waiting" => 0,
            "error" => 1,
            "starting" | "running" | "idle" => 2,
            "interrupted" => 3,
            _ => 4,
        }
    }
}
fn catalog_state(session: &Session) -> &'static str {
    if session.read_only {
        "ended"
    } else {
        match session.status.as_str() {
            "waiting" => "needs",
            "error" => "failed",
            "interrupted" => "stalled",
            "exited" => "ended",
            _ => "running",
        }
    }
}
fn catalog_status(session: &Session, zh: bool) -> String {
    if session.released {
        return if zh {
            "已停止".into()
        } else {
            "Stopped".into()
        };
    }
    if session.read_only {
        return if zh {
            "只读".into()
        } else {
            "Read-only".into()
        };
    }
    match catalog_state(session) {
        "needs" => {
            if zh {
                "需要你"
            } else {
                "Needs you"
            }
        }
        "failed" => {
            if zh {
                "失败"
            } else {
                "Failed"
            }
        }
        "ended" => {
            if zh {
                "已结束"
            } else {
                "Ended"
            }
        }
        "stalled" => {
            if zh {
                "停滞"
            } else {
                "Stalled"
            }
        }
        _ => {
            if zh {
                "运行中"
            } else {
                "Running"
            }
        }
    }
    .into()
}
fn catalog_open_label(session: &Session, zh: bool) -> &'static str {
    if session.read_only {
        if zh {
            "打开记录"
        } else {
            "Open transcript"
        }
    } else if session.mode == "chat" {
        if zh { "打开聊天" } else { "Open chat" }
    } else if zh {
        "打开终端"
    } else {
        "Open terminal"
    }
}
fn catalog_status_value(status: &str, zh: bool) -> &'static str {
    match status {
        "starting" => {
            if zh {
                "启动中"
            } else {
                "Starting"
            }
        }
        "running" => {
            if zh {
                "运行中"
            } else {
                "Running"
            }
        }
        "idle" => {
            if zh {
                "空闲"
            } else {
                "Idle"
            }
        }
        "waiting" => {
            if zh {
                "需要你"
            } else {
                "Needs you"
            }
        }
        "exited" => {
            if zh {
                "已结束"
            } else {
                "Ended"
            }
        }
        "interrupted" => {
            if zh {
                "停滞"
            } else {
                "Stalled"
            }
        }
        "error" => {
            if zh {
                "失败"
            } else {
                "Failed"
            }
        }
        _ => {
            if zh {
                "未知"
            } else {
                "Unknown"
            }
        }
    }
}
fn catalog_summary(total: usize, scope: CatalogScope, zh: bool) -> String {
    let qualifier = match (scope, zh) {
        (CatalogScope::Archived, true) => "已归档",
        (CatalogScope::Archived, false) => "archived",
        (CatalogScope::Chat, true) => "聊天",
        (CatalogScope::Chat, false) => "chats",
        (CatalogScope::Terminal, true) => "终端",
        (CatalogScope::Terminal, false) => "terminals",
        (CatalogScope::Group, true) => "群聊",
        (CatalogScope::Group, false) => "group chats",
        (CatalogScope::Active, true) => "运行中",
        (CatalogScope::Active, false) => "active",
        (CatalogScope::Recent, true) => "最近",
        (CatalogScope::Recent, false) => "recent",
        (CatalogScope::Followed, true) => "已关注",
        (CatalogScope::Followed, false) => "followed",
        (CatalogScope::Bookmarked, true) => "已收藏",
        (CatalogScope::Bookmarked, false) => "bookmarked",
        (_, true) => "未归档",
        (_, false) => "unarchived",
    };
    if zh {
        format!("{total} 个会话 · {qualifier}")
    } else {
        format!(
            "{total} {} · {qualifier}",
            if total == 1 { "session" } else { "sessions" }
        )
    }
}

fn intent_label(intent: &str, zh: bool) -> &'static str {
    match (intent, zh) {
        ("review", true) => "评审",
        ("fix", true) => "修复",
        ("research", true) => "调研",
        ("test", true) => "测试",
        ("docs", true) => "文档",
        ("review", false) => "Review",
        ("fix", false) => "Fix",
        ("research", false) => "Research",
        ("test", false) => "Test",
        ("docs", false) => "Documentation",
        _ => "标签",
    }
}
fn catalog_branch(
    trees: &HashMap<String, Vec<threadterm_client::protocol::Worktree>>,
    session: &Session,
    zh: bool,
) -> String {
    owning_worktree(trees, session)
        .and_then(|tree| tree.branch.clone())
        .or_else(|| {
            session.worktree_path.as_ref().map(|_| {
                if zh {
                    "工作目录".into()
                } else {
                    "working directory".into()
                }
            })
        })
        .unwrap_or_else(|| {
            if zh {
                "未提供工作目录".into()
            } else {
                "No working directory".into()
            }
        })
}
fn owning_worktree<'a>(
    trees: &'a HashMap<String, Vec<threadterm_client::protocol::Worktree>>,
    session: &Session,
) -> Option<&'a threadterm_client::protocol::Worktree> {
    let project = session.project_id.as_deref()?;
    let cwd = crate::sidebar::canonical(session.worktree_path.as_deref()?);
    trees
        .get(project)?
        .iter()
        .filter(|tree| {
            let root = crate::sidebar::canonical(&tree.path);
            cwd == root
                || cwd
                    .strip_prefix(&root)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|tree| tree.path.len())
}
fn archived_parent(session: &Session, rows: &Value) -> bool {
    rows.as_array().into_iter().flatten().any(|row| {
        row["visibility"] == "archived"
            && match row["kind"].as_str() {
                Some("project") => row["id"].as_str() == session.project_id.as_deref(),
                Some("worktree") => {
                    row["projectId"].as_str() == session.project_id.as_deref()
                        && row["worktreePath"]
                            .as_str()
                            .zip(session.worktree_path.as_deref())
                            .is_some_and(|(left, right)| {
                                crate::sidebar::canonical(left) == crate::sidebar::canonical(right)
                            })
                }
                _ => false,
            }
    })
}
fn preview_text(session: &Session, preview: &CatalogPreview, zh: bool, latest: bool) -> String {
    if !preview.complete {
        return match session.status.as_str() {
            "waiting" => {
                if zh {
                    "等待你的回复…".into()
                } else {
                    "Waiting for your response…".into()
                }
            }
            "starting" | "running" => {
                if session.mode == "chat" {
                    if zh {
                        "Agent 正在处理…".into()
                    } else {
                        "Agent is working…".into()
                    }
                } else if zh {
                    "终端正在运行；正在读取最近输出…".into()
                } else {
                    "Terminal is running; reading recent output…".into()
                }
            }
            "idle" => {
                if zh {
                    "已就绪，正在读取最近消息…".into()
                } else {
                    "Ready; reading the latest message…".into()
                }
            }
            _ => {
                if zh {
                    "正在读取已保存的记录…".into()
                } else {
                    "Reading the saved transcript…".into()
                }
            }
        };
    }
    if preview.text.trim().is_empty() {
        return if session.mode == "chat" || session.read_only {
            if zh {
                "暂无消息".into()
            } else {
                "No messages yet".into()
            }
        } else if zh {
            "暂无输出".into()
        } else {
            "No output yet".into()
        };
    }
    if latest {
        latest_line(&preview.text)
    } else {
        preview.text.clone()
    }
}
fn terminal_preview(value: &Value, query: &str) -> CatalogPreview {
    let Some(data) = value["data"].as_str() else {
        return CatalogPreview {
            text: String::new(),
            hits: Vec::new(),
            issue: Some("terminal.read returned no data".into()),
            complete: true,
        };
    };
    match base64::engine::general_purpose::STANDARD.decode(data) {
        Ok(bytes) => {
            let text = clean_output(&String::from_utf8_lossy(&bytes));
            let hits = contains_query(&text, query)
                .then(|| CatalogHit {
                    item_id: String::new(),
                    created_at: String::new(),
                    text: matching_sentence(&text, query),
                })
                .into_iter()
                .collect();
            CatalogPreview {
                text,
                hits,
                issue: None,
                complete: true,
            }
        }
        Err(error) => CatalogPreview {
            text: String::new(),
            hits: Vec::new(),
            issue: Some(error.to_string()),
            complete: true,
        },
    }
}
fn chat_preview(value: &Value, query: Option<&str>) -> CatalogPreview {
    let messages = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            if !matches!(item["role"].as_str(), Some("user" | "assistant")) {
                return None;
            }
            let text = item["parts"]
                .as_array()?
                .iter()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str().or_else(|| part["data"].as_str()))
                .collect::<String>();
            let item_id = item["id"].as_str()?.trim();
            if item_id.is_empty() {
                return None;
            }
            (!text.trim().is_empty()).then(|| CatalogHit {
                item_id: item_id.to_owned(),
                created_at: item["createdAt"].as_str().unwrap_or_default().to_owned(),
                text: clean_output(&text),
            })
        })
        .collect::<Vec<_>>();
    let text = messages
        .last()
        .map(|hit| hit.text.clone())
        .unwrap_or_default();
    let hits = messages
        .into_iter()
        .filter(|hit| query.is_none_or(|query| contains_query(&hit.text, query)))
        .collect();
    CatalogPreview {
        text,
        hits,
        issue: None,
        complete: true,
    }
}

#[derive(Default)]
struct GroupPreviewPage {
    preview: CatalogPreview,
    before: Option<String>,
    has_more: bool,
}

fn group_preview_page(value: &Value, query: &str) -> GroupPreviewPage {
    let Some(messages) = value.get("messages").and_then(Value::as_array) else {
        return GroupPreviewPage {
            preview: CatalogPreview {
                issue: Some("group.read returned no messages".into()),
                complete: true,
                ..CatalogPreview::default()
            },
            ..GroupPreviewPage::default()
        };
    };
    let text = messages
        .iter()
        .rev()
        .filter_map(|message| message.get("body").and_then(Value::as_str))
        .find(|body| !body.trim().is_empty())
        .map(clean_output)
        .unwrap_or_default();
    let hits = messages
        .iter()
        .filter_map(|message| {
            let body = clean_output(message.get("body")?.as_str()?);
            let item_id = message.get("id")?.as_str()?.trim();
            if item_id.is_empty() {
                return None;
            }
            contains_query(&body, query).then(|| CatalogHit {
                item_id: item_id.to_owned(),
                created_at: message
                    .get("createdAt")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                text: body,
            })
        })
        .collect();
    GroupPreviewPage {
        preview: CatalogPreview {
            text,
            hits,
            issue: None,
            complete: !value
                .get("hasMore")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        before: value
            .get("before")
            .and_then(Value::as_str)
            .map(str::to_owned),
        has_more: value
            .get("hasMore")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

fn group_preview_key(id: &str) -> String {
    format!("group:{id}")
}

fn normalized_query(value: &str) -> String {
    value.trim().to_lowercase()
}

fn contains_query(value: &str, normalized_query: &str) -> bool {
    !normalized_query.is_empty() && value.to_lowercase().contains(normalized_query)
}

fn search_epoch_matches(
    current_generation: u64,
    current_query: &str,
    result_generation: u64,
    result_query: &str,
) -> bool {
    current_generation == result_generation && current_query == result_query
}

fn matching_sentence(value: &str, query: &str) -> String {
    let clean = clean_output(value);
    let candidate = clean
        .lines()
        .flat_map(|line| line.split_inclusive(['。', '！', '？', '.', '!', '?']))
        .map(str::trim)
        .find(|sentence| contains_query(sentence, query))
        .or_else(|| {
            clean
                .lines()
                .map(str::trim)
                .find(|line| contains_query(line, query))
        })
        .or_else(|| clean.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or_default();
    let mut shortened = candidate.chars().take(220).collect::<String>();
    if candidate.chars().count() > 220 {
        shortened.push('…');
    }
    shortened
}
fn clean_output(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.next() {
                Some('[') => {
                    // CSI: parameters/intermediates end at the first final byte.
                    for code in chars.by_ref() {
                        if ('@'..='~').contains(&code) {
                            break;
                        }
                    }
                }
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    // OSC and the other ECMA-48 control strings end at BEL or ST.
                    while let Some(code) = chars.next() {
                        if code == '\u{7}' {
                            break;
                        }
                        if code == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) | None => {}
            }
        } else if ch == '\u{9b}' {
            for code in chars.by_ref() {
                if ('@'..='~').contains(&code) {
                    break;
                }
            }
        } else if ch == '\n' || ch == '\r' || ch == '\t' || !ch.is_control() {
            out.push(ch);
        }
    }
    out
}
fn latest_line(value: &str) -> String {
    value
        .lines()
        .rev()
        .find_map(|line| {
            let line = line.trim();
            (!line.is_empty()).then(|| line.chars().take(180).collect())
        })
        .unwrap_or_default()
}
fn catalog_date(value: &str, zh: bool) -> String {
    let Ok(date) = chrono::DateTime::parse_from_rfc3339(value) else {
        return "—".into();
    };
    let date = date.with_timezone(&chrono::Local);
    if zh {
        date.format("%Y年%-m月%-d日 %H:%M").to_string()
    } else {
        date.format("%b %-d, %Y, %-I:%M %p").to_string()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::{
        BrowseFilters, CatalogPreview, CatalogScope, catalog_summary, catalogue_scope_options,
        chat_preview, clean_output, group_preview_page, intent_label, latest_line,
        matching_sentence, search_epoch_matches, status_word_for_kinds,
    };
    use crate::widgets_status::StatusWord;
    use serde_json::json;
    #[test]
    pub(in crate::pages) fn output_preview_removes_ansi_and_controls() {
        assert_eq!(clean_output("\u{1b}[31mred\u{1b}[0m\0\nnext"), "red\nnext");
        assert_eq!(
            clean_output("before\u{1b}]0;private title\u{7}after"),
            "beforeafter"
        );
        assert_eq!(latest_line("one\n\n two "), "two");
    }
    #[test]
    pub(in crate::pages) fn summary_uses_the_filtered_set() {
        assert_eq!(
            catalog_summary(40, CatalogScope::All, true),
            "40 个会话 · 未归档"
        );
        assert_eq!(
            catalog_summary(2, CatalogScope::Archived, false),
            "2 sessions · archived"
        );
        let scopes = catalogue_scope_options(false);
        assert_eq!(scopes.first().map(|(_, id, _)| *id), Some("all"));
        assert_eq!(scopes.len(), 9);
        assert_eq!(intent_label("research", true), "调研");
        assert_eq!(intent_label("unknown", false), "标签");
        let _ = CatalogPreview::default();
    }
    #[test]
    fn chat_preview_keeps_item_identity_for_message_hits() {
        let preview = chat_preview(
            &json!([
                {"id":"m1","role":"user","createdAt":"2026-11-28T10:00:00Z","parts":[{"type":"text","text":"first sentence"}]},
                {"id":"m2","role":"assistant","createdAt":"2026-11-28T10:01:00Z","parts":[{"type":"text","text":"matching sentence"}]}
            ]),
            Some("matching"),
        );
        assert_eq!(preview.hits.len(), 1);
        assert_eq!(preview.hits[0].item_id, "m2");
        assert_eq!(preview.hits[0].text, "matching sentence");
    }

    #[test]
    fn group_search_page_keeps_cursor_and_exact_message() {
        let page = group_preview_page(
            &json!({
                "before":"m1",
                "hasMore":true,
                "messages":[
                    {"id":"m1","createdAt":"2026-11-28T09:00:00Z","body":"Earlier. Needle is here! Later."},
                    {"id":"m2","createdAt":"2026-11-28T10:00:00Z","body":"Newest room message"}
                ]
            }),
            "needle",
        );
        assert_eq!(page.before.as_deref(), Some("m1"));
        assert!(page.has_more);
        assert_eq!(page.preview.hits[0].item_id, "m1");
        assert_eq!(
            matching_sentence(&page.preview.hits[0].text, "needle"),
            "Needle is here!"
        );
    }

    #[test]
    fn stale_query_or_scope_generation_is_fenced() {
        assert!(search_epoch_matches(7, "needle", 7, "needle"));
        assert!(!search_epoch_matches(8, "needle", 7, "needle"));
        assert!(!search_epoch_matches(7, "new", 7, "needle"));
    }

    #[test]
    fn palette_searches_both_projects_and_preserves_the_browse_filter_for_return() {
        let browse = BrowseFilters::capture(
            CatalogScope::Chat,
            Some("project-a".into()),
            Some("d:/work/a".into()),
            Some("idle".into()),
            Some("fix".into()),
        );
        let global = BrowseFilters::global_search();

        assert_eq!(global.project, None, "project-b must remain searchable");
        assert_eq!(global.scope, CatalogScope::All);
        assert_eq!(global.directory, None);
        assert_eq!(global.status, None);
        assert_eq!(global.intent, None);
        assert_eq!(browse.project.as_deref(), Some("project-a"));
        assert_eq!(browse.scope, CatalogScope::Chat);
    }

    #[test]
    fn actionable_status_words_use_decision_priority() {
        assert_eq!(
            status_word_for_kinds(
                [StatusWord::Error, StatusWord::Answer, StatusWord::Approve].into_iter(),
            ),
            Some(StatusWord::Approve)
        );
        assert_eq!(
            status_word_for_kinds([StatusWord::Error].into_iter()),
            Some(StatusWord::Error),
        );
        assert_eq!(
            status_word_for_kinds(std::iter::empty::<StatusWord>()),
            None
        );
    }
}

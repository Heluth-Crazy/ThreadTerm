//! The app's view of the runtime: one authenticated connection (the runtime is started when none runs, and the
//! connection is re-made when it drops), the data the sidebar and pages read (snapshot, project catalog, worktrees,
//! visibility), live events for the views, and session leases.
//!
//! Leases follow `renderer/src/controlLease.ts`: a session is claimed once while any view holds it, renewed every
//! 10 s with whether it is visible, and released when the last holder lets go. A claim refused because another client
//! holds the session leaves it read-only here until that client lets go (or, for a terminal, the user takes over).

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::StreamExt as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::{
    ProjectCatalogItem, ProviderCapability, RuntimeEvent, Session, SessionActivity, Settings,
    Snapshot, Worktree,
};
use threadterm_client::{Client, Endpoint, Incoming, RequestError};

use crate::sidebar::ProjectRow;

/// How long a session lease lives without renewal is the runtime's business; the desktop renews every 10 s.
const RENEW_EVERY: Duration = Duration::from_secs(10);
/// How long a freshly started runtime gets to open its pipe.
const START_WAIT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Connecting,
    /// No runtime was running; this app started one and waits for it.
    Starting,
    Connected,
    /// Not connected; the reason, and whether another attempt is scheduled.
    Failed {
        reason: String,
        retrying: bool,
    },
}

/// Metadata already sent by worktree.list, used by the catalogue pages.
#[derive(Clone, Default, serde::Deserialize)]
pub(crate) struct WorktreeDetails {
    pub head: Option<String>,
    #[serde(default)]
    pub locked: bool,
}

#[derive(serde::Deserialize)]
struct CatalogWorktree {
    #[serde(flatten)]
    record: Worktree,
    #[serde(flatten)]
    details: WorktreeDetails,
}

#[cfg(test)]
mod worktree_details_tests {
    use super::CatalogWorktree;
    use serde_json::json;

    #[test]
    fn worktree_metadata_is_optional_and_preserved() {
        let record = |value| serde_json::from_value::<CatalogWorktree>(value).unwrap();
        let modern = record(json!({"id":"modern","path":"D:/modern","head":"abcd1234","locked":true}));
        assert_eq!(modern.record.id, "modern");
        assert_eq!(modern.details.head.as_deref(), Some("abcd1234"));
        assert!(modern.details.locked);
        let older = record(json!({"id":"older","path":"D:/older"}));
        assert!(older.details.head.is_none());
        assert!(!older.details.locked);
    }
}

#[derive(Clone)]
pub enum StoreEvent {
    /// Connected (again) and the first snapshot is in: views re-read what they show.
    Ready,
    /// The snapshot, the catalog, the worktrees or the visibility changed.
    Changed,
    Runtime(Rc<RuntimeEvent>),
    /// A session's lease changed state.
    Lease(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum LeaseState {
    Claiming,
    Held(i64),
    /// Another client (usually another ThreadTerm window or app) controls the session.
    Busy,
    Lost(String),
}

struct Slot {
    refs: usize,
    state: LeaseState,
    visible: bool,
    _task: Option<Task<()>>,
}

pub struct Store {
    pub link: Link,
    client: Option<Client>,
    endpoint: Option<Endpoint>,
    peer: Option<threadterm_client::peer::Profile>,
    watcher: bool,
    pub projects: Vec<ProjectRow>,
    pub sessions: Vec<Session>,
    pub settings: Settings,
    pub providers: Vec<ProviderCapability>,
    pub(crate) provider_issue: Option<String>, // parity-p4
    pub groups: Vec<threadterm_client::protocol::group::GroupSummary>,
    /// Actionable inbox items (`inboxVisibility.ts`).
    pub inbox: usize,
    pub(crate) inbox_receipts: crate::pages::InboxReceipts, // parity-p4
    pub inbox_items: Vec<threadterm_client::protocol::InboxItem>,
    /// The session the main window shows (its session page), kept by the shell; the task island drops a finished
    /// card once its session has been seen there (#83).
    pub shown_session: Option<String>,
    pub(crate) supervision: crate::pages::SupervisionMonitor, // parity-p4
    pub trees: HashMap<String, Vec<Worktree>>,
    pub(crate) worktree_details: HashMap<String, WorktreeDetails>,
    /// `(kind, id)` → `archived` / `removed` for catalog entries that are not active.
    pub visibility: HashMap<(String, String), String>,
    pub(crate) worktree_visibility: HashMap<(String, String), String>, // parity-p4
    leases: HashMap<String, Slot>,
    /// Bumped on every new connection, so work started for an old one is dropped.
    generation: u64,
    started_runtime: bool,
    /// Quit stopped the runtime (#81): a closed connection is the end, not a reason to reconnect or start it again.
    pub(crate) quitting: bool,
    reload: Option<Task<()>>,
    debounce: Option<Task<()>>,
    connecting: Option<Task<()>>,
    pub loaded: bool,
}

impl EventEmitter<StoreEvent> for Store {}

static NEXT_OPERATION: AtomicU64 = AtomicU64::new(1);

/// Kinds that represent work the user can still act on.
///
/// The runtime snapshot deliberately includes inbox history and does not expose
/// its internal `resolved` column. In particular, terminal `completed` / `failed`
/// / `interrupted` exit records are born resolved, so unread cannot be used as a
/// pending-work predicate. Approval liveness and explicit local dismissals are
/// reconciled by [`crate::pages::InboxReceipts`].
pub fn actionable(item: &threadterm_client::protocol::InboxItem) -> bool {
    matches!(
        item.kind.as_str(),
        "approval"
            | "error"
            | "quiet"
            | "waiting"
            | "attention"
            | "question"
            | "retry_exhausted"
            | "autowake_exhausted"
    )
}

/// A fresh operation id (UUID v4 layout) for a runtime write; retries of the same write reuse theirs.
pub fn operation_id() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let mix = |mut x: u64| {
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        x ^ (x >> 33)
    };
    let counter = NEXT_OPERATION.fetch_add(1, Ordering::Relaxed);
    let a = mix(now ^ (u64::from(std::process::id()) << 32) ^ counter);
    let b = mix(a ^ now.rotate_left(17) ^ counter.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0x0fff,
        0x8000 | ((b >> 48) & 0x3fff),
        b & 0xffff_ffff_ffff
    )
}

impl Store {
    pub fn connection_generation(&self) -> u64 {
        self.generation
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty();
        this.inbox_receipts =
            crate::pages::InboxReceipts::load_from(this.browser_profile_root().as_deref());
        this.connect(cx);
        this
    }

    pub fn peer(
        profile: threadterm_client::peer::Profile,
        watcher: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut store = Self::empty();
        store.endpoint = Some(profile.local.clone());
        store.peer = Some(profile);
        store.watcher = watcher;
        store.inbox_receipts =
            crate::pages::InboxReceipts::load_from(store.browser_profile_root().as_deref());
        store.connect(cx);
        store
    }

    /// Peer certificate pins are stable across address changes and contain no shared secret.
    pub(crate) fn browser_profile_root(&self) -> Option<std::path::PathBuf> {
        let root = crate::browser::native_root()?;
        match &self.peer {
            None => Some(root),
            Some(profile) => {
                let key: String = profile
                    .pin
                    .as_bytes()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                Some(root.join("peer-browser-profiles").join(key))
            }
        }
    }

    pub fn is_peer(&self) -> bool {
        self.peer.is_some()
    }

    /// The static reference data (`--fixture`): no runtime, nothing written.
    pub fn fixture(projects: Vec<ProjectRow>, sessions: Vec<Session>) -> Self {
        let mut this = Self::empty();
        this.link = Link::Failed {
            reason: "fixture".into(),
            retrying: false,
        };
        this.projects = projects;
        this.sessions = sessions;
        this.loaded = true;
        this
    }

    fn empty() -> Self {
        Self {
            link: Link::Connecting,
            client: None,
            endpoint: None,
            peer: None,
            watcher: false,
            projects: Vec::new(),
            sessions: Vec::new(),
            settings: Settings::default(),
            providers: Vec::new(),
            provider_issue: None, // parity-p4
            groups: Vec::new(),
            inbox: 0,
            // Fixtures and not-yet-configured stores are memory-only. `new` and
            // `peer` attach the receipts to their own profile before connecting.
            inbox_receipts: Default::default(),
            inbox_items: Vec::new(),
            shown_session: None,
            supervision: Default::default(), // parity-p4
            trees: HashMap::new(),
            worktree_details: HashMap::new(),
            visibility: HashMap::new(),
            worktree_visibility: HashMap::new(), // parity-p4
            leases: HashMap::new(),
            generation: 0,
            started_runtime: false,
            reload: None,
            debounce: None,
            connecting: None,
            quitting: false,
            loaded: false,
        }
    }

    pub fn client(&self) -> Option<Client> {
        self.client.clone()
    }

    pub(crate) fn browser_control(&self, session_id: &str) -> Option<(Endpoint, Client, i64)> {
        let session = self.session(session_id)?;
        if self.is_peer() || session.mode != "chat" || session.read_only {
            return None;
        }
        let LeaseState::Held(lease) = *self.lease(session_id)? else { return None };
        let client = self.client.as_ref().filter(|client| client.is_connected())?;
        Some((self.endpoint.clone()?, client.clone(), lease))
    }

    /// Where the runtime listens (the output pipe of terminals connects there too).
    pub fn endpoint(&self) -> Option<Endpoint> {
        self.endpoint.clone()
    }

    pub fn zh(&self) -> bool {
        self.settings.language.as_deref() != Some("en")
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// A request on the current connection; fails at once while disconnected.
    pub fn request(
        &self,
        method: &str,
        params: Value,
    ) -> impl std::future::Future<Output = Result<Value, RequestError>> + 'static + use<> {
        let client = self.client.clone();
        let method = method.to_owned();
        async move {
            match client {
                Some(client) => client.request(&method, params).await,
                None => Err(RequestError {
                    code: Some("disconnected".into()),
                    message: "ThreadTerm 运行时未连接".into(),
                }),
            }
        }
    }

    // ── Connection ──────────────────────────────────────────────────────────────────────────────

    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        let endpoint = match self
            .endpoint
            .clone()
            .map(Ok)
            .unwrap_or_else(Endpoint::from_env)
        {
            Ok(endpoint) => endpoint,
            Err(error) => {
                self.link = Link::Failed {
                    reason: format!("{error:#}"),
                    retrying: false,
                };
                return;
            }
        };
        self.endpoint = Some(endpoint.clone());
        if !matches!(self.link, Link::Starting) {
            self.link = Link::Connecting;
        }
        cx.notify();
        let peer = self.peer.clone();
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            loop {
                let (events_tx, events) = futures::channel::mpsc::unbounded();
                let attempt = endpoint.clone();
                let profile = peer.clone();
                let connected = cx
                    .background_spawn(async move {
                        match profile {
                            Some(p) => Client::connect_peer(p, "native-peer", events_tx),
                            None => Client::connect(&attempt, "threadterm-gpui", events_tx),
                        }
                    })
                    .await;
                match connected {
                    Ok(client) => {
                        let _ = this.update(cx, |this, cx| this.on_connected(client, events, cx));
                        return;
                    }
                    Err(error)
                        if peer.is_none() && threadterm_client::runtime_not_running(&error) =>
                    {
                        let launched = this
                            .update(cx, |this, cx| {
                                if this.started_runtime {
                                    return true;
                                }
                                match threadterm_client::runtime_executable() {
                                    Some(exe) => {
                                        match threadterm_client::launch_runtime(&endpoint, &exe) {
                                            Ok(()) => {
                                                this.started_runtime = true;
                                                this.link = Link::Starting;
                                                cx.notify();
                                                true
                                            }
                                            Err(error) => {
                                                this.link = Link::Failed {
                                                    reason: format!("{error:#}"),
                                                    retrying: true,
                                                };
                                                cx.notify();
                                                false
                                            }
                                        }
                                    }
                                    None => {
                                        this.link = Link::Failed {
                                            reason: "运行时没有运行，也没找到可启动的运行时".into(),
                                            retrying: true,
                                        };
                                        cx.notify();
                                        false
                                    }
                                }
                            })
                            .unwrap_or(false);
                        let wait = if launched && started.elapsed() < START_WAIT {
                            250
                        } else {
                            2000
                        };
                        cx.background_executor()
                            .timer(Duration::from_millis(wait))
                            .await;
                    }
                    Err(error) => {
                        let reason = format!("{error:#}");
                        // Another contract will not change by retrying; everything else (a busy pipe) might.
                        let retrying = !["contract", "pin-mismatch", "alpn-mismatch"]
                            .iter()
                            .any(|s| reason.contains(s));
                        let _ = this.update(cx, |this, cx| {
                            this.link = Link::Failed {
                                reason: reason.clone(),
                                retrying,
                            };
                            cx.notify();
                        });
                        if !retrying {
                            return;
                        }
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                    }
                }
            }
        }));
    }

    /// User-initiated retry from the sidebar's disconnected-runtime row.
    pub fn retry_connection(&mut self, cx: &mut Context<Self>) {
        if matches!(self.link, Link::Failed { .. }) {
            // Replacing the pending retry task cancels its backoff loop before a
            // user request starts a fresh attempt. Peer profiles stay peer-only
            // in `connect`, so this never launches a local runtime for them.
            self.connecting.take();
            self.connect(cx);
        }
    }

    fn on_connected(
        &mut self,
        client: Client,
        mut events: futures::channel::mpsc::UnboundedReceiver<Incoming>,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let generation = self.generation;
        eprintln!(
            "connected to the runtime (epoch {}, {})",
            client.epoch, client.principal
        );
        if self.watcher {
            self.client = Some(client.clone());
            self.loaded = false;
            self.connecting = Some(cx.spawn(async move |this, cx| {
                let result =
                    crate::machines::watcher::follow(&client, &mut events, &this, cx).await;
                if let Err(error) = result {
                    let _ = this.update(cx, |s, cx| s.on_closed(format!("{error:#}"), cx));
                }
            }));
            return;
        }
        self.client = Some(client);
        self.link = Link::Connected;
        self.connecting = Some(cx.spawn(async move |this, cx| {
            while let Some(incoming) = events.next().await {
                let alive = this.update(cx, |this, cx| {
                    if this.generation != generation {
                        return;
                    }
                    match incoming {
                        Incoming::Event(event) => this.on_event(event, cx),
                        Incoming::Closed(reason) => this.on_closed(reason, cx),
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
        // Every lease of the old connection is gone with it; claim again for the views that still hold them.
        let held: Vec<String> = self
            .leases
            .iter()
            .filter(|(_, slot)| slot.refs > 0)
            .map(|(id, _)| id.clone())
            .collect();
        for id in held {
            self.claim(id, cx);
        }
        self.reload(true, cx);
    }

    fn on_closed(&mut self, reason: String, cx: &mut Context<Self>) {
        eprintln!("runtime connection closed: {reason}");
        self.client = None;
        if self.quitting {
            cx.notify();
            return;
        }
        // ux-w1: a previously bootstrapped runtime can be started again after it exits.
        self.started_runtime = false;
        self.link = Link::Failed {
            reason,
            retrying: true,
        };
        let ids: Vec<String> = self.leases.keys().cloned().collect();
        for id in ids {
            if let Some(slot) = self.leases.get_mut(&id) {
                slot.state = LeaseState::Lost("disconnected".into());
                slot._task = None;
            }
            cx.emit(StoreEvent::Lease(id));
        }
        cx.notify();
        self.connecting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |this, cx| this.connect(cx));
        }));
    }

    fn on_event(&mut self, event: RuntimeEvent, cx: &mut Context<Self>) {
        match event.event.as_str() {
            "session.activity" => {
                let id = event
                    .data
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if let Ok(activity) = serde_json::from_value::<SessionActivity>(
                    event.data.get("activity").cloned().unwrap_or_default(),
                ) && let Some(session) = self.sessions.iter_mut().find(|s| s.id == id)
                    && session
                        .activity
                        .as_ref()
                        .is_none_or(|old| old.revision <= activity.revision)
                {
                    session.activity = Some(activity);
                    cx.emit(StoreEvent::Changed);
                    cx.notify();
                }
            }
            "state.changed" | "session.status" | "session.created" | "session.removed"
            | "runtime.cursor" | "inbox.created" => self.reload_soon(cx),
            "inbox.resolved" => {
                // parity-p4
                if let Some(id) = event.data["id"].as_str() {
                    self.resolve_inbox_item(id, cx);
                }
                self.reload_soon(cx);
            }
            _ => {}
        }
        cx.emit(StoreEvent::Runtime(Rc::new(event)));
    }

    // ── Data ────────────────────────────────────────────────────────────────────────────────────

    /// A burst of changes reads the snapshot once.
    pub fn reload_soon(&mut self, cx: &mut Context<Self>) {
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |this, cx| this.reload(false, cx));
        }));
    }

    /// Reads the snapshot, the project catalog, the visibility list and every Git project's worktrees.
    pub fn reload(&mut self, first: bool, cx: &mut Context<Self>) {
        let Some(client) = self.client() else { return };
        let generation = self.generation;
        let started = std::time::Instant::now();
        let groups = client.call("group.list", json!({}));
        let snapshot = crate::pages::page_snapshot(client.clone(), self.inbox_receipts.clone()); // parity-p4
        let catalog = client.call::<Vec<ProjectCatalogItem>>("project.catalog.list", json!({}));
        let visibility = client
            .call::<Vec<crate::pages::ScopedVisibility>>("catalog.visibility.list", json!({})); // parity-p4
        self.reload = Some(cx.spawn(async move |this, cx| {
            let (snapshot, catalog, visibility, groups) =
                futures::join!(snapshot, catalog, visibility, groups);
            let git: Vec<String> = catalog
                .as_ref()
                .map(|items| {
                    items
                        .iter()
                        .filter(|item| item.git.as_ref().is_some_and(|git| git.available))
                        .map(|item| item.id.clone())
                        .collect()
                })
                .unwrap_or_default();
            let lists =
                futures::future::join_all(git.iter().map(|id| {
                    client.call::<Vec<CatalogWorktree>>("worktree.list", json!({"projectId": id}))
                }))
                .await;
            let mut worktree_details = HashMap::new();
            let trees = git.into_iter().zip(lists).filter_map(|(id, list)| {
                let records = list.ok()?.into_iter().map(|tree| {
                    worktree_details.insert(tree.record.id.clone(), tree.details);
                    tree.record
                }).collect();
                Some((id, records))
            }).collect();
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                if let Ok(groups) = groups {
                    this.groups = groups;
                }
                match snapshot {
                    Ok((snapshot, mut receipts)) => {
                        // parity-p4
                        // Snapshot/transcript reads run concurrently with inbox
                        // actions and runtime events. Local receipts created or
                        // retired after the read started always win the merge.
                        receipts.merge_live(&this.inbox_receipts);
                        this.inbox_receipts = receipts;
                        this.worktree_details = worktree_details;
                        this.apply(snapshot, catalog.ok(), visibility.ok(), trees);
                        crate::pages::sync_supervision(this, cx);
                    }
                    Err(error) => eprintln!("runtime.snapshot: {error:#}"),
                }
                if first {
                    this.provider_issue = None; // parity-p4
                    if this.providers.is_empty() {
                        crate::new_session::await_provider_detection(client, cx);
                    } // parity-p4
                    eprintln!(
                        "sidebar data in {} ms: {} projects, {} sessions",
                        started.elapsed().as_millis(),
                        this.projects.len(),
                        this.sessions.len()
                    );
                    this.loaded = true;
                    cx.emit(StoreEvent::Ready);
                }
                cx.emit(StoreEvent::Changed);
                cx.notify();
            });
        }));
    }

    fn apply(
        &mut self,
        snapshot: Snapshot,
        catalog: Option<Vec<ProjectCatalogItem>>,
        visibility: Option<Vec<crate::pages::ScopedVisibility>>,
        trees: HashMap<String, Vec<Worktree>>,
    ) {
        if let Some(rows) = visibility {
            self.apply_page_visibility(rows);
        } // parity-p4
        self.inbox_items = snapshot.inbox.clone();
        self.projects = match catalog {
            Some(catalog) => catalog
                .into_iter()
                .map(|item| ProjectRow {
                    git: item.git.as_ref().is_some_and(|git| git.available),
                    pinned: item.pinned,
                    id: item.id,
                    name: item.name,
                    path: item.path,
                })
                .collect(),
            None => snapshot
                .projects
                .into_iter()
                .map(|p| ProjectRow {
                    id: p.id,
                    name: p.name,
                    path: p.path,
                    git: false,
                    pinned: false,
                })
                .collect(),
        };
        self.trees = trees;
        self.settings = snapshot.settings;
        self.providers = snapshot.providers;
        self.sessions = snapshot.sessions;
        self.project_live_archive(); // ux-w1
        self.inbox_receipts
            .reconcile(&self.inbox_items, &self.sessions); // ux-w4
        self.inbox = self.pending_work_count(); // parity-p4
    }

    /// Commits exactly the revision the form displayed. The caller can preserve its draft on conflict.
    pub fn update_settings(
        &self,
        patch: Value,
        revision: i64,
    ) -> impl std::future::Future<Output = Result<Value, RequestError>> + 'static + use<> {
        self.request(
            "settings.update",
            json!({"patch":patch,"expectedRevision":revision,"operationId":operation_id()}),
        )
    }

    /// Marks 待处理 entries read.
    pub fn read_inbox(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let request = self.request(
            "inbox.read",
            json!({"ids": ids, "operationId": operation_id()}),
        );
        cx.spawn(async move |this, cx| {
            let _ = request.await;
            let _ = this.update(cx, |this, cx| this.reload(false, cx));
        })
        .detach();
    }

    /// A one-shot write whose result only needs a fresh snapshot afterwards (session actions, visibility changes).
    pub fn write(&mut self, method: &str, params: Value, cx: &mut Context<Self>) {
        let request = self.request(method, params);
        let method = method.to_owned();
        cx.spawn(async move |this, cx| {
            if let Err(error) = request.await {
                eprintln!("{method}: {error}");
            }
            let _ = this.update(cx, |this, cx| this.reload(false, cx));
        })
        .detach();
    }

    // ── Leases ──────────────────────────────────────────────────────────────────────────────────

    pub fn lease(&self, id: &str) -> Option<&LeaseState> {
        self.leases.get(id).map(|slot| &slot.state)
    }

    pub fn epoch(&self, id: &str) -> Option<i64> {
        match self.lease(id) {
            Some(LeaseState::Held(epoch)) => Some(*epoch),
            _ => None,
        }
    }

    /// One more holder of `id`'s lease; the first one claims it.
    pub fn acquire(&mut self, id: &str, cx: &mut Context<Self>) {
        let slot = self.leases.entry(id.to_owned()).or_insert(Slot {
            refs: 0,
            state: LeaseState::Claiming,
            visible: true,
            _task: None,
        });
        slot.refs += 1;
        if slot.refs == 1 || matches!(slot.state, LeaseState::Lost(_)) {
            self.claim(id.to_owned(), cx);
        }
    }

    /// One holder fewer; the last one releases the lease.
    pub fn release(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(slot) = self.leases.get_mut(id) else {
            return;
        };
        slot.refs = slot.refs.saturating_sub(1);
        if slot.refs > 0 {
            return;
        }
        let held = self.epoch(id);
        self.leases.remove(id);
        if let Some(epoch) = held {
            let request = self.request(
                "session.release",
                json!({"sessionId": id, "leaseEpoch": epoch}),
            );
            cx.background_spawn(async move {
                let _ = request.await;
            })
            .detach();
        }
    }

    pub fn set_visible(&mut self, id: &str, visible: bool) {
        if let Some(slot) = self.leases.get_mut(id) {
            slot.visible = visible;
        }
    }

    /// Takes a terminal over from the client that controls it (the runtime allows this for terminals only).
    pub fn take_over(&mut self, id: &str, cx: &mut Context<Self>) {
        self.claim_with(id.to_owned(), true, cx);
    }

    /// Asks again for a lease another client held; it may have let go.
    pub fn retry_lease(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.leases.get(id).is_some_and(|slot| slot.refs > 0) {
            self.claim(id.to_owned(), cx);
        }
    }

    fn claim(&mut self, id: String, cx: &mut Context<Self>) {
        self.claim_with(id, false, cx);
    }

    fn claim_with(&mut self, id: String, takeover: bool, cx: &mut Context<Self>) {
        let Some(client) = self.client() else { return };
        let Some(slot) = self.leases.get_mut(&id) else {
            return;
        };
        slot.state = LeaseState::Claiming;
        let generation = self.generation;
        let mut params = json!({"sessionId": id, "clientId": client.principal});
        if takeover {
            params["takeover"] = json!(true);
        }
        let claim = client.request("session.claim", params);
        let session = id.clone();
        slot._task = Some(cx.spawn(async move |this, cx| {
            let outcome = claim.await;
            let epoch = this.update(cx, |this, cx| {
                if this.generation != generation {
                    return None;
                }
                let slot = this.leases.get_mut(&session)?;
                let epoch = match outcome {
                    Ok(value) => value.get("leaseEpoch").and_then(Value::as_i64),
                    Err(error) => {
                        slot.state = if error.to_string().contains("lease_held") { LeaseState::Busy } else { LeaseState::Lost(error.to_string()) };
                        None
                    }
                };
                if let Some(epoch) = epoch {
                    slot.state = LeaseState::Held(epoch);
                }
                cx.emit(StoreEvent::Lease(session.clone()));
                cx.notify();
                epoch
            });
            let Ok(Some(epoch)) = epoch else { return };
            // Renew while held; a failed renewal means another client or a reconnect fenced this one out.
            loop {
                cx.background_executor().timer(RENEW_EVERY).await;
                let Ok(Some(request)) = this.update(cx, |this, _| {
                    let slot = this.leases.get(&session)?;
                    (this.generation == generation && slot.state == LeaseState::Held(epoch))
                        .then(|| this.request("session.renew", json!({"sessionId": session, "leaseEpoch": epoch, "visible": slot.visible})))
                }) else {
                    return;
                };
                if let Err(error) = request.await {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(slot) = this.leases.get_mut(&session) {
                            slot.state = LeaseState::Lost(error.to_string());
                        }
                        cx.emit(StoreEvent::Lease(session.clone()));
                        cx.notify();
                    });
                    return;
                }
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{actionable, operation_id, Store};
    use threadterm_client::protocol::{InboxItem, Session};

    #[test]
    fn operation_ids_are_uuid_shaped_and_distinct() {
        let a = operation_id();
        let b = operation_id();
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    }

    #[test]
    fn catalogue_count_matches_all_sessions_membership() {
        let session = |id: &str| -> Session {
            serde_json::from_value(serde_json::json!({
                "id": id,
                "title": id,
                "provider": "codex",
                "mode": "chat",
                "status": "idle"
            }))
            .unwrap()
        };
        let mut member = session("member");
        member.group = Some(
            serde_json::from_value(serde_json::json!({"id":"g","handle":"@g"})).unwrap(),
        );
        let mut reviewed = session("reviewed");
        reviewed.code_review = Some(serde_json::json!({}));
        let mut archived = session("archived");
        archived.archived = true;
        let mut store = Store::fixture(
            Vec::new(),
            vec![session("plain"), member, reviewed, archived],
        );
        store.groups.push(
            serde_json::from_value(serde_json::json!({
                "id":"g",
                "title":"G",
                "projectId":null,
                "worktreePath":null,
                "updatedAt":"",
                "members":[]
            }))
            .unwrap(),
        );

        assert_eq!(store.catalogue_count(), 2);
    }

    #[test]
    fn archived_session_keeps_its_pending_approval_count() {
        let mut archived: Session = serde_json::from_value(serde_json::json!({
            "id":"archived","title":"Archived","provider":"codex","mode":"chat","status":"idle","archived":true
        })).unwrap();
        archived.archived = true;
        let mut store = Store::fixture(Vec::new(), vec![archived]);
        store.inbox_items = serde_json::from_value(serde_json::json!([
            {"id":"approval-1","sessionId":"archived","kind":"approval","read":true}
        ])).unwrap();
        assert!(store.needs_attention(&store.inbox_items[0]));
        assert_eq!(store.pending_count(), 1);
    }

    #[test]
    fn reading_an_error_or_question_does_not_clear_pending_work() {
        for kind in ["error", "waiting", "attention", "quiet", "retry_exhausted"] {
            let item = InboxItem {
                id: kind.into(),
                session_id: "s".into(),
                kind: kind.into(),
                title: String::new(),
                created_at: String::new(),
                read: true,
            };
            assert!(
                actionable(&item),
                "{kind} must remain actionable after read"
            );
        }
    }

    #[test]
    fn resolved_terminal_history_is_never_pending_work() {
        for kind in ["completed", "failed", "interrupted", "reply", "stalled"] {
            let item = InboxItem {
                id: format!("terminal:exit:{kind}"),
                session_id: "terminal".into(),
                kind: kind.into(),
                title: String::new(),
                created_at: String::new(),
                read: false,
            };
            assert!(
                !actionable(&item),
                "{kind} is history, not a pending decision"
            );
        }
    }
}

//! Settle stops a session and its delegates before moving them to the 已收尾 shelf.

use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::{Session, Snapshot};
use threadterm_client::protocol::group::Group;

use super::catalogue_rooms::{self, ArchivedRoom};
use crate::icon;
use super::{Palette, Shell};
use crate::store::{Store, operation_id};
use crate::tile;

/// `SETTLED_PAGE`.
const PAGE: usize = 10;
static TABULAR: std::sync::LazyLock<FontFeatures> =
    std::sync::LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
pub(crate) const AUTO_SETTLE_CHOICES: [i64; 5] = [3, 7, 14, 30, 0];
pub(crate) const AUTO_SETTLE_KEY: &str = "sessions.autoSettleDays";

pub(crate) fn auto_settle_days(value: Option<&Value>) -> i64 {
    value.and_then(Value::as_i64).filter(|days| AUTO_SETTLE_CHOICES.contains(days)).unwrap_or(7)
}

pub(crate) fn quiet_days_label(days: i64, zh: bool) -> String {
    match (days, zh) {
        (0, true) => "从不".into(),
        (0, false) => "Never".into(),
        (_, true) => format!("{days} 天没动静"),
        (_, false) => format!("After {days} quiet days"),
    }
}

pub(crate) fn auto_settle_patch(days: i64) -> Option<Value> {
    AUTO_SETTLE_CHOICES.contains(&days).then(|| json!({(AUTO_SETTLE_KEY): days}))
}

impl Store {
    // ux2-d: a completed inbox delivery and the ordinary archive command share
    // the same catalogue operation, including compatibility with a live process.
    pub(crate) async fn archive_catalogue_member(
        store: &Entity<Store>,
        id: &str,
        previously_archived: bool,
        rows: &[Value],
        keep_process: bool,
        cx: &mut AsyncApp,
    ) -> Result<bool, String> {
        let row = rows
            .iter()
            .find(|r| r["kind"] == "session" && r["id"] == id);
        if previously_archived
            || row.is_some_and(|r| matches!(r["visibility"].as_str(), Some("archived" | "removed")))
            || store.read_with(cx, |store, _| store.has_live_archive(id))
        {
            return Ok(false);
        }
        let request = store.read_with(cx, |store, _| {
            let revision = row
                .and_then(|row| row["revision"].as_i64())
                .or_else(|| store.session(id).map(|s| s.organization_revision))
                .unwrap_or_default();
            store.request(
                "catalog.visibility.update",
                json!({
                    "kind":"session","id":id,"visibility":"archived",
                    "expectedRevision":revision,"operationId":operation_id()
                }),
            )
        });
        match request.await {
            Ok(_) => Ok(true),
            Err(error)
                if keep_process
                    && error
                        .message
                        .contains("end_active_sessions_before_changing_catalog_visibility") =>
            {
                store
                    .update(cx, |store, cx| store.change_live_archive(id, true, cx))
                    .map(|()| true)
            }
            Err(error) => Err(error.message),
        }
    }
}

/// `sessionWorking`: a turn runs, or it waits for someone.
pub fn working(session: &Session) -> bool {
    if session.read_only {
        return false;
    }
    if session.status == "starting"
        || (session.mode == "chat" && matches!(session.status.as_str(), "running" | "waiting"))
    {
        return true;
    }
    let activity = session
        .activity
        .as_ref()
        .map(|a| a.state.as_str())
        .unwrap_or_default();
    if matches!(
        activity,
        "running" | "awaiting_approval" | "awaiting_input" | "awaiting_parent"
    ) {
        return true;
    }
    let delegation = session
        .delegation
        .as_ref()
        .map(|d| d.state.as_str())
        .unwrap_or_default();
    matches!(
        delegation,
        "starting"
            | "running"
            | "awaiting_parent"
            | "awaiting_user"
            | "cancelling"
            | "cancel_failed"
    )
}

/// `settleGroup`: the session and the delegates it started (and theirs).
pub fn group(id: &str, sessions: &[Session]) -> Vec<Session> {
    let Some(root) = sessions.iter().find(|s| s.id == id) else {
        return Vec::new();
    };
    let mut out = vec![root.clone()];
    let mut seen: HashSet<String> = HashSet::from([id.to_owned()]);
    let mut at = 0;
    while at < out.len() {
        let parent = out[at].id.clone();
        for child in sessions {
            if child
                .delegation
                .as_ref()
                .is_some_and(|d| d.parent_session_id == parent)
                && seen.insert(child.id.clone())
            {
                out.push(child.clone());
            }
        }
        at += 1;
    }
    out
}

/// The root a session archives and comes back with: it, or the session that delegated it (and so on up).
fn root_of(id: &str, sessions: &[Session]) -> String {
    let mut root = id.to_owned();
    let mut seen = HashSet::from([root.clone()]);
    while let Some(parent) = sessions
        .iter()
        .find(|s| s.id == root)
        .and_then(|s| s.delegation.as_ref())
        .map(|d| d.parent_session_id.clone())
        .filter(|parent| sessions.iter().any(|s| &s.id == parent) && seen.insert(parent.clone()))
    {
        root = parent;
    }
    root
}

/// Automatic archiving checks at most this often (the desktop app's sweep).
const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// Automatic archiving and the way back, ported from the desktop app's 收尾 sweep (`autoSettleCandidates`):
/// sessions quiet for `sessions.autoSettleDays` days (default 7, 0 = never) are archived with their delegates, at most
/// once an hour; an archived session that starts working again comes back to the list.
#[derive(Default)]
pub(super) struct Upkeep {
    last_sweep: Option<std::time::Instant>,
    /// Sessions working at the previous look; `None` until the first look, so a restart wakes nothing.
    working: Option<HashSet<String>>,
    /// When each session was last brought back from 已收尾 (saved in the catalogue preferences).
    restored_at: std::collections::HashMap<String, SystemTime>,
    settling: HashSet<String>,
}

impl Upkeep {
    pub(super) fn from_saved(restored_at: &std::collections::BTreeMap<String, u64>) -> Self {
        Self {
            restored_at: restored_at
                .iter()
                .map(|(id, at)| (id.clone(), std::time::UNIX_EPOCH + Duration::from_secs(*at)))
                .collect(),
            ..Self::default()
        }
    }
}

/// `autoSettleCandidates`: roots shown in the tree, not pinned or followed, not a delegate (it goes with its parent),
/// quiet for `days`, with no member working and no live member that cannot be resumed.
pub(super) fn auto_settle_roots(
    sessions: &[Session],
    shown: impl Fn(&Session) -> bool,
    restored: impl Fn(&str) -> Option<SystemTime>,
    can_release: impl Fn(&Session) -> bool,
    now: SystemTime,
    days: i64,
) -> Vec<String> {
    if days <= 0 {
        return Vec::new();
    }
    let Some(cutoff) = now.checked_sub(Duration::from_secs(days as u64 * 86_400)) else {
        return Vec::new();
    };
    sessions
        .iter()
        .filter(|s| {
            s.delegation.is_none()
                && !s.pinned
                && !s.followed
                && !s.archived
                && s.project_id.is_some()
                && shown(s)
                && crate::island::parse_utc(&s.updated_at)
                    .map(|active| restored(&s.id).map_or(active, |back| back.max(active)))
                    .is_some_and(|quiet_since| quiet_since <= cutoff)
                && group(&s.id, sessions)
                    .iter()
                    .all(|m| !working(m) && (!super::menus::live(m) || can_release(m)))
        })
        .map(|s| s.id.clone())
        .collect()
}

fn blocked_reason(members: &[Session], zh: bool) -> Option<String> {
    let working = members.iter().filter(|session| working(session)).collect::<Vec<_>>();
    if working.is_empty() {
        return None;
    }
    let names = working.iter().map(|session| session.title.as_str()).collect::<Vec<_>>()
        .join(if zh { "、" } else { ", " });
    Some(if zh {
        format!("{names} 正在工作或在等待处理，完成后再收尾。")
    } else {
        let verb = if working.len() == 1 { "is" } else { "are" };
        format!("{names} {verb} working or waiting for an answer. Settle once done.")
    })
}

fn stop_refusal(members: &[Session], refused: &[ReleaseRefusal], zh: bool) -> String {
    let names = refused.iter().map(|entry| {
        members.iter().find(|session| session.id == entry.session_id)
            .map_or(entry.session_id.as_str(), |session| session.title.as_str())
    }).collect::<Vec<_>>().join(if zh { "、" } else { ", " });
    if zh {
        format!("{names} 现在无法停止，稍后再收尾。")
    } else {
        format!("{names} cannot be stopped right now. Settle again later.")
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseRefusal {
    session_id: String,
    message: String,
}

#[derive(serde::Deserialize)]
struct BulkRelease {
    refused: Vec<ReleaseRefusal>,
}

async fn settle_group(
    store: &Entity<Store>,
    root: &str,
    automatic: bool,
    zh: bool,
    cx: &mut AsyncApp,
) -> Result<(Vec<String>, Option<String>), String> {
    let request = |method, params| store.read_with(cx, |store, _| store.request(method, params));
    let before: Snapshot = serde_json::from_value(request("runtime.snapshot", json!({})).await.map_err(|error| error.message)?)
        .map_err(|error| error.to_string())?;
    let members = group(root, &before.sessions);
    if let Some(reason) = blocked_reason(&members, zh) {
        return Err(reason);
    }
    let mut live = members.iter().filter(|session| super::menus::live(session)).map(|session| &session.id).collect::<Vec<_>>();
    if automatic && members.iter().any(|session| {
        super::menus::live(session) && super::menus::release_blocked(session, &before.providers, zh).is_some()
    }) {
        return Ok((Vec::new(), None));
    }
    for attempt in 0..2 {
        if live.is_empty() {
            break;
        }
        let result: BulkRelease = serde_json::from_value(request("session.releaseResources.bulk", json!({
            "sessionIds": live, "operationId": operation_id(),
        })).await.map_err(|error| error.message)?).map_err(|error| error.to_string())?;
        if result.refused.is_empty() {
            break;
        }
        if automatic || attempt > 0 || result.refused.iter().any(|entry| {
            let message = entry.message.to_ascii_lowercase();
            !message.contains("no native session id") && !message.contains("cannot resume a terminal")
        }) {
            return Err(stop_refusal(&members, &result.refused, zh));
        }
        for entry in &result.refused {
            request("session.stop", json!({
                "sessionId": entry.session_id, "force": true, "operationId": operation_id(),
            })).await.map_err(|_| stop_refusal(&members, std::slice::from_ref(entry), zh))?;
        }
        live.retain(|id| !result.refused.iter().any(|entry| &entry.session_id == *id));
    }
    let rows: Vec<Value> = serde_json::from_value(request("catalog.visibility.list", json!({})).await.map_err(|error| error.message)?)
        .map_err(|error| error.to_string())?;
    let after: Snapshot = serde_json::from_value(request("runtime.snapshot", json!({})).await.map_err(|error| error.message)?)
        .map_err(|error| error.to_string())?;
    let mut settled = Vec::new();
    for member in members {
        let Some(session) = after.sessions.iter().find(|session| session.id == member.id) else {
            continue;
        };
        let row = rows.iter().find(|row| row["kind"] == "session" && row["id"] == session.id);
        if row.is_some_and(|row| matches!(row["visibility"].as_str(), Some("archived" | "removed"))) {
            continue;
        }
        let revision = row.and_then(|row| row["revision"].as_i64()).unwrap_or(session.organization_revision);
        if let Err(error) = request("catalog.visibility.update", json!({
            "kind": "session", "id": session.id, "visibility": "archived",
            "expectedRevision": revision, "operationId": operation_id(),
        })).await {
            return Ok((settled, Some(error.message)));
        }
        settled.push(member.id);
    }
    Ok((settled, None))
}

fn settled_notice(title: &str, automatic: Option<(usize, i64)>, zh: bool) -> String {
    match (automatic, zh) {
        (Some((count, days)), true) => format!("已自动收尾 {count} 个 {days} 天没动静的会话"),
        (Some((count, days)), false) => format!("Settled {count} sessions quiet for {days} days"),
        (None, true) => format!("已收尾「{title}」"),
        (None, false) => format!("Settled “{title}”"),
    }
}

/// "刚刚", "5 分钟前", "3 小时前", "2 天前".
fn when(updated_at: &str, zh: bool) -> String {
    let Some(at) = crate::island::parse_utc(updated_at) else {
        return String::new();
    };
    let minutes = SystemTime::now()
        .duration_since(at)
        .unwrap_or_default()
        .as_secs()
        / 60;
    let (hours, days) = (minutes / 60, minutes / 60 / 24);
    match (minutes, zh) {
        (0, true) => "刚刚".into(),
        (0, false) => "Just now".into(),
        _ if days > 0 => {
            if zh {
                format!("{days} 天前")
            } else {
                format!("{days} d ago")
            }
        }
        _ if hours > 0 => {
            if zh {
                format!("{hours} 小时前")
            } else {
                format!("{hours} h ago")
            }
        }
        _ => {
            if zh {
                format!("{minutes} 分钟前")
            } else {
                format!("{minutes} min ago")
            }
        }
    }
}

#[derive(Clone)]
enum ShelfRow {
    Session(Session),
    Room(ArchivedRoom),
}

impl ShelfRow {
    fn key(&self) -> String {
        match self {
            Self::Session(session) => format!("session:{}", session.id),
            Self::Room(room) => format!("room:{}", room.id),
        }
    }

    fn updated_at(&self) -> &str {
        match self {
            Self::Session(session) => &session.updated_at,
            Self::Room(room) => &room.updated_at,
        }
    }
}

fn ordered_shelf_rows(sessions: Vec<Session>, rooms: Vec<ArchivedRoom>) -> Vec<ShelfRow> {
    let mut rows = sessions
        .into_iter()
        .map(ShelfRow::Session)
        .chain(rooms.into_iter().map(ShelfRow::Room))
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| {
        chrono::DateTime::parse_from_rfc3339(b.updated_at())
            .ok()
            .cmp(&chrono::DateTime::parse_from_rfc3339(a.updated_at()).ok())
            .then(a.key().cmp(&b.key()))
    });
    rows
}

impl Shell {
    fn render_shelf_row(
        &self,
        row: &ShelfRow,
        zh: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, title, updated_at, room, provider) = match row {
            ShelfRow::Session(session) => (
                session.id.clone(),
                session.title.clone(),
                session.updated_at.clone(),
                false,
                session.provider.clone(),
            ),
            ShelfRow::Room(room) => (
                room.id.clone(),
                room.title.clone(),
                room.updated_at.clone(),
                true,
                String::new(),
            ),
        };
        let target = if room {
            format!("group:{key}")
        } else {
            key.clone()
        };
        let restore = target.clone();
        let open_id = target.clone();
        let restore_id = restore.clone();
        let label = if room { if zh { "恢复群聊" } else { "Restore group" } }
            else if zh { "回到列表" } else { "Back to the list" };
        div()
            .id(SharedString::from(format!("settled-{target}")))
            .accessibility_id(format!("settled-{target}"))
            .role(Role::Button)
            .aria_label(title.clone())
            .group("settled-row")
            .relative()
            .flex_none()
            .h(px(28.))
            .ml(px(10.))
            .mr(px(22.))
            .pl(px(36.))
            .pr(px(10.))
            .rounded(px(threadterm_mac::radius::ROW))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .hover(move |s| s.bg(p.fill_hover))
            .focusable()
            .tab_stop(true)
            .focus_visible(move |s| threadterm_mac::focus_ring(s, p.into()))
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.open_session(target.clone(), window, cx)
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if activation_key(event) {
                    cx.stop_propagation();
                    this.open_session(open_id.clone(), window, cx);
                }
            }))
            .child(if room {
                icon("users", 16., p.muted).into_any_element()
            } else {
                tile(&provider, 16., &p).into_any_element()
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(p.muted)
                    .child(title.clone()),
            )
            .child(
                div()
                    .min_w(px(22.))
                    .group_hover("settled-row", |s| s.invisible())
                    .text_size(px(11.5))
                    .font_features(TABULAR.clone())
                    .text_color(p.faint)
                    .child(when(&updated_at, zh)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("restore-{restore}")))
                    .accessibility_id(format!("restore-{restore}"))
                    .role(Role::Button)
                    .aria_label(format!("{label} {title}"))
                    .tooltip(move |window, cx| crate::tooltip(label, window, cx))
                    .absolute()
                    .right(px(8.))
                    .size(px(22.))
                    .rounded(px(threadterm_mac::radius::ROW))
                    .flex()
                    .items_center()
                    .justify_center()
                    .invisible()
                    .group_hover("settled-row", |s| s.visible())
                    .focusable()
                    .tab_stop(true)
                    .focus_visible(move |s| threadterm_mac::focus_ring(s.visible(), p.into()).bg(p.raised))
                    .hover(move |s| s.bg(p.fill_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.restore_shelf_row(&restore, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if activation_key(event) {
                            cx.stop_propagation();
                            this.restore_shelf_row(&restore_id, cx);
                        }
                    }))
                    .child(icon("undo-2", 14., p.muted)),
            )
            .into_any_element()
    }

    fn archive_machine_id(&self) -> &str {
        self.machine
            .as_ref()
            .map_or("local", |machine| machine.id.as_str())
    }

    fn observe_room_archive(&mut self, group: &Group) -> bool {
        if !self.catalogue_state.rooms.observe(group) {
            return false;
        }
        if let Err(error) = catalogue_rooms::record(
            self.catalogue_preferences_root.as_deref(),
            self.archive_machine_id(),
            group,
        ) {
            eprintln!("catalogue room archive preference: {error:#}");
        }
        true
    }

    pub(crate) fn record_room_archive(&mut self, group: &Group, cx: &mut Context<Self>) {
        if !self.observe_room_archive(group) {
            return;
        }
        if group.archived {
            self.settle_notice = Some((
                vec![format!("group:{}", group.summary.id)],
                if self.zh {
                    format!("已归档群聊「{}」", group.summary.title)
                } else {
                    format!("Archived group “{}”", group.summary.title)
                },
            ));
            self.settle_notice_task = Some(cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(Duration::from_secs(6)).await;
                let _ = shell.update(cx, |shell, cx| {
                    shell.settle_notice = None;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn archived_rooms(&self) -> Vec<ArchivedRoom> {
        self.catalogue_state
            .rooms
            .entries
            .iter()
            .cloned()
            .into_iter()
            .filter(|room| {
                self.catalogue_state
                    .scope_project
                    .as_ref()
                    .is_none_or(|id| room.project_id.as_ref() == Some(id))
            })
            .collect()
    }

    /// Shared, scope-aware count for the archive shelf and session-mode empty state.
    pub(super) fn catalogue_archived_count(&self, cx: &App) -> usize {
        ordered_shelf_rows(self.settled(cx), self.archived_rooms()).len()
    }

    fn restore_room(&mut self, id: String, cx: &mut Context<Self>) {
        self.set_room_archive(id, false, cx);
    }

    /// Archive a room from any sidebar projection. The room operation retains
    /// all member transports, matching session archive semantics.
    pub(super) fn archive_room(&mut self, id: &str, cx: &mut Context<Self>) {
        self.set_room_archive(id.to_owned(), true, cx);
    }

    fn set_room_archive(&mut self, id: String, archived: bool, cx: &mut Context<Self>) {
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = async {
                let group: Group = client
                    .call("group.read", json!({"id": id, "limit": 1}))
                    .await?;
                client
                    .call::<Group>(
                        "group.archive",
                        json!({
                            "id": group.summary.id,
                            "archived": archived,
                            "expectedRevision": group.revision,
                            "operationId": operation_id(),
                        }),
                    )
                    .await
            }
            .await;
            let _ = this.update(cx, |shell, cx| match result {
                Ok(group) => {
                    shell.record_room_archive(&group, cx);
                    shell.store.update(cx, |store, cx| store.reload_soon(cx));
                    cx.notify();
                }
                Err(error) => shell.show_issue(format!("{id} · {error}"), cx),
            });
        })
        .detach();
    }

    /// Reconcile local room shelf receipts after a restart. `group.list` omits
    /// archived rooms, so member-session group IDs and prior receipts are read
    /// individually to retain their real archived state.
    pub(super) fn refresh_archived_rooms(&mut self, cx: &mut Context<Self>) {
        if self.catalogue_state.rooms.hydrated {
            return;
        }
        if self.store.read(cx).client().is_none() {
            return;
        }
        let root = self.catalogue_preferences_root.clone();
        let machine = self.archive_machine_id().to_owned();
        self.catalogue_state
            .rooms
            .hydrate(root.as_deref(), &machine);
        let cached: HashSet<_> = self
            .catalogue_state
            .rooms
            .entries
            .iter()
            .map(|r| r.id.clone())
            .collect();
        let active: HashSet<_> = self.groups.iter().map(|room| room.id.as_str()).collect();
        let mut unknown = cached;
        unknown.extend(
            self.sessions
                .iter()
                .filter_map(|s| s.group.as_ref())
                .filter(|g| !active.contains(g.id.as_str()))
                .map(|g| g.id.clone()),
        );
        self.check_room_archives(unknown.into_iter(), cx);
    }

    pub(super) fn check_room_archives(
        &mut self,
        ids: impl Iterator<Item = String>,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        for id in ids {
            let client = client.clone();
            cx.spawn(async move |shell, cx| {
                if let Ok(group) = client
                    .call::<Group>("group.read", json!({"id": id,"limit":1}))
                    .await
                {
                    let _ = shell.update(cx, |shell, cx| {
                        if shell.observe_room_archive(&group) {
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }
    /// Settled sessions whose project is shown, newest first; delegates stay with their parent.
    fn settled(&self, cx: &App) -> Vec<Session> {
        let store = self.store.read(cx);
        let settled: Vec<&Session> = self
            .sessions
            .iter()
            .filter(|s| {
                let own_archive = s.archived
                    || self
                        .visibility
                        .get(&("session".into(), s.id.clone()))
                        .is_some_and(|v| v == "archived");
                let active_project = s.project_id.as_ref().is_none_or(|id| {
                    !self
                        .visibility
                        .contains_key(&("project".into(), id.clone()))
                });
                let active_branch = s
                    .project_id
                    .as_ref()
                    .zip(s.worktree_path.as_ref())
                    .is_none_or(|(id, path)| {
                        !store
                            .worktree_visibility
                            .contains_key(&(id.clone(), crate::sidebar::canonical(path)))
                    });
                own_archive
                    && active_project
                    && active_branch
                    && store.page_visibility(s) == "archived"
                    && self
                        .catalogue_state
                        .scope_project
                        .as_ref()
                        .is_none_or(|id| s.project_id.as_ref() == Some(id))
            })
            .collect();
        settled_roots(settled.into_iter())
    }

    pub(crate) fn settle(&mut self, id: &str, cx: &mut Context<Self>) {
        let members = group(id, &self.sessions);
        if let Some(reason) = blocked_reason(&members, self.zh) {
            self.show_issue(reason, cx);
        } else {
            self.start_settle(vec![id.to_owned()], None, cx);
        }
    }

    /// Brings back sessions that start working and settles quiet sessions.
    pub(super) fn settle_upkeep(&mut self, cx: &mut Context<Self>) {
        if self.fixture || self.options.detached {
            return;
        }
        let store = self.store.read(cx);
        if !store.loaded || store.is_peer() {
            return;
        }
        let now_working: HashSet<String> =
            self.sessions.iter().filter(|s| working(s)).map(|s| s.id.clone()).collect();
        let own_archive = |s: &Session| {
            s.archived
                || store.has_live_archive(&s.id)
                || self
                    .visibility
                    .get(&("session".into(), s.id.clone()))
                    .is_some_and(|v| v == "archived")
        };
        let mut woke: Vec<String> = Vec::new();
        if let Some(before) = &self.upkeep.working {
            for s in self.sessions.iter().filter(|s| now_working.contains(&s.id) && !before.contains(&s.id)) {
                let root = root_of(&s.id, &self.sessions);
                if self.sessions.iter().find(|r| r.id == root).is_some_and(|r| own_archive(r))
                    && !woke.contains(&root)
                {
                    woke.push(root);
                }
            }
        }
        self.upkeep.working = Some(now_working);
        let days = auto_settle_days(store.settings.extra.get(AUTO_SETTLE_KEY));
        let due = self.upkeep.last_sweep.is_none_or(|at| at.elapsed() >= SWEEP_EVERY);
        let roots = if due {
            self.upkeep.last_sweep = Some(std::time::Instant::now());
            let restored_at = &self.upkeep.restored_at;
            auto_settle_roots(
                &self.sessions,
                |s| store.page_visibility(s) == "active",
                |id| restored_at.get(id).copied(),
                |s| super::menus::release_blocked(s, &store.providers, self.zh).is_none(),
                SystemTime::now(),
                days,
            )
        } else {
            Vec::new()
        };
        for root in woke {
            self.unsettle(&root, cx);
        }
        self.start_settle(roots, Some(days), cx);
    }

    fn start_settle(&mut self, roots: Vec<String>, auto_days: Option<i64>, cx: &mut Context<Self>) {
        let roots = roots.into_iter().filter(|root| {
            self.upkeep.settling.insert(root_of(root, &self.sessions))
        }).collect::<Vec<_>>();
        let Some(first) = roots.first() else { return };
        let title = self.sessions.iter().find(|session| &session.id == first)
            .map(|session| session.title.clone()).unwrap_or_default();
        let locks = roots.iter().map(|root| root_of(root, &self.sessions)).collect::<Vec<_>>();
        let store = self.store.clone();
        let zh = self.zh;
        cx.spawn(async move |shell, cx| {
            let mut changed = Vec::new();
            let mut count = 0;
            let mut issue = None;
            for root in roots {
                match settle_group(&store, &root, auto_days.is_some(), zh, cx).await {
                    Ok((ids, failure)) => {
                        if !ids.is_empty() {
                            count += 1;
                            changed.extend(ids);
                        }
                        if let Some(failure) = failure {
                            issue = Some(failure);
                        }
                    }
                    Err(reason) if auto_days.is_none() => issue = Some(reason),
                    Err(_) => {}
                }
            }
            store.update(cx, |store, cx| store.reload_soon(cx));
            let _ = shell.update(cx, |shell, cx| {
                for root in locks {
                    shell.upkeep.settling.remove(&root);
                }
                if !changed.is_empty() {
                    let text = settled_notice(&title, auto_days.map(|days| (count, days)), zh);
                    shell.settle_notice = Some((changed, text));
                    shell.settle_notice_task = Some(cx.spawn(async move |shell, cx| {
                        cx.background_executor().timer(Duration::from_secs(6)).await;
                        let _ = shell.update(cx, |shell, cx| {
                            shell.settle_notice = None;
                            cx.notify();
                        });
                    }));
                }
                if let Some(issue) = issue {
                    shell.show_issue(issue, cx);
                }
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn unsettle(&mut self, id: &str, cx: &mut Context<Self>) {
        let ids = group(id, &self.sessions).into_iter().map(|session| session.id).collect();
        self.unsettle_members(ids, cx);
    }

    fn undo_settle(&mut self, cx: &mut Context<Self>) {
        if let Some((ids, _)) = self.settle_notice.take() {
            if let [id] = ids.as_slice() && let Some(room) = id.strip_prefix("group:") {
                self.restore_room(room.to_owned(), cx);
            } else {
                self.unsettle_members(ids, cx);
            }
        }
    }

    fn restore_shelf_row(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(room) = id.strip_prefix("group:") {
            self.restore_room(room.to_owned(), cx);
        } else {
            self.unsettle(id, cx);
        }
    }

    fn unsettle_members(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let now = SystemTime::now();
        let unix = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs());
        for id in &ids {
            self.upkeep.restored_at.insert(id.clone(), now);
        }
        self.persist_restored(&ids, unix);
        let mut canonical = Vec::new();
        for id in ids {
            if self.store.read(cx).has_live_archive(&id) {
                if let Err(reason) = self
                    .store
                    .update(cx, |store, cx| store.change_live_archive(&id, false, cx))
                {
                    self.show_issue(reason, cx);
                    continue;
                }
                if !self.store.read(cx).session(&id).is_some_and(|s| s.archived) {
                    continue;
                }
            }
            canonical.push(id);
        }
        if !canonical.is_empty() {
            self.set_visibility("session", canonical, "active", cx);
        }
        cx.notify();
    }


    fn toggle_settled(&mut self, cx: &mut Context<Self>) {
        self.settled_open = !self.settled_open;
        self.settled_shown = PAGE;
        self.persist_settled_shelf();
        cx.notify();
    }

    pub(super) fn render_settled(&self, sidebar_height: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let rows = ordered_shelf_rows(self.settled(cx), Vec::new());
        let rooms = ordered_shelf_rows(Vec::new(), self.archived_rooms());
        let total = rows.len();
        let more = total.saturating_sub(self.settled_shown);
        let open = self.settled_open;
        let shown = self.settled_shown;
        let max_height = (sidebar_height * 0.5).min(px(420.));
        let days = auto_settle_days(self.store.read(cx).settings.extra.get(AUTO_SETTLE_KEY));
        let tip = match (days, zh) {
            (0, true) => "自动收尾已关闭（在 ⋯ 菜单里修改）".into(),
            (0, false) => "Automatic settling is off (change it in the ⋯ menu)".into(),
            (_, true) => format!("{days} 天没动静的会话会自动收尾（在 ⋯ 菜单里修改）"),
            (_, false) => format!("Sessions quiet for {days} days settle automatically (change it in the ⋯ menu)"),
        };
        div()
            .mt_auto()
            .flex_none()
            .flex()
            .flex_col()
            .when(!rooms.is_empty(), |this| {
                this.child(threadterm_mac::separator(p.into()).mx(px(10.)).my(px(6.)))
                    .child(div().px(px(18.)).py(px(4.)).text_size(px(12.)).text_color(p.muted)
                        .child(if zh { "已归档群聊" } else { "Archived group chats" }))
                    .child(div().id("archived-rooms-list").max_h(max_height.min(px(96.))).overflow_y_scroll()
                        .children(rooms.iter().map(|row| self.render_shelf_row(row, zh, p, cx))))
            })
            .when(total > 0, |this| {
                this.child(threadterm_mac::separator(p.into()).mx(px(10.)).my(px(6.)))
                    .child(
                    div()
                        .id("settled-head")
                        .accessibility_id("settled-head")
                        .role(Role::Button)
                        .aria_label(if zh {
                            "已收尾"
                        } else {
                            "Settled"
                        })
                        .aria_expanded(open)
                        .tooltip(move |window, cx| crate::tooltip(tip.clone(), window, cx))
                        .h(px(28.))
                        .ml(px(10.))
                        .mr(px(22.))
                        .px(px(8.))
                        .rounded(px(threadterm_mac::radius::ROW))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.fill_hover))
                        .active(move |s| s.bg(p.fill_selected))
                        .focusable()
                        .tab_stop(true)
                        .focus_visible(move |s| threadterm_mac::focus_ring(s, p.into()))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_settled(cx)))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if activation_key(event) {
                                cx.stop_propagation();
                                this.toggle_settled(cx);
                            }
                        }))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(match (open, zh) {
                            (true, true) => "收起已收尾",
                            (true, false) => "Hide settled",
                            (false, true) => "已收尾",
                            (false, false) => "Settled",
                        }))
                        .child(
                            div()
                                .font_features(TABULAR.clone())
                                .text_color(p.faint)
                                .child(SharedString::from(total.to_string())),
                        ),
                )
                .when(open, |this| {
                    this.child(
                        div()
                            .id("settled-list")
                            .accessibility_id("settled-list")
                            .max_h(max_height)
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(
                                rows.iter()
                                    .take(shown)
                                    .map(|row| self.render_shelf_row(row, zh, p, cx)),
                            )
                            .when(more > 0, |this| {
                                let next = more.min(PAGE);
                                this.child(
                                    div()
                                        .id("settled-more")
                                        .accessibility_id("settled-more")
                                        .role(Role::Button)
                                        .aria_label(if zh {
                                            format!("再显示 {next} 个")
                                        } else {
                                            format!("Show {next} more")
                                        })
                                        .h(px(28.))
                                        .ml(px(10.))
                                        .mr(px(22.))
                                        .pl(px(36.))
                                        .rounded(px(threadterm_mac::radius::ROW))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(12.))
                                        .text_color(p.muted)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(p.fill_hover))
                                        .active(move |s| s.bg(p.fill_selected))
                                        .focusable()
                                        .tab_stop(true)
                                        .focus_visible(move |s| {
                                            s.border_2().border_color(p.primary)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.settled_shown += PAGE;
                                            cx.notify();
                                        }))
                                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                            if activation_key(event) {
                                                cx.stop_propagation();
                                                this.settled_shown += PAGE;
                                                cx.notify();
                                            }
                                        }))
                                        .child(SharedString::from(if zh {
                                            format!("再显示 {next} 个")
                                        } else {
                                            format!("Show {next} more")
                                        })),
                                )
                            }),
                    )
                })
            })
            .into_any_element()
    }

    pub(super) fn render_settle_notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (ids, text) = self.settle_notice.as_ref()?;
        let room_archive = ids.first().is_some_and(|id| id.starts_with("group:"));
        let p = self.p;
        let sidebar_width = self.catalog_sidebar_width();
        let in_sidebar = settle_notice_in_sidebar(sidebar_width, self.sidebar_is_rail());
        let notice = super::corner_notice(p)
                .id(if room_archive { "archive-notice" } else { "settle-notice" })
                .accessibility_id(if room_archive { "archive-notice" } else { "settle-notice" })
                .role(Role::Status)
                .when(in_sidebar, |notice| {
                    notice
                        .absolute()
                        .left(px(10.))
                        .bottom(px(86.))
                        .max_w(px(sidebar_width - 20.))
                })
                .when(!in_sidebar, |notice| notice.max_w(px(320.)))
                .px(px(12.))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(9.))
                .text_size(px(12.5))
                .text_color(p.text)
                .child(div().min_w_0().truncate().child(text.clone()))
                .child(div().text_color(p.muted).child("·"))
                .child(
                    threadterm_mac::button("settle-undo", if self.zh { "撤销" } else { "Undo" },
                        p.into(), threadterm_mac::ButtonKind::Ghost).accessibility_id("settle-undo")
                        .on_click(cx.listener(|shell, _, _, cx| shell.undo_settle(cx))),
                );
        if in_sidebar {
            Some(notice.into_any_element())
        } else {
            Some(
                div()
                    .absolute()
                    .left(px(sidebar_width))
                    .right_0()
                    .top(px(super::SESSION_HEADER_HEIGHT + super::SESSION_TAB_BAR_HEIGHT + 12.))
                    .flex()
                    .justify_center()
                    .child(notice)
                    .into_any_element(),
            )
        }
    }
}

fn settle_notice_in_sidebar(sidebar_width: f32, sidebar_is_rail: bool) -> bool {
    sidebar_width >= 175. && !sidebar_is_rail
}

fn activation_key(event: &KeyDownEvent) -> bool {
    matches!(event.keystroke.key.as_str(), "enter" | "space")
}

fn settled_roots<'a>(sessions: impl Iterator<Item = &'a Session>) -> Vec<Session> {
    let sessions = sessions.collect::<Vec<_>>();
    let ids = sessions.iter().map(|session| session.id.as_str()).collect::<HashSet<_>>();
    let mut roots = sessions.iter().copied().filter(|session| session.delegation.as_ref()
        .is_none_or(|child| !ids.contains(child.parent_session_id.as_str())))
        .cloned().collect::<Vec<_>>();
    roots.sort_by(|left, right| crate::island::parse_utc(&right.updated_at)
        .cmp(&crate::island::parse_utc(&left.updated_at)).then(left.id.cmp(&right.id)));
    roots
}

#[cfg(test)]
mod tests {
    use super::{ArchivedRoom, ShelfRow, auto_settle_roots, auto_settle_days, auto_settle_patch, blocked_reason,
        group, ordered_shelf_rows, root_of, settle_notice_in_sidebar, settled_roots, settled_notice, working};
    use threadterm_client::protocol::Session;

    fn session(id: &str, extra: serde_json::Value) -> Session {
        let mut base = serde_json::json!({"id": id, "title": id, "provider": "codex", "mode": "chat", "status": "idle"});
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    /// A project session last active on `updated` (UTC, 2026-12-20 is "now" below).
    fn quiet(id: &str, updated: &str, extra: serde_json::Value) -> Session {
        let mut fields = serde_json::json!({"projectId": "p", "updatedAt": updated});
        fields.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        session(id, fields)
    }

    #[test]
    fn automatic_settle_takes_quiet_roots_only() {
        let now = crate::island::parse_utc("2026-12-20T12:00:00.000Z").unwrap();
        let old = "2026-12-01T00:00:00.000Z";
        let sessions = vec![
            quiet("quiet", old, serde_json::json!({"nativeId": "quiet-live"})),
            quiet("recent", "2026-12-18T00:00:00.000Z", serde_json::json!({})),
            quiet("pinned", old, serde_json::json!({"pinned": true})),
            quiet("followed", old, serde_json::json!({"followed": true})),
            quiet("archived", old, serde_json::json!({"archived": true})),
            quiet("running", old, serde_json::json!({"status": "running"})),
            quiet("asks", old, serde_json::json!({"activity": {"state": "awaiting_input"}})),
            quiet("shell", old, serde_json::json!({"mode": "terminal", "status": "running"})),
            quiet("unresumable-chat", old, serde_json::json!({})),
            quiet("ended-shell", old, serde_json::json!({"mode": "terminal", "status": "exited"})),
            session("no-project", serde_json::json!({"updatedAt": old})),
            quiet("hidden", old, serde_json::json!({})),
            quiet("parent", old, serde_json::json!({})),
            quiet("busy-child", old, serde_json::json!({
                "delegation": {"id": "d", "parentSessionId": "parent", "state": "running"}})),
            quiet("calm-parent", old, serde_json::json!({"nativeId": "calm-live"})),
            quiet("calm-child", old, serde_json::json!({
                "status": "exited",
                "delegation": {"id": "e", "parentSessionId": "calm-parent", "state": "completed"}})),
            quiet("parent-of-shell", old, serde_json::json!({"status": "exited"})),
            quiet("child-shell", old, serde_json::json!({"mode": "terminal", "status": "running",
                "delegation": {"id": "f", "parentSessionId": "parent-of-shell", "state": "completed"}})),
        ];
        let shown = |s: &Session| s.id != "hidden";
        let can_release = |s: &Session| super::super::menus::release_blocked(s, &[], false).is_none();
        let never = |_: &str| None;
        let roots = auto_settle_roots(&sessions, shown, never, can_release, now, 7);
        assert_eq!(roots, ["quiet", "ended-shell", "calm-parent"]);
        // 14 days: the session quiet for 19 days still goes, 0 turns it off.
        assert_eq!(auto_settle_roots(&sessions, shown, never, can_release, now, 14), ["quiet", "ended-shell", "calm-parent"]);
        assert_eq!(auto_settle_roots(&sessions, shown, never, can_release, now, 30), Vec::<String>::new());
        assert!(auto_settle_roots(&sessions, shown, never, can_release, now, 0).is_empty());
        // Brought back from 已归档 two days ago: quiet only since then, so it stays; a restore before the activity
        // changes nothing.
        let two_days_ago = crate::island::parse_utc("2026-12-18T12:00:00.000Z");
        let long_ago = crate::island::parse_utc("2026-10-01T00:00:00.000Z");
        let restored = |id: &str| match id {
            "quiet" => two_days_ago,
            "ended-shell" => long_ago,
            _ => None,
        };
        assert_eq!(auto_settle_roots(&sessions, shown, restored, can_release, now, 7), ["ended-shell", "calm-parent"]);
        // A delegate archives and comes back with its root.
        assert_eq!(root_of("calm-child", &sessions), "calm-parent");
        assert_eq!(root_of("quiet", &sessions), "quiet");
    }

    #[test]
    fn archive_groups_include_running_descendants_and_track_their_activity() {
        let sessions = vec![
            session("root", serde_json::json!({})),
            session(
                "child",
                serde_json::json!({"delegation": {"id": "d1", "parentSessionId": "root", "state": "completed"}}),
            ),
            session(
                "grandchild",
                serde_json::json!({"delegation": {"id": "d2", "parentSessionId": "child", "state": "running"}}),
            ),
            session("other", serde_json::json!({})),
        ];
        let ids: Vec<String> = group("root", &sessions).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["root", "child", "grandchild"]);
        assert!(!working(&sessions[0]));
        assert!(working(&sessions[2]));
        assert!(working(&session(
            "x",
            serde_json::json!({"status": "running"})
        )));
        assert!(!working(&session(
            "x",
            serde_json::json!({"mode": "terminal", "status": "running"})
        )));
    }

    #[test]
    fn a_session_settles_with_its_delegates_and_never_while_working() {
        let sessions = vec![
            session("root", serde_json::json!({})),
            session(
                "child",
                serde_json::json!({"delegation": {"id": "d1", "parentSessionId": "root", "state": "completed"}}),
            ),
            session(
                "grandchild",
                serde_json::json!({"delegation": {"id": "d2", "parentSessionId": "child", "state": "running"}}),
            ),
            session("other", serde_json::json!({})),
        ];
        let ids: Vec<String> = group("root", &sessions).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["root", "child", "grandchild"]);
        assert!(!working(&sessions[0]));
        assert!(working(&sessions[2]));
        assert!(working(&session(
            "x",
            serde_json::json!({"status": "running"})
        )));
        assert!(!working(&session(
            "x",
            serde_json::json!({"mode": "terminal", "status": "running"})
        )));
    }

    #[test]
    fn archive_shelf_mixes_rooms_and_session_roots_by_newest_activity_before_paging() {
        let sessions = vec![
            session(
                "older-session",
                serde_json::json!({"updatedAt":"2026-11-28T10:00:00Z"}),
            ),
            session(
                "newer-session",
                serde_json::json!({"updatedAt":"2026-11-28T12:00:00Z"}),
            ),
        ];
        let rooms = vec![ArchivedRoom {
            id: "room".into(),
            title: "Release room".into(),
            project_id: None,
            worktree_path: None,
            updated_at: "2026-11-28T11:00:00Z".into(),
        }];
        let ordered = ordered_shelf_rows(sessions, rooms);
        assert_eq!(
            ordered.iter().map(ShelfRow::key).collect::<Vec<_>>(),
            vec![
                "session:newer-session",
                "room:room",
                "session:older-session"
            ]
        );
        assert_eq!(ordered.into_iter().take(2).count(), 2);
    }

    #[test]
    fn blocked_reason_names_working_members_and_ignores_read_only_history() {
        let sessions = [session("ready", serde_json::json!({})),
            session("waiting", serde_json::json!({"status": "waiting"})),
            session("history", serde_json::json!({"status": "running", "readOnly": true}))];
        assert_eq!(blocked_reason(&sessions, true).as_deref(), Some("waiting 正在工作或在等待处理，完成后再收尾。"));
        assert_eq!(blocked_reason(&sessions, false).as_deref(), Some("waiting is working or waiting for an answer. Settle once done."));
        assert!(blocked_reason(&sessions[..1], false).is_none());
    }

    #[test]
    fn shelf_roots_are_recent_first_and_only_hide_children_of_visible_parents() {
        let parent = session("parent", serde_json::json!({"updatedAt":"2026-12-01T12:00:00Z"}));
        let child = session("child", serde_json::json!({"updatedAt":"2026-12-01T14:00:00Z",
            "delegation": {"id": "d", "parentSessionId": "parent", "state": "completed"}}));
        let newest = session("newest", serde_json::json!({"updatedAt":"2026-12-01T13:00:00Z"}));
        assert_eq!(settled_roots([&parent, &child, &newest].into_iter()).into_iter()
            .map(|session| session.id).collect::<Vec<_>>(), ["newest", "parent"]);
        assert_eq!(settled_roots([&child, &newest].into_iter()).into_iter()
            .map(|session| session.id).collect::<Vec<_>>(), ["child", "newest"]);
    }

    #[test]
    fn settle_choice_patch_uses_the_same_values_as_the_reader() {
        use super::{AUTO_SETTLE_CHOICES, AUTO_SETTLE_KEY};
        for days in AUTO_SETTLE_CHOICES {
            let patch = auto_settle_patch(days).unwrap();
            assert_eq!(patch, serde_json::json!({"sessions.autoSettleDays": days}));
            assert_eq!(auto_settle_days(patch.get(AUTO_SETTLE_KEY)), days);
        }
        assert!(auto_settle_patch(4).is_none());
        assert_eq!(auto_settle_days(None), 7);
    }

    #[test]
    fn notices_explain_manual_and_automatic_settling() {
        assert_eq!(settled_notice("计划", None, true), "已收尾「计划」");
        assert_eq!(settled_notice("", Some((12, 3)), true), "已自动收尾 12 个 3 天没动静的会话");
        assert_eq!(settled_notice("Plan", None, false), "Settled “Plan”");
    }

    #[test]
    fn settle_notice_moves_out_of_the_sidebar_when_it_is_a_rail() {
        assert!(settle_notice_in_sidebar(244., false));
        assert!(!settle_notice_in_sidebar(52., true));
        assert!(!settle_notice_in_sidebar(244., true));
    }
}

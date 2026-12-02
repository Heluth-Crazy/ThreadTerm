//! Archiving moves a session and its delegates from the project tree to the 已归档 shelf.
//! It never stops a process. The shelf lists archived sessions ten at a time, newest first,
//! each with 回到列表. Archiving shows a 撤销 notice for 6 s.

use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::Session;
use threadterm_client::protocol::group::Group;

use super::catalogue_rooms::{self, ArchivedRoom};
use crate::icon;
use super::{Palette, Shell};
use crate::store::{Store, operation_id};
use crate::tile;

/// `SETTLED_PAGE`.
const PAGE: usize = 10;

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
    /// When each session was last brought back from 已归档 (saved in the catalogue preferences).
    restored_at: std::collections::HashMap<String, SystemTime>,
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
/// quiet for `days` (since its last activity, or since it was brought back from 已归档 if that is later), with no
/// member working and no terminal whose shell still runs (archiving keeps processes, and a hidden shell would be easy
/// to forget). A chat with an idle process is archived like the hover action does.
pub(super) fn auto_archive_roots(
    sessions: &[Session],
    shown: impl Fn(&Session) -> bool,
    restored: impl Fn(&str) -> Option<SystemTime>,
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
                    .all(|m| !working(m) && !(m.mode != "chat" && super::menus::live(m)))
        })
        .map(|s| s.id.clone())
        .collect()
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
        div()
            .id(SharedString::from(format!("settled-{target}")))
            .accessibility_id(format!("settled-{target}"))
            .role(Role::Button)
            .aria_label(title.clone())
            .flex_none()
            .h(px(28.))
            .ml(px(10.))
            .mr(px(22.))
            .pl(px(36.))
            .pr(px(10.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .hover(move |s| s.bg(p.fill_hover))
            .focusable()
            .tab_stop(true)
            .focus_visible(move |s| s.border_2().border_color(p.primary))
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.open_session(target.clone(), window, cx)
                }),
            )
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
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.faint)
                    .child(when(&updated_at, zh)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("restore-{restore}")))
                    .accessibility_id(format!("restore-{restore}"))
                    .role(Role::Button)
                    .aria_label(if room {
                        if zh { "恢复群聊" } else { "Restore group" }
                    } else if zh {
                        "回到列表"
                    } else {
                        "Back to the list"
                    })
                    .size(px(22.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(p.fill_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.unsettle(&restore, cx);
                    }))
                    .child(icon("undo-2", 12., p.muted)),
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
        let ids: HashSet<&str> = settled.iter().map(|s| s.id.as_str()).collect();
        let mut out: Vec<Session> = settled
            .into_iter()
            .filter(|s| {
                s.delegation
                    .as_ref()
                    .is_none_or(|d| !ids.contains(d.parent_session_id.as_str()))
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.id.cmp(&b.id)));
        out
    }

    /// Archive the session and its delegated group without touching their processes.
    /// A running process stays available after its catalogue row moves to 已归档.
    pub(crate) fn settle(&mut self, id: &str, cx: &mut Context<Self>) {
        // ux2-d
        self.archive(group(id, &self.sessions), None, None, cx);
    }

    /// Runs after each store sync of the main window: brings back archived sessions that started working again, and
    /// archives sessions quiet for the configured days (see [`Upkeep`]).
    pub(super) fn archive_upkeep(&mut self, cx: &mut Context<Self>) {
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
        let days = store
            .settings
            .extra
            .get("sessions.autoSettleDays")
            .and_then(Value::as_i64)
            .filter(|days| [0, 3, 7, 14, 30].contains(days))
            .unwrap_or(7);
        let due = self.upkeep.last_sweep.is_none_or(|at| at.elapsed() >= SWEEP_EVERY);
        let roots = if due {
            self.upkeep.last_sweep = Some(std::time::Instant::now());
            let restored_at = &self.upkeep.restored_at;
            auto_archive_roots(
                &self.sessions,
                |s| store.page_visibility(s) == "active",
                |id| restored_at.get(id).copied(),
                SystemTime::now(),
                days,
            )
        } else {
            Vec::new()
        };
        for root in woke {
            self.unsettle(&root, cx);
        }
        if !roots.is_empty() {
            let mut seen = HashSet::new();
            let members: Vec<Session> = roots
                .iter()
                .flat_map(|root| group(root, &self.sessions))
                .filter(|s| seen.insert(s.id.clone()))
                .collect();
            self.archive(members, None, Some((roots.len(), days)), cx);
        }
    }

    pub(super) fn archive_after_stopping(
        &mut self,
        root: &str,
        confirmed: &[String],
        stopped_any: bool,
        cx: &mut Context<Self>,
    ) {
        let members = confirmed
            .iter()
            .filter_map(|id| self.sessions.iter().find(|s| &s.id == id).cloned())
            .collect::<Vec<_>>();
        if members.first().is_some_and(|s| s.id == root) {
            self.archive(members, Some(stopped_any), None, cx);
        }
    }

    /// `automatic`: the number of roots and the quiet days, when the sweep archives them (one notice for all).
    fn archive(
        &mut self,
        members: Vec<Session>,
        stop_confirmation: Option<bool>,
        automatic: Option<(usize, i64)>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = members.first().cloned() else {
            return;
        };
        let has_live_process = members.iter().any(super::menus::live);
        let members: Vec<(String, bool)> = members
            .iter()
            .map(|session| (session.id.clone(), session.archived))
            .collect();
        let store = self.store.clone();
        let zh = self.zh;
        let list = store.read(cx).request("catalog.visibility.list", json!({}));
        cx.spawn(async move |this, cx| {
            let rows = match list.await {
                Ok(value) if value.is_array() => value.as_array().unwrap().clone(),
                result => {
                    let message = result
                        .err()
                        .map(|e| e.message)
                        .unwrap_or_else(|| "Invalid catalogue response".into());
                    let _ = this.update(cx, |shell, cx| shell.show_issue(message, cx));
                    return;
                }
            };
            let mut archived = Vec::new();
            let mut failures = Vec::new();
            for (id, legacy_archived) in members {
                match Store::archive_catalogue_member(
                    &store,
                    &id,
                    legacy_archived,
                    &rows,
                    stop_confirmation.is_none(),
                    cx,
                )
                .await
                {
                    Ok(true) => archived.push(id),
                    Ok(false) => {}
                    Err(reason) => failures.push(reason),
                }
            }
            store.update(cx, |store, cx| store.reload_soon(cx));
            let _ = this.update(cx, |this, cx| {
                if !archived.is_empty() {
                    let text = if let Some((roots, days)) = automatic {
                        if zh {
                            format!("已自动归档 {roots} 个 {days} 天没动静的会话")
                        } else {
                            format!("Archived {roots} sessions quiet for {days} days")
                        }
                    } else if zh {
                        if stop_confirmation == Some(true) {
                            format!("已停止进程并归档「{}」", root.title)
                        } else if has_live_process && stop_confirmation.is_none() {
                            format!("已归档「{}」· 进程仍在运行", root.title)
                        } else {
                            format!("已归档「{}」", root.title)
                        }
                    } else if stop_confirmation == Some(true) {
                        format!("Stopped processes and archived “{}”", root.title)
                    } else if has_live_process && stop_confirmation.is_none() {
                        format!("Archived “{}” · process is still running", root.title)
                    } else {
                        format!("Archived “{}”", root.title)
                    };
                    this.settle_notice = Some((archived, text));
                    this.settle_notice_task = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(6)).await;
                        let _ = this.update(cx, |this, cx| {
                            this.settle_notice = None;
                            cx.notify();
                        });
                    }));
                }
                if !failures.is_empty() {
                    let message = if zh {
                        "部分会话未能归档，未归档的会话仍保留在列表中。"
                    } else {
                        "Some sessions could not be archived and remain in the list."
                    };
                    this.show_issue(message.to_owned(), cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Restore an archived group to the tree without changing its processes.
    pub(crate) fn unsettle(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(room_id) = id.strip_prefix("group:") {
            self.settle_notice = None;
            self.restore_room(room_id.to_owned(), cx);
            return;
        }
        let ids = self
            .settle_notice
            .as_ref()
            .filter(|(ids, _)| ids.iter().any(|saved| saved == id))
            .map(|(ids, _)| ids.clone())
            .unwrap_or_else(|| {
                group(id, &self.sessions)
                    .into_iter()
                    .map(|session| session.id)
                    .collect()
            });
        self.settle_notice = None;
        // Automatic archiving counts these as quiet from now at the earliest.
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

    pub(crate) fn open_archive_from_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_settings(window, cx);
        self.show_sidebar_by_user();
        self.settled_open = true;
        self.settled_shown = PAGE;
        self.persist_settled_shelf();
        self.catalogue_state.tree_scroll.scroll_to_bottom();
        self.catalogue_state.tree_focus.focus(window, cx);
        cx.notify();
    }

    /// The 已归档 shelf at the bottom of the sidebar, and the 撤销 notice after archiving.
    pub(super) fn render_settled(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let rows = ordered_shelf_rows(self.settled(cx), self.archived_rooms());
        let total = rows.len();
        let more = total.saturating_sub(self.settled_shown);
        let open = self.settled_open;
        let shown = self.settled_shown;
        div()
            .flex_none()
            .flex()
            .flex_col()
            .when(total > 0 || open, |this| {
                this.child(
                    div()
                        .id("settled-head")
                        .accessibility_id("settled-head")
                        .role(Role::Button)
                        .aria_label(if zh {
                            "已归档的会话"
                        } else {
                            "Archived sessions"
                        })
                        .aria_expanded(open)
                        .h(px(28.))
                        .ml(px(10.))
                        .mr(px(22.))
                        .px(px(8.))
                        .rounded(px(6.))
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
                        .focus_visible(move |s| s.border_2().border_color(p.primary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settled_open = !this.settled_open;
                            this.settled_shown = PAGE;
                            if this.settled_open {
                                this.catalogue_state.tree_scroll.scroll_to_bottom();
                            }
                            this.persist_settled_shelf();
                            cx.notify();
                        }))
                        .child(icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            12.,
                            p.faint,
                        ))
                        .child(if zh { "已归档" } else { "Archived" })
                        .child(
                            div()
                                .text_color(p.faint)
                                .child(SharedString::from(total.to_string())),
                        ),
                )
                .when(open, |this| {
                    this.child(
                        div()
                            .id("settled-list")
                            .max_h(px(308.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .when(total == 0, |list| {
                                list.child(div().ml(px(22.)).text_color(p.muted).child(
                                    if zh { "没有已归档的会话" } else { "No archived sessions" },
                                ))
                            })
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
                                        .rounded(px(6.))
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
                                        .child(icon("chevron-down", 12., p.faint))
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

    pub(super) fn archive_notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (ids, text) = self.settle_notice.as_ref()?;
        let first = ids.first()?.clone();
        let p = self.p;
        Some(
            super::corner_notice(p)
                .id("archive-notice")
                .accessibility_id("archive-notice")
                .role(Role::Status)
                .absolute()
                .left(px(18.))
                .bottom(px(50.))
                .max_w(px(540.))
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
                        .on_click(cx.listener(move |shell, _, _, cx| shell.unsettle(&first, cx))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{ArchivedRoom, ShelfRow, auto_archive_roots, group, ordered_shelf_rows, root_of, working};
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
    fn automatic_archiving_takes_quiet_roots_only() {
        let now = crate::island::parse_utc("2026-12-20T12:00:00.000Z").unwrap();
        let old = "2026-12-01T00:00:00.000Z";
        let sessions = vec![
            quiet("quiet", old, serde_json::json!({})),
            quiet("recent", "2026-12-18T00:00:00.000Z", serde_json::json!({})),
            quiet("pinned", old, serde_json::json!({"pinned": true})),
            quiet("followed", old, serde_json::json!({"followed": true})),
            quiet("archived", old, serde_json::json!({"archived": true})),
            quiet("running", old, serde_json::json!({"status": "running"})),
            quiet("asks", old, serde_json::json!({"activity": {"state": "awaiting_input"}})),
            quiet("shell", old, serde_json::json!({"mode": "terminal", "status": "running"})),
            quiet("ended-shell", old, serde_json::json!({"mode": "terminal", "status": "exited"})),
            session("no-project", serde_json::json!({"updatedAt": old})),
            quiet("hidden", old, serde_json::json!({})),
            quiet("parent", old, serde_json::json!({})),
            quiet("busy-child", old, serde_json::json!({
                "delegation": {"id": "d", "parentSessionId": "parent", "state": "running"}})),
            quiet("calm-parent", old, serde_json::json!({})),
            quiet("calm-child", old, serde_json::json!({
                "delegation": {"id": "e", "parentSessionId": "calm-parent", "state": "completed"}})),
        ];
        let shown = |s: &Session| s.id != "hidden";
        let never = |_: &str| None;
        let roots = auto_archive_roots(&sessions, shown, never, now, 7);
        assert_eq!(roots, ["quiet", "ended-shell", "calm-parent"]);
        // 14 days: the session quiet for 19 days still goes, 0 turns it off.
        assert_eq!(auto_archive_roots(&sessions, shown, never, now, 14), ["quiet", "ended-shell", "calm-parent"]);
        assert_eq!(auto_archive_roots(&sessions, shown, never, now, 30), Vec::<String>::new());
        assert!(auto_archive_roots(&sessions, shown, never, now, 0).is_empty());
        // Brought back from 已归档 two days ago: quiet only since then, so it stays; a restore before the activity
        // changes nothing.
        let two_days_ago = crate::island::parse_utc("2026-12-18T12:00:00.000Z");
        let long_ago = crate::island::parse_utc("2026-10-01T00:00:00.000Z");
        let restored = |id: &str| match id {
            "quiet" => two_days_ago,
            "ended-shell" => long_ago,
            _ => None,
        };
        assert_eq!(auto_archive_roots(&sessions, shown, restored, now, 7), ["ended-shell", "calm-parent"]);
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
}

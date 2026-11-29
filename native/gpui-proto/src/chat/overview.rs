//! The chat overview (`ChatOverview.tsx` with `chatOverview.ts`): delegated agents, changes and the agent plan in
//! one card. In a wide chat the card docks in the empty gutter right of the message column and collapses into a chip
//! in the same corner; in a narrow chat the chip opens it as a popover. A chat with none of the three shows nothing.
//!
//! The change rows are read only while the card is on screen, and again when an event says the worktree may have
//! changed (`refreshTriggers.ts`: a Git change in the same worktree, a turn of this chat or one of its delegates
//! ending). The last numbers stay while a refresh runs; an answer older than the newest request is dropped.
//!
//! The change rows open the workbench panel (the turn and the session on 智能体改动, the branch on 源代码管理).
//!
//! Not here yet: Claude's native subagents (`useNativeSubagents`) and the turn's own diff
//! dialog (the panel's 智能体改动 lists the same checkpoints).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use threadterm_client::protocol::{ChatItem, ChatTurnReview, RuntimeEvent, Session};
use threadterm_workbench::View as WbView;

use super::ChatView;
use super::chat_icon as icon; // ux2-icons
use crate::island::parse_utc;
use crate::palette::Palette;
use crate::store::operation_id;
use crate::tile;

/// Desktop docks a 280 px card beside its 920 px message column.
const CARD_WIDTH: f32 = 280.;
const COLUMN_WIDTH: f32 = 920.;
/// Room for the card's right margin and the gap to the message column.
const GUTTER_MARGIN: f32 = 42.;

/// Collapsing the docked card holds for every chat while the app runs (`OVERVIEW_COLLAPSED_KEY`).
static COLLAPSED: AtomicBool = AtomicBool::new(false);

/// Docked only when the empty gutter right of the column fits the card.
pub fn docked(width: f32) -> bool {
    width > 0. && (width - COLUMN_WIDTH) / 2. >= CARD_WIDTH + GUTTER_MARGIN
}

// ── Delegates ───────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Need,
    Quiet,
    Fail,
    Run,
    Done,
}

#[derive(Default)]
pub struct Groups {
    /// Above the fold, in the agreed order: needs you, quiet, failed to stop, running, starting.
    pub active: Vec<Session>,
    pub finished: Vec<Session>,
    /// Needs you + quiet: the number on the chip.
    pub badge: usize,
    pub failed_finished: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ProgressCounts {
    decisions: usize,
    delivered: usize,
    failed: usize,
    running: usize,
}

fn progress_counts(groups: &Groups) -> ProgressCounts {
    ProgressCounts {
        decisions: groups
            .active
            .iter()
            .filter(|delegate| state(delegate) == "awaiting_user")
            .count(),
        delivered: groups
            .finished
            .iter()
            .filter(|delegate| state(delegate) == "completed")
            .count(),
        failed: groups
            .finished
            .iter()
            .chain(&groups.active)
            .filter(|delegate| matches!(state(delegate), "failed" | "cancel_failed"))
            .count(),
        running: groups
            .active
            .iter()
            .filter(|delegate| {
                matches!(
                    state(delegate),
                    "starting" | "running" | "cancelling" | "awaiting_parent"
                )
            })
            .count(),
    }
}

fn state(delegate: &Session) -> &str {
    delegate.delegation.as_ref().map(|d| d.state.as_str()).unwrap_or_default()
}

/// The runtime's open quiet episode (`delegationQuiet`): only while starting or running, and only when it says so.
fn quiet_since(delegate: &Session) -> Option<SystemTime> {
    if !matches!(state(delegate), "starting" | "running") {
        return None;
    }
    delegate.delegation.as_ref()?.last_activity_at.as_deref().and_then(parse_utc)
}

/// `overviewDelegateGroups`.
pub fn groups(delegates: &[Session]) -> Groups {
    let mut ordered: Vec<&Session> = delegates.iter().collect();
    ordered.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    let (mut needs, mut quiet, mut failed_stop, mut running, mut starting, mut finished) = (vec![], vec![], vec![], vec![], vec![], vec![]);
    for delegate in ordered {
        let target = match state(delegate) {
            "awaiting_user" => &mut needs,
            "running" | "starting" if quiet_since(delegate).is_some() => &mut quiet,
            "running" | "awaiting_parent" | "cancelling" => &mut running,
            "starting" => &mut starting,
            "cancel_failed" => &mut failed_stop,
            "completed" | "failed" | "cancelled" | "interrupted" => &mut finished,
            _ => continue,
        };
        target.push(delegate.clone());
    }
    let badge = needs.len() + quiet.len();
    let failed_finished = finished.iter().filter(|d| state(d) == "failed").count();
    let mut active = needs;
    active.extend(quiet);
    active.extend(failed_stop);
    active.extend(running);
    active.extend(starting);
    Groups { active, finished, badge, failed_finished }
}

/// A delegation that has not finished (`delegationActive`): it can still be stopped.
pub fn active(state: &str) -> bool {
    matches!(state, "starting" | "running" | "awaiting_parent" | "awaiting_user" | "cancelling" | "cancel_failed")
}

/// `quietMinutesText`: under a minute never reads as "0 min".
fn minutes(seconds: u64, zh: bool) -> String {
    match (seconds < 60, zh) {
        (true, true) => "不到 1 分钟".into(),
        (true, false) => "under 1 min".into(),
        (false, true) => format!("{} 分钟", seconds / 60),
        (false, false) => format!("{} min", seconds / 60),
    }
}

/// `overviewStateText`: one row's state words and tone; quiet replaces "running · elapsed" when the runtime reports it.
pub fn state_text(delegate: &Session, zh: bool, now: SystemTime) -> (String, Tone) {
    let copy = |en: &str, cn: &str| if zh { cn.to_owned() } else { en.to_owned() };
    let since = |at: SystemTime| now.duration_since(at).unwrap_or_default().as_secs();
    let state = state(delegate);
    if state == "awaiting_user" {
        return (copy("Needs a decision", "待你决定"), Tone::Need);
    }
    if let Some(quiet) = quiet_since(delegate) {
        let m = minutes(since(quiet), zh);
        return (
            if zh {
                format!("无活动 {m}")
            } else {
                format!("No activity for {m}")
            },
            Tone::Quiet,
        );
    }
    match state {
        "running" => match parse_utc(&delegate.created_at) {
            Some(started) => {
                let m = minutes(since(started), zh);
                (
                    if zh {
                        format!("执行中 · {m}")
                    } else {
                        format!("Running · {m}")
                    },
                    Tone::Run,
                )
            }
            None => (copy("Running", "执行中"), Tone::Run),
        },
        "cancel_failed" => (copy("Stop failed", "停止失败"), Tone::Fail),
        "cancelling" => (copy("Stopping", "停止中"), Tone::Run),
        "awaiting_parent" => (copy("Waiting for parent agent", "等待委派方"), Tone::Run),
        "starting" => (copy("Starting", "启动中"), Tone::Run),
        "failed" => (copy("Failed", "失败"), Tone::Fail),
        "completed" => (copy("Delivered result", "交付结果"), Tone::Done),
        "cancelled" => (copy("Cancelled", "已取消"), Tone::Done),
        "interrupted" => (copy("Interrupted", "已中断"), Tone::Done),
        _ => (copy("Finished", "已结束"), Tone::Done),
    }
}

// ── Changes ─────────────────────────────────────────────────────────────────────────────────────

/// One 变更 row's numbers: files touched, lines added and removed (binary files count as files with no lines).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stat {
    pub files: usize,
    pub added: u64,
    pub removed: u64,
}

/// `overviewTurnChanges`: the newest captured turn change, and whether a later turn has started since.
pub fn turn_changes(items: &[ChatItem], live_turn: Option<&str>) -> Option<(u64, bool)> {
    turn_review(items, live_turn).map(|(review, previous)| (review.file_count, previous))
}

fn turn_review(items: &[ChatItem], live_turn: Option<&str>) -> Option<(ChatTurnReview, bool)> {
    let mut newest: Option<&ChatItem> = None;
    for item in items.iter().rev() {
        if item.role == "system" {
            continue;
        }
        if newest.is_none() && (item.turn_id.is_some() || item.turn_review.is_some() || item.role == "user") {
            newest = Some(item);
        }
        let Some(review) = item.turn_review.as_ref() else {
            continue;
        };
        if review.from.is_empty() || review.to.is_empty() || review.file_count == 0 {
            continue;
        }
        let newer_turn = newest.is_some_and(|newest| {
            !std::ptr::eq(newest, item) && (item.turn_id.is_none() || newest.turn_id.as_deref() != item.turn_id.as_deref())
        });
        let previous = match live_turn {
            Some(live) => item.turn_id.as_deref() != Some(live),
            None => newer_turn,
        };
        return Some((review.clone(), previous));
    }
    None
}

/// `git.status` has one entry per working-tree path. A rename has both names
/// in one entry, so counting `path` once is the review scope's distinct-file
/// rule across staged, unstaged, untracked and conflicted states.
fn workspace_file_count(status: &Value) -> usize {
    status
        .get("changes")
        .and_then(Value::as_array)
        .map(|changes| {
            changes
                .iter()
                .filter_map(|change| change.get("path").and_then(Value::as_str))
                .collect::<HashSet<_>>()
                .len()
        })
        .unwrap_or(0)
}

fn stat_of(files: &[Value], added: &str, removed: &str) -> Stat {
    let count = |file: &Value, key: &str| if file.get("binary").and_then(Value::as_bool) == Some(true) { 0 } else { file.get(key).and_then(Value::as_u64).unwrap_or(0) };
    Stat {
        files: files.len(),
        added: files.iter().map(|f| count(f, added)).sum(),
        removed: files.iter().map(|f| count(f, removed)).sum(),
    }
}

/// The session's review range and distinct working-tree file count.
#[derive(Clone, Default)]
pub struct Rows {
    pub session: Option<Stat>,
    pub workspace: Option<usize>,
}

/// What the card remembers for its chat.
#[derive(Default)]
pub struct State {
    /// The chat's width, measured at paint (docked or not).
    pub width: Rc<Cell<f32>>,
    /// The narrow chat's popover.
    open: bool,
    finished_open: bool,
    plan_open: bool,
    message_navigation_open: bool,
    /// The target highlighted by the message-navigation popover.  Keeping the
    /// index in the overview (rather than the virtual transcript) makes the
    /// keyboard order independent of what happens to be mounted in the list.
    message_navigation_index: usize,
    /// Focus moves into the detached destination popover on open.  A plain
    /// card capture cannot receive keys: only a tracked focus handle can.
    message_navigation_focus: Option<FocusHandle>,
    message_navigation_trigger_focus: Option<FocusHandle>,
    overview_focus: Option<FocusHandle>,
    overview_trigger_focus: Option<FocusHandle>,
    /// Keeps the active destination visible while arrow-key navigation moves
    /// beyond the bounded popover viewport.
    message_navigation_scroll: Option<ScrollHandle>,
    rows: Option<Rows>,
    loading: bool,
    generation: u64,
    refresh: Option<Task<()>>,
    stopping: HashSet<String>,
    stop_failed: HashMap<String, String>,
}

impl ChatView {
    /// This chat's delegated agents (`delegation.parentSessionId`).
    fn delegates(&self, cx: &App) -> Vec<Session> {
        let id = self.session_id.as_str();
        self.store
            .read(cx)
            .sessions
            .iter()
            .filter(|s| {
                s.delegation
                    .as_ref()
                    .is_some_and(|d| d.parent_session_id == id)
            })
            .cloned()
            .collect()
    }

    fn overview_shown(&self, wanted: bool) -> bool {
        let docked = docked(self.overview.width.get());
        wanted
            && ((docked && !COLLAPSED.load(Ordering::Relaxed)) || (!docked && self.overview.open))
    }

    /// Runtime events that may change the numbers: a Git change in this worktree, a turn of this chat or a delegate
    /// ending, a delegate's process stopping. Re-read after a short pause, only while the rows are on screen.
    pub(super) fn overview_event(&mut self, event: &RuntimeEvent, cx: &mut Context<Self>) {
        if self.overview.rows.is_none() && !self.overview.loading {
            return;
        }
        let data = &event.data;
        let text = |key: &str| {
            data.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let session = self.store.read(cx).session(&self.session_id).cloned();
        let Some(session) = session else { return };
        let mine =
            |id: &str| id == self.session_id || self.delegates(cx).iter().any(|d| d.id == id);
        let touches = match event.event.as_str() {
            "state.changed" if text("kind") == "git" => {
                session.project_id.as_deref() == Some(text("projectId").as_str())
                    && session.worktree_path.clone().unwrap_or_default() == text("worktreePath")
            }
            "state.changed" => {
                matches!(text("kind").as_str(), "chat.turn.completed" | "chat.error")
                    && mine(&text("sessionId"))
            }
            "session.status" => {
                matches!(
                    text("status").as_str(),
                    "idle" | "exited" | "interrupted" | "error"
                ) && mine(&text("sessionId"))
            }
            _ => false,
        };
        if touches {
            self.overview.refresh = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let _ = this.update(cx, |this, cx| this.load_rows(cx));
            }));
        }
    }

    fn load_rows(&mut self, cx: &mut Context<Self>) {
        if !self.live {
            return;
        }
        let Some(session) = self.store.read(cx).session(&self.session_id).cloned() else {
            return;
        };
        self.overview.generation += 1;
        self.overview.loading = true;
        let ticket = self.overview.generation;
        let store = self.store.read(cx);
        let id = self.session_id.clone();
        let list = store.request("review.list", json!({"sessionId": id}));
        let mut scope = json!({"projectId": session.project_id});
        if let Some(worktree) = session.worktree_path.as_ref() {
            scope["worktreePath"] = json!(worktree);
        }
        let workspace = session.project_id.is_some().then(|| store.request("git.status", scope));
        let changes_store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let session_row = async {
                let state = list.await.ok()?;
                if state.get("available").and_then(Value::as_bool) != Some(true) {
                    return None;
                }
                // `review.list` is newest first: the last ready checkpoint is the session's first snapshot.
                let from = state
                    .get("checkpoints")?
                    .as_array()?
                    .iter()
                    .rfind(|c| c.get("status").and_then(Value::as_str) == Some("ready"))?
                    .get("id")?
                    .as_str()?
                    .to_owned();
                let request = changes_store.read_with(cx, |store, _| {
                    store.request("review.changes", json!({"sessionId": id, "from": from}))
                });
                let files = request.await.ok()?.get("files")?.as_array()?.clone();
                Some(stat_of(&files, "added", "removed"))
            };
            let workspace_row = async { workspace?.await.ok().map(|status| workspace_file_count(&status)) };
            let (session_row, workspace_row) = futures::join!(session_row, workspace_row);
            let _ = this.update(cx, |this, cx| {
                if this.overview.generation != ticket {
                    return;
                }
                this.overview.loading = false;
                this.overview.rows = Some(Rows {
                    session: session_row,
                    workspace: workspace_row,
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_delegate(&mut self, id: String, cx: &mut Context<Self>) {
        self.overview.stopping.insert(id.clone());
        self.overview.stop_failed.remove(&id);
        let request = self.store.read(cx).request(
            "session.stop",
            json!({"sessionId": id, "operationId": operation_id()}),
        );
        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let _ = this.update(cx, |this, cx| {
                this.overview.stopping.remove(&id);
                if let Err(error) = outcome {
                    this.overview.stop_failed.insert(id, error.message);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ux2-b: the parent summary in either projection uses the same task progress card.
    pub(crate) fn show_catalogue_progress(&mut self, cx: &mut Context<Self>) {
        if docked(self.overview.width.get()) {
            COLLAPSED.store(false, Ordering::Relaxed);
        }
        self.overview.open = true;
        cx.notify();
    }

    /// A wide chat's card (or its chip when collapsed), docked in the chat's top-right corner.
    pub(super) fn render_overview(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.overview_element(false, cx)
    }

    /// A narrow chat's chip, for the shell's tab bar (as the desktop's header button): the card opens below it, so
    /// nothing covers the transcript.
    pub fn header_overview(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.overview_element(true, cx)
    }

    fn overview_element(&mut self, header: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if header == docked(self.overview.width.get()) {
            return None;
        }
        let p = self.p;
        let zh = self.zh;
        let now = SystemTime::now();
        let delegates = self.delegates(cx);
        let groups = groups(&delegates);
        let plan = self.current_plan();
        let live_turn = self.live_turn().and_then(|turn| turn.turn_id.clone());
        let turn = self
            .store
            .read(cx)
            .session(&self.session_id)
            .and_then(|s| s.project_id.as_ref())
            .and_then(|_| turn_review(&self.items, live_turn.as_deref()));
        let rows = self.overview.rows.clone().unwrap_or_default();
        let session_changes = rows.session.filter(|s| s.files > 0);
        let workspace_changes = rows.workspace.filter(|files| *files > 0);
        let message_count = self.turns.iter().filter(|turn| turn.user.is_some()).count();
        let has_messages = message_count >= 3;
        let wanted = !delegates.is_empty() || plan.is_some() || turn.is_some();
        let has_sections = !delegates.is_empty()
            || plan.is_some()
            || turn.is_some()
            || session_changes.is_some()
            || workspace_changes.is_some()
            || has_messages;
        // Read the change numbers once the card is on screen (and keep them current from events).
        if self.overview_shown(wanted || self.overview.rows.is_some())
            && self.overview.rows.is_none()
            && !self.overview.loading
        {
            self.load_rows(cx);
        }
        if !has_sections {
            return None;
        }
        let docked = docked(self.overview.width.get());
        // The header card itself uses 300 px.  Reserve 340 px for the list,
        // its 8 px gap and viewport margins before placing it to the left.
        // Smaller layouts use the desktop's below-anchor fallback.
        let navigation_beside = self.overview.width.get() >= 660.;
        let navigation_width = (self.overview.width.get() - 16.).clamp(160., 340.);
        let collapsed = COLLAPSED.load(Ordering::Relaxed);
        let copy = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let overview_focus = self
            .overview
            .overview_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let overview_trigger_focus = self
            .overview
            .overview_trigger_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();

        // The card.
        let mut card = div()
            .id("overview-card")
            .accessibility_id("overview-card")
            .role(Role::Group)
            .w(px(if docked { CARD_WIDTH } else { 300. }))
            .max_h(px(560.))
            .overflow_y_scroll()
            .rounded(px(16.))
            .bg(if p.dark { p.raised } else { p.control })
            .border_1()
            .border_color(p.border)
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.18),
                offset: point(px(0.), px(6.)),
                blur_radius: px(20.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .flex_col()
            .track_focus(&overview_focus)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                if this.overview.message_navigation_open {
                    this.close_message_navigation(window, cx);
                } else {
                    this.overview.open = false;
                    if let Some(focus) = this.overview.overview_trigger_focus.as_ref() {
                        window.focus(focus, cx);
                    }
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let section_box = || {
            div()
                .px(px(8.))
                .pt(px(8.))
                .pb(px(10.))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(2.))
        };
        if !delegates.is_empty() {
            let counts = progress_counts(&groups);
            let count = if zh {
                [
                    (counts.decisions > 0).then(|| format!("{} 待你决定", counts.decisions)),
                    (counts.delivered > 0).then(|| format!("{} 交付结果", counts.delivered)),
                    (counts.failed > 0).then(|| format!("{} 失败", counts.failed)),
                    (counts.running > 0).then(|| format!("{} 进行中", counts.running)),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
            } else {
                [
                    (counts.decisions > 0).then(|| format!("{} decisions", counts.decisions)),
                    (counts.delivered > 0).then(|| format!("{} delivered", counts.delivered)),
                    (counts.failed > 0).then(|| format!("{} failed", counts.failed)),
                    (counts.running > 0).then(|| format!("{} running", counts.running)),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
            };
            let mut section = section_box().child(section_head(
                copy("Task progress", "任务进展"),
                Some(count),
                docked,
                &p,
                cx,
            ));
            // Decisions and completed outcomes stay before background work.
            // This lets a user act on the result before scanning progress.
            for delegate in groups
                .active
                .iter()
                .filter(|delegate| state(delegate) == "awaiting_user")
            {
                section = section.child(self.delegate_row(delegate, now, cx));
            }
            for delegate in groups
                .finished
                .iter()
                .filter(|delegate| state(delegate) == "completed")
            {
                section = section.child(self.delegate_row(delegate, now, cx));
            }
            for delegate in groups
                .finished
                .iter()
                .chain(&groups.active)
                .filter(|delegate| matches!(state(delegate), "failed" | "cancel_failed"))
            {
                section = section.child(self.delegate_row(delegate, now, cx));
            }
            for delegate in groups
                .active
                .iter()
                .filter(|delegate| !matches!(state(delegate), "awaiting_user" | "cancel_failed"))
            {
                section = section.child(self.delegate_row(delegate, now, cx));
            }
            let other_finished = groups
                .finished
                .iter()
                .filter(|delegate| !matches!(state(delegate), "completed" | "failed"))
                .collect::<Vec<_>>();
            if !other_finished.is_empty() {
                let open = self.overview.finished_open;
                let label = if zh {
                    format!("{} 个其他已结束", other_finished.len())
                } else {
                    format!("{} other finished", other_finished.len())
                };
                let finished_focus = self.control_focus("overview-finished", cx);
                section = section.child(
                    div()
                        .id("overview-finished")
                        .accessibility_id("overview-finished")
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .track_focus(&finished_focus)
                        .focusable()
                        .tab_stop(true)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.fill_hover))
                        .active(move |s| s.bg(p.fill_selected))
                        .focus_visible(move |s| s.border_2().border_color(p.primary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.overview.finished_open = !this.overview.finished_open;
                            cx.notify();
                        }))
                        .child(icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            12.,
                            p.muted,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(SharedString::from(label)),
                        ),
                );
                if open {
                    for delegate in other_finished {
                        section = section.child(self.delegate_row(delegate, now, cx));
                    }
                }
            }
            card = card.child(section);
        }
        if has_messages {
            let open = self.overview.message_navigation_open;
            let count = message_count;
            let message_navigation_trigger_focus = self
                .overview
                .message_navigation_trigger_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            let navigation =
                open.then(|| self.render_message_navigation(count, navigation_width, cx));
            let trigger = div()
                .id("overview-message-navigation")
                .accessibility_id("overview-message-navigation")
                .role(Role::Button)
                .aria_label(copy("Messages", "消息导航"))
                .h(px(32.))
                .px(px(10.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .hover(move |style| style.bg(p.fill_hover))
                .track_focus(&message_navigation_trigger_focus)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.overview.message_navigation_open = !this.overview.message_navigation_open;
                    this.overview.message_navigation_index = 0;
                    if this.overview.message_navigation_open {
                        let focus = this
                            .overview
                            .message_navigation_focus
                            .get_or_insert_with(|| cx.focus_handle())
                            .clone();
                        this.overview.message_navigation_scroll = Some(ScrollHandle::new());
                        window.focus(&focus, cx);
                    } else if let Some(focus) =
                        this.overview.message_navigation_trigger_focus.as_ref()
                    {
                        window.focus(focus, cx);
                    }
                    cx.notify();
                }))
                .child(icon("layers", 13., p.muted))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(p.text)
                        .child(copy("Messages", "消息导航")),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(SharedString::from(if zh {
                            format!("{count} 条")
                        } else {
                            count.to_string()
                        })),
                )
                .child(icon("chevron-right", 13., p.faint));
            let mut section = section_box()
                .when(!delegates.is_empty(), |s| {
                    s.border_t_1().border_color(p.border)
                })
                .child(section_head(copy("Session", "会话"), None, false, &p, cx));
            // This is a sibling popover, not an expanding card section.  The
            // desktop keeps the overview readable while browsing destinations:
            // beside the docked card and below the header-card row when narrow.
            section = section.child(div().relative().child(trigger).when_some(
                navigation,
                |row, navigation| {
                    if navigation_beside {
                        row.child(deferred(
                            div()
                                .absolute()
                                .right_full()
                                .mr(px(8.))
                                .top(px(0.))
                                .child(navigation),
                        ))
                    } else {
                        row.child(deferred(
                            div()
                                .absolute()
                                .right(px(0.))
                                .top_full()
                                .mt(px(6.))
                                .child(navigation),
                        ))
                    }
                },
            ));
            card = card.child(section);
        }
        if turn.is_some() || session_changes.is_some() || workspace_changes.is_some() {
            let mut section = section_box().child(section_head(
                copy("Changes", "变更"),
                None,
                docked && delegates.is_empty(),
                &p,
                cx,
            ));
            // A row opens its matching review scope.
            let link = |row: Div, id: &'static str, view: WbView, cx: &mut Context<Self>| {
                row.id(id)
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.overview.open = false;
                        if let Some(on_panel) = this.on_panel.clone() {
                            on_panel(view, window, cx);
                        }
                    }))
            };
            if let Some((review, _previous)) = turn.as_ref() {
                let review_for_click = review.clone();
                let row = change_row("file-diff", copy("This turn", "本轮"), review.file_count as usize, None, &p, zh)
                    .id("overview-turn").rounded(px(6.)).cursor_pointer().hover(move |s| s.bg(p.fill_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.overview.open = false;
                        if let Some(open) = this.on_review_turn.clone() {
                            open(review_for_click.clone(), None, window, cx);
                        } else if let Some(on_panel) = this.on_panel.clone() {
                            on_panel(WbView::AgentChanges, window, cx);
                        }
                    }));
                section = section.child(row);
            }
            if let Some(stat) = session_changes {
                let row = change_row(
                    "message-square",
                    copy("This session", "本会话"),
                    stat.files,
                    Some(stat),
                    &p,
                    zh,
                );
                section = section.child(link(row, "overview-session", WbView::AgentChanges, cx));
            }
            if let Some(files) = workspace_changes {
                let row = change_row(
                    "git-branch",
                    copy("Workspace", "工作区"),
                    files,
                    None,
                    &p,
                    zh,
                );
                section = section.child(link(row, "overview-workspace", WbView::SourceControl, cx));
            }
            card = card.child(section);
        }
        if let Some(entries) = plan {
            let done = entries
                .iter()
                .filter(|(_, status)| status == "completed")
                .count();
            let total = entries.len();
            let current = entries
                .iter()
                .find(|(_, s)| s == "in_progress")
                .or_else(|| entries.iter().find(|(_, s)| s == "pending"))
                .map(|(c, _)| c.clone());
            let text = match &current {
                Some(current) => format!("{done}/{total} · {}{current}", copy("Now: ", "当前：")),
                None => format!("{done}/{total}"),
            };
            let percent = if total == 0 {
                0.
            } else {
                done as f32 / total as f32
            };
            let open = self.overview.plan_open;
            let first = delegates.is_empty()
                && turn.is_none()
                && session_changes.is_none()
                && workspace_changes.is_none();
            let mut section = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(section_head(
                    copy("Plan", "计划"),
                    Some(format!("{done}/{total}")),
                    docked && first,
                    &p,
                    cx,
                ))
                .child(
                    div()
                        .id("overview-plan")
                        .px(px(4.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.fill_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.overview.plan_open = !this.overview.plan_open;
                            cx.notify();
                        }))
                        .child(
                            div().h(px(4.)).w_full().rounded(px(2.)).bg(p.soft).child(
                                div()
                                    .h_full()
                                    .w(relative(percent))
                                    .rounded(px(2.))
                                    .bg(p.primary),
                            ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(p.text)
                                        .child(SharedString::from(text)),
                                )
                                .child(icon(
                                    if open {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    },
                                    12.,
                                    p.muted,
                                )),
                        ),
                );
            if open {
                section = section.children(entries.into_iter().map(|(content, status)| {
                    let (mark, color) = match status.as_str() {
                        "completed" => ("circle-check", p.primary),
                        "in_progress" => ("circle-dot", p.running),
                        _ => ("circle", p.faint),
                    };
                    div()
                        .px(px(4.))
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .child(div().pt(px(2.)).child(icon(mark, 12., color)))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(if status == "completed" {
                                    p.muted
                                } else {
                                    p.text
                                })
                                .child(SharedString::from(content)),
                        )
                }));
            }
            card = card.child(section);
        }

        let chip = || {
            let label = if !delegates.is_empty() {
                let counts = progress_counts(&groups);
                let running = counts.running;
                if counts.failed > 0 {
                    if zh {
                        format!("任务进展 · {} 失败", counts.failed)
                    } else {
                        format!("Task progress · {} failed", counts.failed)
                    }
                } else if running > 0 {
                    if zh {
                        format!("任务进展 · {running} 个进行中")
                    } else {
                        format!("Task progress · {running} running")
                    }
                } else {
                    copy("Task progress", "任务进展").to_owned()
                }
            } else {
                copy("Overview", "概览").to_owned()
            };
            let preview = turn.as_ref().map(|(review, _)| match zh {
                true => format!("本轮 {} 个文件", review.file_count),
                false => format!("This turn · {} files", review.file_count),
            });
            let open = self.overview.open;
            div()
                .id("overview-chip")
                .accessibility_id("overview-chip")
                .role(Role::Button)
                .aria_label(label.clone())
                .h(px(26.))
                .min_w_0()
                .max_w_full()
                .overflow_hidden()
                .pl(px(6.))
                .pr(px(8.))
                .rounded(px(6.))
                .when(open, |this| this.bg(p.fill_selected))
                .text_color(p.muted)
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.fill_hover))
                .active(move |s| s.bg(p.fill_selected))
                .focus_visible(move |s| s.border_2().border_color(p.primary))
                .track_focus(&overview_trigger_focus)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if self::docked(this.overview.width.get()) {
                        COLLAPSED.store(false, Ordering::Relaxed);
                    } else {
                        this.overview.open = !this.overview.open;
                        if this.overview.open {
                            if let Some(focus) = this.overview.overview_focus.as_ref() {
                                window.focus(focus, cx);
                            }
                        }
                    }
                    cx.notify();
                }))
                .when(groups.active.is_empty(), |this| {
                    this.child(icon("users", 14., p.muted))
                })
                .children(
                    groups
                        .active
                        .iter()
                        .take(4)
                        .map(|d| tile(&d.provider, 16., &p)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(p.text)
                        .child(SharedString::from(label)),
                )
                .when_some(preview.filter(|_| !docked), |this, preview| {
                    this.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(p.muted)
                            .child(SharedString::from(preview)),
                    )
                })
                .when(groups.badge > 0, |this| {
                    this.child(
                        div()
                            .min_w(px(16.))
                            .h(px(16.))
                            .px(px(4.))
                            .rounded(px(8.))
                            .bg(rgb(0xf5a524))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.5))
                            .text_color(rgb(0x1b1b1b))
                            .child(SharedString::from(if groups.badge > 99 {
                                "99+".to_owned()
                            } else {
                                groups.badge.to_string()
                            })),
                    )
                })
        };

        if !header {
            let corner = div()
                .absolute()
                .top(px(12.))
                .right(px(16.))
                .flex()
                .flex_col()
                .items_end()
                .gap(px(6.));
            return Some(
                if collapsed {
                    corner.child(chip())
                } else {
                    corner.child(card)
                }
                .into_any_element(),
            );
        }
        let open = self.overview.open;
        // The deferred navigation list is geometrically outside the 300 px
        // card. While it is open its own outside handler closes only the list,
        // so this parent cannot dismiss the overview before a destination click.
        let card = if self.overview.message_navigation_open {
            card
        } else {
            card.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.overview.open = false;
                cx.notify();
            }))
        };
        Some(
            div()
                .relative()
                .flex()
                .items_center()
                .child(chip())
                .when(open, |this| {
                    // Deferred: the popover paints over the transcript, which comes later in the tree.
                    this.child(deferred(
                        div().absolute().top(px(32.)).right(px(0.)).child(card),
                    ))
                })
                .into_any_element(),
        )
    }

    /// The desktop `ChatMessageNavigation` list is deliberately detached from
    /// the overview card: it has a bounded 420 px scroll region and selecting
    /// one destination never expands or reflows the delegate summary.
    fn render_message_navigation(
        &self,
        count: usize,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let selected = self
            .overview
            .message_navigation_index
            .min(count.saturating_sub(1));
        let mut destinations = Vec::with_capacity(count);
        let mut rows = div()
            .id("overview-message-navigation-list")
            .role(Role::ListBox)
            .w(px(width))
            .max_h(px(420.))
            .overflow_y_scroll()
            .when_some(
                self.overview.message_navigation_scroll.as_ref(),
                |rows, scroll| rows.track_scroll(scroll),
            )
            .p(px(4.))
            .flex()
            .flex_col()
            .gap(px(2.));
        for (item_index, turn) in self.turns.iter().enumerate() {
            let Some(text) = &turn.user else { continue };
            let position = destinations.len();
            destinations.push(item_index);
            let label = text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or(if zh {
                    "图片或上下文"
                } else {
                    "Image or context"
                })
                .to_owned();
            let created_at = self
                .starts
                .get(item_index)
                .and_then(|&start| self.items.get(start))
                .map(|item| item.created_at.as_str())
                .unwrap_or_default();
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("overview-message-{item_index}")))
                    .accessibility_id(format!("overview-message-{item_index}"))
                    .role(Role::ListBoxOption)
                    .aria_selected(position == selected)
                    .h(px(60.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(7.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(4.))
                    .cursor_pointer()
                    .when(position == selected, |style| style.bg(p.fill_selected))
                    .hover(move |style| style.bg(p.fill_hover))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.overview.message_navigation_index != position {
                            this.overview.message_navigation_index = position;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.jump_to_message(item_index, window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.5))
                                    .text_color(p.faint)
                                    .child(SharedString::from(format!("{}.", position + 1))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .text_color(p.text)
                                    .child(SharedString::from(label)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(SharedString::from(message_time(created_at))),
                    ),
            );
        }
        div()
            .id("overview-message-popover")
            .accessibility_id("overview-message-popover")
            .role(Role::Dialog)
            .aria_label(if zh {
                "消息导航"
            } else {
                "Message navigation"
            })
            .w(px(width))
            .rounded(px(12.))
            .border_1()
            .border_color(p.border)
            .bg(if p.dark { p.raised } else { p.control })
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.18),
                offset: point(px(0.), px(6.)),
                blur_radius: px(20.),
                spread_radius: px(0.),
                inset: false,
            }])
            .occlude()
            .when_some(
                self.overview.message_navigation_focus.as_ref(),
                |popover, focus| {
                    popover.track_focus(focus).capture_key_down(cx.listener(
                        move |this, event: &KeyDownEvent, window, cx| {
                            if this.message_navigation_key(event, &destinations, window, cx) {
                                cx.stop_propagation();
                            }
                        },
                    ))
                },
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.close_message_navigation(window, cx);
            }))
            .child(rows)
            .into_any_element()
    }

    fn close_message_navigation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overview.message_navigation_open = false;
        if let Some(focus) = self.overview.message_navigation_trigger_focus.as_ref() {
            window.focus(focus, cx);
        }
        cx.notify();
    }

    fn jump_to_message(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.list.set_follow_mode(FollowMode::Normal);
        self.list.scroll_to_reveal_item(index);
        self.close_message_navigation(window, cx);
    }

    fn message_navigation_key(
        &mut self,
        event: &KeyDownEvent,
        destinations: &[usize],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.overview.message_navigation_open || destinations.is_empty() {
            return false;
        }
        let count = destinations.len();
        let current = self.overview.message_navigation_index.min(count - 1);
        match event.keystroke.key.as_str() {
            "escape" => self.close_message_navigation(window, cx),
            "home" => self.overview.message_navigation_index = 0,
            "end" => self.overview.message_navigation_index = count - 1,
            "up" => self.overview.message_navigation_index = current.saturating_sub(1),
            "down" => self.overview.message_navigation_index = (current + 1).min(count - 1),
            "enter" => self.jump_to_message(destinations[current], window, cx),
            _ => return false,
        }
        if matches!(event.keystroke.key.as_str(), "home" | "end" | "up" | "down") {
            if let Some(scroll) = self.overview.message_navigation_scroll.as_ref() {
                scroll.scroll_to_item(self.overview.message_navigation_index);
            }
        }
        cx.notify();
        true
    }

    /// A delegated chat's origin line (`DelegationPanel.tsx`): who delegated it, its state and branch.
    pub(super) fn render_origin(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.p;
        let zh = self.zh;
        let store = self.store.read(cx);
        let delegation = store.session(&self.session_id)?.delegation.clone()?;
        let parent = store.session(&delegation.parent_session_id).cloned();
        let (state, tone) = state_text(store.session(&self.session_id)?, zh, SystemTime::now());
        let parent_id = delegation.parent_session_id.clone();
        Some(
            div()
                .flex()
                .justify_center()
                .px(px(12.))
                .child(
                    div()
                        .w_full()
                        .max_w(px(760.))
                        .px(px(12.))
                        .py(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(if zh { "委派自" } else { "Delegated by" })
                        .map(|this| match parent {
                            Some(parent) => this.child(
                                div()
                                    .id("delegation-parent")
                                    .px(px(4.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.fill_hover))
                                    .text_color(p.text)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(on_open) = this.on_open.clone() {
                                            on_open(parent_id.clone(), window, cx);
                                        }
                                    }))
                                    .child(tile(&parent.provider, 12., &p))
                                    .child(SharedString::from(parent.title)),
                            ),
                            None => this.child(if zh { "其他代理" } else { "another agent" }),
                        })
                        .child(
                            div()
                                .px(px(6.))
                                .rounded(px(5.))
                                .bg(p.soft)
                                .text_color(tone_color(tone, &p))
                                .child(SharedString::from(state)),
                        )
                        .when_some(delegation.branch, |this, branch| {
                            this.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(crate::MONO_FONT)
                                    .text_size(px(11.))
                                    .text_color(p.faint)
                                    .child(SharedString::from(branch)),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    fn delegate_row(
        &self,
        delegate: &Session,
        now: SystemTime,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.p;
        let zh = self.zh;
        let (text, tone) = state_text(delegate, zh, now);
        let color = tone_color(tone, &p);
        let id = delegate.id.clone();
        let row_focus = self.control_focus(&format!("delegate-{id}"), cx);
        let open = id.clone();
        let key_open = id.clone();
        let stop = id.clone();
        let stopping = self.overview.stopping.contains(&id);
        let failed = self.overview.stop_failed.get(&id).cloned();
        let delegation = delegate.delegation.as_ref();
        let can_stop = delegation.is_some_and(|d| active(&d.state));
        let tip = [
            Some(delegate.title.clone()),
            delegation.and_then(|d| d.branch.clone()).map(|b| {
                if zh {
                    format!("分支：{b}")
                } else {
                    format!("Branch: {b}")
                }
            }),
            delegation.and_then(|d| d.outcome.clone()),
            failed.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
        div()
            .id(SharedString::from(format!("delegate-{id}")))
            .accessibility_id(format!("delegate-{id}"))
            .role(Role::Button)
            .aria_label(format!("{} · {}", delegate.title, state_text(delegate, zh, now).0))
            .h(px(28.))
            .px(px(4.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .track_focus(&row_focus)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .hover(move |s| s.bg(p.fill_hover))
            .active(move |s| s.bg(p.fill_selected))
            .focus_visible(move |s| s.border_2().border_color(p.primary))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "space" | "enter") {
                    if let Some(on_open) = this.on_open.clone() {
                        on_open(key_open.clone(), window, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .tooltip(move |window, cx| crate::tooltip(SharedString::from(tip.clone()), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(on_open) = this.on_open.clone() {
                    on_open(open.clone(), window, cx);
                }
            }))
            .child(tile(&delegate.provider, 16., &p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(p.text)
                    .child(SharedString::from(delegate.title.clone())),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(if failed.is_some() {
                        rgb(0xff6961).into()
                    } else {
                        color
                    })
                    .child(SharedString::from(if failed.is_some() {
                        (if zh { "停止失败" } else { "Stop failed" }).to_owned()
                    } else {
                        text
                    })),
            )
            .when(can_stop, |this| {
                let stop_focus = self.control_focus(&format!("delegate-stop-{id}"), cx);
                this.child(
                    div()
                        .id(SharedString::from(format!("delegate-stop-{id}")))
                        .flex_none()
                        .px(px(6.))
                        .rounded(px(5.))
                        .track_focus(&stop_focus)
                        .focusable()
                        .tab_stop(true)
                        .bg(p.control)
                        .text_size(px(11.5))
                        .text_color(p.text)
                        .when(!stopping, |this| this.cursor_pointer())
                        .active(move |s| s.bg(p.fill_selected))
                        .focus_visible(move |s| s.border_2().border_color(p.primary))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !this.overview.stopping.contains(&stop) {
                                this.stop_delegate(stop.clone(), cx);
                            }
                        }))
                        .child(if stopping {
                            if zh { "停止中…" } else { "Stopping…" }
                        } else if zh {
                            "停止"
                        } else {
                            "Stop"
                        }),
                )
            })
            .into_any_element()
    }
}

/// The navigation list follows the desktop's local-time display.  Invalid or
/// legacy timestamps remain visibly unknown rather than pretending to be now.
fn message_time(created_at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(created_at)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| "—".to_owned())
}

fn tone_color(tone: Tone, p: &Palette) -> Hsla {
    match tone {
        Tone::Need | Tone::Quiet => rgb(0xf5a524).into(),
        Tone::Fail => rgb(0xff6961).into(),
        Tone::Run => p.running,
        Tone::Done => p.muted,
    }
}

/// A section's head; the first section of a docked card carries the collapse button.
fn section_head(
    label: &'static str,
    count: Option<String>,
    collapse: bool,
    p: &Palette,
    cx: &mut Context<ChatView>,
) -> Div {
    let p = *p;
    div()
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.muted)
                .child(label),
        )
        .child(div().flex_1())
        .when_some(count, |this, count| {
            this.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(p.faint)
                    .child(SharedString::from(count)),
            )
        })
        .when(collapse, |this| {
            this.child(
                div()
                    .id("overview-collapse")
                    .size(px(20.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .on_click(cx.listener(|_, _, _, cx| {
                        COLLAPSED.store(true, Ordering::Relaxed);
                        cx.notify();
                    }))
                    .child(icon("minimize-2", 12., p.muted)),
            )
        })
}

/// One 变更 row: icon, label, files, `+added −removed` (U+2212, as the review panel).
fn change_row(
    name: &str,
    label: &'static str,
    files: usize,
    stat: Option<Stat>,
    p: &Palette,
    zh: bool,
) -> Div {
    let p = *p;
    let files = if zh {
        format!("{files} 个文件")
    } else {
        format!("{files} {}", if files == 1 { "file" } else { "files" })
    };
    div()
        .h(px(28.))
        .px(px(4.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(icon(name, 13., p.muted))
        .child(
            div()
                .flex_1()
                .text_size(px(12.5))
                .text_color(p.text)
                .child(label),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(p.muted)
                .child(SharedString::from(files)),
        )
        .when_some(stat, |this, stat| {
            this.child(
                div()
                    .text_size(px(11.5))
                    .text_color(if stat.added > 0 {
                        rgb(0x3fb950).into()
                    } else {
                        p.faint
                    })
                    .child(SharedString::from(format!("+{}", stat.added))),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(if stat.removed > 0 {
                        rgb(0xff6961).into()
                    } else {
                        p.faint
                    })
                    .child(SharedString::from(format!("−{}", stat.removed))),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::{Tone, active, docked, groups, progress_counts, state_text, turn_changes, turn_review, workspace_file_count};
    use std::time::{Duration, UNIX_EPOCH};
    use threadterm_client::protocol::{ChatItem, Session};

    fn delegate(id: &str, state: &str, created: &str, quiet: Option<&str>) -> Session {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "provider": "codex", "mode": "chat", "status": "running", "createdAt": created, "updatedAt": created,
            "delegation": {"id": format!("d-{id}"), "parentSessionId": "parent", "state": state, "lastActivityAt": quiet},
        }))
        .unwrap()
    }

    fn item(value: serde_json::Value) -> ChatItem {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn groups_follow_the_agreed_order() {
        let list = vec![
            delegate("run", "running", "2026-11-27T10:00:00Z", None),
            delegate("done", "completed", "2026-11-27T09:00:00Z", None),
            delegate(
                "quiet",
                "running",
                "2026-11-27T10:01:00Z",
                Some("2026-11-27T10:02:00Z"),
            ),
            delegate("needs", "awaiting_user", "2026-11-27T10:03:00Z", None),
            delegate("fail", "failed", "2026-11-27T09:30:00Z", None),
            delegate("stop", "cancel_failed", "2026-11-27T09:31:00Z", None),
            delegate("start", "starting", "2026-11-27T10:04:00Z", None),
        ];
        let g = groups(&list);
        let ids: Vec<&str> = g.active.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["needs", "quiet", "stop", "run", "start"]);
        assert_eq!(g.finished.len(), 2);
        assert_eq!(g.badge, 2);
        assert_eq!(g.failed_finished, 1);
        assert_eq!(
            progress_counts(&g),
            super::ProgressCounts {
                decisions: 1,
                delivered: 1,
                failed: 2,
                running: 3,
            }
        );
        assert!(active("cancel_failed") && !active("completed"));
    }

    #[test]
    fn state_words_prefer_the_runtime_quiet() {
        let now = UNIX_EPOCH + Duration::from_secs(1_795_000_000);
        let started = "2026-11-18T00:00:00Z";
        let (text, tone) = state_text(&delegate("q", "running", started, Some(started)), true, now);
        assert_eq!(tone, Tone::Quiet);
        assert!(text.starts_with("无活动 "), "{text}");
        let (text, tone) = state_text(&delegate("r", "running", started, None), false, now);
        assert_eq!(tone, Tone::Run);
        assert!(text.starts_with("Running · "), "{text}");
        assert_eq!(
            state_text(&delegate("n", "awaiting_user", started, None), true, now),
            ("待你决定".to_owned(), Tone::Need)
        );
    }

    #[test]
    fn turn_change_is_previous_once_a_later_turn_starts() {
        let review = serde_json::json!({"from": "a", "to": "b", "fileCount": 3});
        let mut items = vec![
            item(serde_json::json!({"id": "u1", "role": "user", "turnId": "t1", "parts": []})),
            item(
                serde_json::json!({"id": "a1", "role": "assistant", "turnId": "t1", "parts": [], "turnReview": review}),
            ),
        ];
        assert_eq!(turn_changes(&items, None), Some((3, false)));
        items.push(item(
            serde_json::json!({"id": "u2", "role": "user", "turnId": "t2", "parts": []}),
        ));
        assert_eq!(turn_changes(&items, None), Some((3, true)));
        assert_eq!(turn_changes(&items, Some("t1")), Some((3, false)));
        assert_eq!(turn_changes(&items[..1], None), None);
        let (captured, previous) = turn_review(&items, Some("t1")).expect("captured turn range");
        assert_eq!((captured.from.as_str(), captured.to.as_str(), previous), ("a", "b", false));
    }

    #[test]
    fn workspace_count_is_distinct_across_all_worktree_groups_and_renames() {
        let status = serde_json::json!({"changes": [
            {"path": "staged.rs", "indexStatus": "M", "worktreeStatus": " "},
            {"path": "both.rs", "indexStatus": "M", "worktreeStatus": "M"},
            {"path": "new.rs", "untracked": true},
            {"path": "conflict.rs", "indexStatus": "U", "worktreeStatus": "U"},
            {"path": "renamed.rs", "originalPath": "old.rs", "indexStatus": "R", "worktreeStatus": " "},
            {"path": "both.rs", "indexStatus": " ", "worktreeStatus": "M"}
        ]});
        assert_eq!(workspace_file_count(&status), 5, "a rename and staged/unstaged overlap count once");
    }

    #[test]
    fn docks_only_when_the_gutter_fits_the_card() {
        assert!(!docked(1176.));
        assert!(!docked(1563.));
        assert!(docked(1564.));
        assert!(!docked(0.));
    }
}

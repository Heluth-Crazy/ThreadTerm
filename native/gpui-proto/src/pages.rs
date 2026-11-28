use futures::StreamExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use serde_json::{Value, json};
use threadterm_client::protocol::{ChatItem, InboxItem, ProviderCapability, Session};

use crate::palette::Palette;
use crate::shell::Shell;
use crate::store::{LeaseState, Store, StoreEvent, operation_id};
use crate::turns::Approval;
use crate::{icon, tile};

pub(crate) fn section(title: &str, p: Palette) -> Div {
    div()
        .flex_none()
        .mt(px(26.))
        .mb(px(8.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.faint)
        .child(SharedString::from(title.to_owned()))
}

pub(crate) fn row(p: Palette) -> Div {
    div()
        .flex_none()
        .min_h(px(48.))
        .px(px(14.))
        .py(px(8.))
        .flex()
        .items_center()
        .gap(px(12.))
        .border_b_1()
        .border_color(p.border)
}

pub(crate) fn labels(title: &str, detail: Option<&str>, p: Palette) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(13.))
                .text_color(p.text)
                .child(SharedString::from(title.to_owned())),
        )
        .when_some(detail.map(str::to_owned), |this, detail| {
            this.child(
                div()
                    .text_size(px(11.5))
                    .text_color(p.muted)
                    .child(SharedString::from(detail)),
            )
        })
}

fn notice_menu_item(id: String, label: &str, p: Palette) -> Stateful<Div> {
    div()
        .id(SharedString::from(id.clone()))
        .accessibility_id(id)
        .role(Role::MenuItem)
        .tab_stop(true)
        .h(px(30.))
        .px(px(8.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .text_size(px(12.))
        .text_color(p.text)
        .cursor_pointer()
        .hover(move |surface| surface.bg(p.fill_hover))
        .child(label.to_owned())
}

#[derive(Clone, Copy, PartialEq)]
enum Picker {
    Agent,
    Project,
}

#[derive(Clone)]
enum Decision {
    Loading,
    Missing,
    Ready {
        approval: Approval,
        runtime_owned: bool,
    },
}

#[derive(Clone)]
enum DecisionAction {
    Approve(String),
    Answer(Value),
}

#[derive(Clone)]
struct PendingDecision {
    item_id: String,
    session_id: String,
    turn_id: String,
    approval_id: String,
    action: DecisionAction,
}

#[derive(Clone)]
struct Goal {
    parent: Session,
    children: Vec<Session>,
    decisions: Vec<InboxItem>,
    notices: Vec<InboxItem>,
    acceptances: Vec<Session>,
    processed: usize,
}

#[derive(Clone)]
struct Other {
    session: Session,
    decisions: Vec<InboxItem>,
    notices: Vec<InboxItem>,
}

#[derive(Clone)]
struct GoalSubmission {
    project: String,
    provider: String,
    text: String,
    create: String,
    send: String,
}

impl GoalSubmission {
    fn matches(&self, project: &str, provider: &str, text: &str) -> bool {
        self.project == project && self.provider == provider && self.text == text
    }
}

const SUPERVISION_SAMPLE_LIMIT: usize = 80;
const SUPERVISION_CONCURRENCY: usize = 4;
const SUPERVISION_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SupervisionSettings {
    enabled: bool,
    range_minutes: i64,
    threshold: u32,
}

impl Default for SupervisionSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            range_minutes: 15,
            threshold: 3,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct SupervisionObservation {
    idle_since_ms: i64,
    checks: u32,
    signature: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SupervisionAlert {
    idle_since_ms: i64,
    checks: u32,
}

#[derive(Default)]
pub(crate) struct SupervisionMonitor {
    config: SupervisionSettings,
    observations: HashMap<String, SupervisionObservation>,
    alerts: HashMap<String, SupervisionAlert>,
    generation: u64,
    task: Option<Task<()>>,
}

impl SupervisionMonitor {
    fn alert(&self, session_id: &str) -> Option<SupervisionAlert> {
        self.alerts.get(session_id).copied()
    }
}

#[derive(Debug)]
struct SupervisionSample {
    id: String,
    signature: Option<String>,
    failed: bool,
}

fn parse_supervision(value: Option<&Value>) -> SupervisionSettings {
    let default = SupervisionSettings::default();
    let Some(value) = value.and_then(Value::as_object) else {
        return default;
    };
    let range_minutes = value
        .get("rangeMinutes")
        .and_then(Value::as_i64)
        .filter(|value| (5..=60).contains(value))
        .unwrap_or(default.range_minutes);
    let threshold = value
        .get("threshold")
        .and_then(Value::as_u64)
        .filter(|value| (1..=8).contains(value))
        .map(|value| value as u32)
        .unwrap_or(default.threshold);
    SupervisionSettings {
        enabled: value.get("enabled").and_then(Value::as_bool) == Some(true),
        range_minutes,
        threshold,
    }
}

fn supervision_eligible(session: &Session) -> bool {
    !session.read_only
        && !session.archived
        && matches!(
            session.status.as_str(),
            "starting" | "running" | "idle" | "waiting"
        )
}

fn advance_supervision(
    previous: Option<&SupervisionObservation>,
    signature: Option<&str>,
    now_ms: i64,
    settings: SupervisionSettings,
    failed: bool,
) -> (SupervisionObservation, Option<SupervisionAlert>) {
    let baseline = || SupervisionObservation {
        idle_since_ms: now_ms,
        checks: 0,
        signature: signature.map(str::to_owned),
    };
    let Some(previous) = previous else {
        return (baseline(), None);
    };
    if failed || previous.signature.is_none() || previous.signature.as_deref() != signature {
        return (baseline(), None);
    }
    if now_ms.saturating_sub(previous.idle_since_ms) < settings.range_minutes * 60_000 {
        return (previous.clone(), None);
    }
    let next = SupervisionObservation {
        checks: previous.checks.saturating_add(1),
        ..previous.clone()
    };
    let alert = (next.checks >= settings.threshold).then_some(SupervisionAlert {
        idle_since_ms: next.idle_since_ms,
        checks: next.checks,
    });
    (next, alert)
}

fn supervision_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

fn supervision_signature(chat: bool, value: &Value) -> Option<String> {
    if chat {
        let items = value.as_array()?;
        return match items.last() {
            Some(item) => {
                let encoded = serde_json::to_vec(item).ok()?;
                let mut hasher = DefaultHasher::new();
                encoded.hash(&mut hasher);
                Some(format!("chat:{:016x}", hasher.finish()))
            }
            None => Some("chat:empty".into()),
        };
    }
    let cursor = value.get("nextCursor")?.as_i64()?;
    let data = value.get("data")?.as_str()?;
    Some(format!("term:{cursor}:{data}"))
}

/// Reconcile the per-window monitor with the latest runtime snapshot.
/// Disabled means no task and therefore no minute timer or sampling work.
pub(crate) fn sync_supervision(store: &mut Store, cx: &mut Context<Store>) {
    let config = parse_supervision(store.settings.extra.get("supervision"));
    if !config.enabled {
        if store.supervision.config.enabled {
            store.supervision = SupervisionMonitor::default();
        }
        return;
    }
    let valid: HashSet<_> = store
        .sessions
        .iter()
        .filter(|session| {
            supervision_eligible(session) && store.page_visibility(session) == "active"
        })
        .map(|session| session.id.clone())
        .collect();
    store
        .supervision
        .observations
        .retain(|id, _| valid.contains(id));
    store.supervision.alerts.retain(|id, _| valid.contains(id));

    if store.supervision.config == config && store.supervision.task.is_some() {
        return;
    }
    store.supervision.generation = store.supervision.generation.wrapping_add(1);
    store.supervision.task.take();
    store.supervision.config = config;
    let generation = store.supervision.generation;
    store.supervision.task = Some(cx.spawn(async move |this, cx| {
        loop {
            let reads = match this.update(cx, |store, _| {
                if store.supervision.generation != generation
                    || store.supervision.config != config
                    || !store.supervision.config.enabled
                {
                    return None;
                }
                Some(
                    store
                        .sessions
                        .iter()
                        .filter(|session| {
                            supervision_eligible(session)
                                && store.page_visibility(session) == "active"
                        })
                        .take(SUPERVISION_SAMPLE_LIMIT)
                        .map(|session| {
                            let id = session.id.clone();
                            let chat = session.mode == "chat";
                            let (method, params) = if chat {
                                // A bounded transcript tail is read-only; chat.snapshot acknowledges replies.
                                ("chat.read", json!({"sessionId": id, "limit": 1}))
                            } else {
                                (
                                    "terminal.read",
                                    json!({"sessionId": id, "limit": 1, "tail": true}),
                                )
                            };
                            let request = store.request(method, params);
                            async move {
                                let signature = request
                                    .await
                                    .ok()
                                    .and_then(|value| supervision_signature(chat, &value));
                                SupervisionSample {
                                    id,
                                    failed: signature.is_none(),
                                    signature,
                                }
                            }
                        })
                        .collect::<Vec<_>>(),
                )
            }) {
                Ok(Some(reads)) => reads,
                _ => return,
            };

            let samples = futures::stream::iter(reads)
                .buffer_unordered(SUPERVISION_CONCURRENCY)
                .collect::<Vec<_>>()
                .await;
            let applied = this
                .update(cx, |store, cx| {
                    if store.supervision.generation != generation
                        || store.supervision.config != config
                        || !store.supervision.config.enabled
                    {
                        return false;
                    }
                    let valid: HashSet<_> = store
                        .sessions
                        .iter()
                        .filter(|session| {
                            supervision_eligible(session)
                                && store.page_visibility(session) == "active"
                        })
                        .map(|session| session.id.clone())
                        .collect();
                    let now_ms = supervision_now_ms();
                    let mut alerts = HashMap::new();
                    let mut seen = HashSet::new();
                    for sample in samples {
                        if !valid.contains(&sample.id) {
                            continue;
                        }
                        seen.insert(sample.id.clone());
                        let (next, alert) = advance_supervision(
                            store.supervision.observations.get(&sample.id),
                            sample.signature.as_deref(),
                            now_ms,
                            config,
                            sample.failed,
                        );
                        store
                            .supervision
                            .observations
                            .insert(sample.id.clone(), next);
                        if !sample.failed
                            && let Some(alert) = alert
                        {
                            alerts.insert(sample.id, alert);
                        }
                    }
                    // This also forgets eligible rows beyond the deliberate 80-session cap,
                    // matching the renderer hook's `valid && seen` reconciliation.
                    store
                        .supervision
                        .observations
                        .retain(|id, _| valid.contains(id) && seen.contains(id));
                    store.supervision.alerts = alerts;
                    cx.emit(StoreEvent::Changed);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !applied {
                return;
            }
            cx.background_executor().timer(SUPERVISION_INTERVAL).await;
        }
    }));
}

pub struct InboxPage {
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    goal: Entity<TextareaState>,
    picker_focus: FocusHandle,
    goal_project: Option<String>,
    goal_provider: Option<String>,
    picker: Option<Picker>,
    goal_busy: bool,
    goal_submission: Option<GoalSubmission>,
    goal_issue: Option<String>,
    send_back: Option<Session>,
    send_back_note: Entity<InputState>,
    created_goal_ids: HashSet<String>,
    ordered_ids: Vec<String>,
    goal_order: Vec<String>,
    pending_ids: Vec<String>,
    decisions: HashMap<String, Decision>,
    question_picks: HashMap<(String, String), Vec<String>>,
    pending_decision: Option<PendingDecision>,
    decision_busy: Option<String>,
    decision_session: Option<String>,
    failures: HashMap<String, String>,
    rules_open: bool,
    rules_revision: i64,
    rules_enabled: bool,
    rules_minutes: i64,
    rules_threshold: i64,
    rules_saving: bool,
    rules_issue: Option<String>,
    notice_menu: Option<String>,
    notice_detail: Option<InboxItem>,
    _subscriptions: Vec<Subscription>,
}

impl InboxPage {
    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let zh = store.read(cx).zh();
        let goal = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 2)
                .submit_on_enter(false)
                .placeholder(if zh {
                    "交代一个新目标…"
                } else {
                    "Describe a goal for a main agent…"
                })
        });
        let send_back_note = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if zh {
                "说明需要补充或修改的内容…"
            } else {
                "Describe what should change…"
            })
        });
        let input = cx.subscribe_in(&goal, window, |_, field, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                let text = field.read(cx).value();
                if let Some(limit) = crate::new_session::limited_input(&text, 2000) {
                    let limit = limit.to_owned();
                    field.update(cx, |input, cx| input.set_value(limit, window, cx));
                }
                cx.notify();
            }
        });
        let send_back_input = cx.subscribe_in(
            &send_back_note,
            window,
            |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let changed = cx.subscribe(&store, |page, _, event: &StoreEvent, cx| {
            if matches!(
                event,
                StoreEvent::Ready | StoreEvent::Changed | StoreEvent::Lease(_)
            ) {
                page.sync_decisions(cx);
                page.dispatch_pending(cx);
                cx.notify();
            }
        });
        let release_store = store.clone();
        let release = cx.on_release(move |page, cx| {
            if let Some(session_id) = page.decision_session.take() {
                release_store.update(cx, |store, cx| store.release(&session_id, cx));
            }
        });
        let rules = parse_supervision(store.read(cx).settings.extra.get("supervision"));
        let goal_project = store.read(cx).projects.first().map(|p| p.id.clone());
        let goal_provider = first_ready_provider(&store.read(cx).providers);
        let mut page = Self {
            store,
            shell,
            p,
            goal,
            picker_focus: cx.focus_handle(),
            goal_project,
            goal_provider,
            picker: None,
            goal_busy: false,
            goal_submission: None,
            goal_issue: None,
            send_back: None,
            send_back_note,
            created_goal_ids: HashSet::new(),
            ordered_ids: Vec::new(),
            goal_order: Vec::new(),
            pending_ids: Vec::new(),
            decisions: HashMap::new(),
            question_picks: HashMap::new(),
            pending_decision: None,
            decision_busy: None,
            decision_session: None,
            failures: HashMap::new(),
            rules_open: false,
            rules_revision: 0,
            rules_enabled: rules.enabled,
            rules_minutes: rules.range_minutes,
            rules_threshold: i64::from(rules.threshold),
            rules_saving: false,
            rules_issue: None,
            notice_menu: None,
            notice_detail: None,
            _subscriptions: vec![input, send_back_input, changed, release],
        };
        page.sync_decisions(cx);
        page
    }

    fn sync_decisions(&mut self, cx: &mut Context<Self>) {
        let items: Vec<_> = self
            .store
            .read(cx)
            .inbox_items
            .iter()
            .filter(|item| item.kind == "approval" && self.store.read(cx).needs_attention(item))
            .cloned()
            .collect();
        let live: HashSet<_> = items.iter().map(|item| item.id.clone()).collect();
        self.decisions.retain(|id, _| live.contains(id));
        if self
            .pending_decision
            .as_ref()
            .is_some_and(|pending| !live.contains(&pending.item_id))
        {
            if let Some(pending) = self.pending_decision.take() {
                self.store
                    .update(cx, |store, cx| store.release(&pending.session_id, cx));
            }
            self.decision_busy = None;
            self.decision_session = None;
        }
        for item in items {
            if matches!(
                self.decisions.get(&item.id),
                Some(Decision::Loading | Decision::Ready { .. })
            ) {
                continue;
            }
            self.decisions.insert(item.id.clone(), Decision::Loading);
            let request = self.store.read(cx).request(
                "chat.read",
                json!({"sessionId": item.session_id, "limit": 2000}),
            );
            let zh = self.store.read(cx).zh();
            cx.spawn(async move |this, cx| {
                let decision = request
                    .await
                    .ok()
                    .and_then(|value| serde_json::from_value::<Vec<ChatItem>>(value).ok())
                    .and_then(|items| exact_pending_approval(&items, &item, zh))
                    .map(|(approval, runtime_owned)| Decision::Ready {
                        approval,
                        runtime_owned,
                    })
                    .unwrap_or(Decision::Missing);
                let _ = this.update(cx, |page, cx| {
                    if page.store.read(cx).inbox_items.iter().any(|candidate| {
                        candidate.id == item.id && page.store.read(cx).needs_attention(candidate)
                    }) {
                        page.decisions.insert(item.id, decision);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn send_goal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.goal_busy {
            return;
        }
        let text = self.goal.read(cx).value().trim().to_owned();
        let store = self.store.read(cx);
        let project = self
            .goal_project
            .as_ref()
            .and_then(|id| store.projects.iter().find(|p| &p.id == id))
            .cloned();
        let provider = self
            .goal_provider
            .as_ref()
            .and_then(|id| store.providers.iter().find(|p| &p.id == id))
            .cloned();
        let (Some(project), Some(provider)) = (project, provider) else {
            self.goal_issue = Some(if self.store.read(cx).zh() {
                "请选择可用的 Agent 和项目".into()
            } else {
                "Choose an available agent and project.".into()
            });
            cx.notify();
            return;
        };
        if text.is_empty() {
            return;
        }
        // A retry after a lost create/send response must refer to the same goal.
        let submission = self
            .goal_submission
            .take()
            .filter(|last| last.matches(&project.id, &provider.id, &text))
            .unwrap_or_else(|| GoalSubmission {
                project: project.id,
                provider: provider.id,
                text: text.clone(),
                create: operation_id(),
                send: operation_id(),
            });
        self.goal_submission = Some(submission.clone());
        self.goal_busy = true;
        self.goal_issue = None;
        let request = store.request("session.create", json!({
            "cwd": project.path, "projectId": submission.project, "provider": submission.provider,
            "mode": "chat", "title": text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect::<String>(),
            "operationId": submission.create,
        }));
        let store = self.store.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result: Result<String, String> = async {
                let created = request.await.map_err(|error| error.message)?;
                let session: Session = serde_json::from_value(created).map_err(|error| error.to_string())?;
                let id = session.id;
                let _ = this.update(cx, |page, cx| {
                    page.created_goal_ids.insert(id.clone());
                    page.store.update(cx, |store, cx| store.reload_soon(cx));
                    cx.notify();
                });
                let claim = store.read_with(cx, |store, _| {
                    store.request("session.claim", json!({"sessionId": id}))
                }).await.map_err(|error| error.message)?;
                let epoch = claim["leaseEpoch"].as_i64().ok_or_else(|| "Missing lease epoch".to_owned())?;
                let outcome = async {
                    store.read_with(cx, |store, _| store.request("chat.connect", json!({
                        "sessionId": id, "leaseEpoch": epoch, "operationId": operation_id(),
                    }))).await?;
                    store.read_with(cx, |store, _| store.request("chat.send", json!({
                        "sessionId": id, "text": text, "leaseEpoch": epoch, "operationId": submission.send,
                    }))).await
                }.await;
                let _ = store.read_with(cx, |store, _| {
                    store.request("session.release", json!({"sessionId": id, "leaseEpoch": epoch}))
                }).await;
                outcome.map_err(|error| error.message)?;
                Ok(id)
            }.await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.goal_busy = false;
                match result {
                    Ok(id) => {
                        page.goal_submission = None;
                        page.created_goal_ids.insert(id);
                        if page.goal.read(cx).value().trim() == text {
                            page.goal.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        page.store.update(cx, |store, cx| store.reload_soon(cx));
                    }
                    Err(error) => page.goal_issue = Some(error),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn begin_decision(
        &mut self,
        item_id: String,
        session_id: String,
        approval: Approval,
        action: DecisionAction,
        cx: &mut Context<Self>,
    ) {
        if self.decision_busy.is_some() {
            return;
        }
        let Some(turn_id) = approval.turn_id else {
            self.failures.insert(
                item_id,
                if self.store.read(cx).zh() {
                    "请求缺少回合标识，请在会话中处理。".into()
                } else {
                    "This request has no turn identity. Open the session to handle it.".into()
                },
            );
            cx.notify();
            return;
        };
        self.decision_busy = Some(item_id.clone());
        self.decision_session = Some(session_id.clone());
        self.failures.remove(&item_id);
        self.pending_decision = Some(PendingDecision {
            item_id,
            session_id: session_id.clone(),
            turn_id,
            approval_id: approval.approval_id,
            action,
        });
        self.store
            .update(cx, |store, cx| store.acquire(&session_id, cx));
        self.dispatch_pending(cx);
        cx.notify();
    }

    fn dispatch_pending(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_decision.clone() else {
            return;
        };
        let Some(epoch) = self.store.read(cx).epoch(&pending.session_id) else {
            if matches!(
                self.store.read(cx).lease(&pending.session_id),
                Some(LeaseState::Busy | LeaseState::Lost(_))
            ) {
                self.pending_decision = None;
                self.decision_busy = None;
                self.decision_session = None;
                self.failures.insert(
                    pending.item_id,
                    if self.store.read(cx).zh() {
                        "另一个窗口正在处理此会话。".into()
                    } else {
                        "Another window controls this session.".into()
                    },
                );
                self.store
                    .update(cx, |store, cx| store.release(&pending.session_id, cx));
                cx.notify();
            }
            return;
        };
        self.pending_decision = None;
        let (method, mut params) = match pending.action {
            DecisionAction::Approve(choice) => ("chat.approve", json!({"choiceId":choice})),
            DecisionAction::Answer(response) => ("chat.answer", json!({"response":response})),
        };
        params["sessionId"] = json!(pending.session_id);
        params["turnId"] = json!(pending.turn_id);
        params["approvalId"] = json!(pending.approval_id);
        params["leaseEpoch"] = json!(epoch);
        params["operationId"] = json!(operation_id());
        let request = self.store.read(cx).request(method, params);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let result = request.await;
            store.update(cx, |store, cx| store.release(&pending.session_id, cx));
            let _ = this.update(cx, |page, cx| {
                page.decision_busy = None;
                page.decision_session = None;
                if let Err(error) = result {
                    page.failures.insert(pending.item_id.clone(), error.message);
                } else {
                    page.decisions.remove(&pending.item_id);
                    page.store.update(cx, |store, cx| store.reload_soon(cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn decide_delegation(
        &mut self,
        child: &Session,
        decision: &'static str,
        note: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(delegation) = child.delegation.as_ref() else {
            return;
        };
        let id = child.id.clone();
        self.decision_busy = Some(id.clone());
        let mut params =
            json!({"delegationId":delegation.id,"decision":decision,"operationId":operation_id()});
        if let Some(note) = note {
            params["note"] = json!(note);
        }
        let request = self.store.read(cx).request("delegation.decide", params);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |page, cx| {
                page.decision_busy = None;
                if let Err(error) = result {
                    page.failures.insert(id, error.message);
                } else {
                    if decision == "send_back" {
                        page.send_back = None;
                    }
                    page.store.update(cx, |store, cx| store.reload_soon(cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_rules(&mut self, cx: &mut Context<Self>) {
        let config = parse_supervision(self.store.read(cx).settings.extra.get("supervision"));
        self.rules_revision = self.store.read(cx).settings.revision;
        self.rules_enabled = config.enabled;
        self.rules_minutes = config.range_minutes;
        self.rules_threshold = i64::from(config.threshold);
        self.rules_issue = None;
        self.rules_open = true;
        cx.notify();
    }

    fn close_rules(&mut self, cx: &mut Context<Self>) {
        if self.rules_saving {
            return;
        }
        self.rules_open = false;
        self.rules_issue = None;
        cx.notify();
    }

    fn save_rules(&mut self, cx: &mut Context<Self>) {
        if self.rules_saving {
            return;
        }
        self.rules_saving = true;
        self.rules_issue = None;
        let request = self.store.read(cx).update_settings(
            json!({
                "supervision": {
                    "enabled": self.rules_enabled,
                    "rangeMinutes": self.rules_minutes,
                    "threshold": self.rules_threshold,
                }
            }),
            self.rules_revision,
        );
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |page, cx| {
                page.rules_saving = false;
                match result {
                    Ok(_) => {
                        page.rules_open = false;
                        page.store.update(cx, |store, cx| store.reload_soon(cx));
                    }
                    Err(error) => page.rules_issue = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for InboxPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let store = self.store.read(cx);
        let zh = store.zh();
        if self.goal_provider.as_deref().is_none_or(|id| {
            !store.providers.iter().any(|v| {
                v.id == id && v.chat && crate::new_session::availability(v, zh).1 == "ready"
            })
        }) {
            self.goal_provider = first_ready_provider(&store.providers);
        }
        if self
            .goal_project
            .as_deref()
            .is_none_or(|id| !store.projects.iter().any(|p| p.id == id))
        {
            self.goal_project = store.projects.first().map(|p| p.id.clone());
        }
        let mut current: Vec<_> = store
            .inbox_items
            .iter()
            .filter(|item| store.needs_attention(item))
            .cloned()
            .collect();
        current.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let sessions: Vec<_> = store
            .sessions
            .iter()
            .filter_map(|session| {
                let visibility = store.page_visibility(session);
                if visibility == "removed" {
                    return None;
                }
                let mut session = session.clone();
                session.archived = visibility == "archived";
                Some(session)
            })
            .collect();
        let projects = store.projects.clone();
        let providers = store.providers.clone();
        let (mut goals, mut others) = build_workbench(
            &sessions,
            &current,
            &store.inbox_receipts.accepted_delegations,
            &self.created_goal_ids,
        );
        let pending_total = store.pending_work_count();
        let mut current_ids: Vec<_> = current.iter().map(|item| item.id.clone()).collect();
        let acceptance_key = |s: &Session| format!("acceptance:{}", s.id);
        let goal_key = |s: &Session| format!("goal:{}", s.id);
        for goal in &goals {
            current_ids.extend(goal.acceptances.iter().map(acceptance_key));
            if goal.decisions.is_empty() && goal.notices.is_empty() && goal.acceptances.is_empty() {
                current_ids.push(goal_key(&goal.parent));
            }
        }
        stabilize_inbox_order(&mut self.ordered_ids, &mut self.pending_ids, &current_ids);
        let order: HashMap<_, _> = self
            .ordered_ids
            .iter()
            .enumerate()
            .map(|(rank, id)| (id.as_str(), rank))
            .collect();
        let rank = |i: &InboxItem| order.get(i.id.as_str()).copied().unwrap_or(usize::MAX);
        let keep = |items: &mut Vec<InboxItem>| {
            items.retain(|item| order.contains_key(item.id.as_str()));
            items.sort_by_key(rank);
        };
        for goal in &mut goals {
            keep(&mut goal.decisions);
            keep(&mut goal.notices);
            goal.acceptances
                .retain(|s| order.contains_key(acceptance_key(s).as_str()));
            goal.acceptances
                .sort_by_key(|s| order[acceptance_key(s).as_str()]);
        }
        goals.retain(|g| {
            !g.decisions.is_empty()
                || !g.notices.is_empty()
                || !g.acceptances.is_empty()
                || order.contains_key(goal_key(&g.parent).as_str())
                || self.created_goal_ids.contains(&g.parent.id)
        });
        self.goal_order
            .retain(|id| goals.iter().any(|g| &g.parent.id == id));
        for goal in &goals {
            if !self.goal_order.contains(&goal.parent.id) {
                self.goal_order.push(goal.parent.id.clone());
            }
        }
        goals.sort_by_key(|g| self.goal_order.iter().position(|id| id == &g.parent.id));
        for group in &mut others {
            keep(&mut group.decisions);
            keep(&mut group.notices);
        }
        others.retain(|g| !g.decisions.is_empty() || !g.notices.is_empty());
        others.sort_by_key(|g| {
            g.decisions
                .iter()
                .chain(&g.notices)
                .map(rank)
                .min()
                .unwrap_or(usize::MAX)
        });
        let model = (goals, others);
        let new_count = self.pending_ids.len();
        // Runtime stalls and local-only supervision reminders deliberately live below the
        // workbench rows. They never enter `current_ids` or `pending_total`, so neither a
        // reminder nor a minute poll can move a decision under the pointer or inflate the badge.
        let stalls: Vec<_> = store
            .inbox_items
            .iter()
            .filter(|item| item.kind == "stalled" && !item.read)
            .filter(|item| {
                store
                    .session(&item.session_id)
                    .is_none_or(|session| store.page_visibility(session) != "removed")
            })
            .cloned()
            .collect();
        let reminders: Vec<_> = store
            .sessions
            .iter()
            .filter_map(|session| {
                store
                    .supervision
                    .alert(&session.id)
                    .map(|alert| (session.clone(), alert))
            })
            .collect();

        let mut content = div()
            .w(px(800.))
            .max_w_full()
            .pt(px(11.))
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(self.header(pending_total, new_count, zh, cx))
            .when(!projects.is_empty(), |wrap| {
                wrap.child(self.goal_composer(&projects, &providers, zh, cx))
            });
        if pending_total == 0 {
            let running = sessions
                .iter()
                .filter(|s| {
                    s.delegation
                        .as_ref()
                        .is_some_and(|d| live_delegation(&d.state))
                })
                .count();
            content = content.child(
                div()
                    .min_h(px(74.))
                    .px(px(16.))
                    .rounded(px(10.))
                    .bg(p.control)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(24.))
                            .rounded_full()
                            .bg(p.running.opacity(0.15))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("check", 14., p.running)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(if zh {
                                "没有要你处理的事"
                            } else {
                                "Nothing needs you right now"
                            }))
                            .child(div().text_size(px(12.)).text_color(p.muted).child(
                                if running > 0 {
                                    if zh {
                                        format!("主 Agent 正在推进 {running} 个子任务。")
                                    } else {
                                        format!("Main agents are working on {running} subtasks.")
                                    }
                                } else if zh {
                                    "目标推进时，要你决定或验收的事会出现在这里。".into()
                                } else {
                                    "Decisions and finished subtasks appear here as goals progress."
                                        .into()
                                },
                            )),
                    ),
            );
        }
        for goal in model.0 {
            content = content.child(self.goal_section(goal, zh, window, cx));
        }
        if !model.1.is_empty() {
            let mut rows = div().flex().flex_col();
            for (index, group) in model.1.into_iter().enumerate() {
                rows = rows.child(self.other_group(group, index > 0, zh, cx));
            }
            content = content.child(
                div()
                    .mb(px(10.))
                    .child(
                        div()
                            .h(px(30.))
                            .px(px(2.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(icon("inbox", 16., p.muted))
                            .child(if zh { "其他会话" } else { "Other sessions" }),
                    )
                    .child(
                        rows.ml(px(31.))
                            .rounded(px(12.))
                            .bg(if p.dark { p.raised } else { p.control })
                            .border_1()
                            .border_color(p.border)
                            .overflow_hidden(),
                    ),
            );
        }
        for item in stalls {
            let session = sessions
                .iter()
                .find(|session| session.id == item.session_id)
                .cloned();
            content = content.child(self.stalled_note(item, session, zh, cx));
        }
        for (session, alert) in reminders {
            content = content.child(self.supervision_note(session, alert, zh, cx));
        }

        div()
            .id("inbox-page")
            .accessibility_id("inbox-page")
            .role(Role::Group)
            .aria_label(if zh { "待处理" } else { "Inbox" })
            .relative()
            .size_full()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .child(content)
            .when(self.rules_open, |root| {
                root.child(self.rules_dialog(zh, cx))
            })
            .when_some(self.send_back.clone(), |root, child| {
                root.child(self.send_back_dialog(child, zh, cx))
            })
            .when_some(self.notice_detail.clone(), |root, item| {
                root.child(self.notice_record_dialog(item, zh, cx))
            })
    }
}

impl InboxPage {
    fn notice_record_dialog(&self, item: InboxItem, zh: bool, cx: &mut Context<Self>) -> Deferred {
        let p = self.p;
        let close = cx.weak_entity();
        deferred(
            div()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000055))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(420.))
                        .p(px(16.))
                        .rounded(px(12.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .shadow_md()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text)
                                .child(if zh { "记录详情" } else { "Record details" }),
                        )
                        .child(div().text_size(px(12.)).text_color(p.muted).child(format!(
                            "{} · {}",
                            inbox_label(&item.kind, zh).0,
                            session_time(&item.created_at, zh)
                        )))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(p.text)
                                .child(item.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.muted)
                                .child(item.session_id.clone()),
                        )
                        .child(
                            div().flex().justify_end().child(
                                div()
                                    .id("notice-record-close")
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(7.))
                                    .bg(p.soft)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .on_click(move |_, _, cx| {
                                        let _ = close.update(cx, |page, cx| {
                                            page.notice_detail = None;
                                            cx.notify();
                                        });
                                    })
                                    .child(if zh { "关闭" } else { "Close" }),
                            ),
                        ),
                ),
        )
    }
    fn header(&self, pending: usize, new_count: usize, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        div()
            .h(px(30.))
            .mb(px(4.))
            .flex_none()
            .flex()
            .items_start()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("inbox-title")
                            .accessibility_id("inbox-title")
                            .role(Role::Label)
                            .aria_label(format!(
                                "{} {pending}",
                                if zh { "待处理" } else { "Inbox" }
                            ))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if zh { "待处理" } else { "Inbox" })
                            .when(pending > 0, |title| {
                                title.child(
                                    div()
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(p.faint)
                                        .child(pending.to_string()),
                                )
                            }),
                    )
                    .child(div().text_size(px(11.)).text_color(p.muted).child(if zh {
                        "只放两类事：要你决定的，要你验收的。其余的主 Agent 自己处理。"
                    } else {
                        "Only decisions and acceptance land here. The main agent handles the rest."
                    })),
            )
            .when(new_count > 0, |row| {
                row.child(
                    div()
                        .id("inbox-new-items")
                        .accessibility_id("inbox-new-items")
                        .role(Role::Button)
                        .h(px(26.))
                        .px(px(9.))
                        .rounded(px(6.))
                        .bg(p.soft)
                        .text_color(p.primary)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|page, _, _, cx| {
                            let new = std::mem::take(&mut page.pending_ids);
                            page.ordered_ids.retain(|id| !new.contains(id));
                            page.ordered_ids.splice(0..0, new);
                            cx.notify();
                        }))
                        .child(if zh {
                            format!("新增 {new_count} 项")
                        } else {
                            format!("{new_count} new")
                        }),
                )
            })
            .child(
                div()
                    .id("inbox-rules")
                    .accessibility_id("inbox-rules")
                    .role(Role::Button)
                    .aria_label(if zh { "规则" } else { "Rules" })
                    .h(px(26.))
                    .px(px(10.))
                    .ml(px(8.))
                    .rounded(px(6.))
                    .bg(if p.dark { p.raised } else { p.control })
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .on_click(cx.listener(|page, _, _, cx| page.open_rules(cx)))
                    .child(if zh { "规则" } else { "Rules" }),
            )
    }

    fn goal_composer(
        &self,
        projects: &[crate::sidebar::ProjectRow],
        providers: &[ProviderCapability],
        zh: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let provider_name = self
            .goal_provider
            .as_ref()
            .and_then(|id| providers.iter().find(|v| &v.id == id))
            .map(|v| v.name.clone())
            .unwrap_or_else(|| {
                if zh {
                    "选择 Agent".into()
                } else {
                    "Choose agent".into()
                }
            });
        let project_name = self
            .goal_project
            .as_ref()
            .and_then(|id| projects.iter().find(|v| &v.id == id))
            .map(|v| v.name.clone())
            .unwrap_or_else(|| {
                if zh {
                    "选择项目".into()
                } else {
                    "Choose project".into()
                }
            });
        let can_send = !self.goal_busy
            && !self.goal.read(cx).value().trim().is_empty()
            && self.goal_project.is_some()
            && self.goal_provider.is_some();
        div()
            .id("inbox-new-goal")
            .mb(px(8.))
            .relative()
            .h(px(88.))
            .flex_none()
            .rounded(px(12.))
            .bg(if p.dark { p.raised } else { p.control })
            .border_1()
            .border_color(p.border)
            .shadow_sm()
            .flex()
            .flex_col()
            .child(
                div().h(px(46.)).flex_none().pt(px(8.)).px(px(12.)).child(
                    Textarea::new(&self.goal)
                        .appearance(false)
                        .text_size(px(13.5))
                        .accessibility_id("inbox-goal-input"),
                ),
            )
            .child(
                div()
                    .h(px(42.))
                    .pb(px(8.))
                    .pt(px(2.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(self.picker_chip(
                        Picker::Agent,
                        "inbox-goal-agent",
                        "custom",
                        provider_name,
                        providers,
                        projects,
                        cx,
                    ))
                    .child(self.picker_chip(
                        Picker::Project,
                        "inbox-goal-project",
                        "folder",
                        project_name,
                        providers,
                        projects,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("inbox-goal-send")
                            .accessibility_id("inbox-goal-send")
                            .role(Role::Button)
                            .aria_label(if zh { "交代目标" } else { "Send goal" })
                            .size(px(32.))
                            .rounded_full()
                            .bg(p.primary)
                            .opacity(if can_send { 1. } else { 0.5 })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(can_send, |b| {
                                b.cursor_pointer().on_click(
                                    cx.listener(|page, _, window, cx| page.send_goal(window, cx)),
                                )
                            })
                            .child(icon("arrow-up", 14., p.on_accent)),
                    ),
            )
            .when_some(self.goal_issue.clone(), |root, error| {
                root.child(
                    div()
                        .absolute()
                        .top(px(88.))
                        .left_0()
                        .text_size(px(11.))
                        .text_color(p.danger)
                        .child(error),
                )
            })
    }

    fn picker_chip(
        &self,
        kind: Picker,
        id: &'static str,
        glyph: &'static str,
        label: String,
        providers: &[ProviderCapability],
        projects: &[crate::sidebar::ProjectRow],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let open = self.picker == Some(kind);
        let mut menu = div()
            .id(SharedString::from(format!("{id}-menu")))
            .track_focus(&self.picker_focus)
            .role(Role::Menu)
            .occlude()
            .max_h(px(288.))
            .overflow_y_scroll()
            .on_mouse_down_out(cx.listener(|page, _, _, cx| {
                page.picker = None;
                cx.notify();
            }))
            .on_key_down(cx.listener(|page, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    page.picker = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .absolute()
            .top(px(32.))
            .left_0()
            .min_w(px(210.))
            .p(px(5.))
            .rounded(px(8.))
            .bg(p.raised)
            .border_1()
            .border_color(p.border)
            .shadow_md()
            .flex()
            .flex_col();
        if kind == Picker::Agent {
            let zh = self.store.read(cx).zh();
            for cap in providers
                .iter()
                .filter(|cap| !matches!(cap.id.as_str(), "shell" | "custom"))
            {
                let (reason, action) = crate::new_session::availability(cap, zh);
                let cap = cap.clone();
                let ready = cap.chat && action == "ready";
                let hint = match (action, zh) {
                    ("install", true) => "安装…",
                    ("install", false) => "Install…",
                    ("signIn", true) => "登录",
                    ("signIn", false) => "Sign in",
                    _ if !ready && reason.is_empty() => {
                        if zh {
                            "不支持聊天模式"
                        } else {
                            "Chat unavailable"
                        }
                    }
                    _ => reason,
                };
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("goal-agent-{}", cap.id)))
                        .accessibility_id(format!("goal-agent-{}", cap.id))
                        .role(Role::MenuItem)
                        .h(px(32.))
                        .flex_none()
                        .px(px(8.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.fill_hover))
                        .child(tile(&cap.id, 16., &p))
                        .child(div().flex_1().child(cap.name.clone()))
                        .when(!ready, |row| {
                            row.child(div().text_size(px(11.)).text_color(p.muted).child(hint))
                        })
                        .on_click(cx.listener(move |page, _, w, cx| {
                            cx.stop_propagation();
                            page.picker = None;
                            if ready {
                                page.goal_provider = Some(cap.id.clone());
                            } else if action == "ready" {
                                let _ = page
                                    .shell
                                    .update(cx, |s, cx| s.open_settings("agents", w, cx));
                            } else {
                                crate::new_session::offer_readiness(
                                    &page.shell,
                                    page.goal_project.clone(),
                                    None,
                                    String::new(),
                                    cap.clone(),
                                    w,
                                    cx,
                                );
                            }
                            cx.notify();
                        })),
                );
            }
        } else {
            for project in projects {
                let value = project.id.clone();
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("goal-project-{value}")))
                        .accessibility_id(format!("goal-project-{value}"))
                        .role(Role::MenuItem)
                        .h(px(30.))
                        .flex_none()
                        .px(px(8.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.fill_hover))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.goal_project = Some(value.clone());
                            page.picker = None;
                            cx.notify();
                        }))
                        .child(icon("folder", 14., p.muted))
                        .child(project.name.clone()),
                );
            }
        }
        div()
            .id(id)
            .accessibility_id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .min_w(px(if kind == Picker::Agent { 132. } else { 115. }))
            .relative()
            .h(px(28.))
            .max_w(px(180.))
            .px(px(8.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(p.fill_hover))
            .on_click(cx.listener(move |page, _, w, cx| {
                page.picker = if page.picker == Some(kind) {
                    None
                } else {
                    Some(kind)
                };
                if page.picker.is_some() {
                    w.focus(&page.picker_focus, cx);
                }
                cx.notify();
            }))
            .child(if glyph == "folder" {
                icon(glyph, 14., p.muted).into_any_element()
            } else {
                tile(self.goal_provider.as_deref().unwrap_or("custom"), 16., &p).into_any_element()
            })
            .child(div().truncate().child(label))
            .child(icon("chevron-down", 11., p.faint))
            .when(open, |root| root.child(deferred(menu)))
    }

    fn goal_section(
        &self,
        goal: Goal,
        zh: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let id = goal.parent.id.clone();
        let running = goal
            .children
            .iter()
            .filter(|s| {
                s.delegation
                    .as_ref()
                    .is_some_and(|d| live_delegation(&d.state))
            })
            .count();
        let child_count = goal.children.len();
        let has_items =
            !goal.decisions.is_empty() || !goal.acceptances.is_empty() || !goal.notices.is_empty();
        let mut items = div().flex().flex_col();
        for item in goal.decisions {
            items = items.child(self.decision_card(item, zh, cx));
        }
        for child in goal.acceptances {
            items = items.child(self.acceptance_row(child, zh, cx));
        }
        for item in goal.notices {
            items = items.child(self.notice_row(item, zh, cx));
        }
        div()
            .id(SharedString::from(format!("goal-{id}")))
            .mb(px(10.))
            .child(
                div()
                    .h(px(30.))
                    .px(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(tile(&goal.parent.provider, 18., &p))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(goal.parent.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(if running > 0 {
                                if zh {
                                    format!("{running} 个子任务在跑")
                                } else {
                                    format!("{running} subtasks running")
                                }
                            } else if child_count > 0 && zh {
                                "子任务都结束了".into()
                            } else if child_count > 0 {
                                "Subtasks finished".into()
                            } else if zh {
                                "刚开始".into()
                            } else {
                                "Just started".into()
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("open-goal-{id}")))
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .on_click({
                                let shell = self.shell.clone();
                                move |_, w, cx| {
                                    let _ = shell.update(cx, |shell, cx| {
                                        shell.open_session(id.clone(), w, cx)
                                    });
                                }
                            })
                            .flex()
                            .items_center()
                            .child(if zh { "打开" } else { "Open" }),
                    ),
            )
            .when(has_items, |root| {
                root.child(
                    items
                        .ml(px(31.))
                        .rounded(px(12.))
                        .bg(if p.dark { p.raised } else { p.control })
                        .border_1()
                        .border_color(p.border)
                        .overflow_hidden(),
                )
            })
            .when(goal.processed > 0, |root| {
                root.child(
                    div()
                        .h(px(26.))
                        .ml(px(33.))
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .flex()
                        .items_center()
                        .child(if zh {
                            format!("已处理 {} 项", goal.processed)
                        } else {
                            format!("Handled {}", goal.processed)
                        }),
                )
            })
    }

    fn other_group(&self, group: Other, divider: bool, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let id = group.session.id.clone();
        let open_id = SharedString::from(format!("open-other-{id}"));
        let mut rows = div().flex().flex_col();
        for item in group.decisions {
            rows = rows.child(self.decision_card(item, zh, cx));
        }
        for item in group.notices {
            rows = rows.child(self.notice_row(item, zh, cx));
        }
        div()
            .when(divider, |row| row.border_t_1().border_color(p.border))
            .child(
                div()
                    .h(px(32.))
                    .pt(px(10.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(tile(
                        if group.session.mode == "terminal" {
                            group.session.terminal_agent.as_deref().unwrap_or("shell")
                        } else {
                            &group.session.provider
                        },
                        16.,
                        &p,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(group.session.title),
                    )
                    .child(
                        div()
                            .id(open_id.clone())
                            .accessibility_id(open_id.to_string())
                            .role(Role::Button)
                            .text_color(p.faint)
                            .text_size(px(12.))
                            .h(px(22.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.fill_hover))
                            .on_click({
                                let shell = self.shell.clone();
                                move |_, w, cx| {
                                    let _ = shell.update(cx, |shell, cx| {
                                        shell.open_session(id.clone(), w, cx)
                                    });
                                }
                            })
                            .flex()
                            .items_center()
                            .child(if zh { "打开" } else { "Open" })
                            .child(icon("chevron-right", 11., p.faint)),
                    ),
            )
            .child(rows)
    }

    fn notice_row(&self, item: InboxItem, zh: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let (label, color) = inbox_label(&item.kind, zh);
        let open = item.session_id.clone();
        let read = item.id.clone();
        let open_selector = SharedString::from(format!("open-inbox-{read}"));
        let title = item.title.clone();
        let created_at = session_time(&item.created_at, zh);
        let session = self.store.read(cx).session(&item.session_id).cloned();
        let followed = session.as_ref().is_some_and(|session| session.followed);
        let menu_open = self.notice_menu.as_deref() == Some(item.id.as_str());
        div()
            .id(SharedString::from(format!("inbox-{}", item.id)))
            .accessibility_id(format!("inbox-{}", item.id))
            .role(Role::Group)
            .aria_label(item.title.clone())
            .h(px(46.))
            .flex_none()
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().size(px(8.)).flex_none().rounded_full().bg(color))
            .child(
                div()
                    .h(px(20.))
                    .px(px(7.))
                    .rounded_full()
                    .bg(color.opacity(0.12))
                    .text_color(color)
                    .text_size(px(11.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(div().size(px(5.)).rounded_full().bg(color))
                    .child(label),
            )
            .child(div().flex_1().truncate().text_size(px(12.5)).child(title))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.faint)
                    .child(created_at),
            )
            .child(
                div()
                    .id(open_selector.clone())
                    .accessibility_id(open_selector.to_string())
                    .role(Role::Button)
                    .h(px(22.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(p.soft)
                    .cursor_pointer()
                    .on_click({
                        let shell = self.shell.clone();
                        move |_, w, cx| {
                            let _ = shell
                                .update(cx, |shell, cx| shell.open_session(open.clone(), w, cx));
                        }
                    })
                    .flex()
                    .items_center()
                    .child(if zh { "查看" } else { "View" }),
            )
            .child(self.notice_menu(&item, followed, menu_open, zh, cx))
    }

    fn notice_menu(
        &self,
        item: &InboxItem,
        followed: bool,
        open: bool,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let read = item.id.clone();
        let session = item.session_id.clone();
        let key = read.clone();
        let trigger = div()
            .id(SharedString::from(format!("notice-menu-{read}")))
            .accessibility_id(format!("notice-menu-{read}"))
            .role(Role::Button)
            .aria_label(if zh { "更多操作" } else { "More actions" })
            .tab_stop(true)
            .size(px(24.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(p.fill_hover))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("ellipsis", 14., p.muted))
            .on_click(cx.listener(move |page, _, _, cx| {
                page.notice_menu =
                    (page.notice_menu.as_deref() != Some(key.as_str())).then(|| key.clone());
                cx.notify();
            }));
        div().relative().child(trigger).when(open,|root| {
            let one=read.clone(); let group=session.clone(); let detail=item.clone();
            let menu=div().id("inbox-notice-actions").accessibility_id("inbox-notice-actions").role(Role::Menu).occlude()
                .absolute().right_0().top(px(25.)).w(px(190.)).p(px(5.)).rounded(px(8.)).bg(p.control)
                .border_1().border_color(p.border).shadow_md().flex().flex_col()
                .on_mouse_down_out(cx.listener(|page,_,_,cx|{page.notice_menu=None;cx.notify();}))
                .child(notice_menu_item(format!("notice-read-{read}"),if zh {"标为已读"} else {"Mark read"},p)
                    .on_click(cx.listener(move |page,_,_,cx|page.notice_change(one.clone(),"inbox.read",json!({"ids":[one],"operationId":operation_id()}),cx))))
                .child(notice_menu_item(format!("notice-session-read-{read}"),if zh {"此会话全部标为已读"} else {"Mark this session read"},p)
                    .on_click(cx.listener(move |page,_,_,cx|{
                        let ids=page.store.read(cx).inbox_items.iter().filter(|i|!i.read && i.session_id==group)
                            .map(|i| &i.id).collect::<Vec<_>>();
                        let params=json!({"ids":ids,"operationId":operation_id()});
                        page.notice_change(group.clone(),"inbox.read",params,cx);
                    })))
                .child(notice_menu_item(format!("notice-follow-{read}"),match (followed,zh) {(true,true)=>"取消关注",(true,false)=>"Unfollow",(false,true)=>"关注会话",(false,false)=>"Follow session"},p)
                    .on_click(cx.listener(move |page,_,_,cx|page.notice_change(session.clone(),"session.update",json!({"sessionId":session,"followed":!followed,"operationId":operation_id()}),cx))))
                .child(notice_menu_item(format!("notice-record-{read}"),if zh {"查看记录详情"} else {"Record details"},p)
                    .on_click(cx.listener(move |page,_,_,cx|{page.notice_detail=Some(detail.clone());page.notice_menu=None;cx.notify();})));
            root.child(deferred(menu))
        })
    }

    fn notice_change(
        &mut self,
        key: String,
        method: &'static str,
        params: Value,
        cx: &mut Context<Self>,
    ) {
        let request = self.store.read(cx).request(method, params);
        self.notice_menu = None;
        cx.notify();
        cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                match result {
                    Ok(_) => page.store.update(cx, |s, cx| s.reload_soon(cx)),
                    Err(error) => {
                        page.failures.insert(key, error.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn decision_card(&self, item: InboxItem, zh: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let decision = self
            .decisions
            .get(&item.id)
            .cloned()
            .unwrap_or(Decision::Loading);
        let busy = self.decision_busy.as_ref() == Some(&item.id);
        let followed = self
            .store
            .read(cx)
            .session(&item.session_id)
            .is_some_and(|s| s.followed);
        let more = self
            .notice_menu(
                &item,
                followed,
                self.notice_menu.as_ref() == Some(&item.id),
                zh,
                cx,
            )
            .into_any_element();
        let mut card = div()
            .id(SharedString::from(format!("decision-{}", item.id)))
            .accessibility_id(format!("decision-{}", item.id))
            .role(Role::Group)
            .aria_label(item.title.clone())
            .p(px(12.))
            .border_t_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .gap(px(8.))
            .bg(p.control);
        match decision {
            Decision::Loading => {
                card = card.child(div().text_color(p.muted).child(if zh {
                    "正在加载请求…"
                } else {
                    "Loading request…"
                }))
            }
            Decision::Missing => {
                let id = item.session_id.clone();
                card = card
                    .child(div().text_color(p.muted).child(if zh {
                        "请求详情已变化，请在会话中查看。"
                    } else {
                        "The request changed. Open the session to continue."
                    }))
                    .child(self.open_button(id, item.id.clone(), zh, cx));
            }
            Decision::Ready {
                approval,
                runtime_owned,
            } => {
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().text_size(px(11.)).text_color(p.warning).child(if zh {
                            "要你决定"
                        } else {
                            "Decision needed"
                        }))
                        .child(
                            div()
                                .flex_1()
                                .font_weight(if item.read {
                                    FontWeight::NORMAL
                                } else {
                                    FontWeight::SEMIBOLD
                                })
                                .child(approval.title.clone()),
                        )
                        .child(more),
                );
                if let Some(command) = approval.command.clone() {
                    card = card.child(
                        div()
                            .p(px(7.))
                            .rounded(px(6.))
                            .bg(p.soft)
                            .text_size(px(11.))
                            .child(command),
                    );
                }
                if approval.unsupported
                    || approval.request_type.as_deref() == Some("threadterm.browser_eval")
                {
                    card = card.child(self.open_button(
                        item.session_id.clone(),
                        item.id.clone(),
                        zh,
                        cx,
                    ));
                } else if approval.interaction == "plan" {
                    card = card.child(
                        div()
                            .p(px(8.))
                            .rounded(px(6.))
                            .bg(p.soft)
                            .text_size(px(12.))
                            .child(
                                approval
                                    .plan
                                    .clone()
                                    .filter(|plan| !plan.trim().is_empty())
                                    .unwrap_or_else(|| {
                                        if zh {
                                            "代理提交了空计划。".into()
                                        } else {
                                            "The agent submitted an empty plan.".into()
                                        }
                                    }),
                            ),
                    );
                    let mut actions = div().flex().flex_wrap().gap(px(6.));
                    let mut plan_actions = vec![
                        ("approve", "Approve & build", "批准并执行", true),
                        ("abandon", "Abandon", "放弃", false),
                    ];
                    if runtime_owned {
                        plan_actions
                            .insert(1, ("request_changes", "Request changes", "要求修改", false));
                    }
                    for (action, en, cn, primary) in plan_actions {
                        let row_item = item.clone();
                        let row_approval = approval.clone();
                        actions = actions.child(
                            div()
                                .id(SharedString::from(format!(
                                    "decision-{}-plan-{action}",
                                    item.id
                                )))
                                .h(px(28.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .bg(if primary { p.primary } else { p.soft })
                                .text_color(if primary { p.on_accent } else { p.text })
                                .opacity(if busy { 0.45 } else { 1. })
                                .when(!busy, |button| {
                                    button.cursor_pointer().on_click(cx.listener(
                                        move |page, _, _, cx| {
                                            page.begin_decision(
                                                row_item.id.clone(),
                                                row_item.session_id.clone(),
                                                row_approval.clone(),
                                                DecisionAction::Answer(json!({"action": action})),
                                                cx,
                                            )
                                        },
                                    ))
                                })
                                .flex()
                                .items_center()
                                .child(if zh { cn } else { en }),
                        );
                    }
                    card = card.child(actions);
                } else if approval.interaction == "question" {
                    for q in approval.questions.clone() {
                        let multi = q.multi;
                        let picks = self
                            .question_picks
                            .get(&(item.id.clone(), q.id.clone()))
                            .cloned()
                            .unwrap_or_default();
                        let mut options = div().flex().flex_wrap().gap(px(5.));
                        for (option_index, option) in q.options.into_iter().enumerate() {
                            let chosen = picks.contains(&option);
                            let item_id = item.id.clone();
                            let qid = q.id.clone();
                            let selected_option = option.clone();
                            options = options.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "decision-{}-question-{}-option-{option_index}",
                                        item.id, q.id
                                    )))
                                    .h(px(26.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .bg(if chosen {
                                        p.primary.opacity(0.15)
                                    } else {
                                        p.soft
                                    })
                                    .when(!busy, |b| {
                                        b.cursor_pointer().on_click(cx.listener(
                                            move |page, _, _, cx| {
                                                let values = page
                                                    .question_picks
                                                    .entry((item_id.clone(), qid.clone()))
                                                    .or_default();
                                                if multi {
                                                    if values.contains(&selected_option) {
                                                        values.retain(|v| v != &selected_option);
                                                    } else {
                                                        values.push(selected_option.clone());
                                                    }
                                                } else {
                                                    *values = vec![selected_option.clone()];
                                                }
                                                cx.notify();
                                            },
                                        ))
                                    })
                                    .flex()
                                    .items_center()
                                    .child(option),
                            );
                        }
                        card = card
                            .child(div().text_size(px(12.)).child(if q.question.is_empty() {
                                q.header
                            } else {
                                q.question
                            }))
                            .child(options);
                    }
                    let mut values = serde_json::Map::new();
                    for q in &approval.questions {
                        if let Some(picks) =
                            self.question_picks.get(&(item.id.clone(), q.id.clone()))
                        {
                            values.insert(q.id.clone(), json!(picks));
                        }
                    }
                    let ready = approval.questions.iter().all(|q| {
                        self.question_picks
                            .get(&(item.id.clone(), q.id.clone()))
                            .is_some_and(|picks| !picks.is_empty())
                    });
                    let submit_item = item.clone();
                    let submit_approval = approval.clone();
                    card = card.child(
                        div().flex().gap(px(6.)).child(
                            div()
                                .id(SharedString::from(format!("decision-{}-submit", item.id)))
                                .h(px(28.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .bg(p.primary)
                                .text_color(p.on_accent)
                                .opacity(if ready && !busy { 1. } else { 0.45 })
                                .when(ready && !busy, |b| {
                                    b.cursor_pointer().on_click(cx.listener(
                                        move |page, _, _, cx| {
                                            page.begin_decision(
                                                submit_item.id.clone(),
                                                submit_item.session_id.clone(),
                                                submit_approval.clone(),
                                                DecisionAction::Answer(
                                                    json!({"action":"submit","values":values}),
                                                ),
                                                cx,
                                            )
                                        },
                                    ))
                                })
                                .flex()
                                .items_center()
                                .child(if zh { "提交" } else { "Submit" }),
                        ),
                    );
                } else {
                    let mut choices = div().flex().flex_wrap().gap(px(6.));
                    for choice in approval.choices.clone() {
                        let row_item = item.clone();
                        let row_approval = approval.clone();
                        let choice_id = choice.id.clone();
                        let choice_label = choice.label.clone();
                        let allow = choice.kind == "allow";
                        choices = choices.child(
                            div()
                                .id(SharedString::from(format!(
                                    "decision-{}-choice-{choice_id}",
                                    item.id
                                )))
                                .h(px(28.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .bg(if allow { p.primary } else { p.soft })
                                .text_color(if allow { p.on_accent } else { p.text })
                                .opacity(if busy { 0.45 } else { 1. })
                                .when(!busy, |b| {
                                    b.cursor_pointer().on_click(cx.listener(
                                        move |page, _, _, cx| {
                                            page.begin_decision(
                                                row_item.id.clone(),
                                                row_item.session_id.clone(),
                                                row_approval.clone(),
                                                DecisionAction::Approve(choice_id.clone()),
                                                cx,
                                            )
                                        },
                                    ))
                                })
                                .flex()
                                .items_center()
                                .child(choice_label),
                        );
                    }
                    card = card.child(choices);
                }
            }
        }
        card.when_some(self.failures.get(&item.id).cloned(), |root, error| {
            root.child(div().text_size(px(11.)).text_color(p.danger).child(error))
        })
    }

    fn acceptance_row(&self, child: Session, zh: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let busy = self.decision_busy.as_ref() == Some(&child.id);
        let id = child.id.clone();
        let accepted = child.clone();
        let sent = child.clone();
        let title = child.title.clone();
        let outcome = child.delegation.as_ref().and_then(|d| d.outcome.clone());
        div()
            .id(SharedString::from(format!("accept-{id}")))
            .min_h(px(58.))
            .px(px(12.))
            .py(px(8.))
            .border_t_1()
            .border_color(p.border)
            .flex()
            .items_center()
            .gap(px(9.))
            .child(tile(&child.provider, 18., &p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .when_some(outcome, |root, outcome| {
                        root.child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .truncate()
                                .child(outcome),
                        )
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("accept-{id}-send-back")))
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .bg(p.soft)
                    .opacity(if busy { 0.45 } else { 1. })
                    .when(!busy, |b| {
                        b.cursor_pointer()
                            .on_click(cx.listener(move |page, _, window, cx| {
                                page.failures.remove(&sent.id);
                                page.send_back = Some(sent.clone());
                                page.send_back_note
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                                cx.notify();
                            }))
                    })
                    .flex()
                    .items_center()
                    .child(if zh { "打回" } else { "Send back" }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("accept-{id}-confirm")))
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .bg(p.primary)
                    .text_color(p.on_accent)
                    .opacity(if busy { 0.45 } else { 1. })
                    .when(!busy, |b| {
                        b.cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.decide_delegation(&accepted, "accept", None, cx)
                            }))
                    })
                    .flex()
                    .items_center()
                    .child(if zh { "接受" } else { "Accept" }),
            )
            .when_some(self.failures.get(&id).cloned(), |root, error| {
                root.child(div().text_size(px(11.)).text_color(p.danger).child(error))
            })
    }

    fn open_button(
        &self,
        id: String,
        item_id: String,
        zh: bool,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let selector = SharedString::from(format!("open-decision-{item_id}"));
        div()
            .id(selector)
            .h(px(28.))
            .px(px(10.))
            .rounded(px(6.))
            .bg(p.soft)
            .cursor_pointer()
            .on_click({
                let shell = self.shell.clone();
                move |_, w, cx| {
                    let _ = shell.update(cx, |shell, cx| shell.open_session(id.clone(), w, cx));
                }
            })
            .flex()
            .items_center()
            .child(if zh {
                "在会话中打开"
            } else {
                "Open in session"
            })
    }

    fn send_back_dialog(&self, child: Session, zh: bool, cx: &mut Context<Self>) -> Deferred {
        let p = self.p;
        let note = self.send_back_note.read(cx).value().trim().to_owned();
        let ready = !note.is_empty() && self.decision_busy.is_none();
        let id = child.id.clone();
        deferred(
            div()
                .id("inbox-send-back-modal")
                .absolute()
                .inset_0()
                .occlude()
                .bg(hsla(0., 0., 0., 0.35))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(420.))
                        .p(px(18.))
                        .rounded(px(12.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if zh {
                                    "打回子任务"
                                } else {
                                    "Send task back"
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(child.title.clone()),
                        )
                        .child(
                            div()
                                .h(px(70.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(p.border)
                                .child(
                                    Input::new(&self.send_back_note)
                                        .appearance(false)
                                        .accessibility_id("inbox-send-back-note"),
                                ),
                        )
                        .when_some(self.failures.get(&id).cloned(), |root, error| {
                            root.child(div().text_size(px(11.)).text_color(p.danger).child(error))
                        })
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id("inbox-send-back-cancel")
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(6.))
                                        .bg(p.soft)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|page, _, _, cx| {
                                            page.send_back = None;
                                            cx.notify();
                                        }))
                                        .flex()
                                        .items_center()
                                        .child(if zh { "取消" } else { "Cancel" }),
                                )
                                .child(
                                    div()
                                        .id("inbox-send-back-submit")
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(6.))
                                        .bg(p.primary)
                                        .text_color(p.on_accent)
                                        .opacity(if ready { 1. } else { 0.45 })
                                        .when(ready, |button| {
                                            button.cursor_pointer().on_click(cx.listener({
                                                let child = child.clone();
                                                let note = note.clone();
                                                move |page, _, _, cx| {
                                                    page.decide_delegation(
                                                        &child,
                                                        "send_back",
                                                        Some(note.clone()),
                                                        cx,
                                                    )
                                                }
                                            }))
                                        })
                                        .flex()
                                        .items_center()
                                        .child(if zh { "打回" } else { "Send back" }),
                                ),
                        ),
                ),
        )
    }

    fn stalled_note(
        &self,
        item: InboxItem,
        session: Option<Session>,
        zh: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let followed = session.as_ref().is_some_and(|session| session.followed);
        let can_follow = session.is_some() && !followed;
        let session_id = session.as_ref().map(|session| session.id.clone());
        let key = item.id.clone();
        div()
            .id(SharedString::from(format!("runtime-stall-{}", item.id)))
            .accessibility_id(format!("runtime-stall-{}", item.id))
            .role(Role::Group)
            .min_h(px(38.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(p.warning.opacity(0.08))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().size(px(6.)).rounded_full().bg(p.warning))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(11.5))
                    .text_color(p.muted)
                    .child(if zh {
                        format!("停摆提醒：{}。提醒不表示失败或需要处理。", item.title)
                    } else {
                        format!(
                            "Stalled reminder: {}. A reminder does not indicate failure.",
                            item.title
                        )
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "runtime-stall-follow-{}",
                        item.id
                    )))
                    .accessibility_id(format!("runtime-stall-follow-{}", item.id))
                    .role(Role::Button)
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(p.soft)
                    .opacity(if can_follow { 1. } else { 0.45 })
                    .when(can_follow, |button| {
                        button
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| {
                                if let Some(session_id) = session_id.clone() {
                                    page.notice_change(
                                        key.clone(),
                                        "session.update",
                                        json!({
                                            "sessionId": session_id,
                                            "followed": true,
                                            "operationId": operation_id(),
                                        }),
                                        cx,
                                    );
                                }
                            }))
                    })
                    .flex()
                    .items_center()
                    .child(if followed {
                        if zh { "已关注" } else { "Following" }
                    } else if zh {
                        "关注"
                    } else {
                        "Follow"
                    }),
            )
    }

    fn supervision_note(
        &self,
        session: Session,
        alert: SupervisionAlert,
        zh: bool,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let id = session.id.clone();
        let minutes = supervision_now_ms()
            .saturating_sub(alert.idle_since_ms)
            .div_euclid(60_000);
        div()
            .id(SharedString::from(format!("local-reminder-{}", session.id)))
            .accessibility_id(format!("local-reminder-{}", session.id))
            .role(Role::Group)
            .min_h(px(38.))
            .px(px(10.))
            .rounded(px(8.))
            .bg(p.warning.opacity(0.08))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().size(px(6.)).rounded_full().bg(p.warning))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(p.muted)
                    .child(if zh {
                        format!("{} · 连续没有输出 {} 分钟", session.title, minutes)
                    } else {
                        format!(
                            "{} · No output changes for {} minutes",
                            session.title, minutes
                        )
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "local-reminder-view-{}",
                        session.id
                    )))
                    .accessibility_id(format!("local-reminder-view-{}", session.id))
                    .role(Role::Button)
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(p.soft)
                    .cursor_pointer()
                    .on_click({
                        let shell = self.shell.clone();
                        move |_, window, cx| {
                            let _ = shell
                                .update(cx, |shell, cx| shell.open_session(id.clone(), window, cx));
                        }
                    })
                    .flex()
                    .items_center()
                    .child(if zh { "查看" } else { "View" }),
            )
    }

    fn rules_dialog(&self, zh: bool, cx: &mut Context<Self>) -> Deferred {
        let p = self.p;
        let enabled = self.rules_enabled;
        let saving = self.rules_saving;
        deferred(
            div()
                .id("inbox-rules-modal")
                .absolute()
                .inset_0()
                .occlude()
                .bg(hsla(0., 0., 0., 0.35))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(420.))
                        .p(px(18.))
                        .rounded(px(12.))
                        .bg(p.raised)
                        .border_1()
                        .border_color(p.border)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if zh { "提醒规则" } else { "Reminder rules" }),
                        )
                        .child(
                            div()
                                .id("rules-enabled")
                                .accessibility_id("rules-enabled")
                                .role(Role::CheckBox)
                                .h(px(36.))
                                .px(px(10.))
                                .rounded(px(8.))
                                .bg(p.soft)
                                .opacity(if saving { 0.55 } else { 1. })
                                .when(!saving, |row| {
                                    row.cursor_pointer().on_click(cx.listener(
                                        |page, _, _, cx| {
                                            page.rules_enabled = !page.rules_enabled;
                                            cx.notify();
                                        },
                                    ))
                                })
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .size(px(16.))
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(if enabled { p.primary } else { p.muted })
                                        .bg(if enabled { p.primary } else { p.control })
                                        .when(enabled, |box_| {
                                            box_.child(icon("check", 12., p.on_accent))
                                        }),
                                )
                                .child(if zh {
                                    "开启停摆监督"
                                } else {
                                    "Enable inactivity supervision"
                                }),
                        )
                        .child(stepper(
                            "rules-minutes",
                            if zh {
                                "观察范围（分钟）"
                            } else {
                                "Observation range (minutes)"
                            },
                            self.rules_minutes,
                            5,
                            60,
                            p,
                            cx.listener(|page, delta: &i64, _, cx| {
                                // Desktop number input uses step=5 for the range.
                                page.rules_minutes =
                                    (page.rules_minutes + (*delta * 5)).clamp(5, 60);
                                cx.notify();
                            }),
                        ))
                        .child(stepper(
                            "rules-threshold",
                            if zh {
                                "连续停摆阈值"
                            } else {
                                "Consecutive stall threshold"
                            },
                            self.rules_threshold,
                            1,
                            8,
                            p,
                            cx.listener(|page, delta: &i64, _, cx| {
                                page.rules_threshold =
                                    (page.rules_threshold + *delta).clamp(1, 8);
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child(if zh {
                                    "从当前窗口开始观察，每分钟检查实际输出。提醒不会停止会话，也不发送回复或授予审批。"
                                } else {
                                    "This window checks actual output every minute. Reminders do not stop sessions, send replies or grant approval."
                                }),
                        )
                        .when_some(self.rules_issue.clone(), |root, error| {
                            root.child(div().text_size(px(11.)).text_color(p.danger).child(error))
                        })
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id("inbox-rules-cancel")
                                        .accessibility_id("inbox-rules-cancel")
                                        .role(Role::Button)
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(6.))
                                        .bg(p.soft)
                                        .opacity(if saving { 0.55 } else { 1. })
                                        .when(!saving, |button| {
                                            button.cursor_pointer().on_click(cx.listener(
                                                |page, _, _, cx| page.close_rules(cx),
                                            ))
                                        })
                                        .flex()
                                        .items_center()
                                        .child(if zh { "取消" } else { "Cancel" }),
                                )
                                .child(
                                    div()
                                        .id("inbox-rules-save")
                                        .accessibility_id("inbox-rules-save")
                                        .role(Role::Button)
                                        .h(px(28.))
                                        .px(px(10.))
                                        .rounded(px(6.))
                                        .bg(p.primary)
                                        .text_color(p.on_accent)
                                        .opacity(if saving { 0.55 } else { 1. })
                                        .when(!saving, |button| {
                                            button.cursor_pointer().on_click(cx.listener(
                                                |page, _, _, cx| page.save_rules(cx),
                                            ))
                                        })
                                        .flex()
                                        .items_center()
                                        .child(if saving {
                                            if zh { "保存中…" } else { "Saving…" }
                                        } else if zh {
                                            "保存"
                                        } else {
                                            "Save"
                                        }),
                                ),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod supervision_tests {
    use super::{
        SupervisionObservation, SupervisionSettings, advance_supervision, parse_supervision,
        supervision_signature,
    };
    use serde_json::json;

    fn config() -> SupervisionSettings {
        SupervisionSettings {
            enabled: true,
            range_minutes: 5,
            threshold: 2,
        }
    }

    #[test]
    fn supervision_config_uses_reference_defaults_and_bounds() {
        assert_eq!(parse_supervision(None), SupervisionSettings::default());
        assert_eq!(
            parse_supervision(Some(&json!({
                "enabled": true,
                "rangeMinutes": 4,
                "threshold": 9,
            }))),
            SupervisionSettings {
                enabled: true,
                ..SupervisionSettings::default()
            }
        );
    }

    #[test]
    fn chat_signature_is_fixed_length_and_does_not_retain_item_text() {
        let value = json!([{"id": "message", "text": "private transcript text"}]);
        let signature = supervision_signature(true, &value).unwrap();
        assert_eq!(signature.len(), "chat:".len() + 16);
        assert!(!signature.contains("private"));
        assert_eq!(signature, supervision_signature(true, &value).unwrap());
        assert_ne!(
            signature,
            supervision_signature(true, &json!([{"id": "message-2"}])).unwrap()
        );
    }

    #[test]
    fn supervision_alerts_only_after_consecutive_elapsed_windows() {
        let (baseline, alert) = advance_supervision(None, Some("a"), 0, config(), false);
        assert_eq!(alert, None);
        let (first, alert) =
            advance_supervision(Some(&baseline), Some("a"), 300_000, config(), false);
        assert_eq!(first.checks, 1);
        assert_eq!(alert, None);
        let (second, alert) =
            advance_supervision(Some(&first), Some("a"), 360_000, config(), false);
        assert_eq!(second.checks, 2);
        assert_eq!(alert.map(|alert| alert.checks), Some(2));
    }

    #[test]
    fn supervision_activity_and_failures_reset_strikes() {
        let previous = SupervisionObservation {
            idle_since_ms: 0,
            checks: 1,
            signature: Some("a".into()),
        };
        let (active, alert) =
            advance_supervision(Some(&previous), Some("b"), 600_000, config(), false);
        assert_eq!(active.checks, 0);
        assert_eq!(active.signature.as_deref(), Some("b"));
        assert_eq!(alert, None);

        let (failed, alert) = advance_supervision(Some(&previous), None, 700_000, config(), true);
        assert_eq!(failed.checks, 0);
        assert_eq!(failed.signature, None);
        assert_eq!(alert, None);

        // The first successful read after failure establishes a fresh baseline.
        let (recovered, alert) =
            advance_supervision(Some(&failed), Some("a"), 800_000, config(), false);
        assert_eq!(recovered.checks, 0);
        assert_eq!(recovered.idle_since_ms, 800_000);
        assert_eq!(alert, None);
    }
}

pub(crate) fn inbox_label(kind: &str, zh: bool) -> (&'static str, Hsla) {
    let orange = rgb(0xff9f0a).into();
    let red = rgb(0xff453a).into();
    let gray = rgb(0x8e8e93).into();
    match kind {
        "approval" => (if zh { "待确认" } else { "Approval" }, orange),
        "waiting" | "attention" | "question" => (if zh { "待输入" } else { "Input" }, orange),
        "error" | "failed" => (if zh { "失败" } else { "Failed" }, red),
        "completed" | "reply" => (if zh { "待复核" } else { "Review" }, gray),
        "quiet" => (if zh { "无活动" } else { "No activity" }, orange),
        "autowake_exhausted" => (
            if zh {
                "不再自动叫醒"
            } else {
                "Auto-wake paused"
            },
            gray,
        ),
        _ => (
            if zh {
                "需要处理"
            } else {
                "Needs attention"
            },
            gray,
        ),
    }
}

fn exact_pending_approval(
    items: &[ChatItem],
    item: &InboxItem,
    zh: bool,
) -> Option<(Approval, bool)> {
    let exact = items.iter().find(|candidate| candidate.id == item.id)?;
    let approval = crate::turns::build_turn(std::slice::from_ref(exact), zh)
        .approvals
        .into_iter()
        .find(|approval| matches!(approval.status.as_str(), "pending" | "submitting"))?;
    let runtime_owned = exact.parts.iter().any(|part| {
        part.kind == "approval"
            && part.data.as_ref().is_some_and(|data| {
                data.get("approvalId").and_then(Value::as_str)
                    == Some(approval.approval_id.as_str())
                    && data.get("runtimeOwned").and_then(Value::as_bool) == Some(true)
            })
    });
    Some((approval, runtime_owned))
}
fn first_ready_provider(providers: &[ProviderCapability]) -> Option<String> {
    providers
        .iter()
        .find(|p| p.chat && p.installed && p.auth.as_deref() != Some("unauthenticated"))
        .map(|p| p.id.clone())
}
fn live_delegation(state: &str) -> bool {
    matches!(
        state,
        "starting"
            | "running"
            | "awaiting_parent"
            | "awaiting_user"
            | "cancelling"
            | "cancel_failed"
    )
}
pub(crate) fn session_time(stamp: &str, zh: bool) -> String {
    let Ok(date) = chrono::DateTime::parse_from_rfc3339(stamp) else {
        return "—".into();
    };
    let date = date.with_timezone(&chrono::Local);
    let today = chrono::Local::now().date_naive();
    let age = today.signed_duration_since(date.date_naive()).num_days();
    let day = match (age, zh) {
        (0, true) => "今天".into(),
        (0, false) => "Today".into(),
        (1, true) => "昨天".into(),
        (1, false) => "Yesterday".into(),
        (_, true) => date.format("%-m月%-d日").to_string(),
        (_, false) => date.format("%b %-d").to_string(),
    };
    format!("{day} {}", date.format("%H:%M"))
}

fn build_workbench(
    sessions: &[Session],
    items: &[InboxItem],
    accepted: &HashSet<String>,
    created: &HashSet<String>,
) -> (Vec<Goal>, Vec<Other>) {
    let by_id: HashMap<_, _> = sessions.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut item_rank: HashMap<&str, usize> = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        item_rank.entry(item.session_id.as_str()).or_insert(index);
    }
    let mut children: HashMap<&str, Vec<Session>> = HashMap::new();
    for child in sessions.iter().filter(|s| !s.archived) {
        if let Some(parent) = child
            .delegation
            .as_ref()
            .map(|d| d.parent_session_id.as_str())
        {
            children.entry(parent).or_default().push(child.clone());
        }
    }
    let mut decisions: HashMap<&str, Vec<InboxItem>> = HashMap::new();
    let mut notices: HashMap<&str, Vec<InboxItem>> = HashMap::new();
    for item in items {
        if by_id.contains_key(item.session_id.as_str()) {
            if item.kind == "approval" {
                decisions
                    .entry(&item.session_id)
                    .or_default()
                    .push(item.clone());
            } else {
                notices
                    .entry(&item.session_id)
                    .or_default()
                    .push(item.clone());
            }
        }
    }
    let mut in_goal = HashSet::new();
    let mut goals = Vec::new();
    for parent in sessions
        .iter()
        .filter(|s| s.mode == "chat" && !s.archived && s.delegation.is_none())
    {
        let own = children
            .get(parent.id.as_str())
            .cloned()
            .unwrap_or_default();
        if own.is_empty() && !created.contains(&parent.id) {
            continue;
        }
        in_goal.insert(parent.id.clone());
        for child in &own {
            in_goal.insert(child.id.clone());
        }
        let ids = std::iter::once(parent.id.as_str()).chain(own.iter().map(|s| s.id.as_str()));
        let mut goal_decisions = Vec::new();
        let mut goal_notices = Vec::new();
        for id in ids {
            goal_decisions.extend(decisions.get(id).cloned().unwrap_or_default());
            goal_notices.extend(notices.get(id).cloned().unwrap_or_default());
        }
        let acceptances = own
            .iter()
            .filter(|s| {
                s.delegation
                    .as_ref()
                    .is_some_and(|d| d.state == "completed" && !accepted.contains(&d.id))
            })
            .cloned()
            .collect::<Vec<_>>();
        let processed = own
            .iter()
            .filter(|s| {
                s.delegation
                    .as_ref()
                    .is_some_and(|d| accepted.contains(&d.id))
            })
            .count();
        let pending = goal_decisions.len() + goal_notices.len() + acceptances.len();
        if pending > 0
            || own.iter().any(|s| {
                s.delegation
                    .as_ref()
                    .is_some_and(|d| live_delegation(&d.state))
            })
            || created.contains(&parent.id)
        {
            goals.push(Goal {
                parent: parent.clone(),
                children: own,
                decisions: goal_decisions,
                notices: goal_notices,
                acceptances,
                processed,
            });
        }
    }
    goals.sort_by(|a, b| {
        (!b.decisions.is_empty())
            .cmp(&(!a.decisions.is_empty()))
            .then(b.parent.updated_at.cmp(&a.parent.updated_at))
    });
    let mut others = Vec::new();
    for session in sessions.iter().filter(|s| !in_goal.contains(&s.id)) {
        let ds = decisions
            .get(session.id.as_str())
            .cloned()
            .unwrap_or_default();
        let ns = notices
            .get(session.id.as_str())
            .cloned()
            .unwrap_or_default();
        if !ds.is_empty() || !ns.is_empty() {
            others.push(Other {
                session: session.clone(),
                decisions: ds,
                notices: ns,
            });
        }
    }
    others.sort_by_key(|group| {
        item_rank
            .get(group.session.id.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });
    (goals, others)
}

fn stabilize_inbox_order(
    ordered: &mut Vec<String>,
    pending: &mut Vec<String>,
    current_ids: &[String],
) {
    let current: HashSet<_> = current_ids.iter().cloned().collect();
    if ordered.is_empty() && pending.is_empty() {
        ordered.extend(current_ids.iter().cloned());
        return;
    }
    ordered.retain(|id| current.contains(id));
    let known: HashSet<_> = ordered.iter().chain(pending.iter()).cloned().collect();
    pending.extend(
        current_ids
            .iter()
            .filter(|id| !known.contains(*id))
            .cloned(),
    );
    pending.retain(|id| current.contains(id));
}

fn stepper(
    id: &'static str,
    label: &'static str,
    value: i64,
    min: i64,
    max: i64,
    p: Palette,
    on_change: impl Fn(&i64, &mut Window, &mut App) + 'static,
) -> Div {
    let change = std::rc::Rc::new(on_change);
    let minus = change.clone();
    div()
        .h(px(34.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().flex_1().child(label))
        .child(
            div()
                .id(SharedString::from(format!("{id}-minus")))
                .size(px(26.))
                .rounded(px(6.))
                .bg(p.soft)
                .opacity(if value <= min { 0.4 } else { 1. })
                .when(value > min, |b| {
                    b.cursor_pointer()
                        .on_click(move |_, w, cx| minus(&-1, w, cx))
                })
                .flex()
                .items_center()
                .justify_center()
                .child("−"),
        )
        .child(
            div()
                .w(px(32.))
                .text_align(TextAlign::Center)
                .child(value.to_string()),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id}-plus")))
                .size(px(26.))
                .rounded(px(6.))
                .bg(p.soft)
                .opacity(if value >= max { 0.4 } else { 1. })
                .when(value < max, |b| {
                    b.cursor_pointer()
                        .on_click(move |_, w, cx| change(&1, w, cx))
                })
                .flex()
                .items_center()
                .justify_center()
                .child("+"),
        )
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::json;
    use threadterm_client::protocol::{ChatItem, InboxItem, Session};

    use super::{build_workbench, exact_pending_approval, session_time, stabilize_inbox_order};
    fn session(id: &str, parent: Option<&str>, state: &str) -> Session {
        serde_json::from_value(json!({"id":id,"title":id,"provider":"codex","mode":"chat","status":"idle","delegation":parent.map(|p|json!({"id":id,"parentSessionId":p,"state":state}))})).unwrap()
    }
    #[test]
    fn reading_does_not_remove_a_canonical_pending_decision() {
        let item: InboxItem = serde_json::from_value(
            json!({"id":"q","sessionId":"root","kind":"approval","read":true}),
        )
        .unwrap();
        let (root, child) = (
            session("root", None, ""),
            session("child", Some("root"), "running"),
        );
        let (goals, _) = build_workbench(&[root, child], &[item], &HashSet::new(), &HashSet::new());
        assert_eq!(goals[0].decisions.len(), 1);
    }
    #[test]
    fn acceptance_stays_until_its_delegation_is_decided() {
        let (root, child) = (
            session("root", None, ""),
            session("child", Some("root"), "completed"),
        );
        let (goals, _) = build_workbench(
            &[root.clone(), child.clone()],
            &[],
            &HashSet::new(),
            &HashSet::new(),
        );
        assert_eq!(goals[0].acceptances.len(), 1);
        let accepted = HashSet::from(["child".to_owned()]);
        let (goals, _) = build_workbench(&[root, child], &[], &accepted, &HashSet::new());
        assert!(goals.is_empty());
    }
    #[test]
    fn incoming_rows_wait_behind_the_disclosure() {
        let mut order = vec!["old".into()];
        let mut pending = Vec::new();
        stabilize_inbox_order(&mut order, &mut pending, &["new".into(), "old".into()]);
        assert_eq!(order, ["old"]);
        assert_eq!(pending, ["new"]);
    }

    #[test]
    fn ordinary_session_groups_follow_the_stable_item_order() {
        let older = session("older-session", None, "");
        let newer = session("newer-session", None, "");
        let newer_item: InboxItem = serde_json::from_value(
            json!({"id":"newer","sessionId":"newer-session","kind":"failed"}),
        )
        .unwrap();
        let older_item: InboxItem = serde_json::from_value(
            json!({"id":"older","sessionId":"older-session","kind":"failed"}),
        )
        .unwrap();

        let (_, groups) = build_workbench(
            &[older, newer],
            &[newer_item, older_item],
            &HashSet::new(),
            &HashSet::new(),
        );
        assert_eq!(groups[0].session.id, "newer-session");
        assert_eq!(groups[1].session.id, "older-session");
    }

    #[test]
    fn queued_acceptances_survive_the_last_visible_decision_closing() {
        let mut visible = vec!["decision".into()];
        let mut pending = vec![];
        stabilize_inbox_order(
            &mut visible,
            &mut pending,
            &["decision".into(), "acceptance:c".into()],
        );
        stabilize_inbox_order(&mut visible, &mut pending, &["acceptance:c".into()]);
        stabilize_inbox_order(
            &mut visible,
            &mut pending,
            &["acceptance:c".into(), "goal:p".into()],
        );
        assert!(visible.is_empty());
        assert_eq!(pending, ["acceptance:c", "goal:p"]);
    }

    #[test]
    fn catalogue_uses_worktree_visibility_even_when_git_no_longer_lists_a_branch() {
        let mut chat = session("chat", None, "");
        chat.project_id = Some("project".into());
        chat.worktree_path = Some(r"C:\Project\missing".into());
        let mut terminal = chat.clone();
        terminal.id = "other".into();
        terminal.mode = "terminal".into();
        terminal.worktree_path = Some("C:/Project".into());
        let mut store = crate::store::Store::fixture(vec![], vec![chat.clone(), terminal.clone()]);
        assert!(store.current_terminal(&chat) && store.current_terminal(&terminal));
        store.apply_page_visibility(serde_json::from_value(json!([{
            "kind":"worktree","id":"tree","projectId":"project","worktreePath":"c:/project/MISSING/","visibility":"archived"
        }])).unwrap());
        assert_eq!(store.page_visibility(&chat), "archived");
        assert!(!store.current_terminal(&chat));
        assert!(store.current_terminal(&terminal));
        terminal.code_review = Some(json!({}));
        assert!(!store.current_terminal(&terminal));
    }

    #[test]
    fn compact_time_matches_the_inbox_locale() {
        use chrono::TimeZone;
        let local = chrono::Local
            .with_ymd_and_hms(2001, 11, 16, 9, 42, 0)
            .unwrap()
            .to_rfc3339();
        assert_eq!(session_time(&local, true), "11月16日 09:42");
        assert_eq!(session_time(&local, false), "Nov 16 09:42");
        assert_eq!(session_time("invalid", true), "—");
    }

    #[test]
    fn decision_lookup_never_borrows_another_chat_items_approval() {
        let items: Vec<ChatItem> = serde_json::from_value(json!([
            {"id":"wrong","role":"assistant","turnId":"turn-wrong","parts":[{
                "type":"approval","status":"pending","data":{
                    "approvalId":"approval-wrong","interaction":"permission",
                    "choices":[{"id":"allow","label":"Allow","kind":"allow"}]
                }
            }]},
            {"id":"target","role":"assistant","turnId":"turn-target","parts":[{
                "type":"approval","status":"pending","data":{
                    "approvalId":"approval-target","interaction":"permission",
                    "runtimeOwned":true,
                    "choices":[{"id":"deny","label":"Deny","kind":"deny"}]
                }
            }]}
        ]))
        .unwrap();
        let item: InboxItem =
            serde_json::from_value(json!({"id":"target","sessionId":"session","kind":"approval"}))
                .unwrap();

        let (approval, runtime_owned) = exact_pending_approval(&items, &item, false).unwrap();
        assert_eq!(approval.approval_id, "approval-target");
        assert_eq!(approval.turn_id.as_deref(), Some("turn-target"));
        assert!(runtime_owned);
    }
}

mod history {
    use super::*;
    use serde::Deserialize;
    use serde_json::json;
    use threadterm_client::protocol::ChatItem;

    /// A native record is deliberately identified by the provider/native-id pair.
    /// A native id is only unique inside one provider, so never reduce this to a
    /// title, cwd, or the native id alone.
    #[derive(Clone, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CatalogHistoryItem {
        provider: String,
        native_id: String,
        title: String,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        updated_at: String,
        #[serde(default)]
        resumable: bool,
    }

    pub struct CatalogHistory {
        store: Entity<Store>,
        p: Palette,
        state: CatalogHistoryState,
        selected: Option<CatalogHistoryItem>,
        transcript: Option<Vec<ChatItem>>,
        generation: u64,
        _subscription: Subscription,
    }

    #[derive(Clone)]
    enum CatalogHistoryState {
        Loading,
        Ready(Vec<CatalogHistoryItem>),
        Empty,
        Error(String),
    }

    impl CatalogHistory {
        pub fn new(
            store: Entity<Store>,
            p: Palette,
            _window: &mut Window,
            cx: &mut Context<Self>,
        ) -> Self {
            // A reconnect invalidates the old reader.  Reload then, but avoid a
            // scan for every ordinary Store::Changed snapshot refresh.
            let subscription = cx.subscribe(&store, |this, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Ready) {
                    this.reload(cx);
                }
            });
            let mut rail = Self {
                store,
                p,
                state: CatalogHistoryState::Loading,
                selected: None,
                transcript: None,
                generation: 0,
                _subscription: subscription,
            };
            rail.reload(cx);
            rail
        }

        fn reload(&mut self, cx: &mut Context<Self>) {
            self.generation += 1;
            let generation = self.generation;
            self.state = CatalogHistoryState::Loading;
            self.selected = None;
            self.transcript = None;

            // Unlike a saved ThreadTerm session, history has no local catalogue
            // entry.  Ask every runtime-advertised provider and keep the response
            // records intact; unsupported readers report a compact partial error.
            let providers: Vec<String> = self
                .store
                .read(cx)
                .providers
                .iter()
                .map(|provider| provider.id.clone())
                .collect();
            let requests: Vec<_> = providers
                .iter()
                .map(|provider| {
                    self.store
                        .read(cx)
                        .request("history.list", json!({"provider": provider, "limit": 80}))
                })
                .collect();

            cx.spawn(async move |this, cx| {
                let mut items = Vec::new();
                let mut first_error = None;
                for request in requests {
                    match request.await {
                        Ok(value) => match serde_json::from_value::<HistoryList>(value) {
                            Ok(list) => items.extend(list.items),
                            Err(error) => {
                                first_error.get_or_insert_with(|| error.to_string());
                            }
                        },
                        Err(error) => {
                            first_error.get_or_insert_with(|| error.to_string());
                        }
                    }
                }
                let _ = this.update(cx, |this, cx| {
                    if generation != this.generation {
                        return;
                    }
                    items.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
                    this.state = if items.is_empty() {
                        first_error.map_or(CatalogHistoryState::Empty, CatalogHistoryState::Error)
                    } else {
                        // A list is still useful when one provider cannot scan;
                        // do not discard successful read-only records.
                        CatalogHistoryState::Ready(items)
                    };
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
        }

        fn read(&mut self, item: CatalogHistoryItem, cx: &mut Context<Self>) {
            self.generation += 1;
            let generation = self.generation;
            let provider = item.provider.clone();
            let native_id = item.native_id.clone();
            let request = self.store.read(cx).request(
                "history.read",
                json!({"provider": provider, "nativeId": native_id}),
            );
            self.selected = Some(item);
            self.transcript = None;
            self.state = CatalogHistoryState::Loading;
            cx.spawn(async move |this, cx| {
                let result: Result<Vec<ChatItem>, String> = match request.await {
                    Ok(value) => serde_json::from_value(value).map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                };
                let _ = this.update(cx, |this, cx| {
                    if generation != this.generation {
                        return;
                    }
                    match result {
                        Ok(transcript) => {
                            this.transcript = Some(transcript);
                            this.state = CatalogHistoryState::Ready(Vec::new());
                        }
                        Err(error) => this.state = CatalogHistoryState::Error(error.to_string()),
                    }
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
        }

        fn back_to_list(&mut self, cx: &mut Context<Self>) {
            self.selected = None;
            self.transcript = None;
            self.reload(cx);
        }
    }

    #[derive(Deserialize)]
    struct HistoryList {
        #[serde(default)]
        items: Vec<CatalogHistoryItem>,
    }

    fn history_stamp(updated_at: &str) -> String {
        updated_at
            .chars()
            .take(16)
            .collect::<String>()
            .replace('T', " ")
    }

    fn history_preview(item: &ChatItem) -> String {
        item.parts
            .iter()
            .filter_map(|part| part.text.as_deref())
            .find(|text| !text.trim().is_empty())
            .map(|text| text.replace('\n', " "))
            .unwrap_or_else(|| "—".to_owned())
    }

    impl Render for CatalogHistory {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.p;
            let zh = self.store.read(cx).zh();
            let selected = self.selected.clone();
            let loading = matches!(self.state, CatalogHistoryState::Loading);
            let error = match &self.state {
                CatalogHistoryState::Error(error) => Some(error.clone()),
                _ => None,
            };
            let items = match &self.state {
                CatalogHistoryState::Ready(items) if selected.is_none() => items.clone(),
                _ => Vec::new(),
            };

            div()
                .id("catalog-history")
                .size_full()
                .overflow_y_scroll()
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .bg(p.bg)
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(if zh { "本机历史" } else { "Native history" }),
                                )
                                .child(div().text_size(px(11.5)).text_color(p.muted).child(
                                    if zh {
                                        "读取不会启动或恢复会话"
                                    } else {
                                        "Reading never starts or resumes a session"
                                    },
                                )),
                        )
                        .child(
                            div()
                                .id("catalog-history-reload")
                                .accessibility_id("catalog-history-reload")
                                .role(Role::Button)
                                .aria_label(if zh {
                                    "重新加载本机历史"
                                } else {
                                    "Reload native history"
                                })
                                .h(px(26.))
                                .px(px(9.))
                                .rounded(px(6.))
                                .bg(p.control)
                                .text_size(px(11.5))
                                .text_color(p.text)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .hover(move |this| this.bg(p.fill_hover))
                                .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
                                .child(if zh { "重新加载" } else { "Reload" }),
                        ),
                )
                .when_some(selected.clone(), |this, selected| {
                    let transcript = self.transcript.clone();
                    this.child(
                        div()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(p.border)
                            .bg(p.control)
                            .p(px(12.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("catalog-history-back")
                                    .accessibility_id("catalog-history-back")
                                    .role(Role::Button)
                                    .aria_label(if zh {
                                        "返回历史列表"
                                    } else {
                                        "Back to history list"
                                    })
                                    .text_size(px(11.5))
                                    .text_color(p.primary)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.back_to_list(cx)))
                                    .child(if zh {
                                        "← 全部记录"
                                    } else {
                                        "← All records"
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child(selected.title.clone()),
                            )
                            .child(div().text_size(px(11.5)).text_color(p.muted).child(format!(
                                "{} · {}",
                                selected.provider,
                                history_stamp(&selected.updated_at)
                            )))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .truncate()
                                    .child(selected.cwd.clone().unwrap_or_else(|| {
                                        if zh {
                                            "未记录工作目录".into()
                                        } else {
                                            "No recorded working directory".into()
                                        }
                                    })),
                            )
                            .child(div().text_size(px(11.)).text_color(p.faint).child(
                                if selected.resumable {
                                    if zh {
                                        "可恢复（此处仅只读）"
                                    } else {
                                        "Resumable (read-only here)"
                                    }
                                } else if zh {
                                    "只读"
                                } else {
                                    "Read-only"
                                },
                            ))
                            .when(loading, |this| {
                                this.child(div().text_size(px(11.5)).text_color(p.muted).child(
                                    if zh {
                                        "正在读取记录…"
                                    } else {
                                        "Reading transcript…"
                                    },
                                ))
                            })
                            .when_some(error.clone(), |this, error| {
                                this.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(0xff453a))
                                        .child(error),
                                )
                            })
                            .when_some(transcript, |this, transcript| {
                                this.children(transcript.into_iter().map(|message| {
                                    div()
                                        .rounded(px(7.))
                                        .bg(p.bubble)
                                        .px(px(9.))
                                        .py(px(7.))
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.))
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.muted)
                                                .child(message.role.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(p.text)
                                                .line_clamp(3)
                                                .child(history_preview(&message)),
                                        )
                                }))
                            }),
                    )
                })
                .when(selected.is_none() && loading, |this| {
                    this.child(
                        div()
                            .pt(px(24.))
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(if zh {
                                "正在扫描本机历史…"
                            } else {
                                "Scanning native history…"
                            }),
                    )
                })
                .when(selected.is_none() && !loading && error.is_some(), |this| {
                    this.child(
                        div()
                            .rounded(px(8.))
                            .bg(rgb(0xff453a).opacity(0.10))
                            .p(px(10.))
                            .text_size(px(11.5))
                            .text_color(rgb(0xff453a))
                            .child(error.clone().unwrap_or_default()),
                    )
                })
                .when(
                    selected.is_none() && !loading && error.is_none() && items.is_empty(),
                    |this| {
                        this.child(
                            div()
                                .pt(px(24.))
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(if zh {
                                    "没有可读取的本机历史。"
                                } else {
                                    "No native history is available to read."
                                }),
                        )
                    },
                )
                .when(selected.is_none() && !items.is_empty(), |this| {
                    this.children(items.into_iter().map(|item| {
                        let key = format!("catalog-history-{}-{}", item.provider, item.native_id);
                        let aria = format!("{} · {}", item.title, item.provider);
                        let read = item.clone();
                        div()
                            .id(SharedString::from(key.clone()))
                            .accessibility_id(key)
                            .role(Role::Button)
                            .aria_label(aria)
                            .rounded(px(8.))
                            .border_1()
                            .border_color(p.border)
                            .bg(p.control)
                            .p(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .cursor_pointer()
                            .hover(move |this| this.bg(p.fill_hover))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.read(read.clone(), cx)),
                            )
                            .child(tile(&item.provider, 22., &p))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child(item.title),
                                    )
                                    .child(div().text_size(px(11.)).text_color(p.muted).child(
                                        format!(
                                            "{} · {}",
                                            item.provider,
                                            history_stamp(&item.updated_at)
                                        ),
                                    ))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.5))
                                            .text_color(p.faint)
                                            .child(item.cwd.unwrap_or_else(|| {
                                                if zh {
                                                    "未记录工作目录".into()
                                                } else {
                                                    "No recorded working directory".into()
                                                }
                                            })),
                                    ),
                            )
                            .child(div().text_size(px(11.)).text_color(p.primary).child(if zh {
                                "读取"
                            } else {
                                "Read"
                            }))
                    }))
                })
        }
    }
}

mod terminal_catalog {
    use super::history::CatalogHistory;
    use super::*;
    use base64::Engine as _;
    use gpui_kit::component::input::{Input, InputEvent, InputState};
    use serde_json::{Value, json};
    use std::collections::{HashMap, HashSet};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum CatalogScope {
        Current,
        All,
        Active,
        Recent,
        Followed,
        Bookmarked,
        Archived,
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
        Page,
    }
    #[derive(Clone, Debug, Default)]
    struct CatalogPreview {
        text: String,
        issue: Option<String>,
        complete: bool,
    }
    struct PreviewJob {
        id: String,
        version: String,
        method: &'static str,
        params: Value,
        generation: u64,
    }
    #[derive(Clone)]
    struct FilterOption {
        value: Option<String>,
        label: String,
        selected: bool,
    }

    pub struct TerminalsPage {
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        pub p: Palette,
        focus: FocusHandle,
        search: Entity<InputState>,
        scope: CatalogScope,
        layout: CatalogLayout,
        project: Option<String>,
        directory: Option<String>,
        status: Option<String>,
        popup: Option<CatalogPopup>,
        card_menu: Option<String>,
        card_menu_above: bool,
        previews: HashMap<String, CatalogPreview>,
        preview_versions: HashMap<String, String>,
        preview_queue: VecDeque<PreviewJob>,
        previews_in_flight: usize,
        preview_generation: u64,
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
                    "搜索终端或输出"
                } else {
                    "Search terminals or output"
                })
            });
            let subscriptions = vec![
                cx.subscribe(&store, |this, _, event: &StoreEvent, cx| {
                    if matches!(event, StoreEvent::Ready | StoreEvent::Changed) {
                        if matches!(event, StoreEvent::Ready) {
                            // Retry bounded previews after reconnect and fence any
                            // response still arriving from the previous client.
                            this.preview_versions.clear();
                            this.preview_queue.clear();
                            this.preview_generation = this.preview_generation.wrapping_add(1);
                        }
                        cx.notify();
                    }
                }),
                cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }),
            ];
            Self {
                store,
                shell,
                p,
                focus: cx.focus_handle(),
                search,
                scope: CatalogScope::Current,
                layout: CatalogLayout::Cards,
                project: None,
                directory: None,
                status: None,
                popup: None,
                card_menu: None,
                card_menu_above: false,
                previews: HashMap::new(),
                preview_versions: HashMap::new(),
                preview_queue: VecDeque::new(),
                previews_in_flight: 0,
                preview_generation: 0,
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

        fn toggle_popup(
            &mut self,
            popup: CatalogPopup,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            self.card_menu = None;
            self.popup = (self.popup != Some(popup)).then_some(popup);
            if self.popup.is_some() {
                window.focus(&self.focus, cx);
            }
            cx.notify();
        }
        fn select_filter(
            &mut self,
            popup: CatalogPopup,
            value: Option<String>,
            cx: &mut Context<Self>,
        ) {
            match popup {
                CatalogPopup::Project => {
                    self.project = value;
                    self.directory = None;
                }
                CatalogPopup::Directory => self.directory = value,
                CatalogPopup::Status => self.status = value,
                CatalogPopup::Page => {}
            }
            self.popup = None;
            self.selected.clear();
            cx.notify();
        }
        fn set_scope(&mut self, scope: CatalogScope, cx: &mut Context<Self>) {
            self.scope = scope;
            self.popup = None;
            self.selected.clear();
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
                let (store, p) = (self.store.clone(), self.p);
                self.history = Some(cx.new(|cx| CatalogHistory::new(store, p, window, cx)));
            }
            self.popup = None;
            cx.notify();
        }

        /// Queue only stale previews. `pump_previews` is the single scheduler, so
        /// snapshot churn cannot create overlapping batches above the four-RPC cap.
        fn ensure_previews(&mut self, sessions: &[Session], cx: &mut Context<Self>) {
            let generation = self.preview_generation;
            for session in sessions.iter().take(80) {
                let version = format!(
                    "{}:{}:{}:{}",
                    session.updated_at, session.mode, session.read_only, session.status
                );
                if self.preview_versions.get(&session.id) == Some(&version) {
                    continue;
                }
                self.preview_versions
                    .insert(session.id.clone(), version.clone());
                self.preview_queue.retain(|job| job.id != session.id);
                let method = if session.mode == "chat" || session.read_only {
                    "chat.read"
                } else {
                    "terminal.read"
                };
                let params = if method == "terminal.read" {
                    json!({"sessionId": session.id, "tail": true, "limit": 8192})
                } else {
                    // `chat.read` is bounded and does not acknowledge replies.
                    json!({"sessionId": session.id, "limit": 120})
                };
                self.preview_queue.push_back(PreviewJob {
                    id: session.id.clone(),
                    version,
                    method,
                    params,
                    generation,
                });
            }
            self.pump_previews(cx);
        }

        fn pump_previews(&mut self, cx: &mut Context<Self>) {
            while self.previews_in_flight < 4 {
                let Some(job) = self.preview_queue.pop_front() else {
                    break;
                };
                let PreviewJob {
                    id,
                    version,
                    method,
                    params,
                    generation,
                } = job;
                // Create and poll the transport future only after this job owns one
                // of the four scheduler slots (safe even if request creation is eager).
                let request = self.store.read(cx).request(method, params);
                self.previews_in_flight += 1;
                cx.spawn(async move |this, cx| {
                    let preview = match request.await {
                        Ok(value) if method == "terminal.read" => terminal_preview(&value),
                        Ok(value) => chat_preview(&value),
                        Err(error) => CatalogPreview {
                            text: String::new(),
                            issue: Some(error.message),
                            complete: true,
                        },
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.previews_in_flight = this.previews_in_flight.saturating_sub(1);
                        if this.preview_generation == generation
                            && this.preview_versions.get(&id) == Some(&version)
                        {
                            this.previews.insert(id, preview);
                            cx.notify();
                        }
                        this.pump_previews(cx);
                    });
                })
                .detach();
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
            let targets = self.store.read(cx).sessions.iter()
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
            }).collect::<Vec<_>>();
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
                let failed = outcomes.iter().find_map(|(_, result)| {
                    result.as_ref().err().map(|error| error.message.clone())
                });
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

        fn visible_sessions(&self, cx: &App) -> Vec<Session> {
            let store = self.store.read(cx);
            let query = self.search.read(cx).value().to_lowercase();
            let recent_sessions = self
                .shell
                .upgrade()
                .map(|shell| shell.read(cx).recent_sessions.clone())
                .unwrap_or_default();
            let recent_index = recent_sessions
                .into_iter()
                .enumerate()
                .map(|(index, id)| (id, index))
                .collect::<HashMap<_, _>>();
            let candidates = store
                .sessions
                .iter()
                .filter(|session| session.code_review.is_none())
                .cloned()
                .collect::<Vec<_>>();
            let mut visible = candidates
                .iter()
                .filter(|session| {
                    let visibility = store.page_visibility(session);
                    let scope = match self.scope {
                        CatalogScope::Current => store.current_terminal(session),
                        CatalogScope::All => visibility != "removed",
                        CatalogScope::Active => visibility == "active" && catalog_active(session),
                        CatalogScope::Recent => {
                            visibility != "removed" && recent_index.contains_key(&session.id)
                        }
                        CatalogScope::Followed => visibility != "removed" && session.followed,
                        CatalogScope::Bookmarked => visibility != "removed" && session.bookmarked,
                        CatalogScope::Archived => {
                            visibility != "removed"
                                && (visibility == "archived" || session.archived)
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
                        .map(|preview| preview.text.as_str())
                        .unwrap_or_default();
                    let search = query.is_empty()
                        || format!(
                            "{} {} {} {} {} {}",
                            session.title,
                            session.provider,
                            project_name,
                            branch,
                            session.worktree_path.as_deref().unwrap_or_default(),
                            preview
                        )
                        .to_lowercase()
                        .contains(&query);
                    scope && project && directory && status && search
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

        fn filters_locked(&self, cx: &App) -> bool {
            !self.search.read(cx).value().is_empty()
                || self.project.is_some()
                || self.directory.is_some()
                || self.status.is_some()
        }

        fn render_filter(
            &self,
            kind: CatalogPopup,
            id: &'static str,
            label: &'static str,
            value: String,
            options: Vec<FilterOption>,
            cx: &mut Context<Self>,
        ) -> AnyElement {
            let p = self.p;
            let page = cx.weak_entity();
            let open = self.popup == Some(kind);
            let mut button = div()
                .id(id)
                .relative()
                .w(px(match kind {
                    CatalogPopup::Directory => 106.,
                    _ => 81.,
                }))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(div().text_size(px(11.)).text_color(p.muted).child(label))
                .child(
                    div()
                        .id(SharedString::from(format!("{id}-trigger")))
                        .accessibility_id(format!("{id}-trigger"))
                        .role(Role::Button)
                        .h(px(24.))
                        .px(px(8.))
                        .rounded(px(7.))
                        .bg(p.control)
                        .border_1()
                        .border_color(if open { p.primary } else { p.border })
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .cursor_pointer()
                        .hover(move |style| style.bg(p.fill_hover))
                        .on_click({
                            let page = page.clone();
                            move |_, window, cx| {
                                let _ =
                                    page.update(cx, |page, cx| page.toggle_popup(kind, window, cx));
                            }
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(p.text)
                                .child(value),
                        )
                        .child(icon("chevron-down", 11., p.muted)),
                );
            if open {
                let mut menu = div()
                    .id(SharedString::from(format!("{id}-menu")))
                    .accessibility_id(format!("{id}-menu"))
                    .occlude()
                    .absolute()
                    .top(px(48.))
                    .left_0()
                    .w(px(230.))
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .p(px(5.))
                    .rounded(px(9.))
                    .bg(p.raised)
                    .border_1()
                    .border_color(p.border)
                    .shadow_md()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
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
                        div()
                            .id(SharedString::from(format!(
                                "{id}-{}",
                                pick.as_deref().unwrap_or("all")
                            )))
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .text_size(px(12.))
                            .cursor_pointer()
                            .when(option.selected, |row| {
                                row.bg(p.fill_selected).text_color(p.text)
                            })
                            .when(!option.selected, |row| {
                                row.text_color(p.muted)
                                    .hover(move |style| style.bg(p.fill_hover))
                            })
                            .role(Role::Button)
                            .accessibility_id(option_accessibility_id)
                            .on_click(move |_, _, cx| {
                                let _ = page.update(cx, |page, cx| {
                                    page.select_filter(kind, pick.clone(), cx)
                                });
                            })
                            .child(div().w(px(14.)).when(option.selected, |mark| {
                                mark.child(icon("check", 12., p.primary))
                            }))
                            .child(div().flex_1().min_w_0().truncate().child(option.label)),
                    );
                }
                button = button.child(deferred(menu).with_priority(3));
            }
            button.into_any_element()
        }

        fn render_page_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
            if self.popup != Some(CatalogPopup::Page) {
                return None;
            }
            let (p, zh, page) = (self.p, self.store.read(cx).zh(), cx.weak_entity());
            // `Current` is the safe initial catalogue (and the set used by the
            // sidebar badge). The desktop menu itself exposes exactly these six
            // opt-in scopes; selecting All is what deliberately includes archives.
            let scopes = [
                (
                    CatalogScope::All,
                    if zh { "全部会话" } else { "All sessions" },
                ),
                (CatalogScope::Active, if zh { "活跃" } else { "Active" }),
                (CatalogScope::Recent, if zh { "最近" } else { "Recent" }),
                (
                    CatalogScope::Followed,
                    if zh { "已关注" } else { "Followed" },
                ),
                (
                    CatalogScope::Bookmarked,
                    if zh { "书签" } else { "Bookmarks" },
                ),
                (
                    CatalogScope::Archived,
                    if zh { "已归档" } else { "Archived" },
                ),
            ];
            let mut menu = div()
                .id("terminal-page-menu")
                .accessibility_id("terminal-page-menu")
                .occlude()
                .absolute()
                .top(px(38.))
                .right_0()
                .w(px(230.))
                .p(px(5.))
                .rounded(px(9.))
                .bg(p.raised)
                .border_1()
                .border_color(p.border)
                .shadow_md()
                .flex()
                .flex_col()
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
            for (scope, label) in scopes {
                let scope_id = match scope {
                    CatalogScope::All => "all",
                    CatalogScope::Active => "active",
                    CatalogScope::Recent => "recent",
                    CatalogScope::Followed => "followed",
                    CatalogScope::Bookmarked => "bookmarked",
                    CatalogScope::Archived => "archived",
                    CatalogScope::Current => "current",
                };
                let page = page.clone();
                menu = menu.child(
                    menu_row(
                        SharedString::from(format!("terminal-scope-{scope_id}")),
                        label,
                        self.scope == scope,
                        p,
                    )
                    .on_click(move |_, _, cx| {
                        let _ = page.update(cx, |page, cx| page.set_scope(scope, cx));
                    }),
                );
            }
            menu = menu.child(div().h(px(1.)).my(px(4.)).bg(p.border));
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
            Some(deferred(menu).with_priority(4).into_any_element())
        }

        fn render_card_menu(
            &self,
            session: &Session,
            cx: &mut Context<Self>,
        ) -> Option<AnyElement> {
            if self.card_menu.as_deref() != Some(session.id.as_str()) {
                return None;
            }
            let (p, zh, page) = (self.p, self.store.read(cx).zh(), cx.weak_entity());
            let (selected, busy) = (
                self.selected.contains(&session.id),
                self.busy.contains(&session.id),
            );
            let mut menu = div()
                .id(SharedString::from(format!(
                    "terminal-card-menu-{}",
                    session.id
                )))
                .accessibility_id(format!("terminal-card-menu-{}", session.id))
                .occlude()
                .absolute()
                .right_0()
                .when(self.card_menu_above, |menu| menu.bottom(px(34.)))
                .when(!self.card_menu_above, |menu| menu.top(px(34.)))
                .w(px(210.))
                .max_h(px(220.))
                .overflow_y_scroll()
                .p(px(5.))
                .rounded(px(9.))
                .bg(p.raised)
                .border_1()
                .border_color(p.border)
                .shadow_md()
                .flex()
                .flex_col()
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
            for (name, label, patch) in [
                (
                    "pin",
                    if session.pinned {
                        if zh { "取消固定" } else { "Unpin" }
                    } else if zh {
                        "固定"
                    } else {
                        "Pin"
                    },
                    json!({"pinned": !session.pinned}),
                ),
                (
                    "bookmark",
                    if session.bookmarked {
                        if zh {
                            "移除书签"
                        } else {
                            "Remove bookmark"
                        }
                    } else if zh {
                        "书签"
                    } else {
                        "Bookmark"
                    },
                    json!({"bookmarked": !session.bookmarked}),
                ),
            ] {
                let (page, session) = (page.clone(), session.clone());
                menu = menu.child(
                    menu_row(
                        SharedString::from(format!("terminal-{name}")),
                        label,
                        false,
                        p,
                    )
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
            let (archive_page, archive_session) = (page.clone(), session.clone());
            let active = catalog_active(session) && !session.archived;
            menu = menu.child(
                menu_row(
                    "terminal-archive".into(),
                    if session.archived {
                        if zh { "取消归档" } else { "Unarchive" }
                    } else if zh {
                        "归档"
                    } else {
                        "Archive"
                    },
                    false,
                    p,
                )
                .when(active || busy, |row| row.opacity(0.4))
                .on_click(move |_, _, cx| {
                    if !active && !busy {
                        let patch = json!({"archived": !archive_session.archived});
                        let _ = archive_page.update(cx, |page, cx| {
                            page.organize(archive_session.clone(), patch, cx)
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
                        "关注"
                    } else {
                        "Follow"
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
            Some(deferred(menu).with_priority(4).into_any_element())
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
                                .child(div().text_size(px(10.5)).text_color(p.muted).child(
                                    if zh {
                                        "选择不会打开或恢复进程"
                                    } else {
                                        "Selecting does not open or resume a process"
                                    },
                                )),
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
                                    .on_click(
                                        move |_, window, cx| {
                                            let _ = history_page.update(cx, |page, cx| {
                                                page.toggle_history(window, cx)
                                            });
                                        },
                                    ),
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
                                .child(crate::settings::terminal_icons::mark(
                                    session_agent(session),
                                    20.,
                                    p,
                                    &store.settings,
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(session.title.clone()),
                                )
                                .child(status_pill(session, p, zh)),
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
                                .child(session.worktree_path.clone().unwrap_or_else(|| "—".into())),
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
                                .text_size(px(11.))
                                .text_color(if preview.issue.is_some() {
                                    p.danger
                                } else {
                                    p.muted
                                })
                                .child(
                                    preview.issue.clone().unwrap_or_else(|| {
                                        preview_text(session, &preview, zh, false)
                                    }),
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
                                    .on_click(
                                        move |_, window, cx| {
                                            let _ = shell.update(cx, |shell, cx| {
                                                shell.open_session(open.clone(), window, cx)
                                            });
                                        },
                                    ),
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
                                    .on_click(
                                        move |_, _, cx| {
                                            let followed = !follow_session.followed;
                                            let _ = follow_page.update(cx, |page, cx| {
                                                page.follow_one(
                                                    follow_session.clone(),
                                                    followed,
                                                    cx,
                                                )
                                            });
                                        },
                                    ),
                                ),
                        ),
                )
                .into_any_element()
        }

        fn render_catalog_rows(
            &self,
            sessions: &[Session],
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
                let (inspected, busy, expanded) = (
                    self.inspected.as_ref() == Some(&session.id),
                    self.busy.contains(&session.id),
                    self.expanded.contains(&session.id),
                );
                let (page, inspect_page, shell) =
                    (cx.weak_entity(), cx.weak_entity(), self.shell.clone());
                let (open, card_session, menu_id) =
                    (session.id.clone(), session.clone(), session.id.clone());
                let menu_page = page.clone();
                let source = session.id.clone();
                let reorder_disabled = self.ordering || self.filters_locked(cx);
                let before = (index > 0).then(|| sessions[index - 1].id.clone());
                let after = (index + 1 < sessions.len()).then(|| sessions[index + 1].id.clone());
                let ordered = sessions.to_vec();
                let menu = self.render_card_menu(session, cx);
                let head = div()
                    .flex_none()
                    .flex()
                    .items_start()
                    .gap(px(8.))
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
                                    .child(crate::settings::terminal_icons::mark(
                                        session_agent(session),
                                        16.,
                                        p,
                                        settings,
                                    ))
                                    .when(session.pinned, |title| {
                                        title.child(icon("bookmark", 13., p.muted))
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(session.title.clone()),
                                    ),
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
                    .child(status_pill(session, p, zh));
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
                        crate::icon_button(
                            SharedString::from(format!("terminal-more-{}", session.id)),
                            "ellipsis",
                            &p,
                        )
                        .accessibility_id(format!("terminal-more-{}", session.id))
                        .role(Role::Button)
                        .on_click(move |event: &ClickEvent, window, cx| {
                            let _ = menu_page.update(cx, |page, cx| {
                                let opening = page.card_menu.as_deref() != Some(&menu_id);
                                page.card_menu = opening.then_some(menu_id.clone());
                                if opening {
                                    window.focus(&page.focus, cx);
                                    page.card_menu_above = f32::from(event.position().y)
                                        > f32::from(window.viewport_size().height) - 230.;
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
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_size(px(10.5))
                    .text_color(p.muted)
                    .cursor_pointer()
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
                            "▾ 目录与会话信息"
                        } else {
                            "▾ Directory and session info"
                        }
                    } else if zh {
                        "▸ 目录与会话信息"
                    } else {
                        "▸ Directory and session info"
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
                                            session
                                                .worktree_path
                                                .clone()
                                                .unwrap_or_else(|| "—".into()),
                                        ),
                                )
                                .child(format!(
                                    "{} · {} · {}",
                                    session.provider,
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
                let card = div()
                    .id(SharedString::from(format!("terminal-{}", session.id)))
                    .accessibility_id(format!("terminal-card-{}", session.id))
                    .role(Role::Button)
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
                            .min_h(px(48.))
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(7.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                    })
                    .bg(if inspected {
                        p.fill_selected
                    } else {
                        p.control
                    })
                    .border_1()
                    .border_color(if inspected { p.primary } else { p.border })
                    .cursor_pointer()
                    .hover(move |style| style.bg(p.fill_hover))
                    .on_click(move |_, _, cx| {
                        let _ = inspect_page
                            .update(cx, |page, cx| page.inspect(card_session.id.clone(), cx));
                    })
                    .when(missing, |card| card.opacity(0.85))
                    .when(busy, |card| card.opacity(0.65));
                // Build only the active layout branch. Using two conditional closures here
                // would move the non-cloneable GPUI element trees (`head` and `actions`)
                // twice, even though only one condition can be true at runtime.
                let preview_value = preview
                    .issue
                    .clone()
                    .unwrap_or_else(|| preview_text(session, &preview, zh, true));
                let preview_id = SharedString::from(format!("terminal-preview-{}", session.id));
                let card = if self.layout == CatalogLayout::Cards {
                    card.child(head)
                        .child(
                            div()
                                .id(preview_id.clone())
                                .accessibility_id(preview_id.clone())
                                .role(Role::Label)
                                .aria_label(preview_value.clone())
                                .h(px(16.))
                                .flex_none()
                                .truncate()
                                .font_family(crate::MONO_FONT).text_size(px(12.))
                                .text_color(if preview.issue.is_some() {
                                    p.danger
                                } else {
                                    p.muted
                                })
                                .child(preview_value),
                        )
                        .child(details)
                        .when(missing, |card| card.child(div().text_size(px(11.5)).text_color(p.muted)
                            .child(if zh { "目录不可用；历史仍可阅读，重新定位后才可继续。" } else { "Working directory is unavailable; history remains readable and can continue after relocation." })))
                        .child(actions)
                } else {
                    card.child(head)
                        .child(
                            div()
                                .id(preview_id.clone())
                                .accessibility_id(preview_id)
                                .role(Role::Label)
                                .aria_label(preview_value.clone())
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child(preview_value),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(p.faint)
                                .child(catalog_date(&session.updated_at, zh)),
                        )
                        .child(actions)
                };
                rows = rows.child(card);
            }
            rows.into_any_element()
        }
    }

    impl Render for TerminalsPage {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = self.p;
            let snapshot_sessions = self
                .store
                .read(cx)
                .sessions
                .iter()
                .filter(|session| session.code_review.is_none())
                .cloned()
                .collect::<Vec<_>>();
            self.ensure_previews(&snapshot_sessions, cx);
            let sessions = self.visible_sessions(cx);
            let store = self.store.read(cx);
            let zh = store.zh();
            let running = sessions
                .iter()
                .filter(|session| catalog_state(session) == "running")
                .count();
            let needs = sessions
                .iter()
                .filter(|session| catalog_state(session) == "needs")
                .count();
            let summary = catalog_summary(sessions.len(), running, needs, zh);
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
            let (settings, projects, trees) = (
                store.settings.clone(),
                store.projects.clone(),
                store.trees.clone(),
            );

            let (header_page, history_page) = (cx.weak_entity(), cx.weak_entity());
            let selected_count = self.selected.len();
            let (follow_page, unfollow_page, clear_page) =
                (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
            let inspected = self
                .inspected
                .as_ref()
                .and_then(|id| snapshot_sessions.iter().find(|session| &session.id == id))
                .cloned();
            let history = self.history.clone();
            let sidebar = self
                .shell
                .upgrade()
                .map(|shell| shell.read(cx).catalog_sidebar_width())
                .unwrap_or(0.);
            let width = f32::from(window.viewport_size().width);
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

            let mut content = div()
                .w_full()
                .pb(px(14.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(56.))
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
                                        .child(if zh { "所有终端" } else { "All terminals" }),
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
                                    crate::icon_button("terminal-page-options", "ellipsis", &p)
                                        .accessibility_id("terminal-page-options")
                                        .role(Role::Button)
                                        .on_click(move |_, window, cx| {
                                            let _ = header_page.update(cx, |page, cx| {
                                                page.toggle_popup(CatalogPopup::Page, window, cx)
                                            });
                                        }),
                                )
                                .when_some(self.render_page_menu(cx), |root, menu| {
                                    root.child(menu)
                                }),
                        ),
                )
                .child(
                    div()
                        .min_h(px(72.))
                        .flex_none()
                        .pl(px(35.))
                        .pr(px(46.))
                        .pb(px(10.))
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap(px(12.))
                        .child(
                            div()
                                .w(px(360.))
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(div().text_size(px(11.)).text_color(p.muted).child(if zh {
                                    "搜索"
                                } else {
                                    "Search"
                                }))
                                .child(
                                    div()
                                        .h(px(32.))
                                        .px(px(9.))
                                        .rounded(px(8.))
                                        .bg(p.control)
                                        .border_1()
                                        .border_color(p.border)
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .child(icon("search", 14., p.muted))
                                        .child(
                                            div().flex_1().min_w_0().child(
                                                Input::new(&self.search)
                                                    .appearance(false)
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
                            cx,
                        ))
                        .child(self.render_filter(
                            CatalogPopup::Directory,
                            "terminal-directory",
                            if zh { "目录" } else { "Directory" },
                            directory_label,
                            directory_options,
                            cx,
                        ))
                        .child(self.render_filter(
                            CatalogPopup::Status,
                            "terminal-status",
                            if zh { "状态" } else { "Status" },
                            status_label,
                            status_options,
                            cx,
                        ))
                        .child(
                            div()
                                .w(px(82.))
                                .flex_none()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(div().text_size(px(11.)).text_color(p.muted).child(if zh {
                                    "显示方式"
                                } else {
                                    "Display"
                                }))
                                .child(
                                    div()
                                        .h(px(28.))
                                        .p(px(2.))
                                        .rounded(px(7.))
                                        .bg(p.soft)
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
                                },
                            ))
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
                .child(
                    self.render_catalog_rows(
                        &sessions, &projects, &trees, &settings, zh, columns, cx,
                    ),
                );

            if sessions.is_empty() {
                let empty_page = cx.weak_entity();
                let search = self.search.clone();
                content = content.child(
                    div().mt(px(45.)).flex().justify_center().child(
                        div()
                            .w(px(440.))
                            .p(px(24.))
                            .rounded(px(10.))
                            .bg(p.raised)
                            .border_1()
                            .border_color(p.border)
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(if zh {
                                "没有匹配终端"
                            } else {
                                "No matching terminals"
                            }))
                            .child(div().text_size(px(12.)).text_color(p.muted).child(if zh {
                                "清除筛选，或选择其他项目和目录。"
                            } else {
                                "Clear filters or choose another project and directory."
                            }))
                            .child(
                                action_button(
                                    "terminal-clear-filters",
                                    if zh { "清除筛选" } else { "Clear filters" },
                                    false,
                                    p,
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = empty_page.update(cx, |page, cx| {
                                        page.project = None;
                                        page.directory = None;
                                        page.status = None;
                                        page.scope = CatalogScope::All;
                                        search.update(cx, |input, cx| {
                                            input.set_value("", window, cx)
                                        });
                                        cx.notify();
                                    });
                                }),
                            ),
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
                        this.popup = None;
                        this.card_menu = None;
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
                        .child(content),
                )
                .when_some(inspected, |root, session| {
                    root.child(self.render_inspector(&session, stacked.then_some(rail_height), cx))
                })
                .when_some(history, |root, history| {
                    root.child(
                        div()
                            .when(!stacked, |rail| {
                                rail.w(px(360.)).h_full().pt(px(44.)).border_l_1()
                            })
                            .when(stacked, |rail| rail.w_full().h(rail_height).border_t_1())
                            .flex_none()
                            .border_color(p.border)
                            .child(history),
                    )
                })
        }
    }

    fn menu_row(id: SharedString, label: &str, selected: bool, p: Palette) -> Stateful<Div> {
        let accessibility_id = id.clone();
        div()
            .id(id)
            .accessibility_id(accessibility_id)
            .role(Role::Button)
            .h(px(28.))
            .px(px(8.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(7.))
            .text_size(px(12.))
            .cursor_pointer()
            .hover(move |style| style.bg(p.fill_hover))
            .child(
                div()
                    .w(px(14.))
                    .when(selected, |mark| mark.child(icon("check", 12., p.primary))),
            )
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
            .size(px(28.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(disabled, |button| button.opacity(0.35))
            .when(!disabled, |button| {
                button.hover(move |style| style.bg(p.fill_hover))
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
            .flex_1()
            .h_full()
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.5))
            .cursor_pointer()
            .when(selected, |button| button.bg(p.control).text_color(p.text))
            .when(!selected, |button| button.text_color(p.muted))
            .on_click(move |_, _, cx| on_pick(cx))
            .child(label)
    }
    fn status_pill(session: &Session, p: Palette, zh: bool) -> Div {
        let state = catalog_state(session);
        let color = match state {
            "needs" => p.warning,
            "running" => p.running,
            "failed" => p.danger,
            "stalled" => p.warning,
            _ => p.muted,
        };
        div()
            .h(px(20.))
            .px(px(7.))
            .rounded_full()
            .bg(color.opacity(0.13))
            .text_color(color)
            .text_size(px(10.5))
            .flex()
            .items_center()
            .child(catalog_status(session, zh))
    }
    fn provider_name(store: &Store, id: &str) -> String {
        store
            .providers
            .iter()
            .find(|provider| provider.id == id)
            .map(|provider| provider.name.clone())
            .unwrap_or_else(|| id.to_owned())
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
            if zh { "打开 Chat" } else { "Open chat" }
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
    fn catalog_summary(total: usize, running: usize, needs: usize, zh: bool) -> String {
        let mut parts = vec![if zh {
            format!("{total} 个终端")
        } else {
            format!(
                "{total} {}",
                if total == 1 { "terminal" } else { "terminals" }
            )
        }];
        if running > 0 {
            parts.push(if zh {
                format!("{running} 个运行中")
            } else {
                format!("{running} running")
            });
        }
        if needs > 0 {
            parts.push(if zh {
                format!("{needs} 个需要你")
            } else {
                format!("{needs} need you")
            });
        }
        parts.join(" · ")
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
                                    crate::sidebar::canonical(left)
                                        == crate::sidebar::canonical(right)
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
    fn terminal_preview(value: &Value) -> CatalogPreview {
        let Some(data) = value["data"].as_str() else {
            return CatalogPreview {
                text: String::new(),
                issue: Some("terminal.read returned no data".into()),
                complete: true,
            };
        };
        match base64::engine::general_purpose::STANDARD.decode(data) {
            Ok(bytes) => CatalogPreview {
                text: clean_output(&String::from_utf8_lossy(&bytes)),
                issue: None,
                complete: true,
            },
            Err(error) => CatalogPreview {
                text: String::new(),
                issue: Some(error.to_string()),
                complete: true,
            },
        }
    }
    fn chat_preview(value: &Value) -> CatalogPreview {
        let text = value
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .find_map(|item| {
                if !matches!(item["role"].as_str(), Some("user" | "assistant")) {
                    return None;
                }
                let joined = item["parts"]
                    .as_array()?
                    .iter()
                    .filter(|part| part["type"] == "text")
                    .filter_map(|part| part["text"].as_str().or_else(|| part["data"].as_str()))
                    .collect::<String>();
                (!joined.trim().is_empty()).then_some(joined)
            })
            .map(|text| clean_output(&text))
            .unwrap_or_default();
        CatalogPreview {
            text,
            issue: None,
            complete: true,
        }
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
    mod tests {
        use super::{CatalogPreview, catalog_summary, clean_output, latest_line};
        #[test]
        fn output_preview_removes_ansi_and_controls() {
            assert_eq!(clean_output("\u{1b}[31mred\u{1b}[0m\0\nnext"), "red\nnext");
            assert_eq!(
                clean_output("before\u{1b}]0;private title\u{7}after"),
                "beforeafter"
            );
            assert_eq!(latest_line("one\n\n two "), "two");
        }
        #[test]
        fn summary_uses_the_filtered_set() {
            assert_eq!(catalog_summary(40, 7, 0, true), "40 个终端 · 7 个运行中");
            let _ = CatalogPreview::default();
        }
    }
}

pub(crate) use terminal_catalog::TerminalsPage;

// The runtime keeps resolved inbox records for history. Its InboxItem has a read flag,
// while the decision receipt lives on the matching approval part of the chat item.
#[derive(Clone, Default)]
pub(crate) struct InboxReceipts {
    decisions: std::collections::HashMap<String, bool>,
    pub(crate) accepted_delegations: HashSet<String>,
}

impl InboxReceipts {
    /// A resolution can arrive after a refresh started but before its transcript read finishes.
    pub(crate) fn preserve_resolved(&mut self, live: &Self) {
        for (id, pending) in &live.decisions {
            if !pending {
                self.resolved(id);
            }
        }
    }

    pub(crate) fn resolved(&mut self, id: &str) {
        self.decisions.insert(id.to_owned(), false);
    }

    fn needs_attention(&self, item: &threadterm_client::protocol::InboxItem) -> bool {
        if item.kind == "approval" {
            self.decisions.get(&item.id).copied().unwrap_or(true)
        } else {
            crate::store::actionable(item)
        }
    }
}

/// The visibility RPC retains a worktree's canonical scope even when Git no longer lists it.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScopedVisibility {
    #[serde(flatten)]
    entry: threadterm_client::protocol::CatalogVisibility,
    project_id: Option<String>,
    worktree_path: Option<String>,
}

impl Store {
    // ux-w2 · tabs use the same acceptance receipts as the inbox.
    pub(crate) fn has_pending_acceptance_for(&self, parent_session_id: &str) -> bool {
        self.sessions.iter().any(|session| {
            self.page_visibility(session) == "active"
                && session.delegation.as_ref().is_some_and(|delegation| {
                    delegation.parent_session_id == parent_session_id
                        && delegation.state == "completed"
                        && !self.inbox_receipts.accepted_delegations.contains(&delegation.id)
                })
        })
    }

    pub(crate) fn current_terminal(&self, session: &Session) -> bool {
        session.code_review.is_none() && self.page_visibility(session) == "active"
    }

    pub(crate) fn apply_page_visibility(&mut self, rows: Vec<ScopedVisibility>) {
        self.visibility.clear();
        self.worktree_visibility.clear();
        for row in rows {
            let entry = row.entry;
            if entry.visibility == "active" {
                continue;
            }
            if entry.kind == "worktree"
                && let (Some(project), Some(path)) = (row.project_id, row.worktree_path)
            {
                self.worktree_visibility.insert(
                    (project, crate::sidebar::canonical(&path)),
                    entry.visibility.clone(),
                );
            }
            self.visibility
                .insert((entry.kind, entry.id), entry.visibility);
        }
    }

    /// The page catalogue follows visibleCatalogSnapshot, including the visibility of ancestors.
    pub(crate) fn page_visibility(&self, session: &Session) -> &'static str {
        let visibility = |kind: &str, id: &str| {
            self.visibility
                .get(&(kind.to_owned(), id.to_owned()))
                .map(String::as_str)
        };
        let project = session.project_id.as_deref();
        let folder = session.worktree_path.as_deref().or_else(|| {
            self.projects
                .iter()
                .find(|p| Some(p.id.as_str()) == project)
                .map(|p| p.path.as_str())
        });
        let tree = project.zip(folder).and_then(|(project, path)| {
            self.worktree_visibility
                .get(&(project.to_owned(), crate::sidebar::canonical(path)))
                .map(String::as_str)
        });
        let scopes = [
            visibility("session", &session.id),
            project.and_then(|id| visibility("project", id)),
            tree,
        ];
        if scopes.contains(&Some("removed")) {
            "removed"
        } else if session.archived || scopes.contains(&Some("archived")) {
            "archived"
        } else {
            "active"
        }
    }

    pub(crate) fn needs_attention(&self, item: &threadterm_client::protocol::InboxItem) -> bool {
        self.inbox_receipts.needs_attention(item)
            && self
                .session(&item.session_id)
                .is_some_and(|s| self.page_visibility(s) != "removed")
    }

    pub(crate) fn pending_work_count(&self) -> usize {
        let parents: HashSet<_> = self
            .sessions
            .iter()
            .filter(|s| {
                s.mode == "chat" && s.delegation.is_none() && self.page_visibility(s) == "active"
            })
            .map(|s| &s.id)
            .collect();
        let acceptances = self
            .sessions
            .iter()
            .filter(|s| {
                self.page_visibility(s) == "active"
                    && s.delegation.as_ref().is_some_and(|d| {
                        d.state == "completed"
                            && parents.contains(&d.parent_session_id)
                            && !self.inbox_receipts.accepted_delegations.contains(&d.id)
                    })
            })
            .count();
        self.inbox_items
            .iter()
            .filter(|i| self.needs_attention(i))
            .count()
            + acceptances
    }
}

/// A plain transcript read has no acknowledgement side effects. Read a short tail first, then
/// look further back only for outstanding IDs that were absent from it.
pub(crate) async fn page_snapshot(
    client: threadterm_client::Client,
    mut receipts: InboxReceipts,
) -> anyhow::Result<(threadterm_client::protocol::Snapshot, InboxReceipts)> {
    use futures::StreamExt as _;
    use threadterm_client::protocol::{ChatItem, Snapshot};
    let data = client
        .call::<serde_json::Value>("runtime.snapshot", serde_json::json!({}))
        .await?;
    receipts.accepted_delegations = data["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let d = s.get("delegation")?;
            d.get("acceptance").filter(|receipt| !receipt.is_null())?;
            d["id"].as_str().map(str::to_owned)
        })
        .collect();
    let snapshot: Snapshot = serde_json::from_value(data)?;
    let mut by_session = std::collections::HashMap::<String, HashSet<String>>::new();
    for item in snapshot.inbox.iter().filter(|item| item.kind == "approval") {
        if receipts.decisions.get(&item.id) != Some(&false) {
            by_session
                .entry(item.session_id.clone())
                .or_default()
                .insert(item.id.clone());
        }
    }
    let checks = futures::stream::iter(by_session)
        .map(|(session, mut ids)| {
            let client = &client;
            async move {
                let mut checked = Vec::new();
                for limit in [Some(120usize), Some(2000), None] {
                    let mut args = serde_json::json!({"sessionId":session});
                    if let Some(limit) = limit {
                        args["limit"] = limit.into();
                    } else if client.principal.starts_with("peer:") {
                        break;
                    }
                    let Ok(items) = client.call::<Vec<ChatItem>>("chat.read", args).await else {
                        break;
                    };
                    let complete = limit.is_none_or(|limit| items.len() < limit);
                    for item in items {
                        if ids.remove(&item.id) {
                            let pending = item.parts.iter().any(|p| {
                                p.kind == "approval"
                                    && matches!(p.status.as_deref(), Some("pending" | "submitting"))
                            });
                            checked.push((item.id, pending));
                        }
                    }
                    // A missing or truncated transcript is not a resolution receipt.
                    if complete || ids.is_empty() {
                        break;
                    }
                }
                // A truncated read or a transport error cannot establish that an outstanding request
                // closed. Keep it visible and let the next successful refresh recover its receipt.
                checked
            }
        })
        .buffer_unordered(3)
        .collect::<Vec<_>>()
        .await;
    receipts.decisions.extend(checks.into_iter().flatten());
    Ok((snapshot, receipts))
}

#[cfg(test)]
mod receipt_tests {
    use super::InboxReceipts;
    use threadterm_client::protocol::InboxItem;

    #[test]
    fn reading_a_question_preserves_it_until_its_own_decision_resolves() {
        let mut receipts = InboxReceipts::default();
        let item: InboxItem =
            serde_json::from_value(serde_json::json!({"id":"q","kind":"approval","read":true}))
                .unwrap();
        receipts.decisions.insert(item.id.clone(), true);
        assert!(receipts.needs_attention(&item));
        receipts.resolved("a-different-question");
        assert!(receipts.needs_attention(&item));
        receipts.resolved(&item.id);
        assert!(!receipts.needs_attention(&item));
    }
}

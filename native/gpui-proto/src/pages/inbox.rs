use super::*;
use crate::widgets_status::{StatusWord, status_word};

fn notice_menu_item(id: String, label: &str, p: Palette) -> gpui_kit::base::Button {
    mac::menu_item(id.clone(), label, p.into(), false, false)
        .accessibility_id(id)
        .child(label.to_owned())
}

fn acceptance_archive_error(message: &str, zh: bool) -> String {
    let lower = message.to_lowercase();
    if lower.contains("revision_conflict") {
        return if zh {
            "子任务刚刚更新。请重试归档。"
        } else {
            "The delegated session was just updated. Try archiving again."
        }
        .into();
    }
    if zh {
        "暂时无法归档子任务。请打开子任务后重试。"
    } else {
        "This delegated session can't be archived right now. Open it and try again."
    }
    .into()
}

/// The two stable inbox surfaces.  Pending work deliberately never changes tab
/// merely because a record was read.
#[derive(Clone, Copy, Eq, PartialEq)]
enum InboxTab {
    Pending,
    Activity,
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

    /// Aggregate supervision status for Settings.
    pub(crate) fn summary(&self) -> (usize, usize) {
        (self.observations.len(), self.alerts.len())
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
    focus: FocusHandle,
    scroll: ScrollHandle,
    row_focus: HashMap<String, FocusHandle>,
    row_anchors: HashMap<String, ScrollAnchor>,
    keyboard_row: Option<String>,
    layer_return_focus: Option<WeakFocusHandle>,
    send_back: Option<Session>,
    send_back_note: Entity<InputState>,
    order_initialized: bool,
    ordered_ids: Vec<String>,
    pending_ids: Vec<String>,
    decisions: HashMap<String, Decision>,
    question_picks: HashMap<(String, String), Vec<String>>,
    pending_decision: Option<PendingDecision>,
    decision_busy: Option<String>,
    decision_session: Option<String>,
    notice_summaries: HashMap<String, String>,
    failures: HashMap<String, String>,
    rules_open: bool,
    rules_revision: i64,
    rules_enabled: bool,
    rules_minutes: i64,
    rules_threshold: i64,
    rules_saving: bool,
    rules_issue: Option<String>,
    notice_menu: Option<String>,
    notice_menu_bounds: Option<Bounds<Pixels>>,
    notice_detail: Option<InboxItem>,
    notice_technical_open: bool,
    answer_item: Option<String>,
    tab: InboxTab,
    _subscriptions: Vec<Subscription>,
}

impl InboxPage {
    fn pending_section(&self, title: &'static str, count: usize, rows: Div) -> Div {
        let p = self.p;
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
                    .child(format!("{title} · {count}")),
            )
            .child(
                rows.rounded(px(12.))
                    .bg(if p.dark { p.raised } else { p.control })
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden(),
            )
    }

    pub fn new(
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let zh = store.read(cx).zh();
        let send_back_note = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if zh {
                "说明需要补充或修改的内容…"
            } else {
                "Describe what should change…"
            })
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
        let mut page = Self {
            store,
            shell,
            p,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            row_focus: HashMap::new(),
            row_anchors: HashMap::new(),
            keyboard_row: None,
            layer_return_focus: None,
            send_back: None,
            send_back_note,
            order_initialized: false,
            ordered_ids: Vec::new(),
            pending_ids: Vec::new(),
            decisions: HashMap::new(),
            question_picks: HashMap::new(),
            pending_decision: None,
            decision_busy: None,
            decision_session: None,
            notice_summaries: HashMap::new(),
            failures: HashMap::new(),
            rules_open: false,
            rules_revision: 0,
            rules_enabled: rules.enabled,
            rules_minutes: rules.range_minutes,
            rules_threshold: i64::from(rules.threshold),
            rules_saving: false,
            rules_issue: None,
            notice_menu: None,
            notice_menu_bounds: None,
            notice_detail: None,
            notice_technical_open: false,
            answer_item: None,
            tab: InboxTab::Pending,
            _subscriptions: vec![send_back_input, changed, release],
        };
        page.sync_decisions(cx);
        page
    }

    fn sync_decisions(&mut self, cx: &mut Context<Self>) {
        let actionable_ids: HashSet<_> = self
            .store
            .read(cx)
            .inbox_items
            .iter()
            .filter(|item| self.store.read(cx).needs_attention(item))
            .map(|item| item.id.clone())
            .collect();
        self.notice_summaries
            .retain(|id, _| actionable_ids.contains(id));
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

        let errors: Vec<_> = self
            .store
            .read(cx)
            .inbox_items
            .iter()
            .filter(|item| item.kind == "error" && self.store.read(cx).needs_attention(item))
            .filter(|item| !self.notice_summaries.contains_key(&item.id))
            .cloned()
            .collect();
        for item in errors {
            // The snapshot intentionally omits inbox.data. The matching turn's
            // persisted error part is the only available one-line explanation.
            self.notice_summaries.insert(item.id.clone(), String::new());
            let request = self.store.read(cx).request(
                "chat.read",
                json!({"sessionId": item.session_id, "limit": 2000}),
            );
            cx.spawn(async move |this, cx| {
                let summary = request
                    .await
                    .ok()
                    .and_then(|value| serde_json::from_value::<Vec<ChatItem>>(value).ok())
                    .and_then(|items| error_summary(&items, &item));
                let _ = this.update(cx, |page, cx| {
                    if page.store.read(cx).inbox_items.iter().any(|candidate| {
                        candidate.id == item.id && page.store.read(cx).needs_attention(candidate)
                    }) {
                        page.notice_summaries
                            .insert(item.id, summary.unwrap_or_default());
                        cx.notify();
                    }
                });
            })
            .detach();
        }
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
                    page.store.update(cx, |store, cx| {
                        // The action has committed even if its outbox event or
                        // follow-up snapshot is delayed. Retire exactly this row
                        // now so a second click cannot submit a fresh operation.
                        store.resolve_inbox_item(&pending.item_id, cx);
                        store.reload_soon(cx);
                    });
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
        if self.decision_busy.is_some() {
            return;
        }
        let Some(delegation) = child.delegation.as_ref() else {
            return;
        };
        let id = child.id.clone();
        self.decision_busy = Some(id.clone());
        self.failures.remove(&id);
        let accepting = decision == "accept";
        let accepted_once = accepting
            && self
                .store
                .read(cx)
                .inbox_receipts
                .archive_receipt(&id)
                .is_some_and(|receipt| receipt.accepted);
        let decision_operation = if accepting {
            self.store
                .update(cx, |store, _| store.begin_accept_archive(child))
        } else {
            operation_id()
        };
        let mut params = json!({"delegationId":delegation.id,"decision":decision,"operationId":decision_operation});
        if let Some(note) = note {
            params["note"] = json!(note);
        }
        let request =
            (!accepted_once).then(|| self.store.read(cx).request("delegation.decide", params));
        let store = self.store.clone();
        let zh = self.store.read(cx).zh();
        cx.spawn(async move |this, cx| {
            let decision_result = match request {
                Some(request) => request.await,
                None => Ok(Value::Null),
            };
            let result = match decision_result {
                Err(error) => Err(error.message),
                Ok(_) if accepting => {
                    store.update(cx, |store, _| store.mark_accept_succeeded(&id));
                    // An already archived delivery only needs the decision. Look up
                    // catalogue revisions before moving any other accepted delivery.
                    let list = store.read_with(cx, |store, _| {
                        store
                            .needs_delivery_archive(&id)
                            .then(|| store.request("catalog.visibility.list", json!({})))
                    });
                    match list {
                        None => Ok(()),
                        Some(request) => match request.await {
                            Ok(value) => match value.as_array() {
                                Some(rows) => Store::archive_catalogue_member(
                                    &store, &id, false, rows, true, cx,
                                )
                                .await
                                .map(|_| ()),
                                None => Err("Invalid catalogue response".into()),
                            },
                            Err(error) => Err(error.message),
                        },
                    }
                }
                Ok(_) => Ok(()),
            };
            if accepting {
                let _ = store.update(cx, |store, _| match &result {
                    Ok(_) => store.mark_archive_succeeded(&id),
                    Err(error) => {
                        store.mark_archive_failed(&id, acceptance_archive_error(error, zh))
                    }
                });
            }
            let _ = this.update(cx, |page, cx| {
                page.decision_busy = None;
                if let Err(error) = result {
                    // Acceptance failures already have a durable, localized
                    // receipt on their row.  Duplicating the transport error in
                    // `failures` used to expose the same raw code twice.
                    if !accepting {
                        page.failures.insert(id.clone(), error);
                    }
                } else {
                    if decision == "send_back" {
                        page.send_back = None;
                    }
                }
                page.store.update(cx, |store, cx| store.reload_soon(cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn move_row_focus(
        &mut self,
        order: &[String],
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if order.is_empty() {
            return false;
        }
        let focused = window.focused(cx);
        let focused_row = focused.as_ref().and_then(|handle| {
            self.row_focus
                .iter()
                .find_map(|(id, row)| (row == handle).then(|| id.clone()))
        });
        if focused_row.is_none() && focused.as_ref().is_some_and(|handle| handle != &self.focus) {
            // A nested decision control or text input owns the arrows.
            return false;
        }
        let current = focused_row.or_else(|| {
            self.keyboard_row
                .clone()
                .filter(|id| order.iter().any(|candidate| candidate == id))
        });
        let target_index = match current.and_then(|id| order.iter().position(|row| row == &id)) {
            Some(index) if down => (index + 1).min(order.len() - 1),
            Some(index) => index.saturating_sub(1),
            None if down => 0,
            None => order.len() - 1,
        };
        let target = order[target_index].clone();
        self.keyboard_row = Some(target.clone());
        if let Some(focus) = self.row_focus.get(&target) {
            window.focus(focus, cx);
        }
        if let Some(anchor) = self.row_anchors.get(&target) {
            anchor.scroll_to(window, cx);
        }
        cx.notify();
        true
    }

    fn prepare_row_navigation(&mut self, order: &[String], cx: &mut Context<Self>) {
        for key in order {
            self.row_focus
                .entry(key.clone())
                .or_insert_with(|| cx.focus_handle());
            self.row_anchors
                .entry(key.clone())
                .or_insert_with(|| ScrollAnchor::for_handle(self.scroll.clone()));
        }
        let visible: HashSet<_> = order.iter().cloned().collect();
        self.row_focus.retain(|key, _| visible.contains(key));
        self.row_anchors.retain(|key, _| visible.contains(key));
        if self
            .keyboard_row
            .as_ref()
            .is_some_and(|key| !visible.contains(key))
        {
            self.keyboard_row = None;
        }
    }

    fn remember_layer_focus(&mut self, window: &Window, cx: &App) {
        if self.layer_return_focus.is_none() {
            self.layer_return_focus = window.focused(cx).map(|handle| handle.downgrade());
        }
    }

    fn has_top_layer(&self) -> bool {
        self.notice_detail.is_some()
            || self.send_back.is_some()
            || self.rules_open
            || self.notice_menu.is_some()
            || self.answer_item.is_some()
    }

    fn open_rules(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.remember_layer_focus(window, cx);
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

    fn dismiss_top_layer(&mut self, cx: &mut Context<Self>) -> bool {
        let dismissed = if self.notice_detail.take().is_some() {
            true
        } else if self.send_back.take().is_some() {
            true
        } else if self.rules_open {
            self.rules_open = false;
            self.rules_issue = None;
            true
        } else if self.notice_menu.take().is_some() {
            true
        } else {
            self.answer_item.take().is_some()
        };
        if dismissed {
            cx.notify();
        }
        dismissed
    }

    fn open_notice_detail(&mut self, item: InboxItem, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_layer_focus(window, cx);
        self.notice_menu = None;
        self.notice_technical_open = false;
        self.notice_detail = Some(item);
        self.focus.focus(window, cx);
        cx.notify();
    }
}

impl Render for InboxPage {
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
        let (
            zh,
            loaded,
            mut current,
            sessions,
            pending_total,
            acceptance_ids,
            stalls,
            reminders,
            history,
        ) = {
            let store = self.store.read(cx);
            let current = store
                .inbox_items
                .iter()
                .filter(|item| store.needs_attention(item))
                .cloned()
                .collect::<Vec<_>>();
            let sessions = store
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
                .collect::<Vec<_>>();
            let acceptance_ids = store.pending_delivery_ids();
            let stalls = store
                .inbox_items
                .iter()
                .filter(|item| item.kind == "stalled" && !item.read)
                .filter(|item| {
                    store
                        .session(&item.session_id)
                        .is_none_or(|session| store.page_visibility(session) != "removed")
                })
                .cloned()
                .collect::<Vec<_>>();
            let reminders = store
                .sessions
                .iter()
                .filter_map(|session| {
                    store
                        .supervision
                        .alert(&session.id)
                        .map(|alert| (session.clone(), alert))
                })
                .collect::<Vec<_>>();
            (
                store.zh(),
                store.loaded,
                current,
                sessions,
                store.pending_work_count(),
                acceptance_ids,
                stalls,
                reminders,
                store.inbox_items.clone(),
            )
        };
        current.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let mut current_ids: Vec<_> = current.iter().map(|item| item.id.clone()).collect();
        let acceptance_key = |s: &Session| format!("acceptance:{}", s.id);
        current_ids.extend(
            sessions
                .iter()
                .filter(|session| acceptance_ids.contains(&session.id))
                .map(acceptance_key),
        );
        if loaded {
            stabilize_inbox_order(
                &mut self.order_initialized,
                &mut self.ordered_ids,
                &mut self.pending_ids,
                &current_ids,
            );
        }
        let order: HashMap<_, _> = self
            .ordered_ids
            .iter()
            .enumerate()
            .map(|(rank, id)| (id.as_str(), rank))
            .collect();
        let new_count = self.pending_ids.len();
        // New arrivals stay behind the explicit disclosure. Merely assigning
        // them a rank after every visible row still exposes them and can shift
        // content while the pointer is over the list.
        current.retain(|item| order.contains_key(item.id.as_str()));
        // Runtime stalls and local-only supervision reminders deliberately live below the
        // workbench rows. They never enter `current_ids` or `pending_total`, so neither a
        // reminder nor a minute poll can move a decision under the pointer or inflate the badge.

        let visible_pending = current.iter().filter(|item| counts_as_pending_decision(item)).count()
            + sessions.iter().filter(|session| {
                acceptance_ids.contains(&session.id) && order.contains_key(acceptance_key(session).as_str())
            }).count();
        let visible_errors = current.iter().filter(|item| is_inbox_error(item)).count();
        let header = self.header(visible_pending, visible_errors, new_count, zh, cx);
        let page_column = |body: Div| {
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .w_full()
                        .pt(px(11.))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .window_control_area(WindowControlArea::Drag)
                        .child(header.w(px(800.)).max_w_full()),
                )
                .child(body)
        };
        let mut content = div()
            .w(px(800.))
            .max_w_full()
            .pb(px(20.))
            .flex()
            .flex_col()
            .gap(px(10.));
        if self.tab == InboxTab::Activity {
            let mut history = history;
            history.sort_by(|a, b| b.created_at.cmp(&a.created_at));
            let activity_order = std::sync::Arc::new(
                history
                    .iter()
                    .map(|item| item.id.clone())
                    .collect::<Vec<_>>(),
            );
            self.prepare_row_navigation(&activity_order, cx);
            if history.is_empty() {
                content = content.child(
                    div()
                        .min_h(px(74.))
                        .px(px(16.))
                        .rounded(px(10.))
                        .bg(p.control)
                        .flex()
                        .items_center()
                        .text_color(p.muted)
                        .child(if zh {
                            "暂时没有动态。"
                        } else {
                            "No activity yet."
                        }),
                );
            } else {
                let mut rows = div()
                    .rounded(px(12.))
                    .bg(if p.dark { p.raised } else { p.control })
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .flex()
                    .flex_col();
                for item in history {
                    rows = rows.child(self.activity_row(item, zh, cx));
                }
                content = content.child(rows);
            }
            let navigation = activity_order.clone();
            return div()
                .id("inbox-page")
                .accessibility_id("inbox-page")
                .role(Role::Group)
                .aria_label(if zh { "需要我" } else { "Inbox" })
                .track_focus(&self.focus)
                .on_key_down(cx.listener(move |page, event: &KeyDownEvent, window, cx| {
                    let handled = match event.keystroke.key.as_str() {
                        "escape" => page.dismiss_top_layer(cx),
                        "up" | "down" => page.move_row_focus(
                            &navigation,
                            event.keystroke.key == "down",
                            window,
                            cx,
                        ),
                        _ => false,
                    };
                    if handled {
                        cx.stop_propagation();
                    }
                }))
                .relative()
                .size_full()
                .px(px(16.))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .flex()
                .justify_center()
                .child(page_column(content))
                .when(self.rules_open, |root| {
                    root.child(self.rules_dialog(zh, cx))
                })
                .when_some(self.notice_detail.clone(), |root, item| {
                    root.child(self.notice_record_dialog(item, zh, cx))
                });
        }
        if pending_total == 0 && current.is_empty() && new_count == 0 {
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
        // These sections are global, rather than being nested below a goal. That gives the
        // user one predictable place for each outcome while `ordered_ids` still prevents an
        // arriving record from moving a row underneath the pointer.
        let mut decisions: Vec<_> = current
            .iter()
            .filter(|item| counts_as_pending_decision(item))
            .cloned()
            .collect();
        let mut errors: Vec<_> = current
            .iter()
            .filter(|item| is_inbox_error(item))
            .cloned()
            .collect();
        let mut acceptances: Vec<_> = sessions
            .iter()
            .filter(|session| {
                acceptance_ids.contains(&session.id)
                    && order.contains_key(acceptance_key(session).as_str())
            })
            .cloned()
            .collect();
        let item_rank =
            |item: &InboxItem| order.get(item.id.as_str()).copied().unwrap_or(usize::MAX);
        decisions.sort_by_key(item_rank);
        errors.sort_by_key(item_rank);
        acceptances.sort_by_key(|session| {
            order
                .get(acceptance_key(session).as_str())
                .copied()
                .unwrap_or(usize::MAX)
        });
        let pending_order = std::sync::Arc::new(
            decisions
                .iter()
                .map(|item| item.id.clone())
                .chain(acceptances.iter().map(|session| acceptance_key(session)))
                .chain(errors.iter().map(|item| item.id.clone()))
                .collect::<Vec<_>>(),
        );
        self.prepare_row_navigation(&pending_order, cx);
        if !decisions.is_empty() {
            let count = decisions.len();
            let mut rows = div().flex().flex_col();
            for item in decisions {
                rows = if item.kind == "approval" {
                    rows.child(self.decision_card(item, zh, cx))
                } else {
                    rows.child(self.notice_row(item, zh, cx))
                };
            }
            content = content.child(self.pending_section(
                if zh { "待决定" } else { "Decisions" },
                count,
                rows,
            ));
        }
        if !acceptances.is_empty() {
            let count = acceptances.len();
            let mut rows = div().flex().flex_col();
            for session in acceptances {
                rows = rows.child(self.acceptance_row(session, zh, cx));
            }
            content = content.child(self.pending_section(
                if zh { "待验收" } else { "Review" },
                count,
                rows,
            ));
        }
        if !errors.is_empty() {
            let count = errors.len();
            let mut rows = div().flex().flex_col();
            for item in errors {
                rows = rows.child(self.notice_row(item, zh, cx));
            }
            content = content.child(self.pending_section(
                StatusWord::Error.label(zh),
                count,
                rows,
            ));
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

        let navigation = pending_order.clone();
        div()
            .id("inbox-page")
            .accessibility_id("inbox-page")
            .role(Role::Group)
            .aria_label(if zh { "需要我" } else { "Needs you" })
            .track_focus(&self.focus)
            .on_key_down(cx.listener(move |page, event: &KeyDownEvent, window, cx| {
                let handled = match event.keystroke.key.as_str() {
                    "escape" => page.dismiss_top_layer(cx),
                    "up" | "down" => {
                        page.move_row_focus(&navigation, event.keystroke.key == "down", window, cx)
                    }
                    _ => false,
                };
                if handled {
                    cx.stop_propagation();
                }
            }))
            .relative()
            .size_full()
            .px(px(16.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .justify_center()
            .child(page_column(content))
            .when(self.rules_open, |root| {
                root.child(self.rules_dialog(zh, cx))
            })
            .when_some(self.send_back.clone(), |root, child| {
                root.child(self.send_back_dialog(child, zh, window, cx))
            })
            .when_some(self.notice_detail.clone(), |root, item| {
                root.child(self.notice_record_dialog(item, zh, cx))
            })
    }
}

impl InboxPage {
    /// The former bell history, now a full page tab. Opening a record may mark
    /// it read, but it remains in this list and pending decisions remain pending.
    fn activity_row(&self, item: InboxItem, zh: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let session_id = item.session_id.clone();
        let item_id = item.id.clone();
        let row_focus = self.row_focus.get(&item.id).cloned();
        let row_anchor = self.row_anchors.get(&item.id).cloned();
        let was_read = item.read;
        let (label, color) = inbox_label(&item.kind, zh);
        let session = self.store.read(cx).session(&item.session_id).cloned();
        let group_id = session
            .as_ref()
            .and_then(|session| session.group.as_ref().map(|group| group.id.clone()));
        let title = inbox_title(self.store.read(cx), session.as_ref(), &item.title);
        let scope = session
            .as_ref()
            .map(|session| inbox_scope(self.store.read(cx), session))
            .unwrap_or_default();
        div()
            .id(SharedString::from(format!("inbox-activity-{}", item.id)))
            .accessibility_id(format!("inbox-activity-{}", item.id))
            .role(Role::Button)
            .tab_stop(true)
            .when_some(row_focus, |row, focus| row.track_focus(&focus))
            .when_some(row_anchor, |row, anchor| row.anchor_scroll(Some(anchor)))
            .min_h(px(62.))
            .px(px(14.))
            .py(px(9.))
            .border_b_1()
            .border_color(p.border)
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .hover(move |row| row.bg(p.fill_hover))
            .active(move |row| row.bg(p.fill_selected))
            .focus_visible(move |row| row.border_2().border_color(p.primary))
            .on_click(cx.listener({
                let shell = self.shell.clone();
                move |page, _, window, cx| {
                    if !was_read {
                        page.store
                            .update(cx, |store, cx| store.read_inbox(vec![item_id.clone()], cx));
                    }
                    if !session_id.is_empty() {
                        let _ = shell.update(cx, |shell, cx| {
                            if let Some(group_id) = &group_id {
                                shell.open_group(group_id, window, cx);
                            } else {
                                shell.open_session(session_id.clone(), window, cx);
                            }
                        });
                    }
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().mr(px(3.)).size(px(8.)).flex_none().rounded_full().bg(
                                if was_read {
                                    p.faint.opacity(0.4)
                                } else {
                                    color
                                },
                            ))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(if was_read {
                                        FontWeight::NORMAL
                                    } else {
                                        FontWeight::SEMIBOLD
                                    })
                                    .child(title),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .h(px(18.))
                                    .px(px(7.))
                                    .rounded_full()
                                    .bg(color.opacity(0.12))
                                    .text_color(color)
                                    .text_size(px(11.))
                                    .flex()
                                    .items_center()
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .ml(px(17.))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(p.muted)
                            .child(if scope.is_empty() {
                                session_time(&item.created_at, zh)
                            } else {
                                format!("{scope} · {}", session_time(&item.created_at, zh))
                            }),
                    ),
            )
    }

    fn notice_record_dialog(&self, item: InboxItem, zh: bool, cx: &mut Context<Self>) -> Deferred {
        let p = self.p;
        let close = cx.weak_entity();
        let diagnostic = self
            .notice_summaries
            .get(&item.id)
            .filter(|s| !s.is_empty())
            .cloned();
        let error = is_inbox_error(&item);
        let summary = if error {
            error_recovery_summary(diagnostic.as_deref().unwrap_or_default(), zh)
        } else {
            item.title.clone()
        };
        let details = diagnostic.map_or_else(|| item.session_id.clone(), |raw| {
            format!("{}\n{}", item.session_id, raw)
        });
        let copy = details.clone();
        let expanded = self.notice_technical_open;
        let title = if zh { "记录详情" } else { "Record details" };
        deferred(crate::fade_overlay(
            "inbox-record-open",
            mac::scrim()
                .id("inbox-record-scrim")
                .flex()
                .justify_center()
                .items_start()
                .pt(px(mac::SHEET_TOP)).px(px(12.)).pb(px(12.))
                .on_click(cx.listener(|page, _, _, cx| {
                    page.notice_detail = None;
                    cx.notify();
                }))
                .child(mac::sheet_slide(
                    "inbox-record-sheet-in",
                    mac::dialog("inbox-record-sheet", title, p.into())
                        .w(px(420.)).max_w_full().max_h_full()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(mac::dialog_header().child(title))
                        .child(
                            mac::dialog_body()
                                .gap(px(10.))
                                .child(div().text_size(px(12.)).text_color(p.muted).child(format!(
                                    "{} · {}",
                                    if error { StatusWord::Error.label(zh) } else { inbox_label(&item.kind, zh).0 },
                                    session_time(&item.created_at, zh)
                                )))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(p.text)
                                        .child(summary),
                                )
                                .child(
                                    mac::button("inbox-error-technical", match (expanded, zh) {
                                        (false, true) => "技术细节",
                                        (true, true) => "收起技术细节",
                                        (false, false) => "Technical details",
                                        (true, false) => "Hide technical details",
                                    }, p.into(), mac::ButtonKind::Ghost)
                                        .justify_start()
                                        .aria_expanded(expanded)
                                        .on_click(cx.listener(|page, _, _, cx| {
                                            page.notice_technical_open = !page.notice_technical_open;
                                            cx.notify();
                                        })),
                                )
                                .when(expanded, |body| {
                                    body.child(
                                        div()
                                            .id("inbox-error-diagnostic")
                                            .max_h(px(180.))
                                            .overflow_y_scroll()
                                            .p(px(8.))
                                            .bg(p.soft)
                                            .text_size(px(12.))
                                            .text_color(p.text)
                                            .child(details),
                                    )
                                    .child(mac::button("inbox-error-copy", if zh { "复制技术细节" } else { "Copy technical details" },
                                        p.into(), mac::ButtonKind::Default)
                                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))))
                                }),
                        )
                        .child(
                            mac::dialog_footer().child(
                                mac::button(
                                    "notice-record-close",
                                    if zh { "关闭" } else { "Close" },
                                    p.into(),
                                    mac::ButtonKind::Default,
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = close.update(cx, |page, cx| {
                                        page.notice_detail = None;
                                        cx.notify();
                                    });
                                }),
                            ),
                        ),
                )),
        ))
    }
    fn header(&self, pending: usize, errors: usize, new_count: usize, zh: bool, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let pending_tab = self.tab == InboxTab::Pending;
        let tab = |id: &'static str, label: &'static str, active: bool, target: InboxTab| {
            div()
                .id(id)
                .accessibility_id(id)
                .role(Role::Tab)
                .aria_selected(active)
                .tab_stop(true)
                .h(px(24.))
                .w(px(76.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.5))
                .flex()
                .items_center()
                .justify_center()
                .bg(if active {
                    if p.dark { p.fill_selected } else { p.control }
                } else {
                    p.soft
                })
                .text_color(if active { p.text } else { p.muted })
                .when(active, |button| button.border_1().border_color(p.border))
                .hover(move |button| {
                    button.bg(if active {
                        p.fill_selected
                    } else {
                        p.fill_hover
                    })
                })
                .active(move |button| button.bg(p.fill_selected))
                .focus_visible(move |button| button.border_2().border_color(p.primary))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.tab = target;
                    cx.notify();
                }))
                .child(label)
        };
        div()
            .h(px(46.))
            // The shell reserves this top-right region for native caption controls.
            .pr(px(138.))
            .flex_none()
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(
                        div()
                            .id("inbox-title")
                            .accessibility_id("inbox-title")
                            .role(Role::Label)
                            .aria_label(format!(
                                "{} {pending}",
                                if zh { "需要我" } else { "Needs you" }
                            ))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(if zh { "需要我" } else { "Needs you" })
                            .when(pending > 0, |title| {
                                title.child(
                                    div()
                                        .h(px(18.))
                                        .px(px(7.))
                                        .rounded(px(9.))
                                        .bg(p.warning.opacity(if p.dark { 0.22 } else { 0.12 }))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(11.))
                                        .text_color(p.warning)
                                        .flex()
                                        .items_center()
                                        .child(pending.to_string()),
                                )
                            }),
                    )
                    .child(div().text_size(px(11.)).text_color(p.muted).child(inbox_count_summary(pending, errors, zh))),
            )
            .when(new_count > 0 && pending_tab, |row| {
                row.child(
                    div()
                        .id("inbox-new-items")
                        .accessibility_id("inbox-new-items")
                        .role(Role::Button)
                        .tab_stop(true)
                        .h(px(mac::BUTTON_HEIGHT))
                        .px(px(9.))
                        .rounded(px(6.))
                        .bg(p.soft)
                        .text_color(p.primary)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .hover(move |button| button.bg(p.fill_hover))
                        .active(move |button| button.bg(p.fill_selected))
                        .focus_visible(move |button| button.border_2().border_color(p.primary))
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
                mac::menu_trigger(div()
                    .id("inbox-rules")
                    .accessibility_id("inbox-rules")
                    .role(Role::Button)
                    .aria_label(if zh { "规则" } else { "Rules" })
                    .tab_stop(true)
                    .size(px(mac::BUTTON_HEIGHT))
                    .ml(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.fill_hover))
                    .active(move |s| s.bg(p.fill_selected))
                    .focus_visible(move |s| s.border_2().border_color(p.primary))
                    .tooltip(move |window, cx| {
                        crate::tooltip(if zh { "规则" } else { "Rules" }, window, cx)
                    })
                    .on_click(cx.listener(|page, _, window, cx| page.open_rules(window, cx)))
                    .child(icon("settings", 14., p.muted)), self.rules_open),
            )
            .child(
                mac::segment_track(p.into())
                    .id("inbox-tabs")
                    .ml(px(8.))
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .gap(px(2.))
                    .role(Role::TabList)
                    .child(tab(
                        "inbox-tab-pending",
                        if zh { "待处理" } else { "Pending" },
                        pending_tab,
                        InboxTab::Pending,
                    ))
                    .child(tab(
                        "inbox-tab-activity",
                        if zh { "动态" } else { "Activity" },
                        !pending_tab,
                        InboxTab::Activity,
                    )),
            )
    }

    fn notice_row(&self, item: InboxItem, zh: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let row_focus = self.row_focus.get(&item.id).cloned();
        let row_anchor = self.row_anchors.get(&item.id).cloned();
        let status = match item.kind.as_str() {
            "waiting" | "attention" | "question" | "quiet" => StatusWord::Answer,
            _ => StatusWord::Error,
        };
        let open = item.session_id.clone();
        let item_id = item.id.clone();
        let open_selector = SharedString::from(format!("open-inbox-{item_id}"));
        let diagnostic = self
            .notice_summaries
            .get(&item.id)
            .is_some_and(|raw| status == StatusWord::Error && !raw.is_empty())
            .then(|| item.clone());
        let session = self.store.read(cx).session(&item.session_id).cloned();
        let provider_id = session
            .as_ref()
            .map(|session| session.provider.as_str())
            .unwrap_or("shell")
            .to_owned();
        let title = inbox_title(self.store.read(cx), session.as_ref(), &item.title);
        let group_id = session
            .as_ref()
            .and_then(|session| session.group.as_ref().map(|group| group.id.clone()));
        let scope = session
            .as_ref()
            .map(|session| inbox_scope(self.store.read(cx), session))
            .unwrap_or_default();
        let login = (status == StatusWord::Error)
            .then(|| session.as_ref())
            .flatten()
            .and_then(|session| {
                self.store
                    .read(cx)
                    .providers
                    .iter()
                    .find(|provider| {
                        provider.id == session.provider
                            && provider.auth.as_deref() == Some("unauthenticated")
                    })
                    .cloned()
                    .map(|provider| {
                        (
                            provider,
                            session.project_id.clone(),
                            session.worktree_path.clone(),
                        )
                    })
            });
        let summary = self
            .notice_summaries
            .get(&item.id)
            .filter(|summary| status == StatusWord::Error && !summary.is_empty())
            .map(|summary| error_recovery_summary(summary, zh))
            .unwrap_or_else(|| match (item.kind.as_str(), zh) {
                ("quiet", true) => "Agent 一段时间没有输出，请查看是否需要继续等待。".into(),
                ("quiet", false) => {
                    "The agent has been quiet; check whether it should keep waiting.".into()
                }
                (_, _) if status == StatusWord::Answer && !item.title.trim().is_empty() => {
                    item.title.clone()
                }
                (_, true) if status == StatusWord::Answer => "打开会话查看待回答的问题。".into(),
                (_, false) if status == StatusWord::Answer => {
                    "Open the session to answer the question.".into()
                }
                ("retry_exhausted", true) => "自动重试已经用完，请查看这一轮并决定下一步。".into(),
                ("retry_exhausted", false) => {
                    "Automatic retries are exhausted; review this run.".into()
                }
                ("autowake_exhausted", true) => "主 Agent 已停止自动跟进，请查看这一轮。".into(),
                ("autowake_exhausted", false) => {
                    "Automatic follow-up stopped; review this run.".into()
                }
                (_, true) if login.is_some() => "Agent 需要重新登录，这一轮没有完成。".into(),
                (_, false) if login.is_some() => {
                    "The agent must sign in again; this run did not finish.".into()
                }
                (_, true) => "这一轮没有完成，请查看错误详情。".into(),
                (_, false) => "This run did not finish; review the error details.".into(),
            });
        let dismiss_id = item.id.clone();
        div()
            .id(SharedString::from(format!("inbox-{}", item.id)))
            .accessibility_id(format!("inbox-{}", item.id))
            .role(Role::Group)
            .aria_label(title.clone())
            .tab_stop(true)
            .when_some(row_focus, |row, focus| row.track_focus(&focus))
            .when_some(row_anchor, |row, anchor| row.anchor_scroll(Some(anchor)))
            .min_h(px(88.))
            .flex_none()
            .px(px(14.))
            .py(px(11.))
            .flex()
            .items_start()
            .gap(px(9.))
            .child(div().pt(px(2.)).child(tile(&provider_id, 16., &p)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(title),
                            )
                            .child(status_word(status, zh, p))
                            .when(!scope.is_empty(), |row| {
                                row.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(p.faint)
                                        .child(scope),
                                )
                            }),
                    )
                    .child(
                        div()
                            .mt(px(3.))
                            .mb(px(8.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(p.text)
                            .child(summary),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .when_some(login, |actions, (provider, project, cwd)| {
                                let label = if zh {
                                    format!("登录 {}", provider.name)
                                } else {
                                    format!("Sign in {}", provider.name)
                                };
                                actions.child(
                                    div()
                                        .id(SharedString::from(format!("inbox-login-{}", item.id)))
                                        .accessibility_id(format!("inbox-login-{}", item.id))
                                        .role(Role::Button)
                                        .tab_stop(true)
                                        .h(px(26.))
                                        .px(px(9.))
                                        .rounded(px(6.))
                                        .bg(p.primary)
                                        .text_color(p.on_accent)
                                        .cursor_pointer()
                                        .hover(move |button| button.bg(p.primary.opacity(0.86)))
                                        .active(move |button| button.bg(p.primary.opacity(0.72)))
                                        .focus_visible(move |button| {
                                            button.border_2().border_color(p.primary)
                                        })
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.))
                                        .child(label)
                                        .on_click({
                                            let shell = self.shell.clone();
                                            move |_, window, cx| {
                                                crate::new_session::offer_readiness(
                                                    &shell,
                                                    project.clone(),
                                                    cwd.clone(),
                                                    String::new(),
                                                    provider.clone(),
                                                    window,
                                                    cx,
                                                )
                                            }
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .id(open_selector.clone())
                                    .accessibility_id(open_selector.to_string())
                                    .role(Role::Button)
                                    .tab_stop(true)
                                    .h(px(mac::BUTTON_HEIGHT))
                                    .px(px(9.))
                                    .rounded(px(6.))
                                    .bg(p.soft)
                                    .cursor_pointer()
                                    .hover(move |button| button.bg(p.fill_hover))
                                    .active(move |button| button.bg(p.fill_selected))
                                    .focus_visible(move |button| {
                                        button.border_2().border_color(p.primary)
                                    })
                                    .on_click({
                                        let shell = self.shell.clone();
                                        let page = cx.weak_entity();
                                        move |_, w, cx| {
                                            if let Some(item) = &diagnostic {
                                                let _ = page.update(cx, |page, cx| {
                                                    page.open_notice_detail(item.clone(), w, cx);
                                                });
                                                return;
                                            }
                                            let _ = shell.update(cx, |shell, cx| {
                                                if let Some(group_id) = &group_id {
                                                    shell.open_group(group_id, w, cx);
                                                } else {
                                                    shell.open_session(open.clone(), w, cx);
                                                }
                                            });
                                        }
                                    })
                                    .flex()
                                    .items_center()
                                    .child(if status == StatusWord::Error {
                                        if zh { "详情" } else { "Details" }
                                    } else if zh {
                                        "在聊天中查看"
                                    } else {
                                        "View in chat"
                                    }),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("dismiss-inbox-{item_id}")))
                                    .accessibility_id(format!("dismiss-inbox-{item_id}"))
                                    .role(Role::Button)
                                    .tab_stop(true)
                                    .h(px(26.))
                                    .px(px(9.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(move |button| button.bg(p.fill_hover))
                                    .active(move |button| button.bg(p.fill_selected))
                                    .focus_visible(move |button| {
                                        button.border_2().border_color(p.primary)
                                    })
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.store.update(cx, |store, cx| {
                                            store.dismiss_inbox_error(&dismiss_id);
                                            cx.emit(StoreEvent::Changed);
                                            cx.notify();
                                        });
                                        page.ordered_ids.retain(|id| id != &dismiss_id);
                                        page.pending_ids.retain(|id| id != &dismiss_id);
                                        cx.notify();
                                    }))
                                    .flex()
                                    .items_center()
                                    .child(if zh { "忽略" } else { "Dismiss" }),
                            ),
                    ),
            )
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
        let bounds = mac::MenuTrigger::default();
        let trigger = bounds.track(mac::menu_trigger(mac::icon_button(
            format!("notice-menu-{read}"),
            if zh { "更多操作" } else { "More actions" },
            p.into(),
            icon("ellipsis", 14., p.muted),
        ).accessibility_id(format!("notice-menu-{read}")).size(px(24.)), open))
            .on_click(cx.listener(move |page, _, window, cx| {
                let opening = page.notice_menu.as_deref() != Some(key.as_str());
                if opening {
                    page.remember_layer_focus(window, cx);
                }
                page.notice_menu = opening.then(|| key.clone());
                page.notice_menu_bounds = bounds.bounds();
                cx.notify();
            }));
        div().relative().child(trigger).when_some(self.notice_menu_bounds.filter(|_| open), |root, bounds| {
            let one=read.clone(); let group=session.clone(); let detail=item.clone();
            let menu=mac::menu(p.into()).id("inbox-notice-actions").accessibility_id("inbox-notice-actions").role(Role::Menu)
                .w(px(190.))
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
                    .on_click(cx.listener(move |page,_,window,cx| page.open_notice_detail(detail.clone(), window, cx))));
            root.child(deferred(mac::menu_below(bounds, mac::MenuAlignment::Trailing)
                .child(crate::fade_overlay("inbox-actions-open", menu))))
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
        let row_focus = self.row_focus.get(&item.id).cloned();
        let row_anchor = self.row_anchors.get(&item.id).cloned();
        let decision = self
            .decisions
            .get(&item.id)
            .cloned()
            .unwrap_or(Decision::Loading);
        let busy = self.decision_busy.is_some();
        let session = self.store.read(cx).session(&item.session_id).cloned();
        let followed = session.as_ref().is_some_and(|session| session.followed);
        let provider_id = session
            .as_ref()
            .map(|session| session.provider.as_str())
            .unwrap_or("shell")
            .to_owned();
        let session_title = inbox_title(self.store.read(cx), session.as_ref(), &item.title);
        let group_id = session
            .as_ref()
            .and_then(|session| session.group.as_ref().map(|group| group.id.clone()));
        let scope = session
            .as_ref()
            .map(|session| inbox_scope(self.store.read(cx), session))
            .unwrap_or_default();
        let word = if matches!(
            &decision,
            Decision::Ready { approval, .. } if approval_requires_answer(&approval.interaction)
        ) {
            StatusWord::Answer
        } else {
            StatusWord::Approve
        };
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
            .aria_label(session_title.clone())
            .tab_stop(true)
            .when_some(row_focus, |row, focus| row.track_focus(&focus))
            .when_some(row_anchor, |row, anchor| row.anchor_scroll(Some(anchor)))
            .p(px(12.))
            .border_t_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .gap(px(8.))
            .bg(p.control)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .child(div().pt(px(1.)).child(tile(&provider_id, 18., &p)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(session_title),
                            )
                            .child(status_word(word, zh, p))
                            .when(!scope.is_empty(), |row| {
                                row.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(p.faint)
                                        .child(scope),
                                )
                            })
                            .child(div().flex_1())
                            .child(more),
                    ),
            );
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
                    .child(self.open_button(id, group_id.clone(), item.id.clone(), zh, cx));
            }
            Decision::Ready {
                approval,
                runtime_owned,
            } => {
                // The Inbox keeps its quick preset choices. Other inputs are
                // answered in the session's transcript card.
                let questions = approval
                    .question
                    .as_ref()
                    .and_then(|card| match &card.form {
                        crate::turns::questions::QuestionForm::Questions(questions)
                            if card.answerable => Some(questions.as_slice()),
                        _ => None,
                    })
                    .unwrap_or_default();
                let simple_question = approval.interaction == "question"
                    && questions.len() == 1
                    && !questions[0].multi
                    && !questions[0].options.is_empty();
                let prompt_title = if simple_question {
                    let question = &questions[0];
                    if question.question.trim().is_empty() {
                        question.header.clone()
                    } else {
                        question.question.clone()
                    }
                } else {
                    approval.title.clone()
                };
                card = card.child(
                    div()
                        .ml(px(28.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(p.text)
                        .child(prompt_title),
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
                    || matches!(approval.interaction.as_str(), "userInput" | "elicitation")
                    || (approval.interaction == "question"
                        && (questions.is_empty() || questions.iter().any(|q| q.options.is_empty())))
                    || approval.request_type.as_deref() == Some("threadterm.browser_eval")
                {
                    card = card.child(self.open_button(
                        item.session_id.clone(),
                        group_id.clone(),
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
                    let mut actions = div().ml(px(28.)).flex().flex_wrap().gap(px(6.));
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
                        let action_selector = format!("decision-{}-plan-{action}", item.id);
                        actions = actions.child(
                            div()
                                .id(SharedString::from(action_selector.clone()))
                                .accessibility_id(action_selector)
                                .role(Role::Button)
                                .tab_stop(true)
                                .h(px(28.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .bg(if primary { p.primary } else { p.soft })
                                .text_color(if primary { p.on_accent } else { p.text })
                                .hover(move |button| button.bg(p.fill_hover))
                                .active(move |button| button.bg(p.fill_selected))
                                .focus_visible(move |button| {
                                    button.border_2().border_color(p.primary)
                                })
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
                    for q in questions.iter().cloned() {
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
                            let row_item = item.clone();
                            let row_approval = approval.clone();
                            let qid = q.id.clone();
                            let selected_option = option.clone();
                            let option_selector = format!(
                                "decision-{}-question-{}-option-{option_index}",
                                item.id, q.id
                            );
                            options = options.child(
                                div()
                                    .id(SharedString::from(option_selector.clone()))
                                    .accessibility_id(option_selector)
                                    .role(Role::Button)
                                    .aria_label(option.clone())
                                    .tab_stop(true)
                                    .h(px(26.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .bg(if chosen {
                                        p.primary.opacity(0.15)
                                    } else {
                                        p.soft
                                    })
                                    .hover(move |button| button.bg(p.fill_hover))
                                    .active(move |button| button.bg(p.fill_selected))
                                    .focus_visible(move |button| {
                                        button.border_2().border_color(p.primary)
                                    })
                                    .when(!busy, |b| {
                                        b.cursor_pointer().on_click(cx.listener(
                                            move |page, _, _, cx| {
                                                if simple_question {
                                                    let mut values = serde_json::Map::new();
                                                    values.insert(
                                                        qid.clone(),
                                                        json!([selected_option.clone()]),
                                                    );
                                                    page.begin_decision(
                                                        row_item.id.clone(),
                                                        row_item.session_id.clone(),
                                                        row_approval.clone(),
                                                        DecisionAction::Answer(json!({
                                                            "action": "submit",
                                                            "values": values,
                                                        })),
                                                        cx,
                                                    );
                                                } else {
                                                    let values = page
                                                        .question_picks
                                                        .entry((item_id.clone(), qid.clone()))
                                                        .or_default();
                                                    if multi {
                                                        if values.contains(&selected_option) {
                                                            values
                                                                .retain(|v| v != &selected_option);
                                                        } else {
                                                            values.push(selected_option.clone());
                                                        }
                                                    } else {
                                                        *values = vec![selected_option.clone()];
                                                    }
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                    })
                                    .flex()
                                    .items_center()
                                    .child(option),
                            );
                        }
                        if simple_question {
                            let answer_id = item.id.clone();
                            let answer_selector = format!("decision-{}-write-answer", item.id);
                            options = options.child(
                                div()
                                    .id(SharedString::from(answer_selector.clone()))
                                    .accessibility_id(answer_selector)
                                    .role(Role::Button)
                                    .tab_stop(true)
                                    .h(px(26.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(move |button| button.bg(p.fill_hover))
                                    .active(move |button| button.bg(p.fill_selected))
                                    .focus_visible(move |button| {
                                        button.border_2().border_color(p.primary)
                                    })
                                    .on_click(cx.listener(move |page, _, window, cx| {
                                        page.remember_layer_focus(window, cx);
                                        page.answer_item = Some(answer_id.clone());
                                        page.send_back_note.update(cx, |input, cx| {
                                            input.set_value("", window, cx);
                                            input.focus(window, cx);
                                        });
                                        cx.notify();
                                    }))
                                    .flex()
                                    .items_center()
                                    .text_color(p.muted)
                                    .child(if zh {
                                        "写回答…"
                                    } else {
                                        "Write an answer…"
                                    }),
                            );
                            card = card.child(options.ml(px(28.)));
                        } else {
                            card = card
                                .child(div().ml(px(28.)).text_size(px(12.)).child(
                                    if q.question.is_empty() {
                                        q.header
                                    } else {
                                        q.question
                                    },
                                ))
                                .child(options.ml(px(28.)));
                        }
                    }
                    let mut values = serde_json::Map::new();
                    for q in questions {
                        if let Some(picks) =
                            self.question_picks.get(&(item.id.clone(), q.id.clone()))
                        {
                            values.insert(q.id.clone(), json!(picks));
                        }
                    }
                    let ready = questions.iter().all(|q| {
                        self.question_picks
                            .get(&(item.id.clone(), q.id.clone()))
                            .is_some_and(|picks| !picks.is_empty())
                    });
                    let submit_item = item.clone();
                    let submit_approval = approval.clone();
                    if !simple_question {
                        card = card.child(
                            div().ml(px(28.)).flex().gap(px(6.)).child(
                                div()
                                    .id(SharedString::from(format!("decision-{}-submit", item.id)))
                                    .accessibility_id(format!("decision-{}-submit", item.id))
                                    .role(Role::Button)
                                    .tab_stop(true)
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .bg(p.primary)
                                    .text_color(p.on_accent)
                                    .hover(move |button| button.bg(p.primary.opacity(0.86)))
                                    .active(move |button| button.bg(p.primary.opacity(0.72)))
                                    .focus_visible(move |button| {
                                        button.border_2().border_color(p.primary)
                                    })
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
                    }
                    if !simple_question {
                        let answer_id = item.id.clone();
                        let answer_selector = format!("decision-{}-write-answer", item.id);
                        card = card.child(
                            div()
                                .id(SharedString::from(answer_selector.clone()))
                                .accessibility_id(answer_selector)
                                .role(Role::Button)
                                .tab_stop(true)
                                .h(px(26.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .bg(p.soft)
                                .cursor_pointer()
                                .hover(move |button| button.bg(p.fill_hover))
                                .active(move |button| button.bg(p.fill_selected))
                                .focus_visible(move |button| {
                                    button.border_2().border_color(p.primary)
                                })
                                .on_click(cx.listener(move |page, _, window, cx| {
                                    page.remember_layer_focus(window, cx);
                                    page.answer_item = Some(answer_id.clone());
                                    page.send_back_note.update(cx, |input, cx| {
                                        input.set_value("", window, cx);
                                        input.focus(window, cx);
                                    });
                                    cx.notify();
                                }))
                                .flex()
                                .items_center()
                                .child(if zh {
                                    "写回答…"
                                } else {
                                    "Write an answer…"
                                }),
                        );
                    }
                    if self.answer_item.as_deref() == Some(item.id.as_str()) {
                        let answer = self.send_back_note.read(cx).value().trim().to_owned();
                        let submit_item = item.clone();
                        let submit_approval = approval.clone();
                        card = card.child(
                            div().ml(px(28.)).flex().gap(px(6.)).items_center()
                                .child(Input::new(&self.send_back_note).appearance(false).flex_1().text_size(px(12.)))
                                .child(div().id(SharedString::from(format!("decision-{}-answer-submit", item.id)))
                                    .accessibility_id(format!("decision-{}-answer-submit", item.id))
                                    .role(Role::Button).tab_stop(true).h(px(26.)).px(px(8.)).rounded(px(6.))
                                    .bg(p.primary).text_color(p.on_accent).opacity(if answer.is_empty() || busy { 0.45 } else { 1. })
                                    .when(!answer.is_empty() && !busy, |button| button.cursor_pointer().on_click(cx.listener(move |page, _, _, cx| {
                                        page.begin_decision(submit_item.id.clone(), submit_item.session_id.clone(), submit_approval.clone(), DecisionAction::Answer(json!({"action":"submit", "answer": answer})), cx);
                                        page.answer_item = None;
                                    }))).flex().items_center().child(if zh { "回答" } else { "Answer" })),
                        );
                    }
                } else {
                    let mut choices = div().flex().flex_wrap().gap(px(6.));
                    for choice in approval.choices.clone() {
                        let row_item = item.clone();
                        let row_approval = approval.clone();
                        let choice_id = choice.id.clone();
                        let choice_label = match (choice.kind.as_str(), zh) {
                            ("allow", true) => "仅允许这次".into(),
                            ("deny", true) => "拒绝".into(),
                            _ => choice.label.clone(),
                        };
                        let allow = choice.kind == "allow";
                        let choice_selector = format!("decision-{}-choice-{choice_id}", item.id);
                        choices = choices.child(
                            div()
                                .id(SharedString::from(choice_selector.clone()))
                                .accessibility_id(choice_selector)
                                .role(Role::Button)
                                .tab_stop(true)
                                .h(px(28.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .bg(if allow { p.primary } else { p.soft })
                                .text_color(if allow { p.on_accent } else { p.text })
                                .hover(move |button| button.bg(p.fill_hover))
                                .active(move |button| button.bg(p.fill_selected))
                                .focus_visible(move |button| {
                                    button.border_2().border_color(p.primary)
                                })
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
                    choices = choices.child(self.open_button(
                        item.session_id.clone(),
                        group_id.clone(),
                        item.id.clone(),
                        zh,
                        cx,
                    ));
                    card = card.child(choices.ml(px(28.)));
                }
            }
        }
        card.when_some(self.failures.get(&item.id).cloned(), |root, error| {
            root.child(div().text_size(px(11.)).text_color(p.danger).child(error))
        })
    }

    fn acceptance_row(&self, child: Session, zh: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let busy = self.decision_busy.is_some();
        let id = child.id.clone();
        let navigation_key = format!("acceptance:{id}");
        let row_focus = self.row_focus.get(&navigation_key).cloned();
        let row_anchor = self.row_anchors.get(&navigation_key).cloned();
        let archive_receipt = self
            .store
            .read(cx)
            .inbox_receipts
            .archive_receipt(&id)
            .cloned();
        let archive_error = archive_receipt
            .as_ref()
            .and_then(|receipt| receipt.error.clone());
        let accepted_once = archive_receipt
            .as_ref()
            .is_some_and(|receipt| receipt.accepted);
        let retrying_accept = archive_receipt.is_some() && !accepted_once;
        let accepted = child.clone();
        let reviewed = child.clone();
        let open_child_for_recovery = archive_error.is_some();
        let title = child.title.clone();
        let scope = inbox_scope(self.store.read(cx), &child);
        let outcome = child.delegation.as_ref().and_then(|d| d.outcome.clone());
        div()
            .id(SharedString::from(format!("accept-{id}")))
            .accessibility_id(format!("accept-{id}"))
            .role(Role::Group)
            .aria_label(title.clone())
            .tab_stop(true)
            .when_some(row_focus, |row, focus| row.track_focus(&focus))
            .when_some(row_anchor, |row, anchor| row.anchor_scroll(Some(anchor)))
            .min_h(px(58.))
            .px(px(12.))
            .py(px(8.))
            .border_t_1()
            .border_color(p.border)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(9.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().mr(px(3.)).flex_none().child(tile(
                                &child.provider,
                                16.,
                                &p,
                            )))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(title),
                            )
                            .child(status_word(StatusWord::Accept, zh, p))
                            .when(archived_for_inbox(self.store.read(cx), &child), |row| {
                                row.child(
                                    div()
                                        .h(px(18.))
                                        .px(px(6.))
                                        .rounded_full()
                                        .bg(p.soft)
                                        .text_size(px(10.))
                                        .text_color(p.muted)
                                        .flex()
                                        .items_center()
                                        .child(if zh { "已归档" } else { "Archived" }),
                                )
                            })
                            .when(!scope.is_empty(), |row| {
                                row.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(p.faint)
                                        .child(scope),
                                )
                            }),
                    )
                    .when_some(archive_error.clone().or(outcome), |root, outcome| {
                        root.child(
                            div()
                                .pl(px(25.))
                                .text_size(px(11.))
                                .text_color(if archive_error.is_some() {
                                    p.danger
                                } else {
                                    p.muted
                                })
                                .truncate()
                                .child(outcome),
                        )
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("accept-{id}-send-back")))
                    .accessibility_id(format!("accept-{id}-send-back"))
                    .role(Role::Button)
                    .tab_stop(true)
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .bg(p.soft)
                    .hover(move |button| button.bg(p.fill_hover))
                    .active(move |button| button.bg(p.fill_selected))
                    .focus_visible(move |button| button.border_2().border_color(p.primary))
                    .opacity(if busy { 0.45 } else { 1. })
                    .when(!busy, |b| {
                        b.cursor_pointer()
                            .on_click(cx.listener(move |page, _, window, cx| {
                                let shell = page.shell.clone();
                                let _ = shell.update(cx, |shell, cx| {
                                    shell.open_session(reviewed.id.clone(), window, cx);
                                    if !open_child_for_recovery {
                                        shell.show_sidebar_view(
                                            crate::shell::sidebar_views::SidebarView::Git,
                                            window,
                                            cx,
                                        );
                                    }
                                });
                                cx.notify();
                            }))
                    })
                    .flex()
                    .items_center()
                    .child(if open_child_for_recovery {
                        if zh {
                            "打开子任务"
                        } else {
                            "Open delegated session"
                        }
                    } else if zh {
                        "审查改动"
                    } else {
                        "Review changes"
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("accept-{id}-confirm")))
                    .accessibility_id(format!("accept-{id}-confirm"))
                    .role(Role::Button)
                    .tab_stop(true)
                    .h(px(26.))
                    .px(px(9.))
                    .rounded(px(6.))
                    .bg(p.primary)
                    .text_color(p.on_accent)
                    .hover(move |button| button.bg(p.primary.opacity(0.86)))
                    .active(move |button| button.bg(p.primary.opacity(0.72)))
                    .focus_visible(move |button| button.border_2().border_color(p.primary))
                    .opacity(if busy { 0.45 } else { 1. })
                    .when(!busy, |b| {
                        b.cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.decide_delegation(&accepted, "accept", None, cx)
                            }))
                    })
                    .flex()
                    .items_center()
                    .child(if zh {
                        if accepted_once {
                            "重试归档"
                        } else if retrying_accept {
                            "重试验收"
                        } else {
                            "验收并归档"
                        }
                    } else {
                        if accepted_once {
                            "Retry archive"
                        } else if retrying_accept {
                            "Retry acceptance"
                        } else {
                            "Accept & archive"
                        }
                    }),
            )
            .when_some(self.failures.get(&id).cloned(), |root, error| {
                root.child(div().text_size(px(11.)).text_color(p.danger).child(error))
            })
    }

    fn open_button(
        &self,
        id: String,
        group_id: Option<String>,
        item_id: String,
        zh: bool,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.p;
        let selector = SharedString::from(format!("open-decision-{item_id}"));
        div()
            .id(selector)
            .accessibility_id(format!("open-decision-{item_id}"))
            .role(Role::Button)
            .tab_stop(true)
            .h(px(28.))
            .px(px(10.))
            .rounded(px(6.))
            .bg(p.soft)
            .cursor_pointer()
            .hover(move |button| button.bg(p.fill_hover))
            .active(move |button| button.bg(p.fill_selected))
            .focus_visible(move |button| button.border_2().border_color(p.primary))
            .on_click({
                let shell = self.shell.clone();
                move |_, w, cx| {
                    let _ = shell.update(cx, |shell, cx| {
                        if let Some(group_id) = &group_id {
                            shell.open_group(group_id, w, cx);
                        } else {
                            shell.open_session(id.clone(), w, cx);
                        }
                    });
                }
            })
            .flex()
            .items_center()
            .child(if zh {
                "在聊天中查看"
            } else {
                "View in chat"
            })
    }

    fn send_back_dialog(
        &self,
        child: Session,
        zh: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Deferred {
        let note_focused = self
            .send_back_note
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let p = self.p;
        let tokens: mac::Tokens = p.into();
        let note = self.send_back_note.read(cx).value().trim().to_owned();
        let ready = !note.is_empty() && self.decision_busy.is_none();
        let id = child.id.clone();
        let title = if zh {
            "打回子任务"
        } else {
            "Send task back"
        };
        deferred(
            mac::scrim()
                .id("inbox-send-back-modal")
                .flex()
                .items_start()
                .justify_center()
                .pt(px(mac::SHEET_TOP))
                .on_click(cx.listener(|page, _, _, cx| {
                    if page.decision_busy.is_none() {
                        page.send_back = None;
                        cx.notify();
                    }
                }))
                .child(mac::sheet_slide(
                    "inbox-send-back-sheet",
                    mac::dialog("inbox-send-back-sheet", title, tokens)
                        .w(px(420.))
                        .max_w_full()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(mac::dialog_header()
                        .child(title))
                        .child(
                            mac::dialog_body()
                        .gap(px(12.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(child.title.clone()),
                        )
                        .child(
                                    mac::field(tokens)
                                .h(px(70.))
                                .when(note_focused, |field| mac::focus_ring(field, tokens))
                                .child(
                                    Input::new(&self.send_back_note)
                                        .appearance(false)
                                        .accessibility_id("inbox-send-back-note"),
                                ),
                        )
                        .when_some(self.failures.get(&id).cloned(), |body, error| {
                                    body.child(div().text_size(px(11.)).text_color(p.danger).child(error),
                                    )
                        }),
                        )
                        .child(
                            mac::dialog_footer()
                                .child(
                                    mac::button("inbox-send-back-cancel",
                                        if zh { "取消" } else { "Cancel" },
                                        tokens,
                                        mac::ButtonKind::Default,
                                    )
                                        .disabled(self.decision_busy.is_some())
                                        .on_click(cx.listener(|page, _, _, cx| {
                                            page.send_back = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    mac::button("inbox-send-back-submit",
                                        if zh { "打回" } else { "Send back" },
                                        tokens,
                                        mac::ButtonKind::Primary,
                                    )
                                        .disabled(!ready).on_click(cx.listener({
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
                                            })),
                                ),
                        ),
                )),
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
        deferred(crate::fade_overlay("inbox-rules-open",
            mac::scrim()
                .id("inbox-rules-modal")
                .flex()
                .justify_center()
                .items_start()
                .pt(px(mac::SHEET_TOP))
                .child(
                    mac::dialog("inbox-rules-sheet", if zh { "提醒规则" } else { "Reminder rules" }, p.into())
                        .w(px(420.))
                        .p(px(18.))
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
        ))
    }
}

#[cfg(test)]
pub(super) mod supervision_tests {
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
    pub(in crate::pages) fn supervision_config_uses_reference_defaults_and_bounds() {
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
    pub(in crate::pages) fn chat_signature_is_fixed_length_and_does_not_retain_item_text() {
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
    pub(in crate::pages) fn supervision_alerts_only_after_consecutive_elapsed_windows() {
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
    pub(in crate::pages) fn supervision_activity_and_failures_reset_strikes() {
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

fn error_summary(items: &[ChatItem], inbox: &InboxItem) -> Option<String> {
    let prefix = format!("{}:error:", inbox.session_id);
    let turn = inbox.id.strip_prefix(&prefix)?;
    let text = items
        .iter()
        .rev()
        .filter(|item| item.turn_id.as_deref() == Some(turn))
        .flat_map(|item| item.parts.iter())
        .find(|part| part.kind == "error")?
        .text
        .as_deref()?;
    let diagnostic = text.trim();
    (!diagnostic.is_empty()).then(|| diagnostic.to_owned())
}

/// Keep raw provider output in the session and record views. The inbox itself
/// leads with a short recoverable state instead of an HTTP envelope or JSON.
fn error_recovery_summary(raw: &str, zh: bool) -> String {
    let normalized = raw.to_ascii_lowercase();
    if normalized.contains("quota")
        || normalized.contains("额度不足")
        || normalized.contains("insufficient credits")
    {
        return if zh {
            "额度不足，本轮未完成。".into()
        } else {
            "The quota is exhausted. This run did not finish.".into()
        };
    }
    if normalized.contains("rate limit")
        || normalized.contains("too many requests")
        || normalized.starts_with("429")
    {
        return if zh {
            "请求过于频繁，请稍后重试。".into()
        } else {
            "Too many requests. Try again later.".into()
        };
    }
    if normalized.contains("sign in")
        || normalized.contains("unauthenticated")
        || normalized.contains("authentication")
    {
        return if zh {
            "需要重新登录，本轮未完成。".into()
        } else {
            "Sign in again to retry this run.".into()
        };
    }
    if zh {
        "这一轮执行失败，请查看错误详情。".into()
    } else {
        "This run failed. Open the details for the error.".into()
    }
}

fn is_inbox_error(item: &InboxItem) -> bool {
    matches!(item.kind.as_str(), "error" | "retry_exhausted" | "autowake_exhausted")
}

fn inbox_count_summary(pending: usize, errors: usize, zh: bool) -> String {
    let summary = match (zh, pending) {
        (true, 0) => "无待处理".into(),
        (false, 0) => "Nothing pending".into(),
        (true, count) => format!("{count} 项待处理"),
        (false, count) => format!("{count} pending"),
    };
    match (zh, errors) {
        (_, 0) => summary,
        (true, count) => format!("{summary} · {count} 个出错"),
        (false, 1) => format!("{summary} · 1 error"),
        (false, count) => format!("{summary} · {count} errors"),
    }
}

fn counts_as_pending_decision(item: &InboxItem) -> bool {
    matches!(
        item.kind.as_str(),
        "approval" | "waiting" | "attention" | "question" | "quiet"
    )
}

fn archived_for_inbox(store: &Store, session: &Session) -> bool {
    store.page_visibility(session) == "archived"
}

fn approval_receipts_from_page(
    ids: &mut HashSet<String>,
    items: &[ChatItem],
    complete: bool,
) -> Vec<(String, bool)> {
    let mut checked = Vec::new();
    for item in items {
        if ids.remove(&item.id) {
            let pending = item.parts.iter().any(|part| {
                part.kind == "approval"
                    && matches!(part.status.as_deref(), Some("pending" | "submitting"))
            });
            checked.push((item.id.clone(), pending));
        }
    }
    if complete {
        checked.extend(ids.drain().map(|id| (id, false)));
    }
    checked
}

/// The runtime uses an `approval` inbox row for both permission/plan requests
/// and questions. Keep the display intent from the transcript already read by
/// `page_snapshot`; no second request is needed just to choose the status word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ApprovalAttention {
    Approve,
    Answer,
}

fn approval_requires_answer(value: &str) -> bool {
    let normalized = value
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "question" | "input" | "userinput" | "elicitation"
    )
}

fn approval_attention_from_item(item: &ChatItem) -> Option<ApprovalAttention> {
    item.parts.iter().find_map(|part| {
        if part.kind != "approval"
            || !matches!(part.status.as_deref(), Some("pending" | "submitting"))
        {
            return None;
        }
        let data = part.data.as_ref();
        let kind = data
            .and_then(|data| data.get("interaction").and_then(Value::as_str))
            .or_else(|| data.and_then(|data| data.get("requestType").and_then(Value::as_str)))
            .unwrap_or_default();
        Some(if approval_requires_answer(kind) {
            ApprovalAttention::Answer
        } else {
            // Permission and plan are the normal approval paths. Unknown
            // runtime-owned requests remain conservative approvals too.
            ApprovalAttention::Approve
        })
    })
}

fn approval_attention_from_page(
    ids: &HashSet<String>,
    items: &[ChatItem],
) -> Vec<(String, ApprovalAttention)> {
    items
        .iter()
        .filter(|item| ids.contains(&item.id))
        .filter_map(|item| approval_attention_from_item(item).map(|kind| (item.id.clone(), kind)))
        .collect()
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

fn inbox_title(store: &Store, session: Option<&Session>, fallback: &str) -> String {
    session
        .and_then(|session| session.group.as_ref())
        .and_then(|member| store.groups.iter().find(|group| group.id == member.id))
        .map(|group| group.title.clone())
        .or_else(|| session.map(|session| session.title.clone()))
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| fallback.to_owned())
}

fn inbox_scope(store: &Store, session: &Session) -> String {
    let project = session
        .project_id
        .as_deref()
        .and_then(|id| store.projects.iter().find(|project| project.id == id));
    let project_name = project
        .map(|project| project.name.clone())
        .unwrap_or_default();
    let branch = session
        .delegation
        .as_ref()
        .and_then(|delegation| delegation.branch.clone())
        .or_else(|| {
            let project_id = session.project_id.as_deref()?;
            let path = session.worktree_path.as_deref()?;
            store.trees.get(project_id)?.iter().find_map(|worktree| {
                (crate::sidebar::canonical(&worktree.path) == crate::sidebar::canonical(path))
                    .then(|| worktree.branch.clone())
                    .flatten()
            })
        });
    match (project_name.is_empty(), branch) {
        (false, Some(branch)) if !branch.is_empty() => format!("{project_name} / {branch}"),
        (false, _) => project_name,
        (true, Some(branch)) => branch,
        (true, None) => String::new(),
    }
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

fn stabilize_inbox_order(
    initialized: &mut bool,
    ordered: &mut Vec<String>,
    pending: &mut Vec<String>,
    current_ids: &[String],
) {
    let current: HashSet<_> = current_ids.iter().cloned().collect();
    if !*initialized {
        *initialized = true;
        for id in current_ids {
            if !ordered.contains(id) {
                ordered.push(id.clone());
            }
        }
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
pub(super) mod tests {
    use serde_json::json;
    use threadterm_client::protocol::{ChatItem, InboxItem, Session};

    use super::{
        archived_for_inbox, exact_pending_approval, inbox_title,
        session_time, stabilize_inbox_order,
    };
    fn session(id: &str, parent: Option<&str>, state: &str) -> Session {
        serde_json::from_value(json!({"id":id,"title":id,"provider":"codex","mode":"chat","status":"idle","delegation":parent.map(|p|json!({"id":id,"parentSessionId":p,"state":state}))})).unwrap()
    }
    #[test]
    pub(in crate::pages) fn reading_does_not_remove_a_canonical_pending_decision() {
        let item: InboxItem = serde_json::from_value(
            json!({"id":"q","sessionId":"root","kind":"approval","read":true}),
        )
        .unwrap();
        let mut store = crate::store::Store::fixture(
            vec![],
            vec![
                session("root", None, ""),
                session("child", Some("root"), "running"),
            ],
        );
        store.inbox_items = vec![item];
        assert_eq!(store.pending_count(), 1);
    }
    #[test]
    pub(in crate::pages) fn acceptance_stays_until_its_delegation_is_decided() {
        let (root, child) = (
            session("root", None, ""),
            session("child", Some("root"), "completed"),
        );
        let mut store = crate::store::Store::fixture(vec![], vec![root, child]);
        assert_eq!(store.pending_count(), 1);
        store
            .inbox_receipts
            .accepted_delegations
            .insert("child".to_owned());
        assert_eq!(store.pending_count(), 0);
    }

    #[test]
    fn pending_badge_counts_decisions_and_deliveries_but_not_ordinary_errors() {
        let parent = session("parent", None, "");
        let child = session("child", Some("parent"), "completed");
        let mut store = crate::store::Store::fixture(vec![], vec![parent, child]);
        store.inbox_items = serde_json::from_value(json!([
            {"id":"approval-1","sessionId":"parent","kind":"approval"},
            {"id":"answer-1","sessionId":"parent","kind":"question"},
            {"id":"error-1","sessionId":"parent","kind":"error"},
            {"id":"error-2","sessionId":"parent","kind":"retry_exhausted"}
        ]))
        .unwrap();

        assert_eq!(store.pending_count(), 3);
    }

    #[test]
    fn archived_delegated_delivery_stays_in_the_pending_predicate() {
        let parent = session("parent", None, "");
        let child = session("child", Some("parent"), "completed");
        let mut store = crate::store::Store::fixture(vec![], vec![parent, child]);
        store
            .visibility
            .insert(("session".into(), "child".into()), "archived".into());

        assert!(archived_for_inbox(&store, store.session("child").unwrap()));
        assert!(store.acceptance_pending(store.session("child").unwrap()));
        assert_eq!(store.pending_count(), 1);
    }

    #[test]
    fn group_member_approval_uses_the_room_title_and_counts_once() {
        let member: Session = serde_json::from_value(json!({
            "id":"member","title":"member chat","provider":"codex","mode":"chat","status":"waiting",
            "group":{"id":"room","handle":"codex"}
        }))
        .unwrap();
        let mut store = crate::store::Store::fixture(vec![], vec![member.clone()]);
        store.groups = serde_json::from_value(json!([{
            "id":"room","title":"发布讨论","projectId":null,"worktreePath":null,
            "updatedAt":"2026-11-28T12:00:00Z","members":[]
        }]))
        .unwrap();
        store.inbox_items = vec![
            serde_json::from_value(json!({
                "id":"approval","sessionId":"member","kind":"approval","read":true
            }))
            .unwrap(),
        ];

        assert_eq!(inbox_title(&store, Some(&member), "fallback"), "发布讨论");
        assert_eq!(store.pending_count(), 1);
    }
    #[test]
    pub(in crate::pages) fn incoming_rows_wait_behind_the_disclosure() {
        let mut initialized = true;
        let mut order = vec!["old".into()];
        let mut pending = Vec::new();
        stabilize_inbox_order(
            &mut initialized,
            &mut order,
            &mut pending,
            &["new".into(), "old".into()],
        );
        assert_eq!(order, ["old"]);
        assert_eq!(pending, ["new"]);
    }

    #[test]
    fn first_arrival_after_an_empty_baseline_is_still_disclosed() {
        let mut initialized = false;
        let mut order = Vec::new();
        let mut pending = Vec::new();
        stabilize_inbox_order(&mut initialized, &mut order, &mut pending, &[]);
        stabilize_inbox_order(
            &mut initialized,
            &mut order,
            &mut pending,
            &["later".into()],
        );
        assert!(order.is_empty());
        assert_eq!(pending, ["later"]);
    }

    #[test]
    pub(in crate::pages) fn ordinary_session_groups_follow_the_stable_item_order() {
        let newer_item: InboxItem = serde_json::from_value(
            json!({"id":"newer","sessionId":"newer-session","kind":"failed"}),
        )
        .unwrap();
        let older_item: InboxItem = serde_json::from_value(
            json!({"id":"older","sessionId":"older-session","kind":"failed"}),
        )
        .unwrap();

        let items = vec![newer_item, older_item];
        let current = items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        let mut initialized = false;
        let mut order = Vec::new();
        let mut pending = Vec::new();
        stabilize_inbox_order(&mut initialized, &mut order, &mut pending, &current);
        let ordered_sessions = order
            .iter()
            .map(|id| {
                items
                    .iter()
                    .find(|item| &item.id == id)
                    .map(|item| item.session_id.as_str())
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(ordered_sessions, ["newer-session", "older-session"]);
    }

    #[test]
    pub(in crate::pages) fn queued_acceptances_survive_the_last_visible_decision_closing() {
        let mut initialized = true;
        let mut visible = vec!["decision".into()];
        let mut pending = vec![];
        stabilize_inbox_order(
            &mut initialized,
            &mut visible,
            &mut pending,
            &["decision".into(), "acceptance:c".into()],
        );
        stabilize_inbox_order(
            &mut initialized,
            &mut visible,
            &mut pending,
            &["acceptance:c".into()],
        );
        stabilize_inbox_order(
            &mut initialized,
            &mut visible,
            &mut pending,
            &["acceptance:c".into(), "goal:p".into()],
        );
        assert!(visible.is_empty());
        assert_eq!(pending, ["acceptance:c", "goal:p"]);
    }

    #[test]
    pub(in crate::pages) fn catalogue_uses_worktree_visibility_even_when_git_no_longer_lists_a_branch() {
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
    pub(in crate::pages) fn compact_time_matches_the_inbox_locale() {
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
    pub(in crate::pages) fn decision_lookup_never_borrows_another_chat_items_approval() {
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

// The runtime keeps resolved inbox records for history. Its InboxItem has a read flag,
// while the decision receipt lives on the matching approval part of the chat item.
// Explicit dismissal of an error and the second half of "accept then archive" have no
// runtime inbox RPC, so those two receipts are native-client state and are persisted.
const INBOX_RECEIPTS_FILE: &str = "inbox-receipts.json";

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct InboxReceipts {
    /// Persistence follows the Store's active local or pinned-peer profile.
    /// `None` is intentionally memory-only for fixtures and offline stores.
    #[serde(skip)]
    root: Option<std::path::PathBuf>,
    #[serde(skip)]
    decisions: std::collections::HashMap<String, bool>,
    /// Transient transcript metadata for the still-pending approval row. It is
    /// refreshed from `chat.read` with the decision receipt and intentionally
    /// does not become a separate persistence contract.
    #[serde(skip)]
    decision_attention: HashMap<String, ApprovalAttention>,
    #[serde(skip)]
    pub(crate) accepted_delegations: HashSet<String>,
    dismissed_errors: HashSet<String>,
    archive: HashMap<String, ArchiveReceipt>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveReceipt {
    delegation_id: String,
    operation_id: String,
    accepted: bool,
    error: Option<String>,
}

impl InboxReceipts {
    pub(crate) fn load_from(root: Option<&std::path::Path>) -> Self {
        let mut receipts: Self = root
            .and_then(|root| std::fs::read(root.join(INBOX_RECEIPTS_FILE)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        receipts.root = root.map(std::path::Path::to_owned);
        receipts
    }

    fn save(&self) -> anyhow::Result<()> {
        let Some(root) = self.root.as_deref() else {
            return Ok(());
        };
        self.save_to(Some(root))
    }

    fn save_to(&self, root: Option<&std::path::Path>) -> anyhow::Result<()> {
        use std::io::Write as _;
        let root = root.ok_or_else(|| anyhow::anyhow!("Native data folder unavailable"))?;
        std::fs::create_dir_all(root)?;
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.persist(root.join(INBOX_RECEIPTS_FILE))?;
        Ok(())
    }

    /// An event, dismissal, or accept/archive result can arrive after a refresh
    /// starts but before its transcript reads finish. Snapshot work does not
    /// author these local receipts, so the current Store copy wins exactly.
    pub(crate) fn merge_live(&mut self, live: &Self) {
        for (id, pending) in &live.decisions {
            if !pending {
                self.resolved(id);
            } else if let Some(attention) = live.decision_attention.get(id) {
                self.decision_attention.insert(id.clone(), *attention);
            }
        }
        self.dismissed_errors.clone_from(&live.dismissed_errors);
        self.archive.clone_from(&live.archive);
        self.accepted_delegations
            .extend(live.accepted_delegations.iter().cloned());
        self.root.clone_from(&live.root);
    }

    pub(crate) fn resolved(&mut self, id: &str) {
        self.decisions.insert(id.to_owned(), false);
        self.decision_attention.remove(id);
    }

    fn approval_attention(&self, id: &str) -> ApprovalAttention {
        self.decision_attention
            .get(id)
            .copied()
            .unwrap_or(ApprovalAttention::Approve)
    }

    fn needs_attention(&self, item: &threadterm_client::protocol::InboxItem) -> bool {
        if item.kind == "approval" {
            self.decisions.get(&item.id).copied().unwrap_or(true)
        } else {
            crate::store::actionable(item) && !self.dismissed_errors.contains(&item.id)
        }
    }

    fn dismiss_error(&mut self, id: &str) {
        self.dismissed_errors.insert(id.to_owned());
        if let Err(error) = self.save() {
            eprintln!("persist inbox dismissal: {error:#}");
        }
    }

    fn begin_archive(&mut self, session: &Session, new_operation_id: String) -> String {
        let delegation_id = session
            .delegation
            .as_ref()
            .map(|delegation| delegation.id.clone())
            .unwrap_or_default();
        let receipt = self
            .archive
            .entry(session.id.clone())
            .or_insert_with(|| ArchiveReceipt {
                delegation_id: delegation_id.clone(),
                operation_id: new_operation_id,
                accepted: false,
                error: None,
            });
        if receipt.delegation_id != delegation_id {
            *receipt = ArchiveReceipt {
                delegation_id,
                operation_id: operation_id(),
                accepted: false,
                error: None,
            };
        }
        receipt.error = None;
        let operation = receipt.operation_id.clone();
        if let Err(error) = self.save() {
            eprintln!("persist acceptance receipt: {error:#}");
        }
        operation
    }

    fn archive_accepted(&mut self, session_id: &str) {
        if let Some(receipt) = self.archive.get_mut(session_id) {
            receipt.accepted = true;
            receipt.error = None;
            if let Err(error) = self.save() {
                eprintln!("persist acceptance receipt: {error:#}");
            }
        }
    }

    fn archive_failed(&mut self, session_id: &str, error: String) {
        if let Some(receipt) = self.archive.get_mut(session_id) {
            receipt.error = Some(error);
            if let Err(error) = self.save() {
                eprintln!("persist archive retry: {error:#}");
            }
        }
    }

    fn finish_archive(&mut self, session_id: &str) {
        if self.archive.remove(session_id).is_some()
            && let Err(error) = self.save()
        {
            eprintln!("persist archive completion: {error:#}");
        }
    }

    fn archive_receipt(&self, session_id: &str) -> Option<&ArchiveReceipt> {
        self.archive.get(session_id)
    }

    /// Discard receipts whose runtime records no longer exist and promote a
    /// locally interrupted accept when the snapshot contains its durable receipt.
    pub(crate) fn reconcile(&mut self, items: &[InboxItem], sessions: &[Session]) {
        let errors: HashSet<_> = items
            .iter()
            .filter(|item| item.kind != "approval" && crate::store::actionable(item))
            .map(|item| item.id.as_str())
            .collect();
        let previous_dismissals = self.dismissed_errors.len();
        self.dismissed_errors
            .retain(|id| errors.contains(id.as_str()));

        let before_archive = self.archive.len();
        self.archive.retain(|session_id, receipt| {
            sessions.iter().any(|session| {
                session.id == *session_id
                    && !session.archived
                    && session.delegation.as_ref().is_some_and(|delegation| {
                        delegation.id == receipt.delegation_id && delegation.state == "completed"
                    })
            })
        });
        let mut promoted = false;
        for receipt in self.archive.values_mut() {
            if !receipt.accepted && self.accepted_delegations.contains(&receipt.delegation_id) {
                receipt.accepted = true;
                promoted = true;
            }
        }
        if (previous_dismissals != self.dismissed_errors.len()
            || before_archive != self.archive.len()
            || promoted)
            && let Err(error) = self.save()
        {
            eprintln!("reconcile inbox receipts: {error:#}");
        }
    }
}

impl Store {
    pub(crate) fn resolve_inbox_item(&mut self, id: &str, cx: &mut Context<Self>) {
        self.inbox_receipts.resolved(id);
        self.inbox = self.pending_work_count();
        cx.emit(StoreEvent::Changed);
        cx.notify();
    }

    pub(crate) fn needs_attention(&self, item: &threadterm_client::protocol::InboxItem) -> bool {
        self.inbox_receipts.needs_attention(item)
            && self
                .session(&item.session_id)
                // A local or runtime archive only removes a session from the
                // catalogue. Its unresolved decision still belongs in 需要我.
                // Removed records are gone permanently and cannot be acted on.
                .is_some_and(|s| self.page_visibility(s) != "removed")
    }

    pub(crate) fn inbox_status_word(
        &self,
        item: &threadterm_client::protocol::InboxItem,
    ) -> Option<StatusWord> {
        match item.kind.as_str() {
            "approval" => Some(match self.inbox_receipts.approval_attention(&item.id) {
                ApprovalAttention::Approve => StatusWord::Approve,
                ApprovalAttention::Answer => StatusWord::Answer,
            }),
            "error" | "failed" => Some(StatusWord::Error),
            "waiting" | "attention" | "question" | "quiet" => Some(StatusWord::Answer),
            _ => None,
        }
    }

    pub(crate) fn dismiss_inbox_error(&mut self, id: &str) {
        self.inbox_receipts.dismiss_error(id);
        self.inbox = self.pending_work_count();
    }

    pub(crate) fn acceptance_pending(&self, session: &Session) -> bool {
        session.delegation.as_ref().is_some_and(|delegation| {
            delegation.state == "completed"
                && (!self
                    .inbox_receipts
                    .accepted_delegations
                    .contains(&delegation.id)
                    || self.inbox_receipts.archive.contains_key(&session.id))
        })
    }

    fn needs_delivery_archive(&self, id: &str) -> bool {
        self.session(id)
            .is_some_and(|session| self.page_visibility(session) == "active")
    }

    fn begin_accept_archive(&mut self, session: &Session) -> String {
        self.inbox_receipts.begin_archive(session, operation_id())
    }

    fn mark_accept_succeeded(&mut self, session_id: &str) {
        self.inbox_receipts.archive_accepted(session_id);
    }

    fn mark_archive_failed(&mut self, session_id: &str, error: String) {
        self.inbox_receipts.archive_failed(session_id, error);
        self.inbox = self.pending_work_count();
    }

    fn mark_archive_succeeded(&mut self, session_id: &str) {
        self.inbox_receipts.finish_archive(session_id);
        self.inbox = self.pending_work_count();
    }

    // An archived delivery still needs its parent for the acceptance action.
    // Use precisely the same eligible IDs in the badge and the list.
    fn pending_delivery_ids(&self) -> HashSet<String> {
        let parents: HashSet<_> = self
            .sessions
            .iter()
            .filter(|s| {
                s.mode == "chat"
                    && s.delegation.is_none()
                    && self.page_visibility(s) != "removed"
            })
            .map(|s| &s.id)
            .collect();
        self.sessions
            .iter()
            .filter(|s| {
                self.page_visibility(s) != "removed"
                    && s.delegation.as_ref().is_some_and(|d| {
                        parents.contains(&d.parent_session_id) && self.acceptance_pending(s)
                    })
            })
            .map(|s| s.id.clone())
            .collect()
    }

    /// The shared badge for unresolved decisions and deliveries awaiting acceptance.
    pub fn pending_count(&self) -> usize {
        let decisions = self
            .inbox_items
            .iter()
            .filter(|item| self.needs_attention(item) && counts_as_pending_decision(item))
            .count();
        decisions + self.pending_delivery_ids().len()
    }

    pub(crate) fn pending_work_count(&self) -> usize {
        self.pending_count()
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
                    let attention = approval_attention_from_page(&ids, &items)
                        .into_iter()
                        .collect::<HashMap<_, _>>();
                    checked.extend(
                        approval_receipts_from_page(&mut ids, &items, complete)
                            .into_iter()
                            .map(|(id, pending)| {
                                let attention =
                                    pending.then(|| attention.get(&id).copied()).flatten();
                                (id, pending, attention)
                            }),
                    );
                    if complete {
                        // The runtime keeps the inbox row after resolution. If a
                        // complete transcript no longer contains the referenced
                        // approval item, it was retired by repair/expiry and is no
                        // longer actionable. A truncated page is deliberately not
                        // enough evidence for that conclusion.
                        break;
                    }
                    if ids.is_empty() {
                        break;
                    }
                }
                // A truncated read or transport error cannot establish that an
                // outstanding request closed. Unchecked IDs stay visible and the
                // next successful refresh can recover their receipt.
                checked
            }
        })
        .buffer_unordered(3)
        .collect::<Vec<_>>()
        .await;
    for (id, pending, attention) in checks.into_iter().flatten() {
        receipts.decisions.insert(id.clone(), pending);
        if let Some(attention) = attention {
            receipts.decision_attention.insert(id, attention);
        } else if !pending {
            receipts.decision_attention.remove(&id);
        }
    }
    Ok((snapshot, receipts))
}

#[cfg(test)]
pub(super) mod receipt_tests {
    use std::collections::HashSet;

    #[test]
    fn header_reports_errors_when_no_decisions_are_pending() {
        assert_eq!(super::inbox_count_summary(0, 2, true), "无待处理 · 2 个出错");
        assert_eq!(super::inbox_count_summary(2, 1, false), "2 pending · 1 error");
        assert_eq!(super::inbox_count_summary(0, 0, true), "无待处理");
    }

    use super::{
        ApprovalAttention, ArchiveReceipt, InboxReceipts, approval_attention_from_item,
        approval_receipts_from_page, error_recovery_summary, error_summary,
    };
    use threadterm_client::protocol::{ChatItem, InboxItem, Session};

    fn session(id: &str, parent: Option<&str>, state: &str) -> Session {
        serde_json::from_value(serde_json::json!({
            "id":id,"title":id,"provider":"codex","mode":"chat","status":"idle",
            "delegation":parent.map(|parent| serde_json::json!({
                "id":id,"parentSessionId":parent,"state":state
            }))
        }))
        .unwrap()
    }

    #[test]
    fn archive_releases_live_chats_and_directly_organizes_history() {
        // Keep the historical regression name. Archiving now preserves a live chat.
        let mut live = session("live", None, "");
        live.status = "running".into();
        let mut store = crate::store::Store::fixture(vec![], vec![live]);
        let receipt = serde_json::json!([{"kind":"session","id":"live","visibility":"archived"}]);
        store.apply_page_visibility(serde_json::from_value(receipt).unwrap());
        let chat = store.session("live").unwrap();
        assert!(super::archived_for_inbox(&store, chat));
        assert_eq!(chat.status, "running");

        store.apply_page_visibility(vec![]);
        let chat = store.session("live").unwrap();
        assert!(!super::archived_for_inbox(&store, chat));
        assert_eq!(chat.status, "running");
    }

    #[test]
    pub(in crate::pages) fn reading_a_question_preserves_it_until_its_own_decision_resolves() {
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

    #[test]
    fn archived_decisions_stay_pending_but_removed_records_do_not() {
        let mut archived = session("archived", None, "");
        archived.archived = true;
        let mut store = crate::store::Store::fixture(vec![], vec![archived]);
        let item = InboxItem {
            id: "approval".into(),
            session_id: "archived".into(),
            kind: "approval".into(),
            title: String::new(),
            created_at: String::new(),
            read: true,
        };
        store.inbox_items = vec![item.clone()];

        assert!(store.needs_attention(&item));
        assert_eq!(store.pending_count(), 1);

        store
            .visibility
            .insert(("session".into(), "archived".into()), "removed".into());
        assert!(!store.needs_attention(&item));
        assert_eq!(store.pending_count(), 0);
    }

    #[test]
    fn acceptance_moves_idle_sessions_only_when_they_are_still_in_the_catalogue() {
        let child = session("child", Some("parent"), "completed");
        let mut store = crate::store::Store::fixture(Vec::new(), vec![child]);
        assert!(store.needs_delivery_archive("child"));
        store
            .visibility
            .insert(("session".into(), "child".into()), "archived".into());
        assert!(!store.needs_delivery_archive("child"));
        store
            .visibility
            .insert(("session".into(), "child".into()), "removed".into());
        assert!(!store.needs_delivery_archive("child"));
    }

    #[test]
    fn late_snapshot_cannot_revive_an_event_resolved_decision() {
        let mut stale_snapshot = InboxReceipts::default();
        stale_snapshot.decisions.insert("approval".into(), true);
        stale_snapshot.archive.insert(
            "already-archived".into(),
            ArchiveReceipt {
                delegation_id: "delegation".into(),
                operation_id: "operation".into(),
                accepted: true,
                error: None,
            },
        );
        let mut live = InboxReceipts::default();
        live.resolved("approval");
        live.dismissed_errors.insert("dismissed-during-read".into());

        stale_snapshot.merge_live(&live);
        assert_eq!(stale_snapshot.decisions.get("approval"), Some(&false));
        assert!(
            stale_snapshot
                .dismissed_errors
                .contains("dismissed-during-read")
        );
        assert!(stale_snapshot.archive.is_empty());
    }

    #[test]
    fn explicit_error_dismissal_is_exact_and_survives_restart() {
        let root = tempfile::tempdir().unwrap();
        let mut receipts = InboxReceipts::load_from(Some(root.path()));
        receipts.dismiss_error("error-one");
        let restored = InboxReceipts::load_from(Some(root.path()));
        let item = |id: &str| InboxItem {
            id: id.into(),
            session_id: "session".into(),
            kind: "error".into(),
            title: String::new(),
            created_at: String::new(),
            read: true,
        };
        assert!(!restored.needs_attention(&item("error-one")));
        assert!(restored.needs_attention(&item("error-two")));
    }

    #[test]
    fn receipt_profiles_are_isolated_and_fixtures_are_memory_only() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let mut receipts = InboxReceipts::load_from(Some(first.path()));
        receipts.dismiss_error("first-only");

        let first_again = InboxReceipts::load_from(Some(first.path()));
        let second_profile = InboxReceipts::load_from(Some(second.path()));
        assert!(first_again.dismissed_errors.contains("first-only"));
        assert!(!second_profile.dismissed_errors.contains("first-only"));

        let fixture = crate::store::Store::fixture(vec![], vec![]);
        assert!(fixture.inbox_receipts.root.is_none());
    }

    #[test]
    fn interrupted_acceptance_keeps_its_operation_and_archive_error() {
        let root = tempfile::tempdir().unwrap();
        let mut receipts = InboxReceipts::default();
        receipts.archive.insert(
            "child".into(),
            ArchiveReceipt {
                delegation_id: "delegation".into(),
                operation_id: "same-operation".into(),
                accepted: true,
                error: Some("revision conflict".into()),
            },
        );
        receipts.save_to(Some(root.path())).unwrap();
        let restored = InboxReceipts::load_from(Some(root.path()));
        let retry = restored.archive_receipt("child").unwrap();
        assert_eq!(retry.operation_id, "same-operation");
        assert!(retry.accepted);
        assert_eq!(retry.error.as_deref(), Some("revision conflict"));
    }

    #[test]
    fn complete_transcript_retires_missing_or_expired_approvals() {
        let expired: Vec<ChatItem> = serde_json::from_value(serde_json::json!([{
            "id":"expired","role":"assistant","parts":[{"type":"approval","status":"expired"}]
        }]))
        .unwrap();
        let mut ids = HashSet::from(["expired".to_owned(), "missing".to_owned()]);
        let mut checked = approval_receipts_from_page(&mut ids, &expired, true);
        checked.sort();
        assert_eq!(
            checked,
            [("expired".into(), false), ("missing".into(), false)]
        );
        assert!(ids.is_empty());

        let mut truncated = HashSet::from(["older".to_owned()]);
        assert!(approval_receipts_from_page(&mut truncated, &[], false).is_empty());
        assert!(truncated.contains("older"));
    }

    #[test]
    fn transcript_interaction_distinguishes_answers_from_approvals() {
        let parse = |interaction: &str| {
            serde_json::from_value::<ChatItem>(serde_json::json!({
                "id": interaction,
                "role": "assistant",
                "parts": [{
                    "type": "approval",
                    "status": "pending",
                    "data": {"interaction": interaction}
                }]
            }))
            .unwrap()
        };
        for interaction in [
            "question",
            "input",
            "userInput",
            "user_input",
            "elicitation",
        ] {
            assert_eq!(
                approval_attention_from_item(&parse(interaction)),
                Some(ApprovalAttention::Answer),
                "{interaction}"
            );
        }
        for interaction in ["permission", "plan"] {
            assert_eq!(
                approval_attention_from_item(&parse(interaction)),
                Some(ApprovalAttention::Approve),
                "{interaction}"
            );
        }

        let request_type: ChatItem = serde_json::from_value(serde_json::json!({
            "id": "request-type", "role": "assistant", "parts": [{
                "type": "approval", "status": "pending",
                "data": {"requestType": "userInput"}
            }]
        }))
        .unwrap();
        assert_eq!(
            approval_attention_from_item(&request_type),
            Some(ApprovalAttention::Answer)
        );
    }

    #[test]
    fn error_summary_is_scoped_to_the_matching_turn() {
        let items: Vec<ChatItem> = serde_json::from_value(serde_json::json!([
            {"id":"other","role":"assistant","turnId":"other","parts":[{"type":"error","text":"wrong"}]},
            {"id":"right","role":"assistant","turnId":"turn","parts":[{"type":"error","text":"  sign in   again  "}]}
        ]))
        .unwrap();
        let inbox: InboxItem = serde_json::from_value(serde_json::json!({
            "id":"session:error:turn","sessionId":"session","kind":"error"
        }))
        .unwrap();
        assert_eq!(
            error_summary(&items, &inbox).as_deref(),
            Some("sign in   again")
        );
    }

    #[test]
    fn error_recovery_summary_keeps_provider_details_out_of_the_inbox_row() {
        assert_eq!(
            error_recovery_summary("400: {\"error\": \"quota exhausted\"}", true),
            "额度不足，本轮未完成。"
        );
        assert_eq!(
            error_recovery_summary("Internal error", false),
            "This run failed. Open the details for the error."
        );
    }

    #[test]
    fn page_and_badge_share_read_independent_pending_predicate() {
        let parent = session("parent", None, "");
        let child = session("child", Some("parent"), "completed");
        let mut store = crate::store::Store::fixture(vec![], vec![parent, child]);
        store.inbox_items = vec![
            serde_json::from_value(serde_json::json!({
                "id":"error","sessionId":"parent","kind":"error","read":true
            }))
            .unwrap(),
            serde_json::from_value(serde_json::json!({
                "id":"parent:exit","sessionId":"parent","kind":"failed","read":false
            }))
            .unwrap(),
        ];
        assert_eq!(
            store.pending_count(),
            1,
            "errors stay actionable but off the badge"
        );

        store
            .inbox_receipts
            .accepted_delegations
            .insert("child".into());
        assert_eq!(store.pending_count(), 0);
        store.inbox_receipts.archive.insert(
            "child".into(),
            ArchiveReceipt {
                delegation_id: "child".into(),
                operation_id: "accept".into(),
                accepted: true,
                error: Some("archive failed".into()),
            },
        );
        assert_eq!(store.pending_count(), 1, "archive retry remains actionable");
        store.inbox_receipts.dismissed_errors.insert("error".into());
        assert_eq!(
            store.pending_count(),
            1,
            "dismissing an error does not change the badge"
        );
    }
}

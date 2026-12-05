mod composer;
mod live_options;
pub(crate) use live_options::with_member_lease;
pub(crate) mod model;
pub(crate) mod member_panel;
mod timeline;

use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::text::TextViewState;
use gpui_kit::base::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use threadterm_client::protocol::group::*;
use threadterm_mac as mac;


use crate::chat::{model_menu, UiOption};
use crate::palette::Palette;
use crate::shell::Shell;
use crate::store::{Store, StoreEvent, operation_id};
use crate::{icon, tile};
use model::{state_label, tr};

fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: Palette,
    enabled: bool,
) -> Button {
    let id = id.into();
    mac::button(id.clone(), label, p.into(), mac::ButtonKind::Default)
        .accessibility_id(id)
        .disabled(!enabled)
}

fn field(value: &str, placeholder: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| {
        let mut input = InputState::new(window, cx).placeholder(placeholder.to_owned());
        input.set_value(value.to_owned(), window, cx);
        input
    })
}

fn line() -> Div {
    div().flex().items_center().gap(px(6.))
}
fn column() -> Div {
    div().flex().flex_col().gap(px(8.))
}
fn text_reveal_fraction(text: &str, query: &str) -> f32 {
    let lower = text.to_lowercase();
    let query = query.trim().to_lowercase();
    if query.is_empty() || lower.is_empty() {
        return 0.;
    }
    lower
        .find(&query)
        .map(|at| (at as f32 / lower.len() as f32).clamp(0., 0.98))
        .unwrap_or(0.)
}

pub struct Room {
    id: String,
    pub title: String,
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    pub p: Palette,
    group: Option<Group>,
    list: ListState,
    markdown: HashMap<String, (String, Entity<TextViewState>)>,
    composer: Entity<TextareaState>,
    composer_zh: bool,
    attachment_trigger_focus: FocusHandle,
    recipient_trigger_focus: FocusHandle,
    recipient_menu_trigger: mac::MenuTrigger,
    recipient_menu_focus: FocusHandle,
    more_trigger_focus: FocusHandle,
    more_menu_focus: FocusHandle,
    member_panel: Option<GroupMember>,
    member_handle: Option<Entity<InputState>>,
    member_options: Vec<UiOption>,
    member_summaries: HashMap<String, String>,
    member_option_menu: model_menu::State,
    add_members: bool,
    add_checks: Option<Prerequisites>,
    add_handle: Option<String>,
    member_controls: HashMap<String, (mac::MenuTrigger, FocusHandle)>,
    member_handle_events: Option<Subscription>,
    add_member_anchor: mac::MenuTrigger,
    add_member_focus: FocusHandle,
    /// The header's member chips scroll sideways when the room is narrow; the edges fade while more lie beyond.
    member_strip_scroll: ScrollHandle,
    add_menu_focus: FocusHandle,
    name: Entity<InputState>,
    renaming: bool,
    more: bool,
    recipients: bool,
    completion_hidden: bool,
    completion_index: usize,
    finding: Option<String>,
    /// Exact catalogue result to reveal. The target survives initial loading
    /// and older-page reads until the runtime message id is present.
    jump_target: Option<(String, String)>,
    jump_reveal: Option<(usize, f32)>,
    overflowing: HashSet<String>,
    manual: Option<(Vec<String>, Vec<String>)>,
    extra: Vec<Value>,
    excluded: HashSet<String>,
    handoff: Option<timeline::HandoffMenu>,
    handoff_controls: HashMap<String, WeakFocusHandle>,
    handoff_menu_focus: FocusHandle,
    expanded: HashSet<String>,
    attachment: Option<Entity<InputState>>,
    busy: bool,
    visible: bool,
    reading: bool,
    ticker: Option<Task<()>>,
    again: bool,
    load_task: Option<Task<()>>,
    file_task: Option<Task<()>>,
    issue: Option<String>,
    _subscriptions: Vec<Subscription>,
}

pub fn tab_key(id: &str) -> String {
    format!("group:{id}")
}

impl Room {
    // ux2-a: the breadcrumb and the room toolbar share the room action menu.
    pub(crate) fn toggle_actions(&mut self, cx: &mut Context<Self>) {
        self.more = !self.more;
        cx.notify();
    }
    pub fn summary(&self) -> Option<&GroupSummary> {
        self.group.as_ref().map(|g| &g.summary)
    }
    pub fn is_visible(&self) -> bool {
        self.visible
    }
    pub fn new(
        id: String,
        title: String,
        store: Entity<Store>,
        shell: WeakEntity<Shell>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let zh = store.read(cx).zh();
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(tr(zh, "Message the group — @ to address an agent…", "发送群聊消息 — 使用 @ 指定智能体…"))
                .auto_grow(1, 8)
                .submit_on_enter(true)
        });
        let name = field("", "", window, cx);
        let subscriptions = vec![
            cx.subscribe_in(&composer, window, |this: &mut Self, _, e: &InputEvent, w, cx| match e {
                InputEvent::PressEnter { shift: false, .. } => this.complete_or_send(w, cx),
                InputEvent::Change => {
                    this.completion_hidden = false;
                    this.completion_index = 0;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&name, window, |this, _, e: &InputEvent, w, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.rename(w, cx)
                }
            }),
            cx.subscribe(&store, |this, _, e: &StoreEvent, cx| match e {
                StoreEvent::Ready => {
                    this.load_task = None;
                    this.reading = false;
                    this.refresh(false, cx);
                }
                StoreEvent::Runtime(e) if e.event == "state.changed" && e.data["kind"] == "group" && e.data["id"] == this.id => {
                    this.refresh(false, cx)
                }
                _ => cx.notify(),
            }),
        ];
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        let room = cx.weak_entity();
        list.set_scroll_handler(move |_, _, cx| {
            let _ = room.update(cx, |room, cx| {
                if room.handoff.take().is_some() {
                    cx.notify();
                }
            });
        });
        let mut this = Self {
            id,
            title,
            store,
            shell,
            p,
            group: None,
            list,
            markdown: HashMap::new(),
            composer,
            composer_zh: zh,
            attachment_trigger_focus: cx.focus_handle().tab_stop(true),
            recipient_trigger_focus: cx.focus_handle().tab_stop(true),
            recipient_menu_trigger: mac::MenuTrigger::default(),
            recipient_menu_focus: cx.focus_handle().tab_stop(true),
            more_trigger_focus: cx.focus_handle().tab_stop(true),
            more_menu_focus: cx.focus_handle().tab_stop(true),
            member_panel: None,
            member_handle: None,
            member_options: Vec::new(),
            member_summaries: HashMap::new(),
            member_option_menu: Default::default(),
            add_members: false,
            add_checks: None,
            add_handle: None,
            member_controls: HashMap::new(),
            member_handle_events: None,
            add_member_anchor: mac::MenuTrigger::default(),
            add_member_focus: cx.focus_handle().tab_stop(true),
            member_strip_scroll: ScrollHandle::new(),
            add_menu_focus: cx.focus_handle(),
            name,
            renaming: false,
            more: false,
            recipients: false,
            completion_hidden: false,
            completion_index: 0,
            finding: None,
            jump_target: None,
            jump_reveal: None,
            overflowing: HashSet::new(),
            manual: None,
            extra: vec![],
            excluded: HashSet::new(),
            handoff: None,
            handoff_controls: HashMap::new(),
            handoff_menu_focus: cx.focus_handle(),
            expanded: HashSet::new(),
            attachment: None,
            busy: false,
            visible: true,
            reading: false,
            ticker: None,
            again: false,
            load_task: None,
            file_task: None,
            issue: None,
            _subscriptions: subscriptions,
        };
        this.refresh(false, cx);
        this
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            if !visible {
                self.dismiss_header_layers(cx);
            }
            self.sync_clock(cx);
            if visible {
                self.refresh(false, cx);
            }
        }
    }

    pub(crate) fn dismiss_header_layers(&mut self, cx: &mut Context<Self>) {
        self.member_panel = None;
        self.member_handle = None;
        self.member_handle_events = None;
        self.add_members = false;
        self.more = false;
        self.handoff = None;
        cx.notify();
    }

    pub(crate) fn jump_to_message(
        &mut self,
        message_id: &str,
        query: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.jump_target = Some((message_id.to_owned(), query.to_owned()));
        self.jump_reveal = None;
        self.issue = None;
        self.jump_to_loaded_message(cx)
    }

    fn jump_to_loaded_message(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((message_id, query)) = self.jump_target.clone() else {
            return false;
        };
        if let Some((index, fraction)) = self
            .group
            .as_ref()
            .and_then(|group| {
                group
                    .messages
                    .iter()
                    .position(|message| message.id == message_id)
                    .map(|index| {
                        let body = &group.messages[index].body;
                        (index, text_reveal_fraction(body, &query))
                    })
            })
        {
            self.list.set_follow_mode(FollowMode::Normal);
            self.list.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
            self.jump_target = None;
            self.jump_reveal = Some((index, fraction));
            cx.notify();
            return true;
        }
        if self
            .group
            .as_ref()
            .is_some_and(|group| group.has_more)
            && !self.reading
        {
            self.refresh(true, cx);
        }
        false
    }

    fn apply(&mut self, page: Group, older: bool, cx: &mut Context<Self>) {
        let old_len = self.group.as_ref().map_or(0, |g| g.messages.len());
        let first = self.group.as_ref().and_then(|g| g.messages.first()).map(|m| m.id.clone());
        model::reconcile(&mut self.group, page, older);
        let g = self.group.as_ref().unwrap();
        if g.archived || self.handoff.as_ref().is_some_and(|menu| {
            !g.messages.iter().any(|message| message.id == menu.message_id)
        }) {
            self.handoff = None;
        }
        self.title.clone_from(&g.summary.title);
        self.member_controls.retain(|id, _| g.summary.members.iter().any(|m| &m.session_id == id));
        for member in &g.summary.members {
            self.member_controls.entry(member.session_id.clone()).or_insert_with(|| {
                (mac::MenuTrigger::default(), cx.focus_handle().tab_stop(true))
            });
        }
        let added = g.messages.len().saturating_sub(old_len);
        let prepend = first
            .and_then(|id| g.messages.iter().position(|m| m.id == id))
            .unwrap_or(0)
            .min(added);
        if prepend > 0 {
            self.list.splice(0..0, prepend);
        }
        if added > prepend {
            self.list.splice(old_len + prepend..old_len + prepend, added - prepend);
        }
        self.list.remeasure();
        self.sync_clock(cx);
        self.refresh_member_summaries(cx);
        self.jump_to_loaded_message(cx);
        cx.notify();
    }

    fn refresh_member_summaries(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.store.read(cx).client() else { return };
        let sessions = self.group.as_ref().into_iter().flat_map(|group| group.summary.members.iter())
            .filter(|member| !self.member_summaries.contains_key(&member.session_id))
            .map(|member| member.session_id.clone()).collect::<Vec<_>>();
        for session_id in sessions {
            let request = client.request("chat.options", json!({"sessionId":session_id.clone()}));
            cx.spawn(async move |this, cx| {
                let options = request.await;
                let _ = this.update(cx, |room, cx| {
                    if let Ok(options) = options {
                        room.member_summaries.insert(session_id, member_panel::member_summary(&UiOption::parse_rows(&options), room.store.read(cx).zh()));
                        cx.notify();
                    }
                });
            }).detach();
        }
    }

    fn sync_clock(&mut self, cx: &mut Context<Self>) {
        let working = self.visible
            && self
                .group
                .as_ref()
                .is_some_and(|g| g.messages.iter().flat_map(|m| &m.deliveries).any(|d| d.state == "working"));
        if !working {
            self.ticker = None;
        } else if self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        }
    }

    fn refresh(&mut self, older: bool, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        if self.reading {
            self.again |= !older;
            return;
        }
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        let id = self.id.clone();
        let oldest = self.group.as_ref().and_then(|g| g.messages.first()).map(|m| m.id.clone());
        let mut params = json!({"id":id});
        if older {
            let Some(cursor) = self.group.as_ref().filter(|g| g.has_more).and_then(|g| g.before.as_ref()) else {
                return;
            };
            params["before"] = json!(cursor);
        }
        self.reading = true;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result: anyhow::Result<Group> = async {
                let mut page: Group = client.call("group.read", params).await?;
                let mut cursor = page.before.clone().filter(|_| page.has_more);
                while !older && oldest.as_ref().is_some_and(|id| !page.messages.iter().any(|m| &m.id == id)) {
                    let Some(before) = cursor.take() else {
                        break;
                    };
                    let previous: Group = client.call("group.read", json!({"id":id,"before":before})).await?;
                    cursor = previous.before.clone().filter(|s| previous.has_more && s != &before);
                    let mut merged = Some(page);
                    model::reconcile(&mut merged, previous, true);
                    page = merged.unwrap();
                }
                Ok(page)
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.reading = false;
                match result {
                    Ok(page) => {
                        this.apply(page, older, cx);
                        if let Some(handle) = this.finding.take()
                            && let Some(g) = &this.group
                            && g.has_more
                            && this.composition(g, cx).missing.contains(&handle)
                        {
                            this.finding = Some(handle);
                            this.refresh(true, cx);
                        }
                    }
                    Err(e) => this.issue = Some(e.to_string()),
                }
                if std::mem::take(&mut this.again) {
                    this.refresh(false, cx);
                }
                cx.notify();
            });
        }));
    }

    fn mutate(&mut self, method: &'static str, mut params: Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(g) = &self.group else {
            return;
        };
        let Some(client) = self.store.read(cx).client() else {
            return;
        };
        params["id"] = json!(self.id);
        params["expectedRevision"] = json!(g.revision);
        params["operationId"] = json!(operation_id());
        let submitted = params["text"].as_str().map(str::to_owned);
        self.busy = true;
        self.issue = None;
        let request = client.call::<Group>(method, params);
        cx.spawn_in(window, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.busy = false;
                match result {
                    Ok(page) => {
                        this.apply(page, false, cx);
                        if method == "group.archive" && let Some(group) = &this.group { // ux2-b
                            let _ = this
                                .shell
                                .update(cx, |shell, cx| shell.record_room_archive(group, cx));
                        }
                        if submitted.as_deref() == Some(this.composer.read(cx).value().as_ref()) {
                            this.composer.update(cx, |s, cx| s.set_value("", w, cx));
                            this.manual = None;
                            this.extra.clear();
                            this.excluded.clear();
                        }
                        if method == "group.rename" {
                            this.renaming = false;
                        }
                        this.more = false;
                        this.store.update(cx, |s, cx| s.reload_soon(cx));
                    }
                    Err(e) => {
                        this.issue = Some(e.to_string());
                        this.refresh(false, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let title = self.name.read(cx).value().trim().to_owned();
        if self.renaming && !title.is_empty() {
            self.mutate("group.rename", json!({"title":title}), w, cx);
        }
    }

    fn close_member_panel(&mut self, restore: bool, w: &mut Window, cx: &mut Context<Self>) {
        let member = self.member_panel.take();
        self.member_handle = None;
        self.member_handle_events = None;
        if restore && let Some(member) = member && let Some((_, focus)) = self.member_controls.get(&member.session_id) {
            focus.focus(w, cx);
        }
        cx.notify();
    }

    fn save_member_handle(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(member), Some(input), Some(group)) = (&self.member_panel, &self.member_handle, &self.group) else {
            return;
        };
        let session_id = member.session_id.clone();
        let handle = input.read(cx).value().trim().trim_start_matches('@').to_owned();
        let mut handles = group.summary.members.iter().filter(|m| m.session_id != session_id)
            .map(|m| m.handle.clone()).collect::<Vec<_>>();
        handles.push(handle.clone());
        if self.busy || group.archived {
            return;
        }
        if handle.is_empty() || !model::valid_handles(&handles) {
            self.member_option_menu.failed(tr(self.store.read(cx).zh(),
                "Use a unique handle of 1–24 lowercase letters, digits or hyphens. All is reserved.",
                "请输入唯一昵称：1–24 个小写字母、数字或连字符。all 为保留名称。").into());
            cx.notify();
        } else if handle != member.handle {
            self.mutate("group.member.update", json!({"sessionId":session_id,"handle":handle}), w, cx);
        }
    }

    pub(super) fn open_member_panel(&mut self, member: GroupMember, w: &mut Window, cx: &mut Context<Self>) {
        if self.member_panel.as_ref().is_some_and(|current| current.session_id == member.session_id) {
            self.close_member_panel(true, w, cx);
            return;
        }
        self.add_members = false;
        self.more = false;
        let input = field(&member.handle, tr(self.store.read(cx).zh(), "Handle", "昵称"), w, cx);
        self.member_handle_events = Some(cx.subscribe_in(&input, w, |room, _, event, w, cx| {
            match event {
                InputEvent::PressEnter { .. } => room.save_member_handle(w, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        }));
        input.read(cx).focus_handle(cx).focus(w, cx);
        let session_id = member.session_id.clone();
        let store = self.store.read(cx);
        let request = store.request("chat.options", json!({"sessionId": session_id.clone()}));
        let client = store.client();
        let held_epoch = store.epoch(&session_id);
        let may_connect = self.group.as_ref().is_some_and(|g| !g.archived)
            && !timeline::member_is_busy(&member.state);
        self.member_panel = Some(member);
        self.member_handle = Some(input);
        self.member_options.clear();
        self.member_option_menu = model_menu::State::embedded(false);
        cx.spawn(async move |this, cx| {
            let state = async {
                let state = request.await.map_err(|error| error.message)?;
                if may_connect && state["options"].as_array().is_some_and(Vec::is_empty)
                    && state["loadState"] != "error"
                    && let Some(client) = client
                {
                    let id = session_id.as_str();
                    let runtime = &client;
                    return with_member_lease(runtime, id, held_epoch, |epoch| async move {
                        runtime.request("chat.connect", json!({
                            "sessionId":id,"leaseEpoch":epoch,"operationId":operation_id(),"resume":true,
                        })).await.map_err(|error| error.message)?;
                        runtime.request("chat.options", json!({"sessionId":id})).await.map_err(|error| error.message)
                    }).await;
                }
                Ok(state)
            }.await;
            let _ = this.update(cx, |room, cx| {
                if room.member_panel.as_ref().is_some_and(|member| member.session_id == session_id) {
                    if let Ok(state) = state {
                        room.member_options = UiOption::parse_rows(&state);
                    } else if let Err(error) = state {
                        room.member_option_menu.failed(error);
                    }
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    fn set_member_option(&mut self, option: String, value: String, cx: &mut Context<Self>) {
        let Some(panel) = self.member_panel.as_ref() else { return };
        let Some(group) = &self.group else { return };
        let Some(member) = group.summary.members.iter().find(|member| member.session_id == panel.session_id) else { return };
        let state = timeline::member_status(member, self.store.read(cx).session(&member.session_id), &group.messages);
        if self.busy || group.archived || self.member_option_menu.is_applying() || timeline::member_is_busy(state) {
            return;
        }
        if !self.member_options.iter().any(|row| row.id == option && row.choices.iter().any(|(choice, _)| choice == &value)) {
            return;
        }
        let session_id = member.session_id.clone();
        let store = self.store.read(cx);
        let Some(client) = store.client() else { return };
        let held_epoch = store.epoch(&session_id);
        self.member_option_menu.applying(value.clone());
        cx.spawn(async move |this, cx| {
            let id = session_id.as_str();
            let runtime = &client;
            let result = with_member_lease(runtime, id, held_epoch, |epoch| async move {
                runtime.request("chat.connect", json!({
                    "sessionId":id,"leaseEpoch":epoch,"operationId":operation_id(),"resume":true,
                })).await.map_err(|error| error.message)?;
                runtime.request("chat.option.set", json!({
                    "sessionId":id,"leaseEpoch":epoch,"optionId":option,"value":value,"operationId":operation_id(),
                })).await.map_err(|error| error.message)
            }).await;
            let _ = this.update(cx, |room, cx| {
                if room.member_panel.as_ref().is_none_or(|member| member.session_id != session_id) {
                    return;
                }
                match result {
                    Ok(state) => {
                        if let Some(error) = state.pointer("/error/message").and_then(Value::as_str) {
                            room.member_option_menu.failed(error.to_owned());
                        } else {
                            room.member_options = UiOption::parse_rows(&state);
                            if let Some(member) = &room.member_panel {
                                room.member_summaries.insert(member.session_id.clone(), member_panel::member_summary(&room.member_options, room.store.read(cx).zh()));
                            }
                            room.member_option_menu.applied();
                        }
                    }
                    Err(error) => room.member_option_menu.failed(error),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn open_add_members(&mut self, handle: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = &self.group else { return };
        let store = self.store.read(cx);
        let providers = store.providers.iter().filter(|provider| !matches!(provider.id.as_str(), "shell" | "custom")).map(|provider| provider.id.clone()).collect::<Vec<_>>();
        let Some(client) = store.client() else { return };
        let cwd = group.cwd.clone();
        self.close_member_panel(false, w, cx);
        self.more = false;
        self.add_members = true;
        self.add_handle = handle;
        self.add_checks = None;
        self.add_menu_focus.focus(w, cx);
        let request = client.call::<Prerequisites>("group.prerequisites", json!({"providers":providers,"cwd":cwd}));
        cx.spawn(async move |this, cx| {
            let checks = request.await;
            let _ = this.update(cx, |room, cx| {
                if room.add_members {
                    match checks {
                        Ok(checks) => room.add_checks = Some(checks),
                        Err(error) => room.issue = Some(error.to_string()),
                    }
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn add_member(&mut self, provider: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy { return; }
        let Some(group) = &self.group else { return };
        let Some(client) = self.store.read(cx).client() else { return };
        let id = self.id.clone();
        let revision = group.revision;
        self.busy = true;
        let mut params = json!({"id":id,"expectedRevision":revision,"provider":provider,"mode":"default","operationId":operation_id()});
        if let Some(handle) = self.add_handle.take() {
            params["handle"] = json!(handle);
        }
        let request = client.call::<Group>("group.member.add", params);
        cx.spawn_in(w, async move |this, cx| {
            let result = request.await;
            let _ = this.update_in(cx, |room, w, cx| {
                room.busy = false;
                room.add_members = false;
                match result {
                    Ok(group) => {
                        let added = group.summary.members.iter().rev().find(|member| member.provider == provider).cloned();
                        room.apply(group, false, cx);
                        if let Some(member) = added { room.open_member_panel(member, w, cx); }
                    }
                    Err(error) => room.issue = Some(error.to_string()),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn header(&self, g: &Group, cx: &mut Context<Self>) -> Div {
        let p = self.p;
        let t: mac::Tokens = p.into();
        let zh = self.store.read(cx).zh();
        let trigger_bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
        let enabled = !self.busy && self.store.read(cx).client().is_some();
        let add = enabled && !g.archived && g.summary.members.len() < 6;
        let archived = g.archived;
        let mut bar = line()
            .gap(px(8.))
            .flex_none()
            .h(px(52.))
            .pl(px(14.))
            .pr(px(6.))
            .border_b_1()
            .border_color(p.border);
        if self.renaming {
            bar = bar
                .child(
                    div()
                        .w(px(230.))
                        .child(Input::new(&self.name).accessibility_id("rename-input")),
                )
                .child(
                    button("save-name", tr(zh, "Save", "保存"), p, enabled).on_click(cx.listener(|s, _, w, cx| s.rename(w, cx))),
                )
                .child(
                    mac::round_icon_button(
                        "cancel-name",
                        tr(zh, "Cancel rename", "取消重命名"),
                        t,
                        icon("x", 12., p.muted),
                        mac::RoundButtonKind::Ghost,
                        mac::BUTTON_HEIGHT,
                    )
                    .accessibility_id("cancel-name")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.renaming = false;
                        cx.notify();
                    })),
                );
        } else {
            bar = bar.child(
                mac::button("group-name", g.summary.title.clone(), t, mac::ButtonKind::Ghost)
                    .h(px(mac::FIELD_HEIGHT)).min_w_0().max_w(px(176.)).justify_start()
                    .text_size(px(12.))
                    .accessibility_id("group-name")
                    .accessibility_label(tr(zh, "Rename group", "重命名群聊"))
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.renaming = true;
                        s.name.update(cx, |n, cx| {
                            n.set_value(s.title.clone(), w, cx);
                            n.focus_handle(cx).focus(w, cx);
                        });
                        cx.notify();
                    })),
            );
        }
        let scroll = self.member_strip_scroll.clone();
        let fade = p.bg;
        let chips = div()
            .relative()
            .min_w_0()
            .flex()
            .child(self.member_chips(g, cx).track_scroll(&self.member_strip_scroll))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let offset = scroll.offset().x;
                        let width = px(24.).min(bounds.size.width * 0.5);
                        let mask = |left: Pixels, angle: f32| {
                            fill(
                                Bounds::new(point(left, bounds.top()), size(width, bounds.size.height)),
                                linear_gradient(angle, linear_color_stop(fade, 0.), linear_color_stop(fade.alpha(0.), 1.)),
                            )
                        };
                        if offset < -px(0.5) {
                            window.paint_quad(mask(bounds.left(), 90.));
                        }
                        if offset > -scroll.max_offset().x + px(0.5) {
                            window.paint_quad(mask(bounds.right() - width, 270.));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        let bar = bar.when(!self.renaming, |b| b.child(chips))
            .when(archived, |b| b.child(tr(zh, "Archived", "已归档")))
            .child(self.add_member_anchor.track(mac::menu_trigger(
                mac::round_icon_button("add-agent", tr(zh, "Add member", "添加成员"), t, icon("plus", 14., p.muted), mac::RoundButtonKind::Ghost, 28.)
                    .accessibility_id("add-agent").disabled(!add)
                    .track_focus(&self.add_member_focus)
                    .aria_expanded(self.add_members)
                    .when(add, |button| button.on_click(cx.listener(|room, _, w, cx| {
                        if room.add_members {
                            room.add_members = false;
                            room.add_member_focus.focus(w, cx);
                            cx.notify();
                        } else { room.open_add_members(None, w, cx); }
                    }))),
                self.add_members,
            )))
            .child(div().flex_1())
            .child(
                div()
                    .relative()
                    .on_children_prepainted({
                        let bounds = trigger_bounds.clone();
                        move |children, _, _| {
                            if let Some(trigger) = children.first() {
                                bounds.set(*trigger);
                            }
                        }
                    })
                    .child(
                        mac::round_icon_button(
                            "group-more",
                            tr(zh, "More group actions", "更多群聊操作"),
                            t,
                            icon("ellipsis", 14., p.muted),
                            mac::RoundButtonKind::Ghost,
                            mac::BUTTON_HEIGHT,
                        )
                            .accessibility_id("group-more")
                            .track_focus(&self.more_trigger_focus)
                            .aria_expanded(self.more)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.more = !s.more;
                                if s.more {
                                    s.close_member_panel(false, w, cx);
                                    s.add_members = false;
                                    s.more_menu_focus.focus(w, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .when(self.more, |anchor| {
                        anchor.child(
                            deferred(
                                mac::menu(t)
                                .id("group-actions-menu")
                                .accessibility_id("group-actions-menu")
                                .role(Role::Menu)
                                .absolute()
                                .right_0()
                                .top_full()
                                .mt(px(6.))
                                .w(px(180.))
                                .track_focus(&self.more_menu_focus)
                                .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                                    if event.keystroke.key == "escape" {
                                        s.more = false;
                                        s.more_trigger_focus.focus(w, cx);
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                }))
                                .on_mouse_down_out(cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                                    if !trigger_bounds.get().contains(&event.position) {
                                        s.more = false;
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    mac::menu_item("rename", tr(zh, "Rename group", "重命名群聊"), t, false, !enabled)
                                        .child(tr(zh, "Rename group", "重命名群聊"))
                                        .on_click(cx.listener(|s, _, w, cx| {
                                            s.more = false;
                                            s.renaming = true;
                                            s.name.update(cx, |name, cx| {
                                                name.set_value(s.title.clone(), w, cx);
                                                name.focus_handle(cx).focus(w, cx);
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    mac::menu_item(
                                        "archive",
                                        if archived {
                                            tr(zh, "Restore group", "恢复群聊")
                                        } else {
                                            tr(zh, "Archive group", "归档群聊")
                                        },
                                        t,
                                        false,
                                        !enabled,
                                    )
                                    .child(if archived {
                                        tr(zh, "Restore group", "恢复群聊")
                                    } else {
                                        tr(zh, "Archive group", "归档群聊")
                                    })
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        s.more = false;
                                        s.more_trigger_focus.focus(w, cx);
                                        s.mutate("group.archive", json!({"archived":!archived}), w, cx)
                                    })),
                                ),
                            )
                            .with_priority(2),
                        )
                    }),
            );
        bar
    }
}

impl model_menu::Host for Room {
    const TRIGGER_ID: &'static str = "group-member-options";

    fn source<'a>(&'a self, cx: &'a App) -> model_menu::Source<'a> {
        let store = self.store.read(cx);
        let provider = self.member_panel.as_ref().map_or("", |member| member.provider.as_str());
        model_menu::Source::new(&self.member_options, provider, store, self.p, store.zh())
    }

    fn menu(&self) -> &model_menu::State { &self.member_option_menu }
    fn menu_mut(&mut self) -> &mut model_menu::State { &mut self.member_option_menu }
    fn is_open(&self) -> bool { self.member_panel.is_some() }
    fn set_open(&mut self, open: bool) {
        if !open {
            self.member_panel = None;
            self.member_handle = None;
        }
    }
    fn choose(&mut self, id: String, value: String, cx: &mut Context<Self>) {
        self.set_member_option(id, value, cx);
    }
}

impl Render for Room {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((message, fraction)) = self.jump_reveal.take() {
            cx.on_next_frame(w, move |this, _, cx| {
                if let Some(bounds) = this.list.bounds_for_item(message) {
                    let offset =
                        px((f32::from(bounds.size.height) * fraction - 48.).max(0.));
                    this.list.scroll_to(ListOffset {
                        item_ix: message,
                        offset_in_item: offset,
                    });
                } else {
                    this.jump_reveal = Some((message, fraction));
                }
                cx.notify();
            });
        }
        let zh = self.store.read(cx).zh();
        if self.composer_zh != zh {
            self.composer_zh = zh;
            self.composer.update(cx, |s, cx| {
                s.set_placeholder(tr(zh, "Message the group — @ to address an agent…", "发送群聊消息 — 使用 @ 指定智能体…"), w, cx)
            });
        }
        let p = self.p;
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .text_size(px(13.));
        if let Some(issue) = &self.issue {
            root = root.child(
                line()
                    .px(px(24.))
                    .py(px(5.))
                    .child(model::issue_text(issue, zh).to_owned())
                    .child(
                        button("retry", tr(zh, "Retry", "重试"), p, true).on_click(cx.listener(|s, _, _, cx| {
                            s.issue = None;
                            s.refresh(false, cx);
                        })),
                    ),
            );
        }
        if self.group.as_ref().is_some_and(|g| g.has_more)
            && !self.reading
            && self.issue.is_none()
            && !self.list.is_following_tail()
            && self.list.logical_scroll_top().item_ix == 0
        {
            self.refresh(true, cx);
        }
        model_menu::sync_search(self, w, cx);
        let Some(g) = &self.group else {
            return root.child(tr(zh, "Loading group chat…", "正在加载群聊…"));
        };
        root = root.child(self.header(g, cx));
        if let Some(panel) = self.member_panel_layer(g, w, cx) {
            root = root.child(panel);
        }
        if let Some(menu) = self.add_member_layer(g, cx) {
            root = root.child(menu);
        }
        if g.files_check.as_ref().is_some_and(|c| c.state == "off")
            && g.summary.members.iter().any(|m| m.mode.as_deref() == Some("read_only"))
        {
            root = root.child(div().mx(px(24.)).py(px(5.)).text_color(p.muted).child(tr(
                zh,
                "Changed-file checks are off for this folder — read-only members’ files are listed from their own tools only.",
                "此文件夹的变更文件检查已关闭 — 只读成员的文件仅按其自身工具记录列出。",
            )));
        }
        if g.has_more {
            root = root.child(
                button("older", tr(zh, "Load older messages", "加载更早的消息"), p, !self.reading)
                    .on_click(cx.listener(|s, _, _, cx| s.refresh(true, cx))),
            );
        }
        let timeline = if g.messages.is_empty() {
            column()
                .size_full()
                .justify_center()
                .items_center()
                .child(icon("users", 26., p.muted))
                .child(tr(
                    zh,
                    "A shared workspace. Private agent context.",
                    "共享工作空间，各智能体保留独立上下文。",
                ))
                .child(div().text_color(p.muted).child(tr(
                    zh,
                    "Address @All to work independently, or choose one member. Only the references you include are shared.",
                    "使用 @All 让成员独立处理，或指定一位成员。只有你附加的引用会被共享。",
                )))
                .into_any_element()
        } else {
            list(self.list.clone(), cx.processor(|s, i: usize, _, cx| s.message(i, cx)))
                .size_full()
                .into_any_element()
        };
        root = root.child(
            div().flex_1().min_h_0().px(px(24.)).flex().flex_col().items_center().child(
                div()
                    .w_full()
                    .max_w(px(920.))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().pt(px(16.)).child(timeline))
                    .child(self.compose(g, w, cx)),
            ),
        );
        if let Some(menu) = self.handoff_layer(g, cx) {
            root = root.child(menu);
        }
        root
    }
}

#[cfg(test)]
mod catalogue_jump_tests {
    use super::text_reveal_fraction;

    #[test]
    fn long_room_message_reveals_a_late_match() {
        let body = format!("{}needle", "earlier ".repeat(800));
        assert!(text_reveal_fraction(&body, "needle") > 0.95);
    }
}

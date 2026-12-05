use gpui_kit::component::input::{InputEvent, InputState};
use threadterm_client::Client;
use threadterm_client::protocol::group::{Group, Prerequisites};

use super::*;
use crate::group::{
    model::{self, tr},
    with_member_lease,
};

const MEMBER_LIMIT: usize = 6;

pub(super) struct DraftMember {
    id: u64,
    provider: String,
    handle: Entity<InputState>,
    options: DraftOptions,
    read_only: bool,
    source: Option<String>,
    updating: bool,
    _subscription: Subscription,
}

#[derive(Default)]
pub(super) struct GroupDraft {
    members: Vec<DraftMember>,
    next_id: u64,
    checks: Option<Prerequisites>,
    check_task: Option<Task<()>>,
    location: Option<String>,
    checked_providers: Vec<String>,
    check_issue: Option<String>,
    source_loading: bool,
    pub(super) selected: Option<u64>,
    add_open: bool,
    add_anchor: threadterm_mac::MenuTrigger,
    add_focus: Option<FocusHandle>,
    add_menu_focus: Option<FocusHandle>,
    chip_anchors: std::collections::HashMap<u64, threadterm_mac::MenuTrigger>,
    chip_focus: std::collections::HashMap<u64, FocusHandle>,
}

fn group_providers(
    recent: impl IntoIterator<Item = String>,
    usable: &[String],
    source: Option<&str>,
) -> Vec<String> {
    let mut members = source.into_iter().map(str::to_owned).collect::<Vec<_>>();
    for provider in recent.into_iter().chain(usable.iter().cloned()) {
        if members.len() == 2 {
            break;
        }
        if usable.contains(&provider) && !members.contains(&provider) {
            members.push(provider);
        }
    }
    members
}

fn next_handle(provider: &str, used: &[String]) -> String {
    let mut base: String = provider
        .bytes()
        .filter_map(|c| {
            (c.is_ascii_alphanumeric() || c == b'-').then_some(c.to_ascii_lowercase() as char)
        })
        .take(20)
        .collect();
    if base.is_empty() || base == "all" {
        base = "agent".into();
    }
    if !used.contains(&base) {
        return base;
    }
    for index in 2.. {
        let handle = format!("{base}-{index}");
        if !used.contains(&handle) {
            return handle;
        }
    }
    unreachable!()
}

fn raw_handle(input: &Entity<InputState>, cx: &App) -> String {
    input
        .read(cx)
        .value()
        .trim()
        .trim_start_matches('@')
        .to_owned()
}

fn member_notice(handle: &str, error: &str, zh: bool) -> String {
    if zh {
        format!("@{handle} 的会话选项未应用。{error}")
    } else {
        format!("Could not apply @{handle}’s session options. {error}")
    }
}

/// Apply the choice made in the draft against the actual newly connected catalogue.
/// The model travels in group.create too, since the delivery engine uses it on startup.
async fn configure_new_member(
    client: &Client,
    id: &str,
    options: &DraftOptions,
) -> Result<(), String> {
    with_member_lease(client, id, None, |epoch| async move {
        client.request("chat.connect", json!({
            "sessionId": id, "leaseEpoch": epoch, "operationId": operation_id(), "resume": false
        })).await.map_err(|e| e.message)?;
        options
            .apply_after_connect(id, epoch, |method, params| {
                let method = method.to_owned();
                async move { client.request(&method, params).await }
            })
            .await
    })
    .await
}

impl NewSession {
    pub(crate) fn attach_group_source(&mut self, source: Option<Session>) {
        self.group_source = source;
    }

    pub(crate) fn group_mode(&self) -> bool {
        self.preferred_provider.as_deref() == Some("group")
    }

    /// 单聊 in the draft's mode switch: back to the agent chosen before the group, else the first ready chat agent.
    pub(super) fn leave_group(&mut self, cx: &mut Context<Self>) {
        let zh = self.zh;
        let provider = self.solo_provider.clone().or_else(|| {
            let store = self.store.read(cx);
            let chat = || store.providers.iter().filter(|cap| cap.chat);
            chat()
                .find(|cap| availability(cap, zh).1 == "ready")
                .or_else(|| chat().next())
                .map(|cap| cap.id.clone())
        });
        let provider = provider.unwrap_or_else(|| "shell".into());
        self.form.seeded = Some(provider.clone());
        self.select_provider(provider, cx);
    }

    pub(super) fn enter_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(solo) = self.preferred_provider.clone().filter(|p| p != "group") {
            self.solo_provider = Some(solo);
        }
        self.preferred_provider = Some("group".into());
        self.option_generation = self.option_generation.wrapping_add(1);
        if self.group.is_some() {
            return;
        }
        self.group = Some(GroupDraft::default());
        cx.emit(DraftModeChanged);
        let generation = self.option_generation;
        let source = self.group_source.clone();
        if let Some(source) = &source {
            self.add_group_member(source.provider.clone(), Some(source.id.clone()), window, cx);
            if let Some(client) = self.store.read(cx).client() {
                self.group.as_mut().unwrap().source_loading = true;
                let id = source.id.clone();
                cx.spawn(async move |this, cx| {
                    let config = client
                        .request("session.config.read", json!({"sessionId":id}))
                        .await;
                    let _ = this.update(cx, |s, cx| {
                        if s.option_generation != generation {
                            return;
                        }
                        if s.group_source.as_ref().is_none_or(|source| source.id != id) {
                            return;
                        }
                        if let Ok(config) = config
                            && let Some(cwd) = config["cwd"].as_str()
                        {
                            s.cwd = Some(cwd.to_owned());
                        }
                        if let Some(group) = &mut s.group {
                            group.source_loading = false;
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        self.refresh_group_checks(cx);
    }

    pub(super) fn refresh_group_checks(&mut self, cx: &mut Context<Self>) {
        let Some(group) = &mut self.group else { return };
        if group.source_loading {
            return;
        }
        let store = self.store.read(cx);
        let location = self.project.as_ref().and_then(|id| {
            store
                .projects
                .iter()
                .find(|p| &p.id == id)
                .map(|p| creation_cwd(self.cwd.as_deref(), &p.path))
        });
        let providers = store
            .providers
            .iter()
            .filter(|p| !matches!(p.id.as_str(), "shell" | "custom"))
            .map(|p| p.id.clone())
            .collect::<Vec<_>>();
        if providers.is_empty()
            || (group.location == location && group.checked_providers == providers)
        {
            return;
        }
        let Some(client) = store.client() else { return };
        group.location.clone_from(&location);
        group.checked_providers.clone_from(&providers);
        group.checks = None;
        group.check_issue = None;
        let mut params = json!({"providers":providers});
        if let Some(cwd) = &location {
            params["cwd"] = json!(cwd);
        }
        let request = client.call::<Prerequisites>("group.prerequisites", params);
        group.check_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |s, cx| {
                let Some(group) = &mut s.group else { return };
                if group.location != location || group.checked_providers != providers {
                    return;
                }
                match result {
                    Ok(checks) => group.checks = Some(checks),
                    Err(error) => group.check_issue = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn seed_group_members(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = &self.group else { return };
        // Only seed an untouched draft, including a draft pinned to one prior session.
        if group.next_id > u64::from(self.group_source.is_some()) {
            return;
        }
        let Some(checks) = &group.checks else { return };
        let store = self.store.read(cx);
        let mut sessions = store
            .sessions
            .iter()
            .filter(|s| s.mode == "chat")
            .collect::<Vec<_>>();
        sessions.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let recent = sessions
            .into_iter()
            .map(|s| s.provider.clone())
            .collect::<Vec<_>>();
        let usable = checks
            .providers
            .iter()
            .filter(|c| c.usable)
            .map(|c| c.provider.clone())
            .collect::<Vec<_>>();
        let source = self.group_source.as_ref().map(|s| s.provider.as_str());
        let defaults = group_providers(recent, &usable, source);
        for provider in defaults.into_iter().skip(usize::from(source.is_some())) {
            self.add_group_member(provider, None, w, cx);
        }
    }

    fn add_group_member(
        &mut self,
        provider: String,
        source: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let group = self.group.as_mut()?;
        if group.members.len() >= MEMBER_LIMIT {
            return None;
        }
        let id = group.next_id;
        group.next_id += 1;
        let used = group
            .members
            .iter()
            .map(|m| raw_handle(&m.handle, cx))
            .collect::<Vec<_>>();
        let value = next_handle(&provider, &used);
        let handle = cx.new(|cx| {
            let mut input = InputState::new(w, cx);
            input.set_value(value, w, cx);
            input
        });
        let subscription = cx.subscribe(&handle, |_, _, _: &InputEvent, cx| cx.notify());
        let mut options = DraftOptions::default();
        options.begin_refresh();
        group.members.push(DraftMember {
            id,
            provider: provider.clone(),
            handle,
            options,
            read_only: false,
            source: source.clone(),
            updating: false,
            _subscription: subscription,
        });
        let store = self.store.clone();
        let generation = self.option_generation;
        cx.spawn(async move |this, cx| {
            let mut options = if let Some(source) = &source {
                let result = store
                    .read_with(cx, |s, _| {
                        s.request("chat.options", json!({"sessionId": source}))
                    })
                    .await;
                result
                    .map(|state| DraftOptions::from_chat_options(&state))
                    .unwrap_or_default()
            } else {
                DraftOptions::seed_from_provider(&store, &provider, cx).await
            };
            if source.is_none() {
                let preferred = store.read_with(cx, |store, _| {
                    crate::settings::default_model(store.browser_profile_root(), &provider)
                });
                if let Some(model) = options.model().cloned() {
                    if let Some(preferred) =
                        preferred.filter(|value| model.choices.iter().any(|(id, _)| id == value))
                    {
                        options.select(&model.id, &preferred);
                    } else if let Some(default) = model.recommended {
                        options.show_preferred_model(&default);
                    }
                }
            }
            let _ = this.update(cx, |s, cx| {
                if s.option_generation != generation {
                    return;
                }
                if let Some(member) = s.group.as_mut().and_then(|g| {
                    g.members
                        .iter_mut()
                        .find(|m| m.id == id && m.provider == provider)
                }) {
                    member.options = options;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
        Some(id)
    }

    pub(super) fn group_member(&self) -> Option<&DraftMember> {
        let group = self.group.as_ref()?;
        group.members.iter().find(|m| Some(m.id) == group.selected)
    }

    pub(super) fn select_member_option(&mut self, id: &str, value: &str, cx: &mut Context<Self>) {
        let Some(group) = &mut self.group else { return };
        let Some(member) = group
            .members
            .iter_mut()
            .find(|m| Some(m.id) == group.selected)
        else {
            return;
        };
        if member.updating {
            return;
        }
        let Some(source) = member.source.clone() else {
            if member.options.select(id, value) {
                cx.notify();
            }
            return;
        };
        let store = self.store.read(cx);
        let Some(client) = store.client() else { return };
        let held_epoch = store.epoch(&source);
        let (seat, id, value) = (member.id, id.to_owned(), value.to_owned());
        member.updating = true;
        cx.spawn(async move |this, cx| {
            let target = &source;
            let runtime = &client;
            let result = with_member_lease(runtime, target, held_epoch, |epoch| async move {
                runtime.request("chat.connect", json!({
                    "sessionId": target, "leaseEpoch": epoch, "operationId": operation_id(), "resume": true
                })).await.map_err(|e| e.message)?;
                let state = runtime.request("chat.option.set", json!({
                    "sessionId": target, "leaseEpoch": epoch, "optionId": id,
                    "value": value, "operationId": operation_id(),
                })).await.map_err(|e| e.message)?;
                match state.pointer("/error/message").and_then(Value::as_str) {
                    Some(error) => Err(error.to_owned()),
                    None => Ok(()),
                }
            }).await;
            let live = client.request("chat.options", json!({"sessionId":source})).await;
            let _ = this.update(cx, |s, cx| {
                let Some(member) = s.group.as_mut().and_then(|g| g.members.iter_mut().find(|m| m.id == seat && m.source.as_deref() == Some(source.as_str()))) else { return };
                member.updating = false;
                if let Ok(live) = live {
                    member.options = DraftOptions::from_chat_options(&live);
                }
                if let Err(error) = result {
                    s.error = Some(member_notice(&raw_handle(&member.handle, cx), &error, s.zh));
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn member_rows(&self) -> Option<(&[crate::chat::UiOption], &str)> {
        let member = self.group_member()?;
        Some((member.options.rows(), &member.provider))
    }

    pub(super) fn group_ready(&self, cx: &App) -> bool {
        let Some(group) = &self.group else {
            return false;
        };
        let Some(checks) = &group.checks else {
            return false;
        };
        self.project.is_some()
            && !group.source_loading
            && !group.members.is_empty()
            && group.members.iter().all(|m| {
                !m.updating
                    && checks
                        .providers
                        .iter()
                        .any(|c| c.provider == m.provider && c.usable)
            })
            && model::valid_handles(
                &group
                    .members
                    .iter()
                    .map(|m| raw_handle(&m.handle, cx))
                    .collect::<Vec<_>>(),
            )
            && group
                .members
                .iter()
                .all(|m| !raw_handle(&m.handle, cx).is_empty())
    }

    fn group_prerequisite_notice(&self, cx: &App) -> Option<String> {
        let group = self.group.as_ref()?;
        if let Some(issue) = &group.check_issue {
            return Some(issue.clone());
        }
        let checks = group.checks.as_ref()?;
        let mut issues = Vec::new();
        if self.project.is_none() {
            issues.push(tr(self.zh, "Choose a project first.", "请先选择项目。").to_owned());
        }
        if !checks.providers.iter().any(|p| p.usable) {
            issues.push(
                tr(
                    self.zh,
                    "A group needs an available chat agent.",
                    "群聊至少需要一个可用的聊天智能体。",
                )
                .to_owned(),
            );
        } else if group.members.iter().any(|m| {
            !checks
                .providers
                .iter()
                .any(|p| m.provider == p.provider && p.usable)
        }) {
            issues.push(
                tr(
                    self.zh,
                    "A selected agent is unavailable.",
                    "所选智能体不可用。",
                )
                .to_owned(),
            );
        }
        if !checks.git.found || checks.folder.as_ref().is_some_and(|f| !f.repository) {
            issues.push(
                tr(
                    self.zh,
                    "Changed-file checks are off for this folder.",
                    "此文件夹的变更文件检查已关闭。",
                )
                .to_owned(),
            );
        }
        let handles = group
            .members
            .iter()
            .map(|m| raw_handle(&m.handle, cx))
            .collect::<Vec<_>>();
        if handles.iter().any(String::is_empty) || !model::valid_handles(&handles) {
            issues.push(tr(self.zh, "Use unique handles of 1–24 lowercase letters, digits or hyphens. All is reserved.",
                "请输入唯一昵称：1–24 个小写字母、数字或连字符。all 为保留名称。").to_owned());
        }
        (!issues.is_empty()).then(|| issues.join(if self.zh { "" } else { " " }))
    }

    pub(super) fn submit_group(&mut self, send: bool, cx: &mut Context<Self>) {
        if self.busy || !self.group_ready(cx) {
            return;
        }
        let group = self.group.as_ref().unwrap();
        if group.selected.is_some() || group.add_open {
            return;
        }
        let Some(cwd) = group.location.clone() else {
            return;
        };
        let store = self.store.read(cx);
        let Some(client) = store.client() else { return };
        let prompt = self
            .draft_input
            .as_ref()
            .map(|draft| draft.read(cx).value().to_string())
            .unwrap_or_default();
        if send && prompt.trim().is_empty() {
            return;
        }
        let mut members = Vec::new();
        let mut choices = Vec::new();
        for member in &group.members {
            let handle = raw_handle(&member.handle, cx);
            let mut row = json!({
                "provider": member.provider, "handle": handle,
                "mode": if member.read_only { "read_only" } else { "default" },
            });
            if member.options.has_explicit_model()
                && let Some(model) = member.options.model()
            {
                row["model"] = json!(&model.value);
            }
            if member.source.is_none() {
                choices.push((handle, member.options.clone()));
            }
            members.push(row);
        }
        let title =
            draft_title(&prompt).unwrap_or_else(|| tr(self.zh, "Group chat", "群聊").to_owned());
        let mut params = json!({
            "cwd": cwd, "projectId": self.project, "members": members, "title": title,
        });
        if let Some(source) = &self.group_source {
            params["fromSessionId"] = json!(&source.id);
        }
        if self
            .create_receipt
            .as_ref()
            .is_none_or(|(previous, _)| previous != &params)
        {
            self.create_receipt = Some((params.clone(), operation_id()));
        }
        params["operationId"] = json!(&self.create_receipt.as_ref().unwrap().1);
        let request = client.call::<Group>("group.create", params);
        let visit = self.shell.upgrade().map(|shell| shell.read(cx).draft_visit);
        let (store, shell, form, zh) = (
            self.store.clone(),
            self.shell.clone(),
            cx.entity_id(),
            self.zh,
        );
        self.busy = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let group = match request.await {
                Ok(group) => group,
                Err(error) => {
                    let _ = this.update(cx, |s, cx| {
                        s.busy = false;
                        s.error = Some(model::issue_text(&error.to_string(), zh).to_owned());
                        cx.notify();
                    });
                    return;
                }
            };
            let mut notices = Vec::new();
            for member in &group.summary.members {
                if let Some((_, options)) = choices.iter().find(|(handle, _)| *handle == member.handle)
                    && let Err(error) = configure_new_member(&client, &member.session_id, options).await
                {
                    notices.push(member_notice(&member.handle, &error, zh));
                }
            }
            if send {
                let handles = group.summary.members.iter().map(|m| m.handle.as_str()).collect::<Vec<_>>();
                let mentions = model::mentions(&prompt, &handles, &[]);
                if let Err(error) = client.request("group.send", json!({
                    "id":group.summary.id, "text":prompt, "to":mentions.to, "operationId":operation_id(),
                })).await {
                    notices.push(format!("{} {}", tr(zh, "The first message could not be sent.", "首条消息未能发送。"), model::issue_text(&error.to_string(), zh)));
                }
            }
            store.update(cx, |store, cx| {
                store.groups.retain(|g| g.id != group.summary.id);
                store.groups.push(group.summary.clone());
                store.reload_soon(cx);
                cx.notify();
            });
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                s.create_receipt = None;
                cx.notify();
            });
            let key = crate::group::tab_key(&group.summary.id);
            let _ = shell.update(cx, |s, cx| {
                s.created_group_if_draft(form, visit, key, (!notices.is_empty()).then(|| notices.join(if zh { "" } else { " " })), cx);
            });
        }).detach();
        cx.notify();
    }
}
use crate::chat::model_menu;
use crate::group::member_panel;
use threadterm_mac as mac;

impl NewSession {
    pub(super) fn close_group_layers(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.close_group_add(false, w, cx);
        self.close_group_member(false, w, cx);
    }

    fn close_group_add(&mut self, restore: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(group) = &mut self.group
            && std::mem::take(&mut group.add_open)
        {
            if restore && let Some(focus) = &group.add_focus {
                focus.focus(w, cx);
            }
            cx.notify();
        }
    }

    fn close_group_member(&mut self, restore: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(group) = &mut self.group
            && let Some(id) = group.selected.take()
        {
            self.form.model_menu = model_menu::State::default();
            if restore && let Some(focus) = group.chip_focus.get(&id) {
                focus.focus(w, cx);
            }
            cx.notify();
        }
    }

    fn open_group_member(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        self.close_group_add(false, w, cx);
        let Some(group) = &mut self.group else { return };
        if group.selected == Some(id) {
            self.close_group_member(true, w, cx);
            return;
        }
        let Some(member) = group.members.iter().find(|m| m.id == id) else {
            return;
        };
        group.selected = Some(id);
        self.form.model_menu = model_menu::State::embedded(true);
        member.handle.read(cx).focus_handle(cx).focus(w, cx);
        cx.notify();
    }

    pub(super) fn render_group_members(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (p, zh) = (self.p, self.zh);
        let store = self.store.read(cx);
        let Some(group) = &mut self.group else {
            return div().into_any_element();
        };
        let mut row = div().flex().flex_wrap().items_center().gap(px(6.)).child(
            div()
                .text_size(px(12.))
                .text_color(p.muted)
                .child(tr(zh, "Members", "成员")),
        );
        for member in &group.members {
            let id = member.id;
            let handle = raw_handle(&member.handle, cx);
            let options = member_panel::member_summary(member.options.rows(), zh);
            let extras = [
                options.as_str(),
                if member.read_only {
                    tr(zh, "Read-only", "只读")
                } else {
                    ""
                },
                if member.source.is_some() {
                    tr(zh, "Current session", "当前会话")
                } else {
                    ""
                },
            ];
            let summary = extras
                .into_iter()
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let focus = group
                .chip_focus
                .entry(id)
                .or_insert_with(|| cx.focus_handle().tab_stop(true))
                .clone();
            let anchor = group.chip_anchors.entry(id).or_default();
            let key = SharedString::from(format!("draft-group-member-{id}"));
            row = row.child(
                anchor
                    .track(member_panel::chip(
                        key.clone(),
                        &member.provider,
                        &handle,
                        "",
                        "",
                        &summary,
                        group.selected == Some(id),
                        p,
                    ))
                    .accessibility_id(key)
                    .track_focus(&focus)
                    .on_click(cx.listener(move |s, _, w, cx| s.open_group_member(id, w, cx)))
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            s.open_group_member(id, w, cx);
                            cx.stop_propagation();
                            w.prevent_default();
                        }
                    })),
            );
        }
        let add_label = tr(zh, "Add member", "添加成员");
        let enabled = !self.busy && group.members.len() < MEMBER_LIMIT && group.checks.is_some();
        let add_open = group.add_open;
        let add_focus = group
            .add_focus
            .get_or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        row = row.child(
            group.add_anchor.track(mac::menu_trigger(
                mac::round_icon_button(
                    "draft-group-add",
                    add_label,
                    p.into(),
                    icon("plus", 14., p.muted),
                    mac::RoundButtonKind::Ghost,
                    mac::FIELD_HEIGHT,
                )
                .accessibility_id("draft-group-add")
                .track_focus(&add_focus)
                .disabled(!enabled)
                .on_click(cx.listener(move |s, _, w, cx| {
                    if s.group.as_ref().is_some_and(|group| group.add_open) {
                        s.close_group_add(true, w, cx);
                        return;
                    }
                    s.close_group_member(false, w, cx);
                    if let Some(group) = &mut s.group {
                        group.add_open = true;
                        group
                            .add_menu_focus
                            .get_or_insert_with(|| cx.focus_handle())
                            .focus(w, cx);
                        cx.notify();
                    }
                })),
                add_open,
            )),
        );

        let mut content = div().flex().flex_col().gap(px(4.)).child(row);
        if let Some(notice) = self.group_prerequisite_notice(cx) {
            content = content.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(notice)
                    .id("draft-group-prerequisites")
                    .accessibility_id("draft-group-prerequisites"),
            );
        }
        let group = self.group.as_ref().unwrap();
        if add_open
            && let Some(bounds) = group.add_anchor.bounds()
            && let Some(checks) = &group.checks
        {
            let rows = member_panel::provider_rows(
                &store.providers,
                checks,
                group.members.iter().map(|m| m.provider.as_str()),
                zh,
            );
            let popup = member_panel::add_menu(p, zh, rows, |item, button| {
                button.on_click(cx.listener(move |s, _, w, cx| {
                    s.close_group_add(!item.usable, w, cx);
                    if item.usable {
                        if let Some(id) = s.add_group_member(item.id.clone(), None, w, cx) {
                            s.open_group_member(id, w, cx);
                        }
                    } else if let Some(capability) = s
                        .store
                        .read(cx)
                        .providers
                        .iter()
                        .find(|cap| cap.id == item.id)
                        .cloned()
                    {
                        s.remedy(&capability, w, cx);
                    }
                }))
            })
            .max_h((bounds.origin.y - px(12.)).max(px(40.)))
            .overflow_y_scroll()
            .when_some(group.add_menu_focus.as_ref(), |menu, focus| {
                menu.track_focus(focus)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => s.close_group_add(true, w, cx),
                    "down" => w.focus_next(cx),
                    "up" => w.focus_prev(cx),
                    _ => return,
                }
                w.prevent_default();
                cx.stop_propagation();
            }));
            // This picker belongs to the composer, so it opens upward. That keeps
            // the creation actions visible on short windows. The occluding scrim
            // also catches clicks in the composer body, which otherwise belongs to
            // a separately managed input element and can miss `on_mouse_down_out`.
            let viewport = w.viewport_size();
            content = content
                .child(deferred(anchored().position(point(px(0.), px(0.))).child(
                    div()
                        .id("group-add-member-scrim")
                        .w(viewport.width)
                        .h(viewport.height)
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|s, _, w, cx| s.close_group_add(true, w, cx)),
                        ),
                )))
                .child(deferred(
                    mac::menu_above(bounds, mac::MenuAlignment::Leading).child(popup),
                ).with_priority(1));
        }
        if let Some(member) = self.group_member() {
            let anchor = self
                .group
                .as_ref()
                .and_then(|group| group.chip_anchors.get(&member.id))
                .and_then(mac::MenuTrigger::bounds);
            if let Some(bounds) = anchor {
                let panel = self.render_draft_member_panel(w, cx);
                content = content.child(deferred(
                    mac::menu_below(bounds, mac::MenuAlignment::Leading).child(panel),
                ));
            } else {
                cx.on_next_frame(w, |_, _, cx| cx.notify());
            }
        }
        content.into_any_element()
    }

    fn render_draft_member_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        model_menu::sync_search(self, w, cx);
        let member = self.group_member().unwrap();
        let id = member.id;
        let p = self.p;
        let zh = self.zh;
        let source = member.source.clone();
        let store = self.store.read(cx);
        let busy = source
            .as_deref()
            .and_then(|id| store.session(id))
            .is_some_and(|session| {
                matches!(session.status.as_str(), "working" | "running" | "queued")
            });
        let handle = &member.handle;
        let name = store
            .providers
            .iter()
            .find(|provider| provider.id == member.provider)
            .map_or_else(
                || crate::tiles::usage_provider_name(&member.provider),
                |p| p.name.as_str(),
            );
        let name = name.to_owned();
        let read_only = member.read_only;
        let editable = !self.busy && !busy && !member.updating;
        let note = busy.then(|| member_panel::busy_note(&raw_handle(handle, cx), zh));
        let mut footer = div().flex().items_center().gap(px(6.));
        if let Some(source) = source {
            let open = tr(zh, "Open its session", "打开它的会话");
            let shell = self.shell.clone();
            footer = footer
                .child(
                    mac::button(
                        "group-member-open-chat",
                        open,
                        p.into(),
                        mac::ButtonKind::Ghost,
                    )
                    .accessibility_id("group-member-open-chat")
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.close_group_member(false, w, cx);
                        let shell = shell.clone();
                        let source = source.clone();
                        w.defer(cx, move |w, cx| {
                            let _ = shell.update(cx, |s, cx| s.open_session(source, w, cx));
                        });
                    })),
                )
                .child(div().text_size(px(11.)).text_color(p.muted).child(tr(
                    zh,
                    "Current session",
                    "当前会话",
                )));
        }
        let removable =
            member.source.is_none() && self.group.as_ref().is_some_and(|g| g.members.len() > 1);
        let remove = tr(zh, "Remove from group", "移出群聊");
        footer = footer.child(div().flex_1()).child(
            mac::button(
                "group-member-remove",
                remove,
                p.into(),
                mac::ButtonKind::Ghost,
            )
            .accessibility_id("group-member-remove")
            .text_color(p.danger)
            .disabled(!removable || self.busy)
            .on_click(cx.listener(move |s, _, w, cx| {
                s.close_group_member(false, w, cx);
                if let Some(group) = &mut s.group {
                    group.members.retain(|member| member.id != id);
                    if let Some(focus) = &group.add_focus {
                        focus.focus(w, cx);
                    }
                    cx.notify();
                }
            })),
        );
        let editor = div()
            .child(model_menu::render_embedded(self, w, cx, editable))
            .child(member_panel::mode_row(
                p,
                zh,
                read_only,
                editable,
                |read_only, button| {
                    button.on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(member) = s
                            .group
                            .as_mut()
                            .and_then(|g| g.members.iter_mut().find(|m| m.id == id))
                        {
                            member.read_only = read_only;
                            cx.notify();
                        }
                    }))
                },
            ))
            .into_any_element();
        member_panel::panel(
            p,
            zh,
            &member.provider,
            &name,
            handle,
            editor,
            note.as_deref(),
            footer,
        )
        .on_mouse_down_out(cx.listener(move |s, e: &MouseDownEvent, w, cx| {
            if !s
                .group
                .as_ref()
                .and_then(|g| g.chip_anchors.get(&id))
                .and_then(mac::MenuTrigger::bounds)
                .is_some_and(|bounds| bounds.contains(&e.position))
            {
                s.close_group_member(false, w, cx);
            }
        }))
        .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| {
            if event.keystroke.key == "escape" {
                if !model_menu::embedded_key(s, event, w, cx) {
                    s.close_group_member(true, w, cx);
                }
                w.prevent_default();
                cx.stop_propagation();
            }
        }))
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{MEMBER_LIMIT, group_providers, member_notice, next_handle};
    use crate::group::model;

    #[test]
    fn default_members_prefer_recent_available_agents_without_duplicates() {
        let usable = ["codex", "kimi", "pi"].map(str::to_owned);
        let recent = ["unavailable", "pi", "pi", "kimi"].map(str::to_owned);
        assert_eq!(
            group_providers(recent.clone(), &usable, None),
            ["pi", "kimi"]
        );
        assert_eq!(
            group_providers(recent, &usable, Some("codex")),
            ["codex", "pi"]
        );
        assert_eq!(group_providers([], &usable, None), ["codex", "kimi"]);
        assert_eq!(group_providers([], &usable[..1], None), ["codex"]);
    }

    #[test]
    fn auto_handles_are_valid_with_duplicates_and_reserved_names() {
        let mut handles = Vec::new();
        for _ in 0..MEMBER_LIMIT {
            handles.push(next_handle("Codex", &handles));
        }
        assert_eq!(handles.len(), 6);
        assert_eq!(handles[5], "codex-6");
        assert!(model::valid_handles(&handles));
        assert_eq!(next_handle("all", &handles), "agent");
        assert!(!model::valid_handles(&["all".into()]));
        assert!(!model::valid_handles(&["codex".into(), "codex".into()]));
    }

    #[test]
    fn refusal_notice_names_the_member() {
        assert_eq!(
            member_notice("codex", "option_not_available:speed", false),
            "Could not apply @codex’s session options. option_not_available:speed"
        );
    }
}
